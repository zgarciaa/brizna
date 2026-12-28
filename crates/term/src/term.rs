//! Terminal state and translation of VT sequences (via `vte`) into grid
//! operations.
//!
//! Covers what pwsh/PSReadLine, ConPTY and common TUIs use: text with
//! autowrap and wide characters, cursor movement, erasing, line/char
//! insertion and deletion, scroll regions, alternate screen, full SGR
//! (16/256/truecolor, underline styles), DSR/DA1–3, DECREQTPARM, tab stops,
//! the DEC special graphics and British charsets in G0–G3 with SI/SO, the
//! window title via OSC 0/2, command blocks via
//! OSC 133 (`prompts.rs`, `blocks.rs`), the working directory via OSC 7
//! and OSC 9;9 (`cwd.rs`) and grapheme clusters
//! (zero-width codepoints join the previous cell, see `grapheme.rs`).
//! On resize the primary screen is rewrapped (`reflow.rs`) and the
//! scrollback laid out again at the new width. Text selection lives in
//! `selection.rs`; OSC 52 clipboard writes are taken out of the byte stream
//! before the parser (`osc52.rs`).
//! Mouse modes (1000/1002/1003, SGR 1006) are tracked in `Modes`; the app
//! encodes the reports.

use crate::blocks::BlockList;
use crate::cell::{Cell, GRAPHEME, SPACER, WIDE};
use crate::grapheme::{GraphemeTable, MAX_CLUSTER_BYTES};
use crate::grid::{Row, Screen};
use crate::link::{self, LinkTable};
use crate::osc52::Osc52;
use crate::reflow::{self, CursorPos};
use crate::scrollback::Scrollback;
use crate::style::{Attrs, Color, Style, StyleId, StyleTable};
use crate::tables::Tables;
use std::time::Instant;
use unicode_width::UnicodeWidthChar;
use vte::{Params, Perform};

mod cwd;
mod hints;
mod links;
mod notices;
mod prompts;
mod search;
mod selection;
mod view;
pub use cwd::{Cwd, CwdKind};
pub use hints::{Hint, Hints};
pub use links::{LinkHit, LinkSpan};
pub use notices::{Finished, Notices};
pub use prompts::PromptInfo;
pub use search::{MATCH_CAP, SearchHit, SearchStatus, SearchStep};
pub use selection::{SelectionKind, SelectionView, Side, WORD_SEPARATORS};
pub use view::ViewLayout;

/// Cursor shape requested by the application (DECSCUSR).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorStyle {
    /// Whatever the user configured.
    #[default]
    Default,
    Block,
    Underline,
    Bar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseMode {
    #[default]
    Off,
    Click,
    Drag,
    Motion,
}

#[derive(Clone, Copy, Debug)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub autowrap: bool,
    pub origin: bool,
    pub insert: bool,
    pub linefeed_newline: bool,
    pub cursor_visible: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub mouse: MouseMode,
    pub sgr_mouse: bool,
    pub sync_output: bool,
    /// win32-input-mode (`CSI ? 9001 h`, Windows Terminal): keys go as
    /// `CSI Vk;Sc;Uc;Kd;Cs;Rc _`. ConPTY turns it on at startup.
    pub win32_input: bool,
    /// DECSCNM (`CSI ? 5 h`): the whole screen is drawn in reverse video.
    pub reverse_screen: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            app_cursor: false,
            app_keypad: false,
            autowrap: true,
            origin: false,
            insert: false,
            linefeed_newline: false,
            cursor_visible: true,
            bracketed_paste: false,
            focus_events: false,
            mouse: MouseMode::Off,
            sgr_mouse: false,
            sync_output: false,
            win32_input: false,
            reverse_screen: false,
        }
    }
}

/// A 94-char set designated into G0–G3.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Charset {
    #[default]
    Ascii,
    DecSpecial,
    /// UK: `#` is `£`.
    British,
}

impl Charset {
    /// The set an `ESC ( F` (or `)`, `*`, `+`) final byte names; `None`
    /// for one brizna does not have (taken as a no-op, as xterm does). The
    /// DEC alternate ROM sets are ASCII (`1`) and DEC graphics (`2`), as in
    /// xterm.
    fn of(byte: u8) -> Option<Charset> {
        match byte {
            b'B' | b'1' => Some(Charset::Ascii),
            b'0' | b'2' => Some(Charset::DecSpecial),
            b'A' => Some(Charset::British),
            _ => None,
        }
    }
}

/// The G0–G3 designations and which of G0 or G1 is shifted into GL (SI and
/// SO; the VT220 locking and single shifts into G2/G3 are not supported).
/// Saved and restored with the cursor (DECSC/DECRC), as in xterm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Charsets {
    g: [Charset; 4],
    /// 0 (SI) or 1 (SO).
    gl: usize,
}

#[derive(Clone, Copy, Debug, Default)]
struct Cursor {
    row: usize,
    col: usize,
    /// The last char landed on the last column; the next one wraps.
    pending_wrap: bool,
}

#[derive(Clone, Copy, Debug)]
struct SavedCursor {
    cursor: Cursor,
    style: Style,
    origin: bool,
    charsets: Charsets,
}

pub struct Term {
    parser: vte::Parser,
    osc52: Osc52,
    s: State,
}

/// The kitty keyboard protocol's flags stack of one screen
/// (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), as Ghostty keeps
/// it: a ring of 8 entries; `stack[idx]` holds the current flags and
/// entry 0 the flags before any push.
#[derive(Clone, Copy, Default)]
struct KittyFlags {
    stack: [u8; 8],
    idx: u8,
}

impl KittyFlags {
    /// The five flags the protocol defines.
    const MASK: u8 = 0b1_1111;

    fn current(&self) -> u8 {
        self.stack[self.idx as usize]
    }

    /// `CSI > flags u`; past 8 entries the oldest is dropped.
    fn push(&mut self, flags: u8) {
        self.idx = (self.idx + 1) % self.stack.len() as u8;
        self.stack[self.idx as usize] = flags & Self::MASK;
    }

    /// `CSI < n u`; popping every entry resets the flags to 0.
    fn pop(&mut self, n: usize) {
        if n >= self.idx as usize {
            *self = Self::default();
            return;
        }
        for _ in 0..n {
            self.stack[self.idx as usize] = 0;
            self.idx -= 1;
        }
    }

    /// `CSI = flags ; mode u`: 1 sets the flags, 2 adds them, 3 removes them.
    fn set(&mut self, flags: u8, mode: usize) {
        let (cur, flags) = (self.current(), flags & Self::MASK);
        self.stack[self.idx as usize] = match mode {
            2 => cur | flags,
            3 => cur & !flags,
            _ => flags,
        };
    }
}

struct State {
    screens: [Screen; 2],
    alt: bool,
    /// Kitty keyboard flags of the primary and the alternate screen.
    kitty: [KittyFlags; 2],
    scrollback: Scrollback,
    cursor: Cursor,
    saved: [Option<SavedCursor>; 2],
    style: Style,
    style_id: StyleId,
    styles: StyleTable,
    graphemes: GraphemeTable,
    links: LinkTable,
    /// The open OSC 8 link printed chars get (0: none).
    link_id: u16,
    /// Scratch: the key of the OSC 8 link being opened.
    link_buf: String,
    /// Scratch: mark bitsets for `collect` (styles, graphemes, links).
    gc_marks: Vec<u64>,
    /// Scratch: the cluster being built when a zero-width codepoint arrives.
    cluster_buf: String,
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,
    modes: Modes,
    cursor_style: CursorStyle,
    charsets: Charsets,
    last_char: Option<char>,
    title: Option<String>,
    /// What the UI may tell the user about (see `notices.rs`).
    notices: Notices,
    responses: Vec<u8>,
    display_offset: usize,
    /// The view laid out by the last `Term::anchor_view` (see `view.rs`).
    vt: view::ViewTable,
    /// Absolute line of the screen's first row: rows pushed into the
    /// scrollback so far (see `selection.rs`). Never below its length.
    top_line: u64,
    selection: Option<selection::Selection>,
    /// Command blocks from OSC 133 marks (see `prompts.rs`).
    blocks: BlockList,
    /// `OSC 133 ; A` marks taken so far (`Term::prompt_count`).
    prompts: u64,
    /// The working directory from OSC 7 / OSC 9;9 (see `cwd.rs`).
    cwd: cwd::CwdState,
    /// Scratch: the blocks' marks while a resize lays rows out again.
    spots: Vec<reflow::Spot>,
    /// The scrollback search, while one is open (see `search.rs`).
    search: Option<Box<search::Search>>,
    /// Bumped when lines are laid out again or cleared (resize, ED 3,
    /// RIS): absolute lines no longer hold the same text.
    layout_gen: u64,
    /// When the terminal was created: block times count from here.
    epoch: Instant,
    /// Tests: the clock `now_ms` reads instead of `epoch`.
    #[cfg(test)]
    fake_ms: Option<u32>,
    full_damage: bool,
    cols: usize,
    lines: usize,
}

fn default_tabs(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c % 8 == 0 && c != 0).collect()
}

impl Term {
    pub fn new(cols: usize, lines: usize, scrollback_lines: usize) -> Self {
        let (cols, lines) = (cols.max(1), lines.max(1));
        Self {
            parser: vte::Parser::new(),
            osc52: Osc52::new(),
            s: State {
                screens: [Screen::new(cols, lines), Screen::new(cols, lines)],
                alt: false,
                scrollback: Scrollback::new(scrollback_lines, cols),
                cursor: Cursor::default(),
                saved: [None, None],
                style: Style::default(),
                style_id: 0,
                styles: StyleTable::new(),
                graphemes: GraphemeTable::new(),
                links: LinkTable::new(),
                link_id: 0,
                link_buf: String::new(),
                gc_marks: Vec::new(),
                cluster_buf: String::new(),
                top: 0,
                bottom: lines - 1,
                tabs: default_tabs(cols),
                modes: Modes::default(),
                kitty: [KittyFlags::default(); 2],
                cursor_style: CursorStyle::Default,
                charsets: Charsets::default(),
                last_char: None,
                title: None,
                notices: Notices::default(),
                responses: Vec::new(),
                display_offset: 0,
                vt: view::ViewTable::default(),
                top_line: 0,
                selection: None,
                blocks: BlockList::new(),
                prompts: 0,
                spots: Vec::new(),
                search: None,
                layout_gen: 0,
                cwd: cwd::CwdState::new(),
                epoch: Instant::now(),
                #[cfg(test)]
                fake_ms: None,
                full_damage: true,
                cols,
                lines,
            },
        }
    }

    /// Feeds PTY output bytes.
    pub fn advance(&mut self, bytes: &[u8]) {
        let Term { parser, osc52, s } = self;
        osc52.feed(bytes, |b| parser.advance(s, b));
    }

    /// Text the application asked to put on the clipboard (OSC 52), if
    /// any since the last call; only the newest write is kept.
    pub fn take_clipboard_write(&mut self) -> Option<String> {
        self.osc52.take()
    }

    pub fn cols(&self) -> usize {
        self.s.cols
    }

    pub fn lines(&self) -> usize {
        self.s.lines
    }

    pub fn modes(&self) -> &Modes {
        &self.s.modes
    }

    /// The kitty keyboard protocol flags the app set on the current
    /// screen (`CSI > flags u` and the rest; `CSI ? u` reports them); 0
    /// when it set none. The app encodes keys with them (`kitty.rs` in
    /// brizna-app).
    pub fn keyboard_flags(&self) -> u8 {
        self.s.kitty[self.s.alt as usize].current()
    }

    pub fn styles(&self) -> &StyleTable {
        &self.s.styles
    }

