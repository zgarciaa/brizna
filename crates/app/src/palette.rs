//! The command palette (Ctrl+Shift+P): a panel centered near the window's
//! top with a query over the actions brizna has, filtered by a fuzzy match
//! as you type, each with its keys from the keymap.
//!
//! The items are a static table and, after its first one ("New tab"), one
//! for each shell the open palette got (`shells.rs`). The scorer is a
//! subsequence match over
//! the folded label (the scrollback search's folding), scored by runs of
//! consecutive chars, matches at word starts and at the label's start, and
//! shorter labels. There are a few dozen items, so every keystroke
//! rescores all of them, in microseconds.
//!
//! The palette's state is created on open and dropped on close. A frame
//! draws into the window's reused `Scene` and allocates nothing; a
//! keystroke reuses the match list, reserved for every item.

use crate::editor::Editor;
use crate::keymap::{Action, Keymap};
use crate::panes::Toward;
use crate::search::{self, Field};
use crate::shells::Shell;
use brizna_config::ThemeChoice;
use brizna_render::{Prim, Rect, Scene, UiMetrics};
use brizna_term::search::fold;
use brizna_theme::Theme;
use std::cmp::Reverse;
use std::rc::Rc;

/// What an item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteAction {
    /// A keymap action, as its keys would run it.
    Key(Action),
    /// The theme for this run (the config is not written).
    Theme(ThemeChoice),
    /// The input editor off in the focused pane, or on again.
    ToggleEditor,
    /// The active tab's name, edited in place.
    RenameTab,
    CopyLastCommand,
    CopyLastOutput,
    /// `config.toml` in its default app, created with the defaults first
    /// when missing.
    OpenConfig,
    OpenConfigFolder,
    /// A tab with this shell of the open palette (`Palette::shell`).
    Shell(u16),
}

pub struct Item {
    pub label: &'static str,
    pub action: PaletteAction,
}

const fn key(label: &'static str, a: Action) -> Item {
    Item { label, action: PaletteAction::Key(a) }
}

const fn cmd(label: &'static str, action: PaletteAction) -> Item {
    Item { label, action }
}

/// Every item, in the order an empty query lists them (and ties keep).
/// Every keymap action is here but `CancelDrag` (Esc during a tab drag,
/// with no palette open) and `Palette` itself.
pub const ITEMS: &[Item] = &[
    key("New tab", Action::NewTab),
    key("Split pane right", Action::SplitRight),
    key("Split pane down", Action::SplitDown),
    key("Close pane", Action::ClosePane),
    key("Maximize or restore pane", Action::ToggleMaximizePane),
    key("New window", Action::NewWindow),
    key("Search the scrollback", Action::Search),
    key("Quick select a link, path or hash", Action::QuickSelect),
    cmd("Copy last command", PaletteAction::CopyLastCommand),
    cmd("Copy last output", PaletteAction::CopyLastOutput),
    key("Copy selection", Action::Copy),
    key("Paste", Action::Paste),
    key("Previous prompt", Action::PrevPrompt),
    key("Next prompt", Action::NextPrompt),
    key("Next tab", Action::NextTab),
    key("Previous tab", Action::PrevTab),
    cmd("Rename tab", PaletteAction::RenameTab),
    key("Go to tab 1", Action::GoToTab(0)),
    key("Go to tab 2", Action::GoToTab(1)),
    key("Go to tab 3", Action::GoToTab(2)),
    key("Go to tab 4", Action::GoToTab(3)),
    key("Go to tab 5", Action::GoToTab(4)),
    key("Go to tab 6", Action::GoToTab(5)),
    key("Go to tab 7", Action::GoToTab(6)),
    key("Go to tab 8", Action::GoToTab(7)),
    key("Go to last tab", Action::LastTab),
    key("Focus pane left", Action::FocusPane(Toward::Left)),
    key("Focus pane right", Action::FocusPane(Toward::Right)),
    key("Focus pane up", Action::FocusPane(Toward::Up)),
    key("Focus pane down", Action::FocusPane(Toward::Down)),
    cmd("Toggle the input editor in this pane", PaletteAction::ToggleEditor),
    key("Larger text", Action::LargerText),
    key("Smaller text", Action::SmallerText),
    key("Reset the text size", Action::ResetTextSize),
    cmd("Theme: dark", PaletteAction::Theme(ThemeChoice::Dark)),
    cmd("Theme: light", PaletteAction::Theme(ThemeChoice::Light)),
    cmd("Theme: system", PaletteAction::Theme(ThemeChoice::System)),
    cmd("Open the config file", PaletteAction::OpenConfig),
    cmd("Open the config folder", PaletteAction::OpenConfigFolder),
];

