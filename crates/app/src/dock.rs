//! The input editor's dock: the bottom rows of a pane while its shell waits
//! at a prompt, with the live prompt's cells (from `A` to `B`, copied under
//! the terminal's lock with their colors) followed by the editor's buffer,
//! drawn as grid cells in the terminal font on `block_header`.
//!
//! The dock overlays the grid instead of taking rows from the PTY: at a
//! prompt the rows below the shell's cursor are empty, and the prompt's own
//! rows (its `A` line down to the cursor's) are hidden while the editor is
//! active, so the prompt shows once and nothing is covered. The shell keeps
//! its full height, and nothing resizes when the dock comes and goes (on the
//! alternate screen, while a command runs). A multi-line buffer grows the
//! dock upward over the grid, up to `MAX_LINES`, scrolling inside past that.
//!
//! Each frame lays the dock out twice (to size it, then to draw it) without
//! allocating; only its own rows are rewritten, and the grid rows it covered
//! are refilled from the terminal when its size changes.

use crate::editor::{Editor, cluster_width};
use crate::highlight::{Dialect, Kind, Lexer};
use crate::snapshot;
use brizna_config::CursorShape as CfgCursor;
use brizna_render::{CursorShape, Frame, FrameCell, FrameCursor, cell_flags, emoji};
use brizna_term::cell::trimmed_len;
use brizna_term::grapheme::next_cluster;
use brizna_term::{MouseMode, PromptInfo, SearchHit, Term, ViewLayout};
use brizna_theme::{Rgba, Theme};

/// Rows the dock takes at most: one plus six for a multi-line buffer.
pub const MAX_LINES: usize = 7;

/// What the editor's text gets besides its chars: token colors and the
/// suggestion after the cursor.
#[derive(Clone, Copy, Debug, Default)]
pub struct Extras<'a> {
    /// Colors the buffer by token kind (`[editor] highlight`).
    pub highlight: Option<Dialect>,
    /// The suggestion's text after the buffer (`suggest::Suggest::tail`),
    /// drawn as a ghost after the cursor.
    pub suggestion: Option<&'a str>,
}

/// A pane's dock state.
#[derive(Default)]
pub struct Dock {
    /// The prompt (`Term::prompt_count`) at which the editor stepped aside,
    /// after a submit or a handover: keys go to the shell until the next.
    pub parked: Option<u64>,
    /// The editor stepped aside for a handover (Tab, Ctrl+R), not a
    /// submit: while the shell edits its line at that prompt, the dock
    /// mirrors the live prompt's rows, so the line does not jump.
    pub handover: bool,
    /// Keys went to the shell since the last submit or handover: its line
    /// at the next prompt may start with them (`shell_has_line`).
    pub ahead: bool,
    /// The IME's composition, drawn underlined at the cursor.
    pub preedit: String,
    /// What the last frame drew.
    shown: Option<Shown>,
    /// The first laid-out row shown (a buffer taller than the dock).
    scroll: usize,
    /// The caret's cell in the frame (row, col) at the last frame.
    pub caret: Option<(usize, usize)>,
    /// Scratch: the search matches in view, copied for the snapshot
    /// (freed when the search closes).
    pub hits: Vec<SearchHit>,
}

/// The rows a frame gave the dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    /// Its first frame row (it goes down to the last one).
    top: usize,
    /// The grid rows it hid (the live prompt's), as a range.
    hidden: Option<(usize, usize)>,
}

/// After a handover, the shell's own line: the screen rows from the live
/// prompt's first row down to the cursor's (or to the last one written
/// below it, a completion list or a search line), drawn at the bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mirror {
    /// The absolute line of the first of those rows.
    line: u64,
    /// Its row in the view (the view is at the bottom).
    start: usize,
    /// How many rows.
    len: usize,
}

impl Dock {
    /// The dock's first frame row at the last frame, if it was shown.
    pub fn top(&self) -> Option<usize> {
        self.shown.map(|s| s.top)
    }

    /// The last frame hid grid row `row`: under the dock, or a row of the
    /// live prompt.
    pub fn hides(&self, row: usize) -> bool {
        self.shown.is_some_and(|s| row >= s.top || s.hidden.is_some_and(|(a, b)| (a..b).contains(&row)))
    }
}

