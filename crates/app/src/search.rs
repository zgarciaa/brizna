//! The scrollback search bar: a rounded panel at a pane's top-right with
//! the query (the editor's buffer type, one line), the count (`3 / 41`, or
//! `no results`) and a case toggle (`Aa`). The search itself runs in the
//! terminal (`Term::search_*`), in chunks the event loop drives while it
//! has work.
//!
//! Everything a frame draws goes into the window's reused `Scene` and the
//! bar's reused status text, so a frame allocates nothing once they have
//! grown. Closing drops the bar, and the terminal frees the matches.

use crate::editor::Editor;
use brizna_render::text::cols;
use brizna_render::{Prim, Rect, Scene, UiMetrics};
use brizna_term::SearchStatus;
use brizna_theme::{Rgba, Theme};
use std::fmt::Write;
use std::time::Instant;

/// The bar's width, logical px (less in a narrower pane).
const WIDTH: f32 = 360.0;
/// Its distance from the pane's top and right edges, logical px.
const MARGIN: f32 = 8.0;
/// Its right edge leaves the scrollbar this much room, logical px.
const SCROLLBAR_ROOM: f32 = 10.0;

/// A pane's search bar.
#[derive(Default)]
pub struct SearchBar {
    /// The query.
    pub editor: Editor,
    pub case_sensitive: bool,
    /// The query and case the terminal's search last started from.
    started: Option<(u64, bool)>,
    /// The terminal's search has work left (`Term::search_pending`).
    pub busy: bool,
    /// When the last redraw for the scan's progress was asked.
    pub redraw_at: Option<Instant>,
    /// `BRIZNA_BENCH`: when `bench:search` started the scan.
    pub bench_since: Option<Instant>,
    /// The terminal's counts at the last frame.
    pub status: SearchStatus,
    /// The status text, reused.
    text: String,
    /// The first byte of the query shown (the caret stays in view).
    scroll: usize,
    /// The last frame's panel and case toggle, physical px.
    pub rect: Rect,
    pub toggle: Rect,
}

impl SearchBar {
    /// The query or the case changed since the search last started: the
    /// text and case to start it again with.
    pub fn changed(&mut self) -> Option<(&str, bool)> {
        let now = (self.editor.revision(), self.case_sensitive);
        if self.started == Some(now) {
            return None;
        }
        self.started = Some(now);
        Some((self.editor.text(), self.case_sensitive))
    }
}

/// Text pasted into the query: one line, its breaks as spaces.
pub fn one_line(text: &str) -> String {
    text.trim_end_matches(['\r', '\n']).replace("\r\n", " ").replace(['\r', '\n', '\t'], " ")
}

/// `n` with its thousands apart: `10 000`.
fn group(out: &mut String, n: usize) {
    let mut div = 1;
    while n / div >= 1000 {
        div *= 1000;
    }
    let _ = write!(out, "{}", n / div);
    while div > 1 {
        div /= 1000;
        let _ = write!(out, " {:03}", (n / div) % 1000);
    }
}

/// The count text: `3 / 41`, `no results`, nothing for an empty query,
/// with an ellipsis while the scan goes on.
pub fn status_text(out: &mut String, s: SearchStatus, empty: bool) {
    out.clear();
    if empty {
        return;
    }
    if s.total == 0 {
        out.push_str(if s.running { "…" } else { "no results" });
        return;
    }
    match s.current {
        Some(c) => group(out, c),
        None => out.push('-'),
    }
    out.push_str(" / ");
    group(out, s.total);
    if s.running {
        out.push('…');
    }
}

/// Advances `s` takes in UI text.
pub fn width(s: &str) -> usize {
    s.chars().filter(|c| !c.is_control()).map(cols).sum()
}