    /// Tables for cells of the screens (scrollback rows bring their own).
    pub fn tables(&self) -> Tables<'_> {
        Tables::new(&self.s.styles, &self.s.graphemes, &self.s.links)
    }

    pub fn cursor_style(&self) -> CursorStyle {
        self.s.cursor_style
    }

    pub fn is_alt_screen(&self) -> bool {
        self.s.alt
    }

    pub fn scrollback_len(&self) -> usize {
        self.s.scrollback.len()
    }

    pub fn scrollback_cell_bytes(&self) -> usize {
        self.s.scrollback.cell_bytes()
    }

    /// Heap bytes owned by the scrollback (see `Scrollback::heap_bytes`).
    pub fn scrollback_heap_bytes(&self) -> usize {
        self.s.scrollback.heap_bytes()
    }

    /// Stored (trimmed) length of scrollback line `idx`, `0` = the oldest.
    #[cfg(test)]
    pub(crate) fn scrollback_line_len(&mut self, idx: usize) -> usize {
        self.s.scrollback.row(idx).map_or(0, |(cells, _)| cells.len())
    }

    /// Cursor position in the view (row, col), if it should be drawn.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        let s = &self.s;
        if !s.modes.cursor_visible {
            return None;
        }
        s.view_row_in(s.top_line + s.cursor.row as u64).map(|row| (row, s.cursor.col))
    }

    /// Pending replies for the PTY (DSR, DA, ...).
    pub fn take_responses(&mut self, out: &mut Vec<u8>) {
        out.append(&mut self.s.responses);
    }

    pub fn take_title(&mut self) -> Option<String> {
        self.s.title.take()
    }

    /// A title is waiting for `take_title`.
    pub fn has_title(&self) -> bool {
        self.s.title.is_some()
    }

    /// Visits the visible rows that changed since the last `clear_damage`,
    /// with the `Tables` that resolve their cells. Scrollback rows may be
    /// shorter than `cols` (they are trimmed): the rest is implicitly empty.
    /// Takes `&mut self` because cold scrollback pages are decoded into the
    /// scrollback's cache (the UI holds the lock anyway).
    pub fn for_each_dirty_row(&mut self, mut f: impl FnMut(usize, &[Cell], Tables<'_>)) {
        let s = &mut self.s;
        let off = s.view_offset();
        let full = s.full_damage || off > 0;
        if s.laid_out() {
            // A laid-out view (`view.rs`): its blank rows only change with
            // the layout, which damages every row.
            let table = std::mem::take(&mut s.vt.rows);
            let m = s.vt.margin;
            for (i, &line) in table[m..table.len() - m].iter().enumerate() {
                match line {
                    Some(l) if l >= s.top_line => {
                        let r = (l - s.top_line) as usize;
                        if r < s.lines && (full || s.screens[0].dirty[r]) {
                            f(i, &s.screens[0].rows[r].cells, Tables::new(&s.styles, &s.graphemes, &s.links));
                        }
                    }
                    Some(l) if full => match s.line(l) {
                        Some((cells, t, _)) => f(i, cells, t),
                        None => f(i, &[], Tables::new(&s.styles, &s.graphemes, &s.links)),
                    },
                    None if full => f(i, &[], Tables::new(&s.styles, &s.graphemes, &s.links)),
                    _ => {}
                }
            }
            s.vt.rows = table;
            return;
        }
        let tables = Tables::new(&s.styles, &s.graphemes, &s.links);
        let scr = &s.screens[s.alt as usize];
        let sb_rows = off.min(s.lines);
        let start = s.scrollback.len() - off;
        let mut i = 0;
        s.scrollback.for_each_row(start, sb_rows, |cells, t| {
            f(i, cells, t);
            i += 1;
        });
        for i in sb_rows..s.lines {
            let r = i - off;
            if full || scr.dirty[r] {
                f(i, &scr.rows[r].cells, tables);
            }
        }
    }

    pub fn clear_damage(&mut self) {
        self.s.full_damage = false;
        for scr in &mut self.s.screens {
            scr.clear_damage();
        }
    }

    pub fn mark_all_dirty(&mut self) {
        self.s.full_damage = true;
    }

    /// Frees memory that only speeds up drawing (the scrollback's decoded
    /// pages) while nothing shows this terminal: a minimized window or a
    /// hidden tab. Output keeps being parsed; nothing visible changes.
    pub fn release_caches(&mut self) {
        self.s.scrollback.release_cache();
    }

    /// Changes the scrollback cap (config reload). The view stays on the
    /// same row unless it was evicted; a selection reaching evicted rows
    /// is dropped.
    pub fn set_scrollback_lines(&mut self, lines: usize) {
        let s = &mut self.s;
        let before = s.scrollback.len();
        s.scrollback.set_max(lines);
        if lines == 0 && before > 0 {
            s.layout_gen += 1;
        }
        if s.scrollback.len() != before {
            s.display_offset = s.display_offset.min(s.max_offset());
            s.check_selection();
            s.check_blocks();
            s.full_damage = true;
        }
    }

    /// `resize` for a change of the text size, which keeps the text the same:
    /// a scrollback whose lines wrap into more rows keeps them all, past its
    /// cap, until the size is the `configured` one again (see
    /// `Scrollback::settle_cap`). Also when the grid does not change.
    pub fn resize_text(&mut self, cols: usize, lines: usize, configured: bool) {
        self.s.scrollback.lift_cap();
        self.resize(cols, lines);
        let s = &mut self.s;
        let before = s.scrollback.len();
        s.scrollback.settle_cap(configured, s.lines);
        if s.scrollback.len() != before {
            s.display_offset = s.display_offset.min(s.max_offset());
            s.check_selection();
            s.check_blocks();
            s.full_damage = true;
        }
    }

    /// Scrolls the view through the scrollback. `delta > 0` = up.
    pub fn scroll_display(&mut self, delta: isize) {
        if self.s.alt {
            return;
        }
        let max = self.s.max_offset() as isize;
        let new = (self.s.display_offset as isize + delta).clamp(0, max) as usize;
        self.s.set_offset(new);
    }

    pub fn scroll_to_bottom(&mut self) {
        self.s.set_offset(0);
    }

    pub fn display_offset(&self) -> usize {
        self.s.view_offset()
    }

    /// Resizes the grid. The primary screen is rewrapped at the new width
    /// together with the scrollback line its first row continues, following
    /// its cursor; rows that no longer fit above it go to the scrollback,
    /// which is laid out again at the new width. The view stays on the same
    /// scrollback row. The alternate screen is cut or padded, not rewrapped.
    pub fn resize(&mut self, cols: usize, lines: usize) {
        let (cols, lines) = (cols.max(1), lines.max(1));
        let s = &mut self.s;
        if cols == s.cols && lines == s.lines {
            return;
        }
        // Rows are laid out again: selected coordinates would not hold.
        s.drop_selection();
        s.layout_gen += 1;
        // The plain view until the next `anchor_view`.
        s.vt.reset();

        // The blocks' marks are followed through the relayout.
        let mut spots = s.block_spots();

        // Scrollback first, remembering the row at the top of the view.
        let sb = &mut s.scrollback;
        let anchor = (s.display_offset > 0).then(|| sb.anchor(sb.len() - s.display_offset)).flatten();
        sb.set_width_following(cols, &mut spots);
        let mut offset = anchor.map(|a| sb.len() - sb.find(a).unwrap_or(0));

        // Primary screen.
        let mut head = Vec::new();
        let popped = sb.pop_wrapped_tail(&mut head, &mut s.styles, &mut s.graphemes, &mut s.links, &mut spots);
        // Rows popped from below the view keep it in place; a view inside
        // them goes back to the bottom.
        offset = offset.and_then(|o| o.checked_sub(popped)).filter(|&o| o > 0);
        let follow: Option<CursorPos> = if s.alt {
            s.saved[0].map(|sc| (sc.cursor.row, sc.cursor.col, sc.cursor.pending_wrap))
        } else {
            Some((s.cursor.row, s.cursor.col, s.cursor.pending_wrap))
        };
        let primary = &mut s.screens[0];
        let out = reflow::rewrap(&mut primary.rows, &head, follow, &mut spots, cols, lines);
        primary.reset_layout(cols);
        let sb_rows = sb.len();
        for row in &out.overflow {
            sb.push(&row.cells, row.wrapped, Tables::new(&s.styles, &s.graphemes, &s.links));
        }
        let evicted = (sb_rows + out.overflow.len()).saturating_sub(sb.len());
        s.display_offset = offset.map_or(0, |o| (o + out.overflow.len()).min(sb.len()));
        s.top_line = (s.top_line + out.overflow.len() as u64).max(sb.len() as u64);
        s.place_blocks(spots, out.overflow.len(), evicted);
        let placed = out.cursor.map(|(row, col, pending_wrap)| Cursor { row, col, pending_wrap });

        // Alternate screen: just enough top rows are dropped to keep its
        // cursor visible.
        let alt = &mut s.screens[1];
        alt.set_cols(cols);
        let old = alt.lines();
        if lines < old {
            if s.alt {
                let from_top = (s.cursor.row + 1).saturating_sub(lines).min(old - lines);
                for _ in 0..from_top {
                    alt.remove_top();
                }
                s.cursor.row -= from_top;
            }
            alt.truncate(lines);
        } else {
            for _ in old..lines {
                alt.push_bottom(Row::new(cols));
            }
        }
        alt.mark_all();

        if s.alt {
            if let (Some(sc), Some(c)) = (&mut s.saved[0], placed) {
                sc.cursor = c;
            }
            s.cursor.pending_wrap = false;
        } else if let Some(c) = placed {
            s.cursor = c;
        }
        let clamp = |c: &mut Cursor| {
            c.row = c.row.min(lines - 1);
            if c.col >= cols {
                c.col = cols - 1;
                c.pending_wrap = false;
            }
        };
        clamp(&mut s.cursor);
        for (i, sc) in s.saved.iter_mut().enumerate() {
            if let Some(sc) = sc {
                // The primary's own save (DECSC) is not followed by the rewrap.
                if !(i == 0 && s.alt) {
                    sc.cursor.pending_wrap = false;
                }
                clamp(&mut sc.cursor);
            }
        }
        s.cols = cols;
        s.lines = lines;
        s.top = 0;
        s.bottom = lines - 1;
        s.tabs = default_tabs(cols);
        s.full_damage = true;
    }
}

impl State {
    #[inline]
    fn scr(&mut self) -> &mut Screen {
        &mut self.screens[self.alt as usize]
    }

    #[inline]
    fn view_offset(&self) -> usize {
        if self.alt { 0 } else { self.display_offset }
    }

    fn set_style(&mut self, style: Style) {
        self.style = style;
        self.style_id = self.intern_style(style);
    }

    /// Fill cell for erase operations: keeps the current background (BCE).
    fn blank(&mut self) -> Cell {
        if self.style.bg == Color::Default {
            Cell::EMPTY
        } else {
            Cell::blank(self.intern_style(self.style.blank_of()))
        }
    }

    fn intern_style(&mut self, style: Style) -> StyleId {
        if let Some(id) = self.styles.find(&style) {
            return id;
        }
        if self.styles.needs_gc() {
            self.collect();
        }
        self.styles.intern(style)
    }

    fn intern_cluster(&mut self, cluster: &str) -> Option<u32> {
        if self.graphemes.needs_gc() {
            self.collect();
        }
        self.graphemes.intern(cluster)
    }

    /// The id of link `key`, collecting first if the table is due.
    fn intern_link(&mut self, key: &str) -> Option<u16> {
        if self.links.needs_gc() {
            self.collect();
        }
        self.links.intern(key)
    }

    /// OSC 8 (`OSC 8 ; params ; uri ST`): opens a link the next printed
    /// chars get, or closes it (an empty URI). A link that is not kept (see
    /// `link::osc8_key`) closes the open one too, as an unknown scheme does
    /// in Ghostty.
    fn osc_8(&mut self, params: &[&[u8]]) {
        self.link_id = 0;
        let mut key = std::mem::take(&mut self.link_buf);
        if link::osc8_key(params, &mut key) {
            self.link_id = self.intern_link(&key).unwrap_or(0);
        }
        self.link_buf = key;
    }

    /// Mark-and-sweep of the style, grapheme and link tables: frees every
    /// entry no cell (nor the current pen) references anymore.
    fn collect(&mut self) {
        let sw = self.styles.slots().div_ceil(64);
        let gw = self.graphemes.slots().div_ceil(64);
        let lw = self.links.slots().div_ceil(64);
        self.gc_marks.clear();
        self.gc_marks.resize(sw + gw + lw, 0);
        let (sm, rest) = self.gc_marks.split_at_mut(sw);
        let (gm, lm) = rest.split_at_mut(gw);
        let set = |marks: &mut [u64], id: usize| {
            if let Some(w) = marks.get_mut(id / 64) {
                *w |= 1 << (id % 64);
            }
        };
        let mut mark = |c: Cell| {
            set(sm, c.style() as usize);
            if c.is_grapheme() {
                set(gm, c.codepoint() as usize);
            }
            if c.link() != 0 {
                set(lm, c.link() as usize);
            }
        };
        mark(Cell::blank(self.style_id).with_link(self.link_id));
        for scr in &self.screens {
            for row in &scr.rows {
                row.cells.iter().for_each(|&c| mark(c));
            }
        }
        self.styles.sweep(sm);
        self.graphemes.sweep(gm);
        self.links.sweep(lm);
    }