/// The prompt the editor edits at, if it is active: the shell is at a
/// prompt whose input started (`B`), the editor did not step aside there,
/// no mouse reporting and not the alternate screen (`at_prompt`).
pub fn active_prompt(term: &Term, enabled: bool, parked: Option<u64>) -> Option<PromptInfo> {
    if !enabled || term.modes().mouse != MouseMode::Off || parked == Some(term.prompt_count()) {
        return None;
    }
    term.at_prompt().filter(|p| p.input.is_some())
}

/// Whether the shell's own line already has text at the prompt the editor is
/// active at: keys typed before the prompt came (a shell still starting, a
/// command still running) went to the shell, which echoes them once it reads
/// its line. The editor must then hand its buffer over: the dock would hide
/// that text, and a submit would run it with the buffer after it.
pub fn shell_has_line(dock: &Dock, term: &Term, enabled: bool) -> bool {
    dock.ahead && active_prompt(term, enabled, dock.parked).is_some() && term.shell_line_has_text()
}

/// The live prompt's first line: its `A` line, or the next one when `A`
/// came after output with nothing of the prompt on that row (zsh's
/// PROMPT_SP).
fn first_line(term: &Term, p: PromptInfo) -> u64 {
    let input_line = p.input.map_or(p.prompt.line, |i| i.line);
    let a = p.prompt;
    let a_row_empty = term.screen_line(a.line).is_some_and(|(cells, _)| trimmed_len(cells) <= a.col as usize);
    if a.line < input_line && a_row_empty { a.line + 1 } else { a.line }
}

/// The rows to mirror after a handover, if the shell still edits its line
/// at the prompt the editor handed over at and the view is at the bottom.
fn mirror_rows(term: &Term, enabled: bool, dock: &Dock) -> Option<Mirror> {
    if !enabled
        || !dock.handover
        || dock.parked != Some(term.prompt_count())
        || term.modes().mouse != MouseMode::Off
        || term.display_offset() != 0
    {
        return None;
    }
    let p = term.at_prompt().filter(|p| p.input.is_some())?;
    let first = first_line(term, p);
    let start = term.view_row(first)?;
    let input_row = term.view_row(p.input.map_or(p.prompt.line, |i| i.line)).unwrap_or(start);
    let cursor_row = term.cursor().map_or(input_row, |(r, _)| r).max(input_row);
    let rows = term.lines();
    let mut last = cursor_row;
    for r in cursor_row + 1..rows {
        if term.screen_line(first + (r - start) as u64).is_some_and(|(cells, _)| trimmed_len(cells) > 0) {
            last = r;
        }
    }
    Some(Mirror { line: first, start, len: last.min(rows - 1) + 1 - start })
}

/// Places cells left to right, wrapping at `cols`.
struct Pen<F> {
    cols: usize,
    row: usize,
    col: usize,
    put: F,
}

impl<F: FnMut(usize, usize, FrameCell)> Pen<F> {
    fn cell(&mut self, cell: FrameCell, width: usize) {
        if width == 0 {
            return;
        }
        if self.col + width > self.cols && self.col > 0 {
            self.newline();
        }
        (self.put)(self.row, self.col, cell);
        if width == 2 && self.col + 1 < self.cols {
            let spacer = FrameCell { ch: 0, flags: cell_flags::SPACER, ..cell };
            (self.put)(self.row, self.col + 1, spacer);
        }
        self.col += width;
    }

    fn newline(&mut self) {
        self.row += 1;
        self.col = 0;
    }

    /// Where the next cell would go.
    fn here(&self) -> (usize, usize) {
        if self.col >= self.cols { (self.row + 1, 0) } else { (self.row, self.col) }
    }
}