/// Where the shells go in the list: after `ITEMS[0]`, "New tab".
const SHELLS_AT: usize = 1;

/// A shell's label: a name too long for the scorer is cut.
fn shell_label(name: &str) -> String {
    "New tab: ".chars().chain(name.chars().filter(|c| !c.is_control())).take(MAX_CHARS).collect()
}

/// The keys an item shows at its right, from the effective keymap.
pub fn keys(a: PaletteAction, keymap: &Keymap) -> Option<&str> {
    match a {
        PaletteAction::Key(a) => keymap.keys(a),
        _ => None,
    }
}

// The scorer.

/// Labels and queries longer than this (in chars) never match: the labels
/// are all within it (a test checks the table's, `shell_label` cuts the
/// shells'), and the score table stays on the stack.
const MAX_CHARS: usize = 64;
/// Each matched char.
const MATCH: i32 = 16;
/// A match at a word's start (after a non-alphanumeric char, or a capital
/// after a lowercase letter).
const WORD_START: i32 = 12;
/// A match at the label's first char, on top of `WORD_START`.
const LABEL_START: i32 = 16;
/// A match right after the previous one.
const CONSECUTIVE: i32 = 10;
/// Each label char skipped between two matches.
const GAP: i32 = 1;
/// Each char of the label: shorter labels first.
const LENGTH: i32 = 1;
const NONE: i32 = i32::MIN / 4;

/// The score of `label` for the folded `query`, `None` if the query is not
/// a subsequence of it. With `pos`, the bits of the label's chars (by char
/// index) of the best match. An empty query scores 0 everywhere.
pub fn score(query: &[char], label: &str, pos: Option<&mut u64>) -> Option<i32> {
    let mut chars = ['\0'; MAX_CHARS];
    let mut bonus = [0i32; MAX_CHARS];
    let mut n = 0;
    let mut prev: Option<char> = None;
    for c in label.chars() {
        if n == MAX_CHARS {
            return None;
        }
        chars[n] = fold(c);
        bonus[n] = match prev {
            None => LABEL_START + WORD_START,
            Some(p) if !p.is_alphanumeric() && c.is_alphanumeric() => WORD_START,
            Some(p) if p.is_lowercase() && c.is_uppercase() => WORD_START,
            _ => 0,
        };
        prev = Some(c);
        n += 1;
    }
    let m = query.len();
    if m == 0 {
        if let Some(pos) = pos {
            *pos = 0;
        }
        return Some(0);
    }
    if m > n {
        return None;
    }
    // best[i][j]: the best score of query[..=i] with query[i] on label[j].
    let mut best = [[NONE; MAX_CHARS]; MAX_CHARS];
    for i in 0..m {
        // The best of best[i - 1][k] - GAP * (j - 1 - k) over k <= j - 2:
        // the previous char matched with a gap before j.
        let mut run = NONE;
        for j in i..n {
            if i > 0 && j >= 2 {
                run = (run - GAP).max(best[i - 1][j - 2] - GAP);
            }
            if chars[j] != query[i] {
                continue;
            }
            let from = if i == 0 {
                0
            } else {
                let next_to = if j >= 1 { best[i - 1][j - 1] + CONSECUTIVE } else { NONE };
                next_to.max(run)
            };
            if from > NONE / 2 {
                best[i][j] = from + MATCH + bonus[j];
            }
        }
    }
    let (end, top) = (m - 1..n).map(|j| (j, best[m - 1][j])).max_by_key(|&(j, s)| (s, Reverse(j)))?;
    if top <= NONE / 2 {
        return None;
    }
    if let Some(pos) = pos {
        // Back from the end: the previous char's place that gave each score.
        *pos = 0;
        let mut j = end;
        for i in (0..m).rev() {
            *pos |= 1 << j;
            if i == 0 {
                break;
            }
            let here = best[i][j] - MATCH - bonus[j];
            j = (i - 1..j)
                .rev()
                .find(|&k| {
                    let step = if k + 1 == j { CONSECUTIVE } else { -GAP * (j - 1 - k) as i32 };
                    best[i - 1][k] > NONE / 2 && best[i - 1][k] + step == here
                })
                .unwrap_or(j - 1);
        }
    }
    Some(top - LENGTH * n as i32)
}