    /// Appends a zero-width codepoint (combining mark, ZWJ, variation
    /// selector) to the cluster of the previous cell: the one under the
    /// cursor while a wrap is pending (last column), else the one to its
    /// left; for a wide char, its left half. Dropped at the start of a line.
    fn attach_zero_width(&mut self, c: char) {
        let row = self.cursor.row;
        let mut col = if self.cursor.pending_wrap {
            self.cursor.col
        } else {
            match self.cursor.col.checked_sub(1) {
                Some(col) => col,
                None => return,
            }
        };
        let cells = &self.screens[self.alt as usize].rows[row].cells;
        if cells[col].is_spacer() {
            match col.checked_sub(1) {
                Some(c) => col = c,
                None => return,
            }
        }
        let prev = cells[col];
        let mut buf = std::mem::take(&mut self.cluster_buf);
        buf.clear();
        if prev.is_grapheme() {
            buf.push_str(self.graphemes.get(prev.codepoint()));
        } else {
            buf.push(prev.ch());
        }
        if buf.len() + c.len_utf8() <= MAX_CLUSTER_BYTES {
            buf.push(c);
            if let Some(id) = self.intern_cluster(&buf) {
                let cell = Cell::cluster(id, prev.style()).with_flags(prev.flags() | GRAPHEME).with_link(prev.link());
                let scr = self.scr();
                scr.rows[row].cells[col] = cell;
                scr.mark(row);
            }
        }
        self.cluster_buf = buf;
    }

    fn goto(&mut self, row: usize, col: usize) {
        let (min, max) = if self.modes.origin { (self.top, self.bottom) } else { (0, self.lines - 1) };
        let row = if self.modes.origin { row + self.top } else { row };
        self.cursor.row = row.clamp(min, max);
        self.cursor.col = col.min(self.cols - 1);
        self.cursor.pending_wrap = false;
    }

    fn linefeed(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == self.bottom {
            self.scroll_up(1);
        } else if self.cursor.row < self.lines - 1 {
            self.cursor.row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == self.top {
            self.scroll_down(1);
        } else if self.cursor.row > 0 {
            self.cursor.row -= 1;
        }
    }

    /// The primary screen's first row no longer continues the newest
    /// scrollback line (it was erased or moved).
    fn break_scrollback_link(&mut self) {
        if !self.alt {
            self.scrollback.end_line();
        }
    }

    fn scroll_up(&mut self, n: usize) {
        let to_scrollback = !self.alt && self.top == 0;
        self.scroll_region_up(self.top, self.bottom, n, to_scrollback);
    }

    fn scroll_down(&mut self, n: usize) {
        self.scroll_region_down(self.top, self.bottom, n);
    }

    /// Moves rows `start..=end` up by `n`; the top ones are dropped (or go to
    /// the scrollback) and blank rows enter at the bottom.
    fn scroll_region_up(&mut self, start: usize, end: usize, n: usize, to_scrollback: bool) {
        let n = n.min(end + 1 - start);
        if n == 0 {
            return;
        }
        let blank = self.blank();
        if start == 0 && !to_scrollback {
            self.break_scrollback_link();
        }
        if to_scrollback {
            for i in 0..n {
                let row = &self.screens[0].rows[start + i];
                self.scrollback.push(&row.cells, row.wrapped, Tables::new(&self.styles, &self.graphemes, &self.links));
                self.top_line += 1;
                if self.display_offset > 0 {
                    // Keep the content the user is looking at in place.
                    self.display_offset = (self.display_offset + 1).min(self.max_offset());
                    self.full_damage = true;
                }
            }
            self.check_selection();
            self.check_blocks();
        }
        let scr = self.scr();
        scr.rows[start..=end].rotate_left(n);
        for r in &mut scr.rows[end + 1 - n..=end] {
            r.clear(blank);
        }
        scr.mark_range(start, end);
    }

    fn scroll_region_down(&mut self, start: usize, end: usize, n: usize) {
        let n = n.min(end + 1 - start);
        if n == 0 {
            return;
        }
        if start == 0 {
            self.break_scrollback_link();
        }
        let blank = self.blank();
        let scr = self.scr();
        scr.rows[start..=end].rotate_right(n);
        for r in &mut scr.rows[start..start + n] {
            r.clear(blank);
        }
        scr.mark_range(start, end);
    }

    fn wrap(&mut self) {
        let row = self.cursor.row;
        self.scr().rows[row].wrapped = true;
        self.cursor.col = 0;
        self.linefeed();
    }

    fn clear_cells(&mut self, row: usize, from: usize, to: usize) {
        if row == 0 && from == 0 {
            self.break_scrollback_link();
        }
        let blank = self.blank();
        let scr = self.scr();
        let cells = &mut scr.rows[row].cells;
        let to = to.min(cells.len());
        if from >= to {
            return;
        }
        fix_wide_edges(cells, from, to);
        cells[from..to].fill(blank);
        if to == cells.len() {
            scr.rows[row].wrapped = false;
        }
        scr.mark(row);
    }

    fn clear_rows(&mut self, from: usize, to: usize) {
        for r in from..to {
            self.clear_cells(r, 0, self.cols);
        }
    }

    fn insert_blank_chars(&mut self, n: usize) {
        let (row, col) = (self.cursor.row, self.cursor.col);
        let blank = self.blank();
        let cols = self.cols;
        let n = n.min(cols - col);
        let scr = self.scr();
        let cells = &mut scr.rows[row].cells;
        fix_wide_edges(cells, col, col + 1);
        cells[col..].rotate_right(n);
        cells[col..col + n].fill(blank);
        if let Some(last) = cells.last_mut()
            && last.is_wide()
        {
            *last = blank;
        }
        scr.mark(row);
    }

    fn delete_chars(&mut self, n: usize) {
        let (row, col) = (self.cursor.row, self.cursor.col);
        let blank = self.blank();
        let cols = self.cols;
        let n = n.min(cols - col);
        let scr = self.scr();
        let cells = &mut scr.rows[row].cells;
        fix_wide_edges(cells, col, col + n);
        cells[col..].rotate_left(n);
        cells[cols - n..].fill(blank);
        scr.mark(row);
    }

    fn tab_forward(&mut self, n: usize) {
        for _ in 0..n {
            let mut c = self.cursor.col + 1;
            while c < self.cols - 1 && !self.tabs[c] {
                c += 1;
            }
            self.cursor.col = c.min(self.cols - 1);
        }
        self.cursor.pending_wrap = false;
    }

    fn tab_backward(&mut self, n: usize) {
        for _ in 0..n {
            let mut c = self.cursor.col.saturating_sub(1);
            while c > 0 && !self.tabs[c] {
                c -= 1;
            }
            self.cursor.col = c;
        }
        self.cursor.pending_wrap = false;
    }

    fn save_cursor(&mut self) {
        self.saved[self.alt as usize] = Some(SavedCursor {
            cursor: self.cursor,
            style: self.style,
            origin: self.modes.origin,
            charsets: self.charsets,
        });
    }

    fn restore_cursor(&mut self) {
        let sc = self.saved[self.alt as usize].unwrap_or(SavedCursor {
            cursor: Cursor::default(),
            style: Style::default(),
            origin: false,
            charsets: Charsets::default(),
        });
        self.cursor = sc.cursor;
        self.cursor.row = self.cursor.row.min(self.lines - 1);
        self.cursor.col = self.cursor.col.min(self.cols - 1);
        self.modes.origin = sc.origin;
        self.charsets = sc.charsets;
        self.set_style(sc.style);
    }

    fn enter_alt(&mut self, save: bool, clear: bool) {
        if self.alt {
            return;
        }
        if save {
            self.save_cursor();
        }
        self.drop_selection();
        self.alt = true;
        // A fresh alternate screen starts with no keyboard flags, so an app
        // that died there without popping them does not hand them to the
        // next one (Claude Code pushes its flags after `?1049h`).
        self.kitty[1] = KittyFlags::default();
        if clear {
            self.screens[1].clear_all(Cell::EMPTY);
        }
        self.full_damage = true;
    }

    fn exit_alt(&mut self, restore: bool, clear: bool) {
        if !self.alt {
            return;
        }
        if clear {
            self.screens[1].clear_all(Cell::EMPTY);
        }
        self.drop_selection();
        self.alt = false;
        if restore {
            self.restore_cursor();
        }
        self.full_damage = true;
    }

    fn reset(&mut self) {
        let (cols, lines) = (self.cols, self.lines);
        self.screens = [Screen::new(cols, lines), Screen::new(cols, lines)];
        self.alt = false;
        self.scrollback.clear();
        self.layout_gen += 1;
        self.drop_selection();
        self.blocks.clear();
        self.cursor = Cursor::default();
        self.saved = [None, None];
        self.styles = StyleTable::new();
        self.graphemes = GraphemeTable::new();
        self.links = LinkTable::new();
        self.link_id = 0;
        self.set_style(Style::default());
        self.top = 0;
        self.bottom = lines - 1;
        self.tabs = default_tabs(cols);
        self.modes = Modes::default();
        self.kitty = [KittyFlags::default(); 2];
        self.cursor_style = CursorStyle::Default;
        self.charsets = Charsets::default();
        self.display_offset = 0;
        self.full_damage = true;
    }

    fn set_private_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.modes.app_cursor = on,
            5 => {
                if self.modes.reverse_screen != on {
                    self.modes.reverse_screen = on;
                    self.full_damage = true;
                }
            }
            6 => {
                self.modes.origin = on;
                self.goto(0, 0);
            }
            7 => self.modes.autowrap = on,
            25 => {
                self.modes.cursor_visible = on;
                let row = self.cursor.row;
                self.scr().mark(row);
            }
            47 => {
                if on {
                    self.enter_alt(false, false)
                } else {
                    self.exit_alt(false, false)
                }
            }
            1047 => {
                if on {
                    self.enter_alt(false, false)
                } else {
                    self.exit_alt(false, true)
                }
            }
            1048 => {
                if on {
                    self.save_cursor()
                } else {
                    self.restore_cursor()
                }
            }
            1049 => {
                if on {
                    self.enter_alt(true, true)
                } else {
                    self.exit_alt(true, false)
                }
            }
            1000 => self.modes.mouse = if on { MouseMode::Click } else { MouseMode::Off },
            1002 => self.modes.mouse = if on { MouseMode::Drag } else { MouseMode::Off },
            1003 => self.modes.mouse = if on { MouseMode::Motion } else { MouseMode::Off },
            1004 => self.modes.focus_events = on,
            1006 => self.modes.sgr_mouse = on,
            2004 => self.modes.bracketed_paste = on,
            2026 => self.modes.sync_output = on,
            9001 => self.modes.win32_input = on,
            // 12 (blink), 1005: ignored.
            _ => {}
        }
    }

    fn set_mode(&mut self, mode: u16, on: bool) {
        match mode {
            4 => self.modes.insert = on,
            20 => self.modes.linefeed_newline = on,
            _ => {}
        }
    }

    fn sgr(&mut self, params: &Params) {
        let mut st = self.style;
        if params.is_empty() {
            st = Style::default();
        }
        let mut it = params.iter();
        while let Some(g) = it.next() {
            let a = &mut st.attrs;
            match g[0] {
                0 => st = Style::default(),
                1 => a.set(Attrs::BOLD),
                2 => a.set(Attrs::DIM),
                3 => a.set(Attrs::ITALIC),
                4 => {
                    a.clear(Attrs::ANY_UNDERLINE);
                    match g.get(1).copied().unwrap_or(1) {
                        0 => {}
                        2 => a.set(Attrs::DOUBLE_UNDERLINE),
                        3 => a.set(Attrs::CURLY_UNDERLINE),
                        4 => a.set(Attrs::DOTTED_UNDERLINE),
                        5 => a.set(Attrs::DASHED_UNDERLINE),
                        _ => a.set(Attrs::UNDERLINE),
                    }
                }
                5 | 6 => a.set(Attrs::BLINK),
                7 => a.set(Attrs::INVERSE),
                8 => a.set(Attrs::HIDDEN),
                9 => a.set(Attrs::STRIKE),
                21 => {
                    a.clear(Attrs::ANY_UNDERLINE);
                    a.set(Attrs::DOUBLE_UNDERLINE);
                }
                22 => a.clear(Attrs::BOLD | Attrs::DIM),
                23 => a.clear(Attrs::ITALIC),
                24 => a.clear(Attrs::ANY_UNDERLINE),
                25 => a.clear(Attrs::BLINK),
                27 => a.clear(Attrs::INVERSE),
                28 => a.clear(Attrs::HIDDEN),
                29 => a.clear(Attrs::STRIKE),
                n @ 30..=37 => st.fg = Color::Indexed(n as u8 - 30),
                38 => {
                    if let Some(c) = ext_color(g, &mut it) {
                        st.fg = c;
                    }
                }
                39 => st.fg = Color::Default,
                n @ 40..=47 => st.bg = Color::Indexed(n as u8 - 40),
                48 => {
                    if let Some(c) = ext_color(g, &mut it) {
                        st.bg = c;
                    }
                }
                49 => st.bg = Color::Default,
                58 => {
                    if let Some(c) = ext_color(g, &mut it) {
                        st.underline_color = c;
                    }
                }
                59 => st.underline_color = Color::Default,
                n @ 90..=97 => st.fg = Color::Indexed(n as u8 - 90 + 8),
                n @ 100..=107 => st.bg = Color::Indexed(n as u8 - 100 + 8),
                _ => {}
            }
        }
        self.set_style(st);
    }
}