/// Draws `bar` over the pane at `pane` (physical px) and remembers where
/// it and its toggle are, for clicks.
pub fn build(
    scene: &mut Scene,
    bar: &mut SearchBar,
    pane: Rect,
    theme: &Theme,
    um: UiMetrics,
    scale: f64,
    focused: bool,
) {
    let s = |v: f32| (v * scale as f32).round();
    let line = (scale as f32).round().max(1.0);
    let adv = um.advance.max(1) as f32;
    let margin = s(MARGIN);
    let w = s(WIDTH).min(pane.w - 2.0 * margin - s(SCROLLBAR_ROOM)).max(0.0);
    let h = (um.height as f32 + s(14.0)).round();
    let rect = Rect::new(pane.x + pane.w - margin - s(SCROLLBAR_ROOM) - w, pane.y + margin, w, h);
    bar.rect = rect;
    if w < 4.0 * adv {
        bar.toggle = Rect::default();
        return;
    }
    let bg = theme.block_header;
    scene.over.push(Prim::Rounded { rect, radius: s(6.0), fill: bg.0, border: theme.divider.0, border_width: line });
    let ty = rect.y + ((rect.h - um.height as f32) / 2.0).round();

    // The case toggle at the right end, filled while on.
    let tw = 2.0 * adv + s(10.0);
    let toggle = Rect::new(rect.x + rect.w - s(5.0) - tw, rect.y + s(5.0), tw, rect.h - s(10.0));
    bar.toggle = toggle;
    let (fill, color) =
        if bar.case_sensitive { (theme.selection.over(bg).0, theme.foreground.0) } else { (0, theme.block_meta.0) };
    scene.over.push(Prim::Rounded { rect: toggle, radius: s(4.0), fill, border: theme.divider.0, border_width: line });
    let p = scene.text("Aa", toggle.x + ((toggle.w - 2.0 * adv) / 2.0).round(), ty, 2.0 * adv, color, false);
    scene.over.push(p);

    // The count, left of the toggle.
    status_text(&mut bar.text, bar.status, bar.editor.is_empty());
    let sw = width(&bar.text) as f32 * adv;
    let sx = toggle.x - s(8.0) - sw;
    if !bar.text.is_empty() {
        let color = if bar.status.total == 0 && !bar.status.running { theme.error.0 } else { theme.block_meta.0 };
        let p = scene.text(&bar.text, sx, ty, sw, color, false);
        scene.over.push(p);
    }

    // The query, scrolled to keep the caret in view.
    let qx = rect.x + s(10.0);
    let room = ((sx - s(8.0) - qx) / adv).floor().max(1.0) as usize;
    let field = Field { x: qx, y: ty, room, bg, placeholder: "Search", placeholder_color: theme.block_meta, focused };
    query_line(scene, &bar.editor, &mut bar.scroll, &field, theme, um, scale);
}

/// Where and how `query_line` draws a one-line field.
pub struct Field<'a> {
    /// The top-left of the text, physical px.
    pub x: f32,
    pub y: f32,
    /// Advances the text may take.
    pub room: usize,
    /// The field's background, under its selection.
    pub bg: Rgba,
    /// Shown while the text is empty.
    pub placeholder: &'a str,
    pub placeholder_color: Rgba,
    /// The caret shows.
    pub focused: bool,
}