// The palette.

/// The panel's width, logical px (less in a narrower window).
const WIDTH: f32 = 560.0;
/// The room it leaves at each side of a narrow window, logical px.
const SIDE: f32 = 16.0;
/// Its top, as a fraction of the window's height.
const TOP: f32 = 0.2;
/// Rows shown at most; the rest scroll.
const MAX_ROWS: usize = 12;

/// A window's open palette.
pub struct Palette {
    /// The query.
    pub editor: Editor,
    /// The query, folded, as last filtered.
    query: [char; MAX_CHARS],
    query_len: usize,
    /// The query's revision the matches are for.
    filtered: Option<u64>,
    /// The shells it offers, with their labels.
    shells: Vec<(String, Rc<Shell>)>,
    /// `(item index, score)`, best first; reserved for every item (`item`).
    matches: Vec<(u16, i16)>,
    /// The selected match.
    selected: usize,
    /// The first match shown.
    top: usize,
    /// The first byte of the query shown.
    scroll: usize,
    /// Rows the last frame showed.
    shown: usize,
    /// The last frame's panel and its list, physical px.
    pub rect: Rect,
    list: Rect,
    row_h: f32,
}

impl Palette {
    /// An empty query listing every item, `shells` among them.
    pub fn new(shells: Vec<Rc<Shell>>) -> Box<Self> {
        let shells: Vec<_> = shells.into_iter().map(|s| (shell_label(&s.name), s)).collect();
        let mut p = Box::new(Self {
            editor: Editor::default(),
            query: ['\0'; MAX_CHARS],
            query_len: 0,
            filtered: None,
            matches: Vec::with_capacity(ITEMS.len() + shells.len()),
            shells,
            selected: 0,
            top: 0,
            scroll: 0,
            shown: MAX_ROWS,
            rect: Rect::default(),
            list: Rect::default(),
            row_h: 0.0,
        });
        p.refilter();
        p
    }

    /// The label and the action of item `i`: the table's, with the shells
    /// at `SHELLS_AT`.
    fn item(&self, i: usize) -> (&str, PaletteAction) {
        let n = self.shells.len();
        match i.checked_sub(SHELLS_AT) {
            Some(s) if s < n => (&self.shells[s].0, PaletteAction::Shell(s as u16)),
            Some(s) => (ITEMS[SHELLS_AT + s - n].label, ITEMS[SHELLS_AT + s - n].action),
            None => (ITEMS[i].label, ITEMS[i].action),
        }
    }

    /// The shell a `PaletteAction::Shell` names.
    pub fn shell(&self, i: u16) -> Option<&Rc<Shell>> {
        self.shells.get(i as usize).map(|(_, s)| s)
    }

    /// Scores every item again if the query changed since the last time;
    /// the best match is selected.
    pub fn refilter(&mut self) {
        let rev = self.editor.revision();
        if self.filtered == Some(rev) {
            return;
        }
        self.filtered = Some(rev);
        self.query_len = 0;
        let mut too_long = false;
        for c in self.editor.text().chars() {
            if self.query_len == MAX_CHARS {
                too_long = true;
                break;
            }
            self.query[self.query_len] = fold(c);
            self.query_len += 1;
        }
        let mut matches = std::mem::take(&mut self.matches);
        matches.clear();
        if !too_long {
            let q = &self.query[..self.query_len];
            for i in 0..ITEMS.len() + self.shells.len() {
                if let Some(s) = score(q, self.item(i).0, None) {
                    matches.push((i as u16, s.clamp(i16::MIN as i32, i16::MAX as i32) as i16));
                }
            }
        }
        matches.sort_unstable_by_key(|&(i, s)| (Reverse(s), i));
        self.matches = matches;
        self.selected = 0;
        self.top = 0;
    }

    /// The matching items' labels, best first.
    #[cfg(test)]
    fn labels(&self) -> Vec<String> {
        self.matches.iter().map(|&(i, _)| self.item(i as usize).0.to_string()).collect()
    }