/// Lays the dock out: the prompt's cells from `A` to `B`, then the buffer
/// (colored by token with `extras.highlight`) with the IME composition at
/// its cursor, wrapped at `cols`, then the suggestion. `put` gets each
/// cell's laid-out row and column. Returns the rows used and the caret's
/// (row, col).
#[allow(clippy::too_many_arguments)]
fn lay_out(
    term: &Term,
    prompt: PromptInfo,
    editor: &Editor,
    preedit: &str,
    extras: Extras,
    cols: usize,
    theme: &Theme,
    reverse: bool,
    put: impl FnMut(usize, usize, FrameCell),
) -> (usize, (usize, usize)) {
    let bg = theme.block_header.0;
    let mut pen = Pen { cols: cols.max(1), row: 0, col: 0, put };
    let (a, b) = (prompt.prompt, prompt.input.unwrap_or(prompt.prompt));
    for line in a.line..=b.line {
        let mut empty = true;
        if let Some((cells, tables)) = term.screen_line(line) {
            let start = if line == a.line { a.col as usize } else { 0 };
            let end = if line == b.line { b.col as usize } else { trimmed_len(cells) };
            let (start, end) = (start.min(cells.len()), end.min(cells.len()));
            empty = end <= start;
            for &c in &cells[start..end.max(start)] {
                if c.is_spacer() {
                    continue;
                }
                let mut fc = snapshot::frame_cell(c, tables, theme, reverse);
                if fc.bg == theme.background.0 {
                    fc.bg = bg;
                }
                fc.flags &= !cell_flags::WIDE;
                let wide = c.is_wide();
                if wide {
                    fc.flags |= cell_flags::WIDE;
                }
                pen.cell(fc, if wide { 2 } else { 1 });
            }
        }
        // A prompt that starts at the end of output without a line break
        // (zsh's PROMPT_SP moves it to the next line) shows no empty row.
        if line != b.line && !(line == a.line && empty) {
            pen.newline();
        }
    }
    let text = editor.text();
    let sel = editor.selection();
    let cursor = editor.cursor();
    let fg = theme.foreground.0;
    let mut caret = None;
    let mut lexer = extras.highlight.map(Lexer::new);
    let composing = |pen: &mut Pen<_>| {
        for c in preedit.chars() {
            let w = brizna_term::grapheme::char_width(c).unwrap_or(1);
            let flags = cell_flags::UNDERLINE | if w == 2 { cell_flags::WIDE } else { 0 };
            pen.cell(FrameCell { ch: c as u32, fg, bg, ul: fg, flags }, w);
        }
        pen.here()
    };
    let mut i = 0;
    while i < text.len() {
        if i == cursor {
            caret = Some(composing(&mut pen));
        }
        let j = next_cluster(text, i);
        let cluster = &text[i..j];
        let fg = lexer.as_mut().map_or(Kind::Default, |l| l.next(&text[i..])).color(theme);
        if cluster == "\n" {
            pen.newline();
        } else {
            let w = cluster_width(cluster);
            let ch = match cluster.chars().next() {
                Some('\t') | None => ' ',
                Some(c) => c,
            };
            let cell_bg =
                if sel.as_ref().is_some_and(|r| r.contains(&i)) { theme.selection.over(Rgba(bg)).0 } else { bg };
            let flags = emoji::vs_flags(cluster) | if w == 2 { cell_flags::WIDE } else { 0 };
            pen.cell(FrameCell { ch: ch as u32, fg, bg: cell_bg, ul: fg, flags }, w);
        }
        i = j;
    }
    let caret = caret.unwrap_or_else(|| composing(&mut pen));
    if let Some(ghost) = extras.suggestion {
        suggestion(&mut pen, ghost, theme);
    }
    let rows = (pen.row + 1).max(caret.0 + 1);
    (rows, caret)
}

/// The suggestion after the caret, in `block_meta` and italic, cut at the
/// end of the caret's row so it never grows the dock: its first line, then
/// `…` when it has more.
fn suggestion<F: FnMut(usize, usize, FrameCell)>(pen: &mut Pen<F>, ghost: &str, theme: &Theme) {
    let (bg, fg) = (theme.block_header.0, theme.block_meta.0);
    if pen.col >= pen.cols {
        pen.newline();
    }
    let (line, more) = match ghost.find('\n') {
        Some(n) => (&ghost[..n], true),
        None => (ghost, false),
    };
    let mut i = 0;
    while i < line.len() {
        let j = next_cluster(line, i);
        let cluster = &line[i..j];
        let w = cluster_width(cluster);
        if pen.col + w > pen.cols {
            return;
        }
        let ch = match cluster.chars().next() {
            Some('\t') | None => ' ',
            Some(c) => c,
        };
        let flags = cell_flags::ITALIC | emoji::vs_flags(cluster) | if w == 2 { cell_flags::WIDE } else { 0 };
        pen.cell(FrameCell { ch: ch as u32, fg, bg, ul: fg, flags }, w);
        i = j;
    }
    if more && pen.col < pen.cols {
        pen.cell(FrameCell { ch: '…' as u32, fg, bg, ul: fg, flags: cell_flags::ITALIC }, 1);
    }
}