/// Extended SGR 38/48/58 color, in the forms `38;5;n`, `38;2;r;g;b`,
/// `38:5:n`, `38:2:r:g:b` or `38:2:cs:r:g:b`.
fn ext_color<'a>(g: &[u16], it: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    let c = |v: u16| v.min(255) as u8;
    if g.len() > 1 {
        match g[1] {
            5 => g.get(2).map(|&n| Color::Indexed(c(n))),
            2 => {
                let rest = &g[2..];
                let rgb = match rest.len() {
                    3 => [rest[0], rest[1], rest[2]],
                    n if n >= 4 => [rest[1], rest[2], rest[3]],
                    _ => return None,
                };
                Some(Color::Rgb(c(rgb[0]), c(rgb[1]), c(rgb[2])))
            }
            _ => None,
        }
    } else {
        match *it.next()?.first()? {
            5 => Some(Color::Indexed(c(*it.next()?.first()?))),
            2 => {
                let r = *it.next()?.first()?;
                let gg = *it.next()?.first()?;
                let b = *it.next()?.first()?;
                Some(Color::Rgb(c(r), c(gg), c(b)))
            }
            _ => None,
        }
    }
}

/// Before overwriting `cells[from..to]`, clears the orphaned halves of wide
/// characters split by either edge.
fn fix_wide_edges(cells: &mut [Cell], from: usize, to: usize) {
    if from < cells.len() && cells[from].is_spacer() && from > 0 && cells[from - 1].is_wide() {
        cells[from - 1] = Cell::blank(cells[from - 1].style());
    }
    if to > 0 && to <= cells.len() && cells[to - 1].is_wide() && to < cells.len() {
        cells[to] = Cell::blank(cells[to].style());
    }
}

fn dec_special(c: char) -> char {
    match c {
        '_' => ' ',
        '`' => '◆',
        'a' => '▒',
        'b' => '␉',
        'c' => '␌',
        'd' => '␍',
        'e' => '␊',
        'f' => '°',
        'g' => '±',
        'h' => '␤',
        'i' => '␋',
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        c => c,
    }
}