    pub fn len(&self) -> usize {
        self.matches.len()
    }

    /// The heap bytes the palette holds besides itself (`bench:palette`).
    pub fn heap_bytes(&self) -> usize {
        let shell = |(label, s): &(String, Rc<Shell>)| {
            let args = s.args.iter().map(|a| size_of::<String>() + a.capacity()).sum::<usize>();
            label.capacity() + size_of::<Shell>() + s.name.capacity() + s.program.capacity() + args
        };
        self.matches.capacity() * size_of::<(u16, i16)>()
            + self.editor.text().len()
            + self.shells.capacity() * size_of::<(String, Rc<Shell>)>()
            + self.shells.iter().map(shell).sum::<usize>()
    }

    /// The selected item's action.
    pub fn chosen(&self) -> Option<PaletteAction> {
        self.matches.get(self.selected).map(|&(i, _)| self.item(i as usize).1)
    }

    /// Up / Down (`by` ±1) wrap around the ends; PageUp / PageDown (a page,
    /// `page`) stop at them.
    pub fn move_by(&mut self, by: isize, page: bool) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        let at = self.selected as isize;
        self.selected = if page {
            (at + by * self.shown.max(1) as isize).clamp(0, n as isize - 1) as usize
        } else {
            (at + by).rem_euclid(n as isize) as usize
        };
    }

    /// The wheel: the list scrolls `rows` (positive: up), the selection
    /// stays in view.
    pub fn scroll_by(&mut self, rows: isize) {
        let n = self.matches.len();
        let max_top = n.saturating_sub(self.shown);
        self.top = (self.top as isize - rows).clamp(0, max_top as isize) as usize;
        self.selected = self.selected.clamp(self.top, (self.top + self.shown).min(n).saturating_sub(1).max(self.top));
    }

    /// The match under a point (physical px), if the last frame drew one
    /// there.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let l = self.list;
        if x < l.x || x >= l.x + l.w || y < l.y || y >= l.y + l.h || self.row_h <= 0.0 {
            return None;
        }
        let i = self.top + ((y - l.y) / self.row_h) as usize;
        (i < self.matches.len()).then_some(i)
    }

    /// Selects the match `i` (a click).
    pub fn select(&mut self, i: usize) {
        if i < self.matches.len() {
            self.selected = i;
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        let r = self.rect;
        x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
    }
}

/// Label runs per row the reserve below allows for: a query of a few chars
/// splits a label into at most this many (matched or not).
const RESERVED_RUNS: usize = 8;

/// Grows the window's scene, on open, by what a frame of `p` adds to
/// the last frame's, so no frame grows it while filtering: the panel and
/// its query, and per row the selection, its stripe, the keys and
/// `RESERVED_RUNS` runs of a label.
pub fn reserve(scene: &mut Scene, p: &Palette) {
    scene.over.reserve(8 + MAX_ROWS * (3 + RESERVED_RUNS) + 2);
    let shells = p.shells.iter().map(|(label, _)| label.len());
    let longest = ITEMS.iter().map(|i| i.label.len()).chain(shells).max().unwrap_or(0);
    scene.text.reserve(MAX_CHARS * 4 + MAX_ROWS * (longest + KEYS_LEN));
}

/// The longest keys a row shows: `Ctrl+Alt+Shift+Backspace`.
const KEYS_LEN: usize = 24;