/// Lays `term`'s view out for this frame (`Term::anchor_view`), once the
/// shell integration's marks came and without mouse reporting (its reports
/// carry screen rows; the plain view then): anchored at the bottom when
/// `bottom` is set, with `padding` rows around every card. At the bottom it
/// keeps free the rows the dock has beyond the live prompt's (a multi-line
/// buffer), so it pushes the lines above up instead of covering them, also
/// on a full screen. Called before anything reads the view
/// (`blocks::collect`, `update`).
#[allow(clippy::too_many_arguments)]
pub fn anchor(
    dock: &Dock,
    editor: &Editor,
    extras: Extras,
    enabled: bool,
    bottom: bool,
    padding: usize,
    term: &mut Term,
    theme: &Theme,
) {
    if term.prompt_count() == 0 || term.modes().mouse != MouseMode::Off {
        term.anchor_view(ViewLayout::default());
        return;
    }
    if !bottom {
        term.anchor_view(ViewLayout { bottom, reserve: 0, padding });
        return;
    }
    let mut reserve = 0;
    if let Some(p) = active_prompt(term, enabled, dock.parked) {
        let (rows, cols) = (term.lines(), term.cols());
        let reverse = term.modes().reverse_screen;
        let (total, _) = lay_out(term, p, editor, &dock.preedit, extras, cols, theme, reverse, |_, _, _| {});
        let lines = total.min(MAX_LINES).min(rows);
        let input_line = p.input.map_or(p.prompt.line, |i| i.line);
        let prompt_rows = term.cursor_line().max(input_line) + 1 - first_line(term, p);
        reserve = lines.saturating_sub(prompt_rows as usize);
    }
    term.anchor_view(ViewLayout { bottom, reserve, padding });
}

/// Copies the damaged rows of `term` into `frame` (`snapshot::update`)
/// with the dock of `editor` over them while it is active. Runs under the
/// terminal's lock. Returns whether the dock is shown.
#[allow(clippy::too_many_arguments)]
pub fn update(
    dock: &mut Dock,
    editor: &Editor,
    extras: Extras,
    enabled: bool,
    frame: &mut Frame,
    term: &mut Term,
    theme: &Theme,
    cursor_cfg: CfgCursor,
    focused: bool,
) -> bool {
    let prompt = active_prompt(term, enabled, dock.parked);
    let (rows, cols) = (term.lines(), term.cols());
    let reverse = term.modes().reverse_screen;
    let mut plan = None;
    if let Some(p) = prompt {
        let (total, caret) = lay_out(term, p, editor, &dock.preedit, extras, cols, theme, reverse, |_, _, _| {});
        let lines = total.min(MAX_LINES).min(rows);
        if caret.0 < dock.scroll {
            dock.scroll = caret.0;
        } else if caret.0 >= dock.scroll + lines {
            dock.scroll = caret.0 + 1 - lines;
        }
        dock.scroll = dock.scroll.min(total - lines);
        let top = rows - lines;
        // The live prompt's rows, from its A line (the next one when A came
        // after output with nothing of the prompt on that row) down to the
        // cursor's.
        let input_line = p.input.map_or(p.prompt.line, |i| i.line);
        let first = first_line(term, p);
        let hidden = term.view_row(input_line).map(|end| {
            let end = term.cursor().map_or(end, |(r, _)| r.max(end));
            let start = term.view_row(first).unwrap_or(0);
            (start.min(top), (end + 1).min(top))
        });
        plan = Some((p, lines, caret, Shown { top, hidden }));
    } else {
        dock.scroll = 0;
    }
    let mirror = if plan.is_none() { mirror_rows(term, enabled, dock) } else { None };
    let shown = plan
        .map(|(.., s)| s)
        .or_else(|| mirror.map(|m| Shown { top: rows - m.len, hidden: Some((m.start, rows - m.len)) }));
    if shown != dock.shown {
        // Rows the dock covered (or will not cover any more) come back
        // from the terminal.
        term.mark_all_dirty();
        dock.shown = shown;
    }
    snapshot::update(frame, term, theme, cursor_cfg, focused, &mut dock.hits);
    dock.caret = None;
    if let (Some(m), Some(shown)) = (mirror, shown) {
        draw_mirror(frame, term, theme, reverse, m, shown.top);
        return false;
    }
    let Some((p, lines, caret, shown)) = plan else { return false };
    if frame.rows != rows || frame.cols != cols || cols == 0 {
        return false;
    }
    let bg = theme.block_header.0;
    let blank = FrameCell { bg: frame.default_bg, ..Default::default() };
    if let Some((a, b)) = shown.hidden {
        for r in a..b {
            frame.row_mut(r).fill(blank);
        }
    }
    let empty = FrameCell { bg, fg: theme.foreground.0, ..Default::default() };
    for r in shown.top..rows {
        frame.row_mut(r).fill(empty);
    }
    let (scroll, top) = (dock.scroll, shown.top);
    lay_out(term, p, editor, &dock.preedit, extras, cols, theme, reverse, |row, col, cell| {
        if row >= scroll && row < scroll + lines && col < cols {
            frame.row_mut(top + row - scroll)[col] = cell;
        }
    });
    if caret.0 >= scroll && caret.0 < scroll + lines {
        let (row, col) = (top + caret.0 - scroll, caret.1.min(cols - 1));
        let shape = if focused { CursorShape::Bar } else { CursorShape::HollowBlock };
        frame.cursor = Some(FrameCursor { row, col, shape, color: theme.cursor.0, text_color: theme.cursor_text.0 });
        dock.caret = Some((row, col));
    } else {
        frame.cursor = None;
    }
    true
}