impl Perform for State {
    fn print(&mut self, c: char) {
        let c = match self.charsets.g[self.charsets.gl] {
            Charset::Ascii => c,
            Charset::DecSpecial => dec_special(c),
            Charset::British if c == '#' => '£',
            Charset::British => c,
        };
        let Some(w) = c.width() else { return };
        if w == 0 {
            self.attach_zero_width(c);
            return;
        }
        let cols = self.cols;
        if self.cursor.pending_wrap && self.modes.autowrap {
            self.wrap();
        }
        if w == 2 && self.cursor.col + 1 >= cols {
            if cols < 2 {
                return;
            }
            if self.modes.autowrap {
                // Leave a pad in the last column (see `reflow.rs`).
                let (r, c0) = (self.cursor.row, self.cursor.col);
                self.clear_cells(r, c0, c0 + 1);
                let cell = &mut self.scr().rows[r].cells[c0];
                *cell = cell.with_flags(SPACER);
                self.wrap();
            } else {
                self.cursor.col = cols - 2;
            }
        }
        if self.modes.insert {
            self.insert_blank_chars(w);
        }
        let (row, col) = (self.cursor.row, self.cursor.col);
        let (sid, link) = (self.style_id, self.link_id);
        let scr = self.scr();
        let cells = &mut scr.rows[row].cells;
        fix_wide_edges(cells, col, col + w);
        if w == 2 {
            cells[col] = Cell::new(c, sid).with_flags(WIDE).with_link(link);
            cells[col + 1] = Cell::blank(sid).with_flags(SPACER).with_link(link);
        } else {
            cells[col] = Cell::new(c, sid).with_link(link);
        }
        scr.mark(row);
        let next = col + w;
        if next >= cols {
            self.cursor.col = cols - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.col = next;
            self.cursor.pending_wrap = false;
        }
        self.last_char = Some(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            // The end of an OSC never comes here.
            0x07 => self.notices.bell = true,
            0x08 => {
                self.cursor.pending_wrap = false;
                self.cursor.col = self.cursor.col.saturating_sub(1);
            }
            0x09 => self.tab_forward(1),
            0x0a..=0x0c => {
                self.linefeed();
                if self.modes.linefeed_newline {
                    self.cursor.col = 0;
                }
            }
            0x0d => {
                self.cursor.col = 0;
                self.cursor.pending_wrap = false;
            }
            // SO and SI: G1 or G0 into GL.
            0x0e => self.charsets.gl = 1,
            0x0f => self.charsets.gl = 0,
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let mut a = [0u16; 16];
        let mut n = 0;
        for g in params.iter() {
            if n < a.len() {
                a[n] = g[0];
                n += 1;
            }
        }
        // Parameter i with a default (0 also means "default").
        let arg = |i: usize, def: usize| if i < n && a[i] != 0 { a[i] as usize } else { def };
        let private = intermediates.first() == Some(&b'?');
        let plain = intermediates.is_empty();
        let (cols, lines) = (self.cols, self.lines);

        match action {
            '@' if plain => self.insert_blank_chars(arg(0, 1)),
            'A' => {
                let min = if self.cursor.row >= self.top { self.top } else { 0 };
                self.cursor.row = self.cursor.row.saturating_sub(arg(0, 1)).max(min);
                self.cursor.pending_wrap = false;
            }
            'B' | 'e' => {
                let max = if self.cursor.row <= self.bottom { self.bottom } else { lines - 1 };
                self.cursor.row = (self.cursor.row + arg(0, 1)).min(max);
                self.cursor.pending_wrap = false;
            }
            'C' | 'a' => {
                self.cursor.col = (self.cursor.col + arg(0, 1)).min(cols - 1);
                self.cursor.pending_wrap = false;
            }
            'D' => {
                self.cursor.col = self.cursor.col.saturating_sub(arg(0, 1));
                self.cursor.pending_wrap = false;
            }
            'E' => {
                let max = if self.cursor.row <= self.bottom { self.bottom } else { lines - 1 };
                self.cursor.row = (self.cursor.row + arg(0, 1)).min(max);
                self.cursor.col = 0;
                self.cursor.pending_wrap = false;
            }
            'F' => {
                let min = if self.cursor.row >= self.top { self.top } else { 0 };
                self.cursor.row = self.cursor.row.saturating_sub(arg(0, 1)).max(min);
                self.cursor.col = 0;
                self.cursor.pending_wrap = false;
            }
            'G' | '`' => {
                self.cursor.col = (arg(0, 1) - 1).min(cols - 1);
                self.cursor.pending_wrap = false;
            }
            'H' | 'f' => self.goto(arg(0, 1) - 1, arg(1, 1) - 1),
            'I' => self.tab_forward(arg(0, 1)),
            'Z' => self.tab_backward(arg(0, 1)),
            'J' => {
                let (row, col) = (self.cursor.row, self.cursor.col);
                match arg(0, 0) {
                    0 => {
                        self.clear_cells(row, col, cols);
                        self.clear_rows(row + 1, lines);
                    }
                    1 => {
                        self.clear_rows(0, row);
                        self.clear_cells(row, 0, col + 1);
                    }
                    2 => {
                        self.drop_selection();
                        self.clear_rows(0, lines);
                    }
                    3 => {
                        self.drop_selection();
                        self.blocks.clear();
                        self.scrollback.clear();
                        self.layout_gen += 1;
                        self.display_offset = 0;
                        self.full_damage = true;
                    }
                    _ => {}
                }
            }
            'K' => {
                let (row, col) = (self.cursor.row, self.cursor.col);
                match arg(0, 0) {
                    0 => self.clear_cells(row, col, cols),
                    1 => self.clear_cells(row, 0, col + 1),
                    2 => self.clear_cells(row, 0, cols),
                    _ => {}
                }
            }
            'L' if plain => {
                let row = self.cursor.row;
                if (self.top..=self.bottom).contains(&row) {
                    self.scroll_region_down(row, self.bottom, arg(0, 1));
                    self.cursor.col = 0;
                    self.cursor.pending_wrap = false;
                }
            }
            'M' if plain => {
                let row = self.cursor.row;
                if (self.top..=self.bottom).contains(&row) {
                    self.scroll_region_up(row, self.bottom, arg(0, 1), false);
                    self.cursor.col = 0;
                    self.cursor.pending_wrap = false;
                }
            }
            'P' if plain => self.delete_chars(arg(0, 1)),
            'S' if plain => self.scroll_up(arg(0, 1)),
            'T' if plain && n <= 1 => self.scroll_down(arg(0, 1)),
            'X' if plain => {
                let (row, col) = (self.cursor.row, self.cursor.col);
                self.clear_cells(row, col, col + arg(0, 1));
            }
            'b' if plain => {
                if let Some(c) = self.last_char {
                    for _ in 0..arg(0, 1).min(cols * lines) {
                        self.print(c);
                    }
                }
            }
            'c' if plain && arg(0, 0) == 0 => {
                // DA1: VT220 with ANSI color and clipboard (OSC 52).
                self.responses.extend_from_slice(b"\x1b[?62;22;52c");
            }
            'c' if intermediates == b">" => self.responses.extend_from_slice(b"\x1b[>0;10;1c"),
            // DA3: the unit ID as DECRPTUI, 0 as xterm reports by default.
            'c' if intermediates == b"=" && arg(0, 0) == 0 => {
                self.responses.extend_from_slice(b"\x1bP!|00000000\x1b\\")
            }
            // DECREQTPARM, xterm's answer: no parity, 8 bits, 38400 baud
            // both ways (128), clock multiplier 1, no flags; unsolicited
            // (2) for a request of 0, solicited (3) for 1.
            'x' if plain && arg(0, 0) <= 1 => {
                let reply: &[u8] = if arg(0, 0) == 0 { b"\x1b[2;1;1;128;128;1;0x" } else { b"\x1b[3;1;1;128;128;1;0x" };
                self.responses.extend_from_slice(reply);
            }
            'd' => {
                let row = arg(0, 1) - 1;
                let col = self.cursor.col;
                self.goto(row, col);
            }
            'g' if plain => match arg(0, 0) {
                0 => {
                    let col = self.cursor.col;
                    self.tabs[col] = false;
                }
                3 => self.tabs.fill(false),
                _ => {}
            },
            'h' | 'l' => {
                let on = action == 'h';
                for &m in &a[..n] {
                    if private {
                        self.set_private_mode(m, on)
                    } else if plain {
                        self.set_mode(m, on)
                    }
                }
            }
            'm' if plain => self.sgr(params),
            'n' => match arg(0, 0) {
                5 => self.responses.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let row = if self.modes.origin { self.cursor.row - self.top } else { self.cursor.row };
                    let s = format!("\x1b[{};{}R", row + 1, self.cursor.col + 1);
                    self.responses.extend_from_slice(s.as_bytes());
                }
                _ => {}
            },
            'r' if plain => {
                let top = arg(0, 1) - 1;
                let bottom = arg(1, lines).min(lines) - 1;
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.goto(0, 0);
                }
            }
            's' if plain => self.save_cursor(),
            'u' if plain => self.restore_cursor(),
            // Kitty keyboard protocol: push, pop, set and query the flags.
            'u' if private => {
                let flags = self.kitty[self.alt as usize].current();
                let _ = std::io::Write::write_fmt(&mut self.responses, format_args!("\x1b[?{flags}u"));
            }
            'u' if intermediates == b">" => self.kitty[self.alt as usize].push(arg(0, 0).min(255) as u8),
            'u' if intermediates == b"<" => self.kitty[self.alt as usize].pop(arg(0, 1)),
            'u' if intermediates == b"=" => self.kitty[self.alt as usize].set(arg(0, 0).min(255) as u8, arg(1, 1)),
            'q' if intermediates == b" " => {
                self.cursor_style = match arg(0, 0) {
                    0 => CursorStyle::Default,
                    1 | 2 => CursorStyle::Block,
                    3 | 4 => CursorStyle::Underline,
                    _ => CursorStyle::Bar,
                };
                let row = self.cursor.row;
                self.scr().mark(row);
            }
            'p' if intermediates == b"!" => {
                // DECSTR (soft reset)
                self.modes = Modes::default();
                self.top = 0;
                self.bottom = lines - 1;
                self.set_style(Style::default());
                self.charsets = Charsets::default();
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        match (intermediates, byte) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.linefeed(),
            ([], b'E') => {
                self.cursor.col = 0;
                self.linefeed();
            }
            ([], b'H') => {
                let col = self.cursor.col;
                self.tabs[col] = true;
            }
            ([], b'M') => self.reverse_index(),
            ([], b'c') => self.reset(),
            ([i @ (b'(' | b')' | b'*' | b'+')], f) => {
                if let Some(set) = Charset::of(f) {
                    self.charsets.g[(i - b'(') as usize] = set;
                }
            }
            ([], b'=') => self.modes.app_keypad = true,
            ([], b'>') => self.modes.app_keypad = false,
            ([b'#'], b'8') => {
                // DECALN: fill the screen with 'E'.
                self.top = 0;
                self.bottom = self.lines - 1;
                let scr = self.scr();
                for r in &mut scr.rows {
                    r.cells.fill(Cell::new('E', 0));
                    r.wrapped = false;
                }
                scr.mark_all();
                self.goto(0, 0);
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        match params {
            [b"0" | b"2", rest @ ..] if !rest.is_empty() => {
                self.title = Some(String::from_utf8_lossy(&rest.join(&b';')).into_owned());
            }
            [b"133", rest @ ..] if !rest.is_empty() => self.osc_133(rest),
            [b"8", ..] => self.osc_8(params),
            [b"7", _, ..] => self.osc_7(params),
            [b"9", b"9", _, ..] => self.osc_9_9(params),
            [b"9", rest @ ..] => self.osc_9(rest),
            [b"777", b"notify", _, ..] => self.notices.message = true,
            // OSC 52 never gets here (see `osc52.rs`).
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_text(t: &Term, row: usize) -> String {
        let cells = &t.s.screens[t.s.alt as usize].rows[row].cells;
        let tables = t.tables();
        let mut s = String::new();
        cells.iter().for_each(|&c| tables.push_text(c, &mut s));
        s.trim_end().to_string()
    }

    fn cell(t: &Term, row: usize, col: usize) -> Cell {
        t.s.screens[t.s.alt as usize].rows[row].cells[col]
    }

    fn sb_text(t: &mut Term, idx: usize) -> String {
        let (cells, tables) = t.s.scrollback.row(idx).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| tables.push_text(c, &mut s));
        s
    }

    #[test]
    fn print_and_crlf() {
        let mut t = Term::new(10, 3, 100);
        t.advance(b"hello\r\nworld");
        assert_eq!(row_text(&t, 0), "hello");
        assert_eq!(row_text(&t, 1), "world");
        assert_eq!(t.cursor(), Some((1, 5)));
    }

    #[test]
    fn mouse_modes() {
        let mut t = Term::new(10, 3, 100);
        assert_eq!(t.modes().mouse, MouseMode::Off);
        t.advance(b"\x1b[?1000h");
        assert_eq!(t.modes().mouse, MouseMode::Click);
        // The last mode set wins, together with the SGR encoding.
        t.advance(b"\x1b[?1002;1006h");
        assert_eq!(t.modes().mouse, MouseMode::Drag);
        assert!(t.modes().sgr_mouse);
        t.advance(b"\x1b[?1003h");
        assert_eq!(t.modes().mouse, MouseMode::Motion);
        // Resetting any tracking mode turns reporting off (as xterm does).
        t.advance(b"\x1b[?1000l");
        assert_eq!(t.modes().mouse, MouseMode::Off);
        assert!(t.modes().sgr_mouse);
        t.advance(b"\x1b[?1006l");
        assert!(!t.modes().sgr_mouse);
        // Modes survive the alt screen and go away on RIS.
        t.advance(b"\x1b[?1002;1006h\x1b[?1049h");
        assert_eq!(t.modes().mouse, MouseMode::Drag);
        t.advance(b"\x1b[?1049l");
        assert_eq!(t.modes().mouse, MouseMode::Drag);
        t.advance(b"\x1bc");
        assert_eq!(t.modes().mouse, MouseMode::Off);
        assert!(!t.modes().sgr_mouse);
    }

    #[test]
    fn win32_input_mode() {
        let mut t = Term::new(10, 3, 100);
        assert!(!t.modes().win32_input);
        // What ConPTY sends at startup.
        t.advance(b"\x1b[?9001h\x1b[?1004h");
        assert!(t.modes().win32_input);
        assert!(t.modes().focus_events);
        t.advance(b"\x1b[?9001l");
        assert!(!t.modes().win32_input);
        t.advance(b"\x1b[?9001h\x1bc");
        assert!(!t.modes().win32_input);
    }

    #[test]
    fn kitty_keyboard_flags() {
        let mut t = Term::new(10, 3, 100);
        assert_eq!(t.keyboard_flags(), 0);
        // What Claude Code sends: pop, push 5, on each screen.
        t.advance(b"\x1b[<u\x1b[>5u");
        assert_eq!(t.keyboard_flags(), 5);
        t.advance(b"\x1b[?1049h");
        assert_eq!(t.keyboard_flags(), 0, "the alternate screen has its own stack");
        t.advance(b"\x1b[<u\x1b[>5u\x1b[?u");
        assert_eq!(t.keyboard_flags(), 5);
        let mut out = Vec::new();
        t.take_responses(&mut out);
        assert_eq!(out, b"\x1b[?5u", "the query reports the current screen's flags");
        t.advance(b"\x1b[<u\x1b[?1049l");
        assert_eq!(t.keyboard_flags(), 5, "the primary screen's flags are kept");
        t.advance(b"\x1b[<u");
        assert_eq!(t.keyboard_flags(), 0);
        // Push and pop nest; pop's default is 1; popping too many resets.
        t.advance(b"\x1b[>1u\x1b[>3u");
        assert_eq!(t.keyboard_flags(), 3);
        t.advance(b"\x1b[<u");
        assert_eq!(t.keyboard_flags(), 1);
        t.advance(b"\x1b[<9u");
        assert_eq!(t.keyboard_flags(), 0);
        // Set: replace (default), add, remove; only the 5 defined flags.
        t.advance(b"\x1b[=255u");
        assert_eq!(t.keyboard_flags(), 31);
        t.advance(b"\x1b[=1u\x1b[=4;2u");
        assert_eq!(t.keyboard_flags(), 5);
        t.advance(b"\x1b[=1;3u");
        assert_eq!(t.keyboard_flags(), 4);
        // A flag left on the alternate screen does not reach the next app.
        t.advance(b"\x1b[?1049h\x1b[>1u\x1b[?1049l\x1b[?1049h");
        assert_eq!(t.keyboard_flags(), 0);
        // A finished command (OSC 133 D) drops the flags it left on the
        // primary screen; the alternate screen's are not touched.
        t.advance(b"\x1b[?1049l\x1b[>5u\x1b]133;D;0\x07");
        assert_eq!(t.keyboard_flags(), 0);
        t.advance(b"\x1b[?1049h\x1b[>5u\x1b]133;D;0\x07");
        assert_eq!(t.keyboard_flags(), 5);
        t.advance(b"\x1b[?1049l\x1b[?u");
        let mut out = Vec::new();
        t.take_responses(&mut out);
        assert_eq!(out, b"\x1b[?0u");
        // RIS clears both screens; plain CSI u still restores the cursor.
        t.advance(b"\x1b[>1u\x1bc");
        assert_eq!(t.keyboard_flags(), 0);
        t.advance(b"ab\x1b[s\x1b[1;5H\x1b[u");
        assert_eq!(t.cursor(), Some((0, 2)));
    }

    #[test]
    fn reverse_screen_mode() {
        let mut t = Term::new(10, 3, 100);
        assert!(!t.modes().reverse_screen);
        t.clear_damage();
        t.advance(b"\x1b[?5h");
        assert!(t.modes().reverse_screen);
        // Every row changes colors, so the whole view is redrawn.
        let mut dirty = 0;
        t.for_each_dirty_row(|_, _, _| dirty += 1);
        assert_eq!(dirty, 3);
        t.clear_damage();
        // Setting it again changes nothing.
        t.advance(b"\x1b[?5h");
        let mut dirty = 0;
        t.for_each_dirty_row(|_, _, _| dirty += 1);
        assert_eq!(dirty, 0);
        // It survives the alt screen and goes away on reset or RIS.
        t.advance(b"\x1b[?1049h\x1b[?1049l");
        assert!(t.modes().reverse_screen);
        t.advance(b"\x1b[?5l");
        assert!(!t.modes().reverse_screen);
        t.advance(b"\x1b[?5h\x1bc");
        assert!(!t.modes().reverse_screen);
    }

    #[test]
    fn autowrap_marks_soft_wrap() {
        let mut t = Term::new(4, 3, 100);
        t.advance(b"abcdef");
        assert_eq!(row_text(&t, 0), "abcd");
        assert_eq!(row_text(&t, 1), "ef");
        assert!(t.s.screens[0].rows[0].wrapped);
        assert!(!t.s.screens[0].rows[1].wrapped);
    }

    #[test]
    fn pending_wrap_cr_does_not_wrap() {
        let mut t = Term::new(4, 3, 100);
        t.advance(b"abcd\rX");
        assert_eq!(row_text(&t, 0), "Xbcd");
        assert_eq!(row_text(&t, 1), "");
    }

    #[test]
    fn scrollback_is_trimmed() {
        let mut t = Term::new(200, 2, 100);
        t.advance(b"one\r\ntwo\r\nsix\r\n");
        assert_eq!(t.scrollback_len(), 2);
        assert_eq!(sb_text(&mut t, 0), "one");
        assert_eq!(sb_text(&mut t, 1), "two");
        // 6 cells of 8 bytes, not 2 x 200.
        assert_eq!(t.scrollback_cell_bytes(), 6 * 8);
    }

    #[test]
    fn scrollback_cap() {
        let mut t = Term::new(10, 1, 3);
        for i in 0..10 {
            t.advance(format!("{i}\r\n").as_bytes());
        }
        assert_eq!(t.scrollback_len(), 3);
        assert_eq!(sb_text(&mut t, 0), "7");
    }

    #[test]
    fn sgr_colors() {
        let mut t = Term::new(10, 2, 0);
        t.advance(b"\x1b[1;31ma\x1b[38;2;1;2;3mb\x1b[38:5:200mc\x1b[0md");
        let cells = &t.s.screens[0].rows[0].cells;
        let st = |i: usize| *t.styles().get(cells[i].style());
        assert_eq!(st(0).fg, Color::Indexed(1));
        assert!(st(0).attrs.has(Attrs::BOLD));
        assert_eq!(st(1).fg, Color::Rgb(1, 2, 3));
        assert!(st(1).attrs.has(Attrs::BOLD));
        assert_eq!(st(2).fg, Color::Indexed(200));
        assert_eq!(cells[3].style(), 0);
    }

    #[test]
    fn styles_are_deduplicated() {
        let mut t = Term::new(80, 2, 0);
        for _ in 0..50 {
            t.advance(b"\x1b[31mx\x1b[32my\x1b[0m");
        }
        // default + rojo + verde
        assert_eq!(t.styles().len(), 3);
    }

    #[test]
    fn cup_and_erase() {
        let mut t = Term::new(5, 3, 0);
        t.advance(b"aaaaa\r\nbbbbb\r\nccccc");
        t.advance(b"\x1b[2;3H\x1b[K");
        assert_eq!(row_text(&t, 1), "bb");
        t.advance(b"\x1b[1J");
        assert_eq!(row_text(&t, 0), "");
        assert_eq!(row_text(&t, 1), "");
        assert_eq!(row_text(&t, 2), "ccccc");
        t.advance(b"\x1b[2J");
        assert_eq!(row_text(&t, 2), "");
    }

    #[test]
    fn bce_erase_keeps_background() {
        let mut t = Term::new(4, 1, 0);
        t.advance(b"\x1b[44m\x1b[2K");
        let c = t.s.screens[0].rows[0].cells[2];
        assert_eq!(t.styles().get(c.style()).bg, Color::Indexed(4));
        assert_eq!(c.codepoint(), 0);
    }

    #[test]
    fn wide_chars() {
        let mut t = Term::new(5, 2, 0);
        t.advance("日本".as_bytes());
        let cells = &t.s.screens[0].rows[0].cells;
        assert!(cells[0].is_wide() && cells[1].is_spacer());
        assert!(cells[2].is_wide() && cells[3].is_spacer());
        assert_eq!(t.cursor(), Some((0, 4)));
        // Does not fit in the last column -> wraps.
        t.advance("語".as_bytes());
        assert_eq!(row_text(&t, 1), "語");
        // Overwriting the right half clears the left half.
        t.advance(b"\x1b[1;2Hx");
        let cells = &t.s.screens[0].rows[0].cells;
        assert_eq!(cells[0], Cell::EMPTY);
        assert_eq!(cells[1].ch(), 'x');
    }

    #[test]
    fn alt_screen_preserves_primary() {
        let mut t = Term::new(10, 3, 10);
        t.advance(b"shell$ ");
        t.advance(b"\x1b[?1049h\x1b[Hvim");
        assert!(t.is_alt_screen());
        assert_eq!(row_text(&t, 0), "vim");
        t.advance(b"\x1b[?1049l");
        assert!(!t.is_alt_screen());
        assert_eq!(row_text(&t, 0), "shell$");
        assert_eq!(t.cursor(), Some((0, 7)));
    }

    #[test]
    fn alt_screen_does_not_feed_scrollback() {
        let mut t = Term::new(10, 2, 10);
        t.advance(b"\x1b[?1049h");
        t.advance(b"1\r\n2\r\n3\r\n4\r\n");
        assert_eq!(t.scrollback_len(), 0);
    }

    #[test]
    fn scroll_region() {
        let mut t = Term::new(5, 4, 10);
        t.advance(b"a\r\nb\r\nc\r\nd");
        t.advance(b"\x1b[2;3r\x1b[3;1H\n");
        assert_eq!(row_text(&t, 0), "a");
        assert_eq!(row_text(&t, 1), "c");
        assert_eq!(row_text(&t, 2), "");
        assert_eq!(row_text(&t, 3), "d");
        assert_eq!(t.scrollback_len(), 0);
    }

    #[test]
    fn insert_delete_lines_and_chars() {
        let mut t = Term::new(5, 3, 0);
        t.advance(b"abcde\r\nfghij\r\nklmno");
        t.advance(b"\x1b[1;2H\x1b[2P");
        assert_eq!(row_text(&t, 0), "ade");
        t.advance(b"\x1b[1;2H\x1b[1@");
        assert_eq!(row_text(&t, 0), "a de");
        t.advance(b"\x1b[2;1H\x1b[L");
        assert_eq!(row_text(&t, 1), "");
        assert_eq!(row_text(&t, 2), "fghij");
        t.advance(b"\x1b[M");
        assert_eq!(row_text(&t, 1), "fghij");
    }

    #[test]
    fn dsr_and_da() {
        let mut t = Term::new(10, 5, 0);
        t.advance(b"\x1b[3;4H\x1b[6n\x1b[c");
        let mut out = Vec::new();
        t.take_responses(&mut out);
        assert_eq!(out, b"\x1b[3;4R\x1b[?62;22;52c");
    }

    #[test]
    fn title() {
        let mut t = Term::new(10, 5, 0);
        t.advance(b"\x1b]0;my title\x07");
        assert_eq!(t.take_title().as_deref(), Some("my title"));
        assert_eq!(t.take_title(), None);
    }

    #[test]
    fn dec_special_graphics() {
        let mut t = Term::new(10, 1, 0);
        t.advance(b"\x1b(0lqk\x1b(Bq");
        assert_eq!(row_text(&t, 0), "┌─┐q");
    }

    #[test]
    fn charsets_g1_and_shifts() {
        // G1 as DEC graphics, used by SO, left by SI (vttest menu 3).
        let mut t = Term::new(20, 1, 0);
        t.advance(b"\x1b)0q\x0eq\x0fq");
        assert_eq!(row_text(&t, 0), "q─q");
        // British in G0: only `#` changes; the alternate ROM sets are
        // ASCII (1) and DEC graphics (2), as in xterm.
        let mut t = Term::new(20, 1, 0);
        t.advance(b"\x1b(A#a\x1b(1#q\x1b(2q\x1b(B#");
        assert_eq!(row_text(&t, 0), "£a#q─#");
        // G2 and G3 can be designated but GL only shifts between G0 and G1.
        let mut t = Term::new(20, 1, 0);
        t.advance(b"\x1b*0\x1b+0q\x0eq");
        assert_eq!(row_text(&t, 0), "qq");
    }

    #[test]
    fn charsets_saved_with_the_cursor_and_reset() {
        let mut t = Term::new(20, 1, 0);
        // DECSC keeps the designations and the shift; DECRC brings them (and
        // the cursor) back.
        t.advance(b"\x1b)0\x0e\x1b7\x0f\x1b)Bq\x1b8\x1b[Cq");
        assert_eq!(row_text(&t, 0), "q─");
        // DECSTR and RIS go back to ASCII in G0 and G1, G0 shifted in.
        t.advance(b"\x1b[!pq\x1b)0q");
        assert_eq!(row_text(&t, 0), "q─qq");
        t.advance(b"\x0e\x1bcq");
        assert_eq!(row_text(&t, 0), "q");
    }

    #[test]
    fn decreqtparm_and_da3() {
        let mut t = Term::new(10, 2, 0);
        // DECREQTPARM: requests 0 and 1 get reports 2 and 3, xterm's values;
        // anything else is ignored.
        t.advance(b"\x1b[x\x1b[1x\x1b[2x");
        let mut out = Vec::new();
        t.take_responses(&mut out);
        assert_eq!(out, b"\x1b[2;1;1;128;128;1;0x\x1b[3;1;1;128;128;1;0x");
        // DA3: unit ID 0 as a DECRPTUI string.
        t.advance(b"\x1b[=c\x1b[=0c\x1b[=1c");
        out.clear();
        t.take_responses(&mut out);
        assert_eq!(out, b"\x1bP!|00000000\x1b\\\x1bP!|00000000\x1b\\");
    }

    #[test]
    fn resize_shrink_keeps_cursor_visible() {
        let mut t = Term::new(10, 4, 10);
        t.advance(b"1\r\n2\r\n3\r\n4");
        t.resize(10, 2);
        assert_eq!(t.scrollback_len(), 2);
        assert_eq!(row_text(&t, 0), "3");
        assert_eq!(row_text(&t, 1), "4");
        assert_eq!(t.cursor(), Some((1, 1)));
        t.resize(4, 5);
        assert_eq!(t.lines(), 5);
        assert_eq!(t.cols(), 4);
    }

    fn screen(t: &Term) -> Vec<String> {
        (0..t.lines()).map(|r| row_text(t, r)).collect()
    }

    fn sb_all(t: &mut Term) -> Vec<String> {
        (0..t.scrollback_len()).map(|i| sb_text(t, i)).collect()
    }

    #[test]
    fn resize_rewraps_the_primary_screen() {
        let mut t = Term::new(8, 3, 100);
        t.advance(b"abcdefgh12\r\nxy");
        t.resize(4, 3);
        // Four rows now: the top one goes to the scrollback.
        assert_eq!(sb_all(&mut t), ["abcd"]);
        assert_eq!(screen(&t), ["efgh", "12", "xy"]);
        assert_eq!(t.cursor(), Some((2, 2)));
        // Widening joins it back, including the part in the scrollback.
        t.resize(8, 3);
        assert_eq!(t.scrollback_len(), 0);
        assert_eq!(screen(&t), ["abcdefgh", "12", "xy"]);
        assert_eq!(t.cursor(), Some((2, 2)));
        t.advance(b"z");
        assert_eq!(row_text(&t, 2), "xyz");
    }

    #[test]
    fn resize_keeps_the_cursor_after_a_full_row_wrapping() {
        let mut t = Term::new(8, 2, 0);
        t.advance(b"abcd");
        t.resize(4, 2);
        assert_eq!(t.cursor(), Some((0, 3)));
        // The next char goes to the next row, not over the 'd'.
        t.advance(b"e");
        assert_eq!(screen(&t), ["abcd", "e"]);
    }

    #[test]
    fn resize_keeps_the_view_on_the_same_line() {
        let mut t = Term::new(4, 2, 100);
        t.advance(b"aaaabbbb\r\nc\r\nd\r\ne\r\nf");
        assert_eq!(sb_all(&mut t), ["aaaa", "bbbb", "c", "d"]);
        t.scroll_display(3);
        t.resize(8, 2);
        let mut top = String::new();
        t.for_each_dirty_row(|r, cells, tables| {
            if r == 0 {
                cells.iter().for_each(|&c| tables.push_text(c, &mut top));
            }
        });
        assert_eq!(top, "aaaabbbb");
    }

    #[test]
    fn alt_screen_is_cut_while_the_primary_is_rewrapped() {
        let mut t = Term::new(6, 3, 100);
        t.advance(b"abcdefgh\x1b[?1049h\x1b[H123456");
        t.resize(3, 3);
        assert_eq!(row_text(&t, 0), "123");
        t.advance(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["abc", "def", "gh"]);
        assert_eq!(t.cursor(), Some((2, 2)));
    }

    #[test]
    fn erasing_the_screen_ends_the_line_in_the_scrollback() {
        let mut t = Term::new(4, 2, 100);
        t.advance(b"abcdefghij");
        assert_eq!(sb_all(&mut t), ["abcd"]);
        t.advance(b"\x1b[2J\x1b[Hxy");
        t.resize(8, 2);
        assert_eq!(sb_all(&mut t), ["abcd"]);
        assert_eq!(row_text(&t, 0), "xy");
    }

    /// Greedy layout of `line` at `cols` ('日' is wide), as rows of text.
    fn layout(line: &str, cols: usize, out: &mut Vec<String>) {
        let (mut row, mut used) = (String::new(), 0);
        for c in line.chars() {
            let w = if c == '日' { 2 } else { 1 };
            if used + w > cols && used > 0 {
                out.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(c);
            used += w;
        }
        out.push(row);
    }

    #[test]
    fn resizes_keep_every_line_laid_out_at_the_current_width() {
        let mut rng = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let lines: Vec<String> = (0..80)
            .map(|_| {
                let n = next() % 40;
                (0..n).map(|_| if next() % 5 == 0 { '日' } else { char::from(b'a' + (next() % 26) as u8) }).collect()
            })
            .collect();
        let mut t = Term::new(10, 6, 10_000);
        for l in &lines {
            t.advance(l.as_bytes());
            t.advance(b"\r\n");
        }
        for (cols, rows) in [(7, 6), (13, 4), (2, 6), (31, 9), (10, 3), (3, 6), (9, 6), (10, 6)] {
            t.resize(cols, rows);
            let mut want = Vec::new();
            lines.iter().for_each(|l| layout(l, cols, &mut want));
            want.push(String::new());
            let (cr, cc) = t.cursor().unwrap();
            assert_eq!(cc, 0);
            let mut got: Vec<String> = sb_all(&mut t).iter().map(|s| s.trim_end().to_string()).collect();
            got.extend((0..=cr).map(|r| row_text(&t, r)));
            assert_eq!(got, want, "{cols}x{rows}");
        }
    }

    #[test]
    fn wide_char_at_the_edge_leaves_a_pad_that_reflow_drops() {
        let mut t = Term::new(3, 2, 100);
        t.advance("ab日".as_bytes());
        assert!(cell(&t, 0, 2).is_spacer() && !cell(&t, 0, 1).is_wide());
        assert_eq!(screen(&t), ["ab", "日"]);
        t.resize(4, 2);
        assert_eq!(screen(&t), ["ab日", ""]);
        assert_eq!(t.cursor(), Some((0, 3)));
        // Overwriting the pad does not erase the char before it.
        let mut t = Term::new(3, 2, 100);
        t.advance("ab日\x1b[1;3Hc".as_bytes());
        assert_eq!(row_text(&t, 0), "abc");
    }

    #[test]
    fn damage_tracking() {
        let mut t = Term::new(5, 3, 0);
        t.clear_damage();
        t.advance(b"\x1b[2;1Hx");
        let mut rows = Vec::new();
        t.for_each_dirty_row(|r, _, _| rows.push(r));
        assert_eq!(rows, [1]);
    }

    #[test]
    fn display_offset_shows_scrollback() {
        let mut t = Term::new(5, 2, 10);
        t.advance(b"a\r\nb\r\nc\r\nd");
        t.scroll_display(1);
        let mut seen = Vec::new();
        t.for_each_dirty_row(|r, cells, _| seen.push((r, cells.first().map(|c| c.ch()).unwrap_or(' '))));
        assert_eq!(seen, [(0, 'b'), (1, 'c')]);
        assert_eq!(t.cursor(), None);
        t.scroll_to_bottom();
        assert_eq!(t.cursor(), Some((1, 1)));
    }

    #[test]
    fn scrollback_cap_changes_live() {
        let mut t = Term::new(5, 2, 10);
        t.advance(b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
        assert_eq!(t.scrollback_len(), 4);
        t.scroll_display(4);
        t.start_selection(0, 0, Side::Left, SelectionKind::Line);
        assert!(t.has_selection());
        t.set_scrollback_lines(2);
        assert_eq!(t.scrollback_len(), 2);
        // The view moved past the evicted rows: it shows the oldest kept.
        assert_eq!(t.display_offset(), 2);
        assert!(!t.has_selection());
        let mut seen = Vec::new();
        t.for_each_dirty_row(|r, cells, _| seen.push((r, cells.first().map(|c| c.ch()).unwrap_or(' '))));
        assert_eq!(seen, [(0, 'c'), (1, 'd')]);
        t.set_scrollback_lines(0);
        assert_eq!(t.scrollback_len(), 0);
        assert_eq!(t.display_offset(), 0);
        t.advance(b"\r\ng");
        assert_eq!(t.scrollback_len(), 0);
    }

    /// Every row of the scrollback and the screen, trailing blank ones apart.
    fn whole_text(t: &mut Term) -> Vec<String> {
        let first = t.s.top_line - t.scrollback_len() as u64;
        let mut out = Vec::new();
        for line in first..t.s.top_line + t.s.lines as u64 {
            let mut s = String::new();
            if let Some((cells, tables, _)) = t.s.line(line) {
                cells.iter().for_each(|&c| tables.push_text(c, &mut s));
            }
            out.push(s.trim_end().to_string());
        }
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out
    }

    /// A full scrollback of 500 rows: lines of 30 to 100 columns, some with
    /// wide chars, each a block.
    fn full_of_blocks() -> Term {
        let mut t = Term::new(40, 12, 500);
        for i in 0..400 {
            let text = if i % 7 == 0 { "日本語 " } else { "word " };
            let line = format!("{i} {}", text.repeat(5 + i % 13));
            t.advance(
                format!("\x1b]133;A\x07$ \x1b]133;B\x07c{i}\r\n\x1b]133;C\x07{line}\r\n\x1b]133;D;0\x07").as_bytes(),
            );
        }
        t.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!(t.scrollback_len(), 500);
        t
    }

    /// Each block with the text its marks are on.
    fn block_texts(t: &mut Term) -> Vec<(String, String)> {
        let marks: Vec<_> = t.blocks().iter().map(|b| (b.prompt(), b.output())).collect();
        let mut at = |line: u64, col: u16| {
            let mut s = String::new();
            if let Some((cells, tables, _)) = t.s.line(line) {
                cells.iter().skip(col as usize).for_each(|&c| tables.push_text(c, &mut s));
            }
            s.trim_end().to_string()
        };
        marks.into_iter().map(|(p, o)| (at(p.line, p.col), o.map_or(String::new(), |o| at(o.line, o.col)))).collect()
    }

    #[test]
    fn a_text_size_there_and_back_keeps_a_full_scrollback() {
        let mut t = full_of_blocks();
        let (rows, blocks) = (whole_text(&mut t), block_texts(&mut t));
        // Down to a quarter of the columns in steps, on to smaller text than
        // the configured, and back.
        for (cols, lines) in [(25, 8), (10, 3), (18, 5), (90, 27)] {
            t.resize_text(cols, lines, false);
            assert_eq!(t.blocks().len(), blocks.len(), "{cols} cols");
        }
        t.resize_text(10, 3, false);
        assert!(t.scrollback_len() > 1200, "{}", t.scrollback_len());
        t.resize_text(40, 12, true);
        assert_eq!(whole_text(&mut t), rows);
        // The first block's prompt had left before: a refit puts such a mark
        // on the first row.
        assert_eq!(block_texts(&mut t)[1..], blocks[1..]);
        // The cap is the configured one again: the next row pushed says so.
        t.advance("\r\n".repeat(13).as_bytes());
        assert_eq!(t.scrollback_len(), 500);
    }

    #[test]
    fn output_with_larger_text_evicts_only_the_oldest_rows() {
        let mut t = full_of_blocks();
        let rows = whole_text(&mut t);
        t.resize_text(10, 3, false);
        let (cap, narrow) = (t.scrollback_len(), whole_text(&mut t));
        for i in 0..20 {
            t.advance(format!("\r\nnew {i}").as_bytes());
        }
        // The raised cap holds, and what is left is the end of what was.
        assert_eq!(t.scrollback_len(), cap);
        let now = whole_text(&mut t);
        let gone = narrow.len() + 20 - now.len();
        assert_eq!(now[..now.len() - 20], narrow[gone..]);
        t.resize_text(40, 12, true);
        let back = whole_text(&mut t);
        let kept = &back[..back.len() - 20];
        // The first row may be the rest of a line cut by the eviction.
        assert!(rows.ends_with(&kept[1..]), "{:?}", &kept[..2]);
        // Far more output than the configured cap leaves at once.
        t.resize_text(10, 3, false);
        t.advance("x\r\n".repeat(3000).as_bytes());
        assert!(t.scrollback_len() > 1000);
        t.resize_text(40, 12, true);
        assert_eq!(t.scrollback_len(), 500);
        assert!(t.blocks().len() <= 1);
    }

    #[test]
    fn a_window_resize_still_evicts_at_the_cap() {
        let mut t = full_of_blocks();
        t.resize(10, 12);
        assert_eq!(t.scrollback_len(), 500);
        // With larger text, at the raised one.
        let mut t = full_of_blocks();
        t.resize_text(20, 6, false);
        let cap = t.scrollback_len();
        assert!(cap > 500);
        t.resize(10, 6);
        assert_eq!(t.scrollback_len(), cap);
        // No scrollback stays none, and a clear forgets the raise.
        let mut t = Term::new(40, 4, 0);
        t.advance("word word word word word word\r\n".repeat(20).as_bytes());
        t.resize_text(10, 2, false);
        t.advance(b"a\r\nb\r\nc\r\n");
        assert_eq!(t.scrollback_len(), 0);
        let mut t = full_of_blocks();
        t.resize_text(10, 3, false);
        t.advance(b"\x1b[3J");
        t.advance("x\r\n".repeat(3000).as_bytes());
        assert_eq!(t.scrollback_len(), 500);
    }

    #[test]
    fn soft_wrapped_line_in_scrollback_keeps_its_rows() {
        let mut t = Term::new(4, 2, 10);
        t.advance(b"\x1b[31mabcdef\x1b[0m\r\ngh\r\nij\r\nk");
        // "abcd" + "ef" (one logical line) and "gh" scrolled off.
        assert_eq!(t.scrollback_len(), 3);
        assert_eq!(t.s.scrollback.row(0).map(|(c, _)| c.len()), Some(4));
        t.scroll_display(3);
        let mut seen = Vec::new();
        t.for_each_dirty_row(|r, cells, tables| {
            let mut s = String::new();
            cells.iter().for_each(|&c| tables.push_text(c, &mut s));
            let red = cells.first().is_some_and(|&c| tables.style(c).fg == Color::Indexed(1));
            seen.push((r, s, red));
        });
        assert_eq!(seen, [(0, "abcd".into(), true), (1, "ef".into(), true)]);
        // ED 3 drops it and returns to the bottom.
        t.advance(b"\x1b[3J");
        assert_eq!((t.scrollback_len(), t.display_offset()), (0, 0));
    }

    #[test]
    fn combining_mark_joins_previous_cell() {
        let mut t = Term::new(10, 2, 0);
        t.advance("e\u{301}x".as_bytes());
        assert_eq!(t.cursor(), Some((0, 2)));
        let c = cell(&t, 0, 0);
        assert!(c.is_grapheme());
        assert_eq!(t.tables().cluster(c), "e\u{301}");
        assert_eq!(t.tables().base(c), 'e' as u32);
        assert_eq!(row_text(&t, 0), "e\u{301}x");
        // Further marks extend the same cluster.
        t.advance("\u{308}".as_bytes());
        assert_eq!(t.tables().cluster(cell(&t, 0, 1)), "x\u{308}");
        t.advance("\u{323}".as_bytes());
        assert_eq!(t.tables().cluster(cell(&t, 0, 1)), "x\u{308}\u{323}");
    }

    #[test]
    fn zero_width_after_wide_char_and_on_pending_wrap() {
        let mut t = Term::new(4, 2, 0);
        // Joins the left half of the wide char, not the spacer.
        t.advance("日\u{301}".as_bytes());
        let c = cell(&t, 0, 0);
        assert!(c.is_grapheme() && c.is_wide());
        assert!(cell(&t, 0, 1).is_spacer());
        assert_eq!(t.tables().cluster(c), "日\u{301}");
        // Last column with a pending wrap: joins it and does not wrap.
        t.advance("ab\u{301}".as_bytes());
        assert_eq!(row_text(&t, 0), "日\u{301}ab\u{301}");
        assert_eq!(row_text(&t, 1), "");
        assert_eq!(t.cursor(), Some((0, 3)));
    }

    #[test]
    fn zwj_sequence_keeps_codepoint_widths() {
        // man ZWJ woman: ZWJ joins the man; the woman is her own wide cell,
        // as wcwidth-based programs (and ConPTY) expect.
        let mut t = Term::new(10, 1, 0);
        t.advance("\u{1f468}\u{200d}\u{1f469}".as_bytes());
        assert_eq!(t.cursor(), Some((0, 4)));
        assert_eq!(t.tables().cluster(cell(&t, 0, 0)), "\u{1f468}\u{200d}");
        assert!(cell(&t, 0, 2).is_wide() && !cell(&t, 0, 2).is_grapheme());
        assert_eq!(row_text(&t, 0), "\u{1f468}\u{200d}\u{1f469}");
        // VS16 does not widen a narrow base.
        t.advance("\r\x1b[K\u{2764}\u{fe0f}x".as_bytes());
        assert_eq!(t.cursor(), Some((0, 2)));
        assert_eq!(row_text(&t, 0), "\u{2764}\u{fe0f}x");
    }

    #[test]
    fn zero_width_at_line_start_is_dropped() {
        let mut t = Term::new(5, 1, 0);
        t.advance("\u{301}a".as_bytes());
        assert_eq!(row_text(&t, 0), "a");
        assert!(!cell(&t, 0, 0).is_grapheme());
        assert_eq!(t.cursor(), Some((0, 1)));
    }

    #[test]
    fn cluster_length_is_capped() {
        let mut t = Term::new(5, 1, 0);
        let mut zalgo = String::from("a");
        zalgo.extend(std::iter::repeat_n('\u{301}', 100));
        t.advance(zalgo.as_bytes());
        let text = t.tables().cluster(cell(&t, 0, 0));
        assert!(text.len() <= MAX_CLUSTER_BYTES);
        assert!(text.starts_with('a'));
        assert_eq!(t.cursor(), Some((0, 1)));
    }

    #[test]
    fn combining_on_blank_cell_keeps_style() {
        let mut t = Term::new(5, 1, 0);
        t.advance("\x1b[41m \u{301}".as_bytes());
        let c = cell(&t, 0, 0);
        assert_eq!(t.tables().cluster(c), " \u{301}");
        assert_eq!(t.tables().base(c), 0);
        assert_eq!(t.tables().style(c).bg, Color::Indexed(1));
    }

    #[test]
    fn style_gc_frees_overwritten_styles() {
        let mut t = Term::new(4, 2, 0);
        for i in 0..5000u32 {
            t.advance(format!("\x1b[38;2;{};{};0mX\r", i % 256, i / 256).as_bytes());
        }
        assert!(t.styles().len() <= 256, "{} live styles", t.styles().len());
        let last = 4999u32;
        let st = t.tables().style(cell(&t, 0, 0));
        assert_eq!(st.fg, Color::Rgb((last % 256) as u8, (last / 256) as u8, 0));
    }

    #[test]
    fn style_gc_keeps_styles_in_use() {
        let mut t = Term::new(40, 4, 1000);
        for i in 0..300u32 {
            t.advance(format!("\x1b[38;2;{};{};1mL\x1b[0m\r\n", i % 256, i / 256).as_bytes());
        }
        // Churn through more styles in a cell that keeps being overwritten.
        for j in 0..3000u32 {
            t.advance(format!("\x1b[1;1H\x1b[38;2;{};{};2mX\x1b[0m", j % 256, j / 256).as_bytes());
        }
        assert!(t.styles().len() < 1000, "{} live styles", t.styles().len());
        // 297 lines went to the scrollback; 297 and 298 are on rows 0 (now
        // overwritten by the churn) and 1, 299 on row 2.
        let rgb = |i: u32| Color::Rgb((i % 256) as u8, (i / 256) as u8, 1);
        for i in 0..297u32 {
            let (cells, tables) = t.s.scrollback.row(i as usize).unwrap();
            assert_eq!(tables.style(cells[0]).fg, rgb(i), "line {i}");
        }
        let fg = |c: Cell| t.tables().style(c).fg;
        assert_eq!(fg(cell(&t, 1, 0)), rgb(298));
        assert_eq!(fg(cell(&t, 2, 0)), rgb(299));
    }

    #[test]
    fn grapheme_gc_frees_overwritten_clusters() {
        let mut t = Term::new(4, 1, 0);
        let cluster =
            |i: u32| format!("{}{}", char::from(b'a' + (i % 26) as u8), char::from_u32(0x300 + i / 26).unwrap());
        for i in 0..2000u32 {
            t.advance(format!("{}\r", cluster(i)).as_bytes());
        }
        assert!(t.s.graphemes.len() <= 64, "{} live clusters", t.s.graphemes.len());
        assert_eq!(t.tables().cluster(cell(&t, 0, 0)), cluster(1999));
    }

    #[test]
    fn osc52_sets_the_clipboard_and_parsing_goes_on() {
        let mut t = Term::new(10, 2, 0);
        // An unterminated title is ended by the OSC 52 that follows it.
        t.advance(b"a\x1b]0;ti\x1b]52;c;aGVs");
        t.advance(b"bG8=\x1b\\b\x1b[31mc");
        assert_eq!(t.take_clipboard_write().as_deref(), Some("hello"));
        assert_eq!(t.take_clipboard_write(), None);
        assert_eq!(t.take_title().as_deref(), Some("ti"));
        assert_eq!(row_text(&t, 0), "abc");
        assert_eq!(t.styles().get(cell(&t, 0, 2).style()).fg, Color::Indexed(1));
    }

    #[test]
    fn osc52_query_is_ignored() {
        let mut t = Term::new(10, 2, 0);
        t.advance(b"\x1b]52;c;?\x07x");
        assert_eq!(t.take_clipboard_write(), None);
        let mut out = Vec::new();
        t.take_responses(&mut out);
        assert!(out.is_empty());
        assert_eq!(row_text(&t, 0), "x");
    }

    /// The link of a screen cell, as `(id, uri)`.
    fn link_at(t: &Term, row: usize, col: usize) -> Option<(String, String)> {
        t.tables().link(cell(t, row, col)).map(|l| (l.id.to_string(), l.uri.to_string()))
    }

    fn uri_at(t: &Term, row: usize, col: usize) -> Option<String> {
        link_at(t, row, col).map(|(_, uri)| uri)
    }

    #[test]
    fn osc8_opens_and_closes_a_link() {
        let mut t = Term::new(20, 3, 100);
        t.advance(b"a\x1b]8;;https://example.com/x\x1b\\link\x1b]8;;\x1b\\b");
        assert_eq!(row_text(&t, 0), "alinkb");
        assert_eq!(uri_at(&t, 0, 0), None);
        for col in 1..5 {
            assert_eq!(uri_at(&t, 0, col).as_deref(), Some("https://example.com/x"));
        }
        assert_eq!(uri_at(&t, 0, 5), None);
        // BEL-terminated, an id among other options, `;` inside the URI.
        t.advance(b"\r\n\x1b]8;foo=1:id=u-7%9;https://x.org/?a=1;b=2\x07L\x1b]8;;\x07");
        assert_eq!(link_at(&t, 1, 0), Some(("u-7%9".into(), "https://x.org/?a=1;b=2".into())));
        // Reopening with another URI switches links without a close.
        t.advance(b"\r\n\x1b]8;;http://a\x1b\\A\x1b]8;;http://b\x1b\\B\x1b]8;;\x1b\\");
        assert_eq!((uri_at(&t, 2, 0).as_deref(), uri_at(&t, 2, 1).as_deref()), (Some("http://a"), Some("http://b")));
        // The same id and URI share one table entry.
        let mut t = Term::new(20, 3, 100);
        t.advance(b"\x1b]8;id=1;http://a\x1b\\x\x1b]8;;\x1b\\ \x1b]8;id=1;http://a\x1b\\y\x1b]8;;\x1b\\");
        assert_eq!(cell(&t, 0, 0).link(), cell(&t, 0, 2).link());
        assert_eq!(t.s.links.len(), 1);
    }

    #[test]
    fn osc8_links_not_kept_close_the_open_one() {
        let mut t = Term::new(20, 2, 100);
        // No scheme: not a link, and it closes the open one.
        t.advance(b"\x1b]8;;http://a\x1b\\x\x1b]8;;example.com\x1b\\y");
        assert_eq!((uri_at(&t, 0, 0).as_deref(), uri_at(&t, 0, 1)), (Some("http://a"), None));
        // ConPTY's own id for a link without one is dropped.
        t.advance(b"\x1b]8;id=7052-3;http://c\x1b\\z\x1b]8;;\x1b\\");
        assert_eq!(link_at(&t, 0, 2), Some((String::new(), "http://c".into())));
        // A URI vte cut at its 1 KiB buffer is dropped, not stored cut.
        let mut long = b"\x1b]8;;https://x/".to_vec();
        long.extend(std::iter::repeat_n(b'a', 1100));
        long.extend_from_slice(b"\x1b\\w\x1b]8;;\x1b\\");
        t.advance(&long);
        assert_eq!(row_text(&t, 0), "xyzw");
        assert_eq!(uri_at(&t, 0, 3), None);
    }

    #[test]
    fn osc8_links_on_wide_chars_erases_and_ris() {
        let mut t = Term::new(10, 2, 100);
        t.advance("\x1b]8;;http://a\x1b\\日x".as_bytes());
        // Both halves of a wide char carry the link.
        assert_eq!(cell(&t, 0, 0).link(), cell(&t, 0, 1).link());
        assert_ne!(cell(&t, 0, 0).link(), 0);
        // Erased cells have none, even with the link still open.
        t.advance(b"\x1b[1;1H\x1b[K");
        assert_eq!(uri_at(&t, 0, 0), None);
        t.advance(b"y");
        assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://a"));
        // RIS closes it and frees the table.
        t.advance(b"\x1bcz");
        assert_eq!(uri_at(&t, 0, 0), None);
        assert!(t.s.links.is_empty());
    }

    #[test]
    fn osc8_links_through_wraps_reflow_and_the_scrollback() {
        let mut t = Term::new(6, 2, 100);
        // A link across a soft wrap.
        t.advance(b"ab\x1b]8;id=1;http://wrap\x1b\\cdefgh\x1b]8;;\x1b\\i");
        assert_eq!((row_text(&t, 0), row_text(&t, 1)), ("abcdef".into(), "ghi".into()));
        assert_eq!(uri_at(&t, 1, 1).as_deref(), Some("http://wrap"));
        assert_eq!(uri_at(&t, 1, 2), None);
        // Wider and narrower: the cells keep their links.
        t.resize(12, 2);
        assert_eq!(row_text(&t, 0), "abcdefghi");
        assert_eq!((uri_at(&t, 0, 1), uri_at(&t, 0, 2).as_deref()), (None, Some("http://wrap")));
        assert_eq!((uri_at(&t, 0, 7).as_deref(), uri_at(&t, 0, 8)), (Some("http://wrap"), None));
        // Narrower: the line's head goes into the scrollback, whose page
        // owns the link, while its tail stays on the screen.
        t.resize(4, 2);
        assert_eq!((row_text(&t, 0), row_text(&t, 1)), ("efgh".into(), "i".into()));
        let first = t.first_line();
        let (cells, tables) = t.line_cells(first).unwrap();
        let uris: Vec<_> = cells.iter().map(|&c| tables.link(c).map(|l| l.uri.to_string())).collect();
        assert_eq!(uris, [None, None, Some("http://wrap".to_string()), Some("http://wrap".to_string())]);
        assert_eq!(tables.link(cells[2]).map(|l| l.id), Some("1"));
        assert_eq!(uri_at(&t, 0, 3).as_deref(), Some("http://wrap"));
        // Wider again: the head comes back to the screen, still linked.
        t.resize(12, 2);
        assert_eq!(row_text(&t, 0), "abcdefghi");
        assert_eq!((uri_at(&t, 0, 1), uri_at(&t, 0, 2).as_deref()), (None, Some("http://wrap")));
        assert_eq!((uri_at(&t, 0, 7).as_deref(), uri_at(&t, 0, 8)), (Some("http://wrap"), None));
    }

    #[test]
    fn osc8_links_survive_cold_pages_and_free_with_their_lines() {
        let mut t = Term::new(10, 2, 10_000);
        t.s.scrollback.set_hot_rows(8);
        for i in 0..3000 {
            t.advance(format!("\x1b]8;id={};https://e.com/{}\x1b\\L{i}\x1b]8;;\x1b\\ x\r\n", i % 5, i % 5).as_bytes());
        }
        let (hot, cold) = t.s.scrollback.page_counts();
        assert!(cold > 0, "hot {hot}, cold {cold}");
        // The oldest line is in a cold page: decoded with its links.
        let first = t.first_line();
        let (cells, tables) = t.line_cells(first).unwrap();
        assert_eq!(tables.link(cells[0]), Some(link::Link { id: "0", uri: "https://e.com/0" }));
        assert_eq!(tables.link(cells[3]), None);
        let (cells, tables) = t.line_cells(first + 7).unwrap();
        assert_eq!(tables.link(cells[1]).map(|l| l.uri), Some("https://e.com/2"));
        // The screen's table holds only what the screen shows.
        t.s.collect();
        assert!(t.s.links.len() <= 2, "{}", t.s.links.len());
        // Clearing the screen and the scrollback frees them all.
        t.advance(b"\x1b[3J\x1b[2J");
        t.s.collect();
        assert!(t.s.links.is_empty());
        assert_eq!(t.scrollback_len(), 0);
    }
}