/// Draws the palette near the top of the window's client area `win`
/// (physical px) and remembers where it and its rows are, for clicks.
/// Each action shows its keys from `keymap`.
#[allow(clippy::too_many_arguments)]
pub fn build(
    scene: &mut Scene,
    p: &mut Palette,
    win: Rect,
    theme: &Theme,
    um: UiMetrics,
    scale: f64,
    focused: bool,
    keymap: &Keymap,
) {
    let s = |v: f32| (v * scale as f32).round();
    let line = (scale as f32).round().max(1.0);
    let adv = um.advance.max(1) as f32;
    let w = s(WIDTH).min(win.w - 2.0 * s(SIDE)).max(0.0);
    let x = (win.x + (win.w - w) / 2.0).round();
    let y = (win.y + win.h * TOP).round();
    let field_h = (um.height as f32 + s(18.0)).round();
    let row_h = (um.height as f32 + s(10.0)).round();
    let pad = s(6.0);
    let n = p.matches.len();
    // As many rows as fit above the window's bottom, at least one.
    let room = win.y + win.h - s(SIDE) - y - field_h - line - 2.0 * pad;
    let fit = (room / row_h).floor().max(1.0) as usize;
    let shown = n.clamp(1, MAX_ROWS).min(fit);
    p.shown = shown;
    if p.selected < p.top {
        p.top = p.selected;
    } else if p.selected >= p.top + shown {
        p.top = p.selected + 1 - shown;
    }
    p.top = p.top.min(n.saturating_sub(shown));
    let h = field_h + line + 2.0 * pad + shown as f32 * row_h;
    let rect = Rect::new(x, y, w, h);
    p.rect = rect;
    p.list = Rect::new(x, y + field_h + line + pad, w, shown as f32 * row_h);
    p.row_h = row_h;
    if w < 8.0 * adv {
        return;
    }
    let bg = theme.tab_active;
    scene.over.push(Prim::Rounded { rect, radius: s(8.0), fill: bg.0, border: theme.divider.0, border_width: line });

    // The query.
    let inset = s(16.0);
    let qx = x + inset;
    let ty = y + ((field_h - um.height as f32) / 2.0).round();
    let qroom = ((w - 2.0 * inset) / adv).floor().max(1.0) as usize;
    let field = Field {
        x: qx,
        y: ty,
        room: qroom,
        bg,
        placeholder: "Type a command",
        placeholder_color: theme.tab_text_inactive,
        focused,
    };
    search::query_line(scene, &p.editor, &mut p.scroll, &field, theme, um, scale);
    let sep = Rect::new(x + line, y + field_h, w - 2.0 * line, line);
    scene.over.push(Prim::Rect { rect: sep, color: theme.divider.0 });

    // The rows.
    let text_dy = ((row_h - um.height as f32) / 2.0).round();
    if n == 0 {
        let t = scene.text(
            "No matching commands",
            qx,
            p.list.y + text_dy,
            w - 2.0 * inset,
            theme.tab_text_inactive.0,
            false,
        );
        scene.over.push(t);
        return;
    }
    let query = &p.query[..p.query_len];
    for r in 0..shown {
        let i = p.top + r;
        let Some(&(idx, _)) = p.matches.get(i) else { break };
        let (label, action) = p.item(idx as usize);
        let ry = p.list.y + r as f32 * row_h;
        let ty = ry + text_dy;
        if i == p.selected {
            let sel = Rect::new(x + pad, ry, w - 2.0 * pad, row_h);
            scene.over.push(Prim::Rounded {
                rect: sel,
                radius: s(4.0),
                fill: theme.tab_hover.0,
                border: 0,
                border_width: 0.0,
            });
            // tab_hover is a small step from the panel: an accent stripe
            // marks the row too.
            let stripe = Rect::new(sel.x + s(2.0), ry + s(6.0), s(3.0), (row_h - s(12.0)).max(line));
            let radius = stripe.w / 2.0;
            scene.over.push(Prim::Rounded { rect: stripe, radius, fill: theme.accent.0, border: 0, border_width: 0.0 });
        }
        // The keys at the right, the label up to them.
        let mut limit = x + w - inset;
        if let Some(k) = keys(action, keymap) {
            let kw = search::width(k) as f32 * adv;
            let kx = (x + w - inset - kw).max(qx);
            let t = scene.text(k, kx, ty, kw, theme.tab_text_inactive.0, false);
            scene.over.push(t);
            limit = kx - s(12.0);
        }
        // The label in runs: the matched chars in the accent.
        let mut mask = 0u64;
        score(query, label, Some(&mut mask));
        let (mut start, mut col, mut run_col) = (0, 0usize, 0usize);
        let mut run_on = mask & 1 != 0;
        let mut chars = label.char_indices().enumerate().peekable();
        while let Some((ci, (b, c))) = chars.next() {
            let on = (mask >> ci) & 1 != 0;
            if on != run_on {
                push_run(scene, &label[start..b], qx + run_col as f32 * adv, ty, limit, run_on, theme);
                (start, run_col, run_on) = (b, col, on);
            }
            col += brizna_render::text::cols(c);
            if chars.peek().is_none() {
                push_run(scene, &label[start..], qx + run_col as f32 * adv, ty, limit, run_on, theme);
            }
        }
    }

    // A thumb when the list scrolls.
    if n > shown {
        let track = Rect::new(x + w - s(6.0), p.list.y + s(2.0), s(3.0), p.list.h - s(4.0));
        let th = (track.h * shown as f32 / n as f32).max(s(12.0)).min(track.h);
        let ty = track.y + (track.h - th) * p.top as f32 / (n - shown) as f32;
        let thumb = Rect::new(track.x, ty.round(), track.w, th.round());
        scene.over.push(Prim::Rounded {
            rect: thumb,
            radius: track.w / 2.0,
            fill: theme.scrollbar.0,
            border: 0,
            border_width: 0.0,
        });
    }
}