/// Draws the shell's own line (`Mirror`) from frame row `top` down, on
/// `block_header`, with the rows it came from blank and the grid's cursor
/// moved along.
fn draw_mirror(frame: &mut Frame, term: &Term, theme: &Theme, reverse: bool, m: Mirror, top: usize) {
    let (rows, cols) = (term.lines(), term.cols());
    if frame.rows != rows || frame.cols != cols || top < m.start {
        return;
    }
    let bg = theme.block_header.0;
    let blank = FrameCell { bg: frame.default_bg, ..Default::default() };
    for r in m.start..top {
        frame.row_mut(r).fill(blank);
    }
    let empty = FrameCell { bg, fg: theme.foreground.0, ..Default::default() };
    for i in 0..m.len {
        let row = frame.row_mut(top + i);
        row.fill(empty);
        let Some((cells, tables)) = term.screen_line(m.line + i as u64) else { continue };
        for (out, &c) in row.iter_mut().zip(&cells[..trimmed_len(cells)]) {
            let mut fc = snapshot::frame_cell(c, tables, theme, reverse);
            if fc.bg == theme.background.0 {
                fc.bg = bg;
            }
            *out = fc;
        }
    }
    if let Some(c) = frame.cursor.as_mut() {
        if c.row >= m.start && c.row < m.start + m.len {
            c.row += top - m.start;
        } else if c.row >= m.start {
            frame.cursor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brizna_theme::DARK;

    const A: &[u8] = b"\x1b]133;A\x07";
    const B: &[u8] = b"\x1b]133;B\x07";

    /// A 12×6 terminal with some output and a prompt `$ ` on row 2.
    fn at_prompt() -> Term {
        let mut t = Term::new(12, 6, 100);
        t.advance(b"out 1\r\nout 2\r\n");
        t.advance(A);
        t.advance(b"\x1b[32m$\x1b[m ");
        t.advance(B);
        t
    }

    fn row_text(f: &mut Frame, r: usize) -> String {
        f.row_mut(r)
            .iter()
            .filter(|c| c.flags & cell_flags::SPACER == 0)
            .map(|c| char::from_u32(c.ch).filter(|&c| c != '\0').unwrap_or(' '))
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    fn draw(dock: &mut Dock, e: &Editor, t: &mut Term, f: &mut Frame) -> bool {
        let shown = update(dock, e, Extras::default(), true, f, t, &DARK, CfgCursor::Bar, true);
        t.clear_damage();
        shown
    }

    #[test]
    fn the_dock_takes_the_prompt_to_the_bottom() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        e.type_text("ls");
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!(row_text(&mut f, 0), "out 1");
        // The live prompt's row is hidden; the dock shows it with the buffer.
        assert_eq!(row_text(&mut f, 2), "");
        assert_eq!(row_text(&mut f, 5), "$ ls");
        let dock_row = f.row_mut(5).to_vec();
        assert_eq!(dock_row[0].fg, DARK.indexed(2).0);
        assert!(dock_row.iter().all(|c| c.bg == DARK.block_header.0));
        let cur = f.cursor.unwrap();
        assert_eq!((cur.row, cur.col, cur.shape), (5, 4, CursorShape::Bar));
        assert_eq!(dock.caret, Some((5, 4)));
        // A multi-line buffer grows the dock upward over the grid.
        e.newline();
        e.type_text("pwd");
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!((row_text(&mut f, 4), row_text(&mut f, 5)), ("$ ls".into(), "pwd".into()));
        assert_eq!(dock.top(), Some(4));
        // Stepping aside (a submit): the grid comes back whole.
        dock.parked = Some(t.prompt_count());
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!((row_text(&mut f, 2), row_text(&mut f, 4), row_text(&mut f, 5)), ("$".into(), "".into(), "".into()));
        assert_eq!(dock.top(), None);
        // The next prompt brings it back.
        t.advance(b"\r\n");
        t.advance(A);
        t.advance(b"$ ");
        t.advance(B);
        e.reset();
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!(row_text(&mut f, 5), "$");
    }

    /// `draw` on a bottom-anchored view (`anchor` first, as a frame does).
    fn draw_anchored(dock: &mut Dock, e: &Editor, t: &mut Term, f: &mut Frame) -> bool {
        anchor(dock, e, Extras::default(), true, true, 0, t, &DARK);
        draw(dock, e, t, f)
    }

    #[test]
    fn an_anchored_view_stacks_the_output_on_the_dock() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        e.type_text("ls");
        assert!(draw_anchored(&mut dock, &e, &mut t, &mut f));
        // The output sits right above the dock, which hides nothing.
        let text = |f: &mut Frame| (0..6).map(|r| row_text(f, r)).collect::<Vec<_>>();
        assert_eq!(text(&mut f), ["", "", "", "out 1", "out 2", "$ ls"]);
        assert_eq!((dock.top(), dock.caret), (Some(5), Some((5, 4))));
        // A multi-line buffer pushes the output up instead of covering it.
        e.newline();
        e.type_text("pwd");
        assert!(draw_anchored(&mut dock, &e, &mut t, &mut f));
        assert_eq!(text(&mut f), ["", "", "out 1", "out 2", "$ ls", "pwd"]);
        // Enter: the shell's echo shows where the dock was, no jump.
        e.reset();
        e.type_text("ls");
        dock.parked = Some(t.prompt_count());
        t.advance(b"ls");
        assert!(!draw_anchored(&mut dock, &e, &mut t, &mut f));
        assert_eq!(text(&mut f), ["", "", "", "out 1", "out 2", "$ ls"]);
        // Its output pushes everything up.
        t.advance(b"\r\na.txt\r\n");
        draw_anchored(&mut dock, &e, &mut t, &mut f);
        assert_eq!(text(&mut f), ["", "out 1", "out 2", "$ ls", "a.txt", ""]);
        // The next prompt goes into the dock, the block right above it.
        t.advance(A);
        t.advance(b"$ ");
        t.advance(B);
        e.reset();
        assert!(draw_anchored(&mut dock, &e, &mut t, &mut f));
        assert_eq!(text(&mut f), ["", "out 1", "out 2", "$ ls", "a.txt", "$"]);
        // On a full screen a multi-line buffer still pushes the output up
        // (the view lifts the screen) instead of covering it.
        t.advance(b"x\r\n");
        t.advance(A);
        t.advance(b"$ ");
        t.advance(B);
        e.type_text("a");
        e.newline();
        e.type_text("b");
        assert!(draw_anchored(&mut dock, &e, &mut t, &mut f));
        assert_eq!(text(&mut f), ["out 2", "$ ls", "a.txt", "$ x", "$ a", "b"]);
        // Mouse reporting: rows go back to the screen's.
        t.advance(b"\x1b[?1000h");
        draw_anchored(&mut dock, &e, &mut t, &mut f);
        assert_eq!((row_text(&mut f, 0), row_text(&mut f, 5)), ("out 1".into(), "$".into()));
    }

    #[test]
    fn a_handover_keeps_the_shell_line_at_the_bottom() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        e.type_text("cd ");
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        // Tab: the editor steps aside and the shell completes in its line.
        dock.parked = Some(t.prompt_count());
        dock.handover = true;
        t.advance(b"cd src/");
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!(dock.top(), Some(5));
        assert_eq!((row_text(&mut f, 2), row_text(&mut f, 5)), ("".into(), "$ cd src/".into()));
        assert!(f.row_mut(5).iter().all(|c| c.bg == DARK.block_header.0));
        assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((5, 9)));
        // A list written below the line comes along with it.
        t.advance(b"\x1b7\r\na  b\x1b8");
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!(dock.top(), Some(4));
        assert_eq!((row_text(&mut f, 4), row_text(&mut f, 5)), ("$ cd src/".into(), "a  b".into()));
        assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((4, 9)));
        // The list goes away.
        t.advance(b"\x1b[J");
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!((dock.top(), row_text(&mut f, 4)), (Some(5), "".into()));
        // The command runs: the grid comes back whole.
        t.advance(b"\r\n\x1b]133;C\x07");
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!(dock.top(), None);
        assert_eq!(row_text(&mut f, 2), "$ cd src/");
        // After a submit there is no mirror.
        let mut t = at_prompt();
        let mut dock = Dock { parked: Some(t.prompt_count()), ..Dock::default() };
        t.advance(b"ls");
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!((dock.top(), row_text(&mut f, 2)), (None, "$ ls".into()));
    }

    #[test]
    fn keys_typed_before_the_prompt_take_the_line_to_the_shell() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock { ahead: true, ..Dock::default() }, Editor::default(), Frame::default());
        // The prompt came, the shell has not echoed the key yet: the editor
        // takes the next ones.
        assert!(!shell_has_line(&dock, &t, true));
        e.type_text("laudep");
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        // The echo: the shell's line is not empty.
        t.advance(b"c");
        assert!(shell_has_line(&dock, &t, true));
        assert!(!shell_has_line(&dock, &t, false));
        // Handed over, the whole line shows once, in the shell's line.
        dock.parked = Some(t.prompt_count());
        (dock.handover, dock.ahead) = (true, false);
        e.reset();
        t.advance(b"laudep");
        assert!(!shell_has_line(&dock, &t, true));
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!((row_text(&mut f, 2), row_text(&mut f, 5)), ("".into(), "$ claudep".into()));
        // The editor is back at the next prompt.
        t.advance(b"\r\n\x1b]133;C\x07");
        t.advance(A);
        t.advance(b"$ ");
        t.advance(B);
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        // Without keys sent to the shell, its line is not looked at.
        t.advance(b"x");
        assert!(!shell_has_line(&dock, &t, true));
    }

    #[test]
    fn long_lines_wrap_and_the_dock_scrolls_to_the_caret() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        // 2 prompt cells + 20 chars at 12 columns: two rows.
        e.type_text("abcdefghijklmnopqrst");
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!((row_text(&mut f, 4), row_text(&mut f, 5)), ("$ abcdefghij".into(), "klmnopqrst".into()));
        // A wide char that does not fit the row's end goes to the next.
        let mut e = Editor::default();
        e.type_text("abcdefghi日");
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!(row_text(&mut f, 5), "日");
        assert_eq!(f.row_mut(5)[1].flags & cell_flags::SPACER, cell_flags::SPACER);
        // Past MAX_LINES (or the pane's rows) the dock keeps the caret in
        // view.
        let mut e = Editor::default();
        for i in 0..10 {
            if i > 0 {
                e.newline();
            }
            e.type_text(&format!("l{i}"));
        }
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!(dock.top(), Some(0));
        assert_eq!((row_text(&mut f, 0), row_text(&mut f, 5)), ("l4".into(), "l9".into()));
        e.home(true, false);
        draw(&mut dock, &e, &mut t, &mut f);
        assert_eq!((row_text(&mut f, 0), row_text(&mut f, 5)), ("$ l0".into(), "l5".into()));
    }

    #[test]
    fn a_two_line_prompt_shows_whole() {
        let mut t = Term::new(12, 6, 100);
        // Output without a line break, then a two-line prompt that moved to
        // a new line first: the dock shows its two lines, no empty one.
        t.advance(b"partial");
        t.advance(A);
        t.advance(b"\r\n~/src\r\n> ");
        t.advance(B);
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        e.type_text("ls");
        assert!(draw(&mut dock, &e, &mut t, &mut f));
        assert_eq!((row_text(&mut f, 4), row_text(&mut f, 5)), ("~/src".into(), "> ls".into()));
        // Its rows are hidden in the grid; the output before A stays.
        assert_eq!(
            (row_text(&mut f, 0), row_text(&mut f, 1), row_text(&mut f, 2)),
            ("partial".into(), "".into(), "".into())
        );
    }

    #[test]
    fn selection_and_preedit() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        e.type_text("abc");
        e.left(false, true);
        dock.preedit.push('日');
        draw(&mut dock, &e, &mut t, &mut f);
        let row = f.row_mut(5).to_vec();
        let sel = DARK.selection.over(DARK.block_header).0;
        // "$ ab" then the composition at the cursor, then the selected "c".
        assert_eq!(row_text(&mut f, 5), "$ ab日c");
        assert_eq!(row[4].flags & cell_flags::UNDERLINE, cell_flags::UNDERLINE);
        assert_eq!((row[6].ch, row[6].bg), ('c' as u32, sel));
        assert_eq!(row[3].bg, DARK.block_header.0);
        assert_eq!(f.cursor.map(|c| c.col), Some(6));
    }

    #[test]
    fn token_colors_and_the_suggestion() {
        let mut t = at_prompt();
        let (mut dock, mut e, mut f) = (Dock::default(), Editor::default(), Frame::default());
        e.type_text("ls -a");
        let mut draw_with = |e: &Editor, extras: Extras, f: &mut Frame| {
            update(&mut dock, e, extras, true, f, &mut t, &DARK, CfgCursor::Bar, true);
            t.clear_damage();
            dock.top()
        };
        // "$ ls -a" in 12 columns, then the suggestion cut at the row's end:
        // it never grows the dock.
        let extras = Extras { highlight: Some(Dialect::Posix), suggestion: Some(" xyz123456") };
        assert_eq!(draw_with(&e, extras, &mut f), Some(5));
        assert_eq!(row_text(&mut f, 5), "$ ls -a xyz1");
        let row = f.row_mut(5).to_vec();
        assert_eq!((row[2].fg, row[3].fg), (DARK.ansi[11].0, DARK.ansi[11].0));
        assert_eq!(row[4].fg, DARK.foreground.0);
        assert_eq!((row[5].fg, row[6].fg), (DARK.ansi[8].0, DARK.ansi[8].0));
        assert!(row[2].flags & cell_flags::ITALIC == 0);
        for c in &row[7..12] {
            assert_eq!(
                (c.fg, c.bg, c.flags & cell_flags::ITALIC),
                (DARK.block_meta.0, DARK.block_header.0, cell_flags::ITALIC)
            );
        }
        // The caret stays after the typed text.
        assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((5, 7)));
        // A multi-line entry: its first line, then an ellipsis.
        let extras = Extras { highlight: None, suggestion: Some("x\ny") };
        draw_with(&e, extras, &mut f);
        assert_eq!(row_text(&mut f, 5), "$ ls -ax…");
        // Without highlighting the text is the foreground.
        assert!(f.row_mut(5)[2..7].iter().all(|c| c.fg == DARK.foreground.0));
        // A selection blends over the token colors.
        e.left(false, true);
        let extras = Extras { highlight: Some(Dialect::Posix), suggestion: None };
        draw_with(&e, extras, &mut f);
        let c = f.row_mut(5)[6];
        assert_eq!((c.fg, c.bg), (DARK.ansi[8].0, DARK.selection.over(DARK.block_header).0));
        // A buffer that fills its row: the suggestion starts the caret's row.
        let mut e = Editor::default();
        e.type_text("abcdefghij");
        let extras = Extras { highlight: None, suggestion: Some("kl") };
        assert_eq!(draw_with(&e, extras, &mut f), Some(4));
        assert_eq!((row_text(&mut f, 4), row_text(&mut f, 5)), ("$ abcdefghij".into(), "kl".into()));
        assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((5, 0)));
    }

    #[test]
    fn inactive_without_a_prompt_or_with_the_screen_taken() {
        let mut e = Editor::default();
        e.type_text("x");
        let mut dock = Dock::default();
        let mut f = Frame::default();
        // No integration: no marks, no dock.
        let mut t = Term::new(12, 6, 100);
        t.advance(b"$ ");
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        // A prompt without B yet, a running command, the alternate screen,
        // mouse reporting: none show it.
        let mut t = Term::new(12, 6, 100);
        t.advance(A);
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        let mut t = at_prompt();
        t.advance(b"\x1b[?1000h");
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        let mut t = at_prompt();
        t.advance(b"\x1b[?1049h");
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        let mut t = at_prompt();
        t.advance(b"ls\r\n\x1b]133;C\x07");
        assert!(!draw(&mut dock, &e, &mut t, &mut f));
        // Disabled in the config.
        let mut t = at_prompt();
        assert!(!update(&mut dock, &e, Extras::default(), false, &mut f, &mut t, &DARK, CfgCursor::Bar, true));
    }
}