/// Draws `editor`'s single line into `field`, scrolled to keep the caret in
/// view (`scroll` is the first byte shown, kept between frames), with its
/// selection and the caret.
pub fn query_line(
    scene: &mut Scene,
    editor: &Editor,
    scroll: &mut usize,
    field: &Field,
    theme: &Theme,
    um: UiMetrics,
    scale: f64,
) {
    let line = (scale as f32).round().max(1.0);
    let adv = um.advance.max(1) as f32;
    let (qx, ty, room) = (field.x, field.y, field.room.max(1));
    let text = editor.text();
    if text.is_empty() {
        let p = scene.text(field.placeholder, qx, ty, room as f32 * adv, field.placeholder_color.0, false);
        scene.over.push(p);
    }
    let cursor = editor.cursor();
    *scroll = (*scroll).min(cursor);
    while width(&text[*scroll..cursor]) >= room {
        let next = text[*scroll..].chars().next().map_or(0, char::len_utf8);
        *scroll += next.max(1);
    }
    // Text taken away (a replaced selection, a deletion) leaves room on the
    // right: scroll back over what then fits, or the start stays hidden.
    while let Some(c) = text[..*scroll].chars().next_back() {
        if width(&text[*scroll - c.len_utf8()..]) >= room {
            break;
        }
        *scroll -= c.len_utf8();
    }
    let start = *scroll;
    let mut end = start;
    let mut used = 0;
    for c in text[start..].chars() {
        let cw = if c.is_control() { 0 } else { cols(c) };
        if used + cw > room {
            break;
        }
        used += cw;
        end += c.len_utf8();
    }
    let x_of = |byte: usize| qx + width(&text[start..byte.clamp(start, end)]) as f32 * adv;
    if let Some(sel) = editor.selection() {
        let (a, b) = (x_of(sel.start), x_of(sel.end));
        if b > a {
            let r = Rect::new(a, ty, b - a, um.height as f32);
            scene.over.push(Prim::Rect { rect: r, color: theme.selection.over(field.bg).0 });
        }
    }
    if end > start {
        let p = scene.text(&text[start..end], qx, ty, used as f32 * adv, theme.foreground.0, false);
        scene.over.push(p);
    }
    if field.focused {
        let caret = Rect::new(x_of(cursor).round(), ty, line, um.height as f32);
        scene.over.push(Prim::Rect { rect: caret, color: theme.cursor.0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(current: Option<usize>, total: usize, running: bool, empty: bool) -> String {
        let mut s = String::new();
        status_text(&mut s, SearchStatus { current, total, running }, empty);
        s
    }

    #[test]
    fn status_texts() {
        assert_eq!(status(Some(3), 41, false, false), "3 / 41");
        assert_eq!(status(Some(1), 12_345, true, false), "1 / 12 345…");
        assert_eq!(status(Some(10_000), 1_000_000, false, false), "10 000 / 1 000 000");
        assert_eq!(status(None, 0, false, false), "no results");
        assert_eq!(status(None, 0, true, false), "…");
        assert_eq!(status(None, 4, false, false), "- / 4");
        assert_eq!(status(None, 0, false, true), "");
    }

    #[test]
    fn a_change_starts_the_search_once() {
        let mut bar = SearchBar::default();
        bar.editor.type_text("ab");
        assert_eq!(bar.changed(), Some(("ab", false)));
        assert_eq!(bar.changed(), None);
        bar.case_sensitive = true;
        assert_eq!(bar.changed(), Some(("ab", true)));
        bar.editor.backspace(false);
        assert_eq!(bar.changed(), Some(("a", true)));
        // Moving the caret changes nothing.
        bar.editor.left(false, false);
        assert_eq!(bar.changed(), None);
    }

    #[test]
    fn pasted_text_is_one_line() {
        assert_eq!(one_line("a\r\nb\nc\td\r\n"), "a b c d");
    }

    #[test]
    fn the_bar_keeps_the_caret_in_view_without_allocating() {
        let um = UiMetrics { advance: 8, height: 16, baseline: 12 };
        let mut scene = Scene::default();
        let mut bar = SearchBar::default();
        bar.editor.type_text(&"x".repeat(100));
        bar.status = SearchStatus { current: Some(1), total: 2, running: false };
        let pane = Rect::new(0.0, 0.0, 800.0, 600.0);
        build(&mut scene, &mut bar, pane, &brizna_theme::DARK, um, 1.0, true);
        assert!(bar.rect.w == WIDTH && bar.rect.x + bar.rect.w <= pane.w - MARGIN);
        // The query shown ends at the caret, which is at the end.
        assert!(bar.scroll > 0);
        let shown: Vec<&str> = scene
            .over
            .iter()
            .filter_map(|p| match p {
                Prim::Text { range, .. } => Some(scene.text_of(range)),
                _ => None,
            })
            .collect();
        assert_eq!(shown[0], "Aa");
        assert_eq!(shown[1], "1 / 2");
        assert_eq!(shown[2].len(), 100 - bar.scroll);
        // A second frame reuses every buffer.
        let caps = (scene.over.capacity(), scene.text.capacity(), bar.text.capacity());
        scene.reset(0, 0.0, Default::default());
        build(&mut scene, &mut bar, pane, &brizna_theme::DARK, um, 1.0, true);
        assert_eq!((scene.over.capacity(), scene.text.capacity(), bar.text.capacity()), caps);
    }

    #[test]
    fn a_shorter_text_scrolls_back_to_its_start() {
        let um = UiMetrics { advance: 8, height: 16, baseline: 12 };
        let field =
            Field { x: 0.0, y: 0.0, room: 10, bg: Rgba(0), placeholder: "", placeholder_color: Rgba(0), focused: true };
        let draw = |editor: &Editor, scroll: &mut usize| {
            let mut scene = Scene::default();
            query_line(&mut scene, editor, scroll, &field, &brizna_theme::DARK, um, 1.0);
            scene.over.iter().find_map(|p| match p {
                Prim::Text { range, .. } => Some(scene.text_of(range).to_owned()),
                _ => None,
            })
        };
        // A long title, selected whole (a rename): its end shows.
        let mut editor = Editor::default();
        editor.insert(r"C:\Program Files\PowerShell\7\pwsh.exe");
        editor.select_all();
        let mut scroll = 0;
        assert_eq!(draw(&editor, &mut scroll).as_deref(), Some(r"\pwsh.exe"));
        assert!(scroll > 0);
        // Typing over it shows the new text from its first character.
        editor.type_text("b");
        assert_eq!(draw(&editor, &mut scroll).as_deref(), Some("b"));
        assert_eq!(scroll, 0);
        editor.type_text("rizna");
        assert_eq!(draw(&editor, &mut scroll).as_deref(), Some("brizna"));
        // Deleting from the end of a scrolled text pulls its start back in.
        editor.select_all();
        editor.type_text(&"x".repeat(20));
        draw(&editor, &mut scroll);
        assert!(scroll > 0);
        for _ in 0..15 {
            editor.backspace(false);
        }
        assert_eq!(draw(&editor, &mut scroll).as_deref(), Some("xxxxx"));
        assert_eq!(scroll, 0);
    }
}