/// One run of a label, cut at `limit` (with an ellipsis when it crosses it).
fn push_run(scene: &mut Scene, s: &str, x: f32, y: f32, limit: f32, matched: bool, theme: &Theme) {
    if s.is_empty() || x >= limit {
        return;
    }
    let color = if matched { theme.accent } else { theme.tab_text };
    let t = scene.text(s, x, y, limit - x, color.0, false);
    scene.over.push(t);
}

// Opening the config.

/// "Open the config file" (`folder` false: created with the defaults when
/// missing, then opened in its default app, else Notepad) or "Open the
/// config folder" (in Explorer, created when missing).
pub fn open_config(folder: bool) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};
    let file = brizna_config::create_default()?;
    let target = if folder { file.parent().map(|d| d.to_path_buf()).unwrap_or(file.clone()) } else { file.clone() };
    let path = HSTRING::from(target.as_os_str());
    // > 32 on success (`ShellExecuteW`'s documented contract).
    let ok = |r: windows::Win32::Foundation::HINSTANCE| r.0 as usize > 32;
    let r = unsafe { ShellExecuteW(None, w!("open"), &path, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if ok(r) {
        return Ok(());
    }
    if !folder {
        // No app is associated with .toml.
        let quoted = HSTRING::from(format!("\"{}\"", target.display()));
        let r = unsafe { ShellExecuteW(None, w!("open"), w!("notepad.exe"), &quoted, PCWSTR::null(), SW_SHOWNORMAL) };
        if ok(r) {
            return Ok(());
        }
    }
    Err(format!("could not open {} (ShellExecute {})", target.display(), r.0 as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> Vec<char> {
        s.chars().map(fold).collect()
    }

    fn sc(query: &str, label: &str) -> Option<i32> {
        score(&q(query), label, None)
    }

    fn positions(query: &str, label: &str) -> Vec<usize> {
        let mut mask = 0;
        score(&q(query), label, Some(&mut mask)).unwrap();
        (0..64).filter(|i| (mask >> i) & 1 != 0).collect()
    }

    fn filtered(query: &str) -> Vec<String> {
        filtered_with(&[], query)
    }

    fn shells(names: &[&str]) -> Vec<Rc<Shell>> {
        names.iter().map(|n| Rc::new(Shell { name: n.to_string(), ..Default::default() })).collect()
    }

    fn filtered_with(names: &[&str], query: &str) -> Vec<String> {
        let mut p = Palette::new(shells(names));
        p.editor.type_text(query);
        p.refilter();
        p.labels()
    }

    #[test]
    fn prefix_beats_word_start_beats_scattered() {
        // "spl": the label's start, a word's start, scattered.
        let prefix = sc("spl", "Split pane right").unwrap();
        let word = sc("spl", "Go splitting").unwrap();
        let scattered = sc("spl", "Search the pipeline").unwrap();
        assert!(prefix > word && word > scattered, "{prefix} {word} {scattered}");
        // Consecutive chars beat the same chars apart.
        assert!(sc("tab", "Stable").unwrap() > sc("tab", "Statue cab").unwrap());
        // Case never matters; the shorter label wins a tie.
        assert_eq!(sc("NEW", "New tab"), sc("new", "New tab"));
        assert!(sc("new", "New tab").unwrap() > sc("new", "New window").unwrap());
    }

    #[test]
    fn no_match() {
        assert_eq!(sc("xyz", "New tab"), None);
        // In order only.
        assert_eq!(sc("bat", "New tab"), None);
        // Longer than the label.
        assert_eq!(sc("new tabs", "New tab"), None);
        assert!(filtered("zzzz").is_empty());
        // A query past the scorer's limit matches nothing.
        assert!(filtered(&"a".repeat(MAX_CHARS + 1)).is_empty());
    }

    #[test]
    fn positions_are_the_best_match() {
        // The word "tab", not the scattered t-a-b of "to" … "tab".
        assert_eq!(positions("tab", "Go to tab 1"), [6, 7, 8]);
        assert_eq!(positions("spd", "Split pane down"), [0, 6, 11]);
        assert_eq!(positions("", "New tab"), Vec::<usize>::new());
        // Folded like the search: an uppercase query on a lowercase label.
        assert_eq!(positions("CONF", "Open the config file"), [9, 10, 11, 12]);
    }

    #[test]
    fn order_of_the_table() {
        // An empty query lists the table as it is.
        let all: Vec<_> = ITEMS.iter().map(|i| i.label).collect();
        assert_eq!(filtered(""), all);
        // Word starts first; ties keep the table's order.
        let tabs = filtered("tab");
        assert_eq!(&tabs[..2], ["New tab", "Next tab"]);
        let others = ["Previous tab", "Go to tab 1", "Go to last tab", "Rename tab"];
        assert!(others.iter().all(|t| tabs.iter().any(|l| l == t)));
        assert_eq!(filtered("theme"), ["Theme: dark", "Theme: light", "Theme: system"]);
        assert_eq!(filtered("sd")[0], "Split pane down");
        assert_eq!(filtered("copy out"), ["Copy last output"]);
    }

    #[test]
    fn shells_go_after_new_tab() {
        let names = ["PowerShell", "Command Prompt", "Ubuntu"];
        let all = filtered_with(&names, "");
        assert_eq!(all.len(), ITEMS.len() + 3);
        let first =
            ["New tab", "New tab: PowerShell", "New tab: Command Prompt", "New tab: Ubuntu", "Split pane right"];
        assert_eq!(&all[..5], first);
        assert_eq!(all.last().unwrap(), ITEMS.last().unwrap().label);
        // One query over both: the table's shorter label first.
        assert_eq!(&filtered_with(&names, "new tab")[..2], ["New tab", "New tab: Ubuntu"]);
        assert_eq!(filtered_with(&names, "ubu"), ["New tab: Ubuntu"]);
        assert_eq!(filtered_with(&names, "theme").len(), 3);

        // The action names the shell, whatever its row is.
        let mut p = Palette::new(shells(&names));
        p.editor.type_text("command prompt");
        p.refilter();
        let Some(PaletteAction::Shell(i)) = p.chosen() else { panic!("{:?}", p.chosen()) };
        assert_eq!(p.shell(i).unwrap().name, "Command Prompt");
        assert!(p.shell(3).is_none());
        p.editor.reset();
        p.refilter();
        p.select(4);
        assert_eq!(p.chosen(), Some(PaletteAction::Key(Action::SplitRight)));
    }

    #[test]
    fn long_shell_names_are_cut() {
        let name = "ñ".repeat(200);
        let all = filtered_with(&[&name], "ñññ");
        assert_eq!((all.len(), all[0].chars().count()), (1, MAX_CHARS));
        assert_eq!(shell_label("a\tb\n"), "New tab: ab");
    }

    #[test]
    fn every_keymap_action_is_in_the_table() {
        for a in crate::keymap::ALL {
            if matches!(a, Action::CancelDrag | Action::Palette) {
                continue;
            }
            let found = ITEMS.iter().filter(|i| i.action == PaletteAction::Key(a)).count();
            assert_eq!(found, 1, "{a:?}");
            assert!(Keymap::default().keys(a).is_some());
        }
        for item in ITEMS {
            assert!(item.label.chars().count() < MAX_CHARS, "{}", item.label);
            assert_ne!(item.action, PaletteAction::Key(Action::CancelDrag));
            assert_ne!(item.action, PaletteAction::Key(Action::Palette));
        }
        // And each palette-only command once.
        for a in [
            PaletteAction::Theme(ThemeChoice::Dark),
            PaletteAction::Theme(ThemeChoice::Light),
            PaletteAction::Theme(ThemeChoice::System),
            PaletteAction::ToggleEditor,
            PaletteAction::RenameTab,
            PaletteAction::CopyLastCommand,
            PaletteAction::CopyLastOutput,
            PaletteAction::OpenConfig,
            PaletteAction::OpenConfigFolder,
        ] {
            assert_eq!(ITEMS.iter().filter(|i| i.action == a).count(), 1, "{a:?}");
        }
    }

    #[test]
    fn moves_wrap_and_pages_stop() {
        let mut p = Palette::new(Vec::new());
        p.shown = 12;
        let n = p.len();
        p.move_by(-1, false);
        assert_eq!(p.selected, n - 1);
        p.move_by(1, false);
        assert_eq!(p.selected, 0);
        p.move_by(1, true);
        assert_eq!(p.selected, 12);
        p.move_by(10, true);
        assert_eq!(p.selected, n - 1);
        assert_eq!(p.chosen(), Some(ITEMS[n - 1].action));
        // A new query selects its best match.
        p.editor.type_text("window");
        p.refilter();
        assert_eq!((p.selected, p.chosen()), (0, Some(PaletteAction::Key(Action::NewWindow))));
    }

    #[test]
    fn no_frame_allocates_after_the_reserve() {
        let um = UiMetrics { advance: 8, height: 16, baseline: 12 };
        let win = Rect::new(0.0, 0.0, 1400.0, 800.0);
        let mut scene = Scene::default();
        let mut p = Palette::new(shells(&["Ubuntu", &"a long name ".repeat(9)]));
        let km = Keymap::default();
        let caps = p.matches.capacity();
        reserve(&mut scene, &p);
        let before = (scene.over.capacity(), scene.text.capacity());
        // Typed a char at a time, moving through the matches: the first
        // frame included, none grows the scene or the matches.
        for query in ["", "t", "to", "tog", "togg", "p", "pa", "pan", "pane", "pane d", "c", "co", "cop", "copy l", "n"]
        {
            p.editor.reset();
            p.editor.type_text(query);
            p.refilter();
            for _ in 0..3 {
                p.move_by(1, false);
                scene.reset(0, 0.0, Default::default());
                build(&mut scene, &mut p, win, &brizna_theme::DARK, um, 1.0, true, &km);
                assert_eq!((scene.over.capacity(), scene.text.capacity()), before, "{query:?}");
            }
        }
        assert_eq!(p.matches.capacity(), caps);
        assert_eq!(p.rect.w, WIDTH);
        assert_eq!(p.rect.y, 160.0);
    }

    #[test]
    fn rows_scroll_with_the_selection_and_take_clicks() {
        let um = UiMetrics { advance: 8, height: 16, baseline: 12 };
        let win = Rect::new(0.0, 0.0, 1400.0, 800.0);
        let mut scene = Scene::default();
        let mut p = Palette::new(Vec::new());
        let km = Keymap::default();
        build(&mut scene, &mut p, win, &brizna_theme::DARK, um, 1.0, true, &km);
        assert_eq!(p.shown, MAX_ROWS);
        p.move_by(-1, false);
        build(&mut scene, &mut p, win, &brizna_theme::DARK, um, 1.0, true, &km);
        assert_eq!(p.top, p.len() - MAX_ROWS);
        // The last row shown is the selected one.
        let y = p.list.y + p.list.h - 1.0;
        assert_eq!(p.row_at(p.list.x + 10.0, y), Some(p.len() - 1));
        assert_eq!(p.row_at(p.list.x + 10.0, p.list.y - 1.0), None);
        assert!(p.contains(p.rect.x + 1.0, p.rect.y + 1.0) && !p.contains(0.0, 0.0));
        // The wheel scrolls back up and the selection follows into view.
        p.scroll_by(100);
        assert_eq!(p.top, 0);
        assert!(p.selected < MAX_ROWS);
        // A short window shows fewer rows.
        let short = Rect::new(0.0, 0.0, 400.0, 300.0);
        build(&mut scene, &mut p, short, &brizna_theme::DARK, um, 1.0, true, &km);
        assert!(p.shown < MAX_ROWS && p.shown >= 1);
        assert_eq!(p.rect.w, 400.0 - 2.0 * SIDE);
    }
}
