//! Command blocks in the UI: each finished block drawn as a card
//! (milestone 5 of Phase 3).
//!
//! A card spans its block's rows, from the prompt line to the last line
//! before the next prompt (or before `D`, which a shell prints at the start
//! of the next line). Its header is the prompt (`A` to `B`'s line), on
//! `block_header`; the rest is on `block`, with a stripe at the left edge by
//! exit status. The open block (at its prompt, or running) has no card.
//!
//! Cards are drawn in the scene's `under` layer, clipped to the pane, and
//! the pane draws over them: cells on the theme's background draw no
//! background, so the card shows through, and any other background is
//! drawn as before. They sit in the pane's padding horizontally, so the
//! grid never moves; the 2 px between cards come from the top of each
//! prompt row. The duration and a failed exit code go at the header's
//! right edge in UI text, in the `over` layer.
//!
//! While a card's prompt is above the view and the card still covers the
//! top row, its header is pinned there: the input line's cells replace the
//! frame's row 0 and the card's header grows down to cover it.
//!
//! Per frame the visible cards are found by binary search in the
//! `BlockList` and copied under the terminal's lock into a reused per-pane
//! `Vec` (`collect`); nothing is allocated after the first frame at a size.

use crate::snapshot;
use brizna_render::{CellMetrics, Frame, FrameCell, Prim, Rect, Scene, UiMetrics};
use brizna_term::{Block, BlockList, Term};
use brizna_theme::{Rgba, Theme};
use std::fmt::Write as _;

/// A finished block as a card, in absolute lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    /// Its first row: the prompt's (`A`) line.
    pub first: u64,
    /// The header's last row: `B`'s line (the input line).
    pub header_last: u64,
    /// Its last row.
    pub last: u64,
    pub exit: Option<i32>,
    pub duration_ms: Option<u32>,
}

/// The view a pane's cards were collected for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The absolute line of the view's top row.
    pub top: u64,
    pub rows: usize,
    /// The first card's header is pinned at the top row.
    pub sticky: bool,
}

/// The card of block `i`, if it finished.
pub fn card(blocks: &BlockList, i: usize) -> Option<Card> {
    let b = blocks.get(i)?;
    let end = b.end()?;
    let first = first_row(b);
    // `D` at a line's start belongs to the next line, not to the block.
    let mut last = if end.col == 0 && end.line > first { end.line - 1 } else { end.line };
    if let Some(next) = blocks.get(i + 1).map(first_row).filter(|&n| n > first) {
        last = last.min(next - 1);
    }
    let last = last.max(first);
    let input = b.input().unwrap_or(b.prompt());
    let header_last = input.line.clamp(first, last);
    Some(Card {
        first,
        header_last,
        last,
        exit: b.exit(),
        duration_ms: b.duration_ms(),
    })
}

/// A block's first row: its prompt's line, or the next one when the
/// prompt started after output on that line and moved itself to a new line
/// (zsh's PROMPT_SP), so the output's last line stays with its block.
fn first_row(b: &Block) -> u64 {
    let a = b.prompt();
    match b.input() {
        Some(i) if a.col > 0 && i.line > a.line => a.line + 1,
        _ => a.line,
    }
}

/// The index of the first block whose first row (`first_row`) is not before
/// `line`.
fn first_from(blocks: &BlockList, line: u64) -> usize {
    let (mut lo, mut hi) = (0, blocks.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if blocks.get(mid).is_some_and(|b| first_row(b) < line) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Copies the cards visible in `term`'s view into `out` (oldest first) and
/// returns the view. None on the alternate screen or a reversed screen (the
/// pane fills its own background there).
pub fn collect(term: &Term, out: &mut Vec<Card>) -> View {
    out.clear();
    let rows = term.lines();
    let top = term.view_top_line();
    let view = View { top, rows, sticky: false };
    if term.is_alt_screen() || term.modes().reverse_screen || rows == 0 {
        return view;
    }
    let blocks = term.blocks();
    let bottom = top + rows as u64 - 1;
    let mut i = first_from(blocks, top + 1).saturating_sub(1);
    while let Some(b) = blocks.get(i) {
        if first_row(b) > bottom {
            break;
        }
        if let Some(c) = card(blocks, i).filter(|c| c.last >= top) {
            out.push(c);
        }
        i += 1;
    }
    View { sticky: out.first().is_some_and(|c| c.first < top), ..view }
}

/// Writes the pinned header into the frame's top row: the cells of the
/// card's input line, the theme's background left transparent so the
/// header shows through. Runs under the terminal's lock.
pub fn write_sticky(frame: &mut Frame, term: &mut Term, card: &Card, theme: &Theme) {
    if frame.rows == 0 || frame.cols == 0 {
        return;
    }
    let empty = FrameCell { bg: frame.default_bg, fg: theme.foreground.0, ..Default::default() };
    let row = frame.row_mut(0);
    row.fill(empty);
    if let Some((cells, tables)) = term.line_cells(card.header_last) {
        for (out, &c) in row.iter_mut().zip(cells) {
            *out = snapshot::frame_cell(c, tables, theme, false);
        }
    }
}

/// Where a pane's grid is, in physical px.
#[derive(Clone, Copy, Debug)]
pub struct Geom {
    /// The pane's area: cards reach its left and right edges.
    pub rect: Rect,
    /// The top of the view's row 0.
    pub origin_y: f32,
    pub cell_h: f32,
    pub scale: f32,
}

impl Geom {
    pub fn of(frame: &Frame, cell: CellMetrics, scale: f64) -> Self {
        Self { rect: frame.rect, origin_y: frame.rect.y + frame.padding[1], cell_h: cell.height as f32, scale: scale as f32 }
    }

    fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).round().max(1.0)
    }

    /// The top of the row showing absolute line `line`.
    fn row_y(&self, view: View, line: u64) -> f32 {
        self.origin_y + (line as i64 - view.top as i64) as f32 * self.cell_h
    }
}

/// Corner radius of a card, logical px.
const RADIUS: f32 = 6.0;
/// Width of the exit-status stripe, logical px.
const STRIPE: f32 = 3.0;
/// Space between two cards, logical px.
const GAP: f32 = 2.0;

/// A card laid out in physical px (it may reach past the pane: the clip
/// cuts it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub card: Rect,
    /// The bottom of the header (the card's bottom when it has no body).
    pub header_bottom: f32,
    pub radius: f32,
    pub stripe: f32,
}

/// Lays out `card`; `sticky`: its header is pinned at the view's top row.
pub fn shape(card: &Card, view: View, g: &Geom, sticky: bool) -> Shape {
    let top = g.row_y(view, card.first) + g.px(GAP);
    let bottom = g.row_y(view, card.last + 1);
    let header = if sticky { g.origin_y + g.cell_h } else { g.row_y(view, card.header_last + 1) };
    Shape {
        card: Rect::new(g.rect.x, top, g.rect.w, bottom - top),
        header_bottom: header.min(bottom),
        radius: g.px(RADIUS),
        stripe: g.px(STRIPE),
    }
}

/// The stripe's color, by exit status.
fn stripe_color(card: &Card, theme: &Theme) -> Rgba {
    match card.exit {
        Some(0) => theme.success,
        Some(_) => theme.error,
        None => theme.block_meta,
    }
}

fn rounded(rect: Rect, radius: f32, fill: Rgba) -> Prim {
    Prim::Rounded { rect, radius, fill: fill.0, border: 0, border_width: 0.0 }
}

/// A short string built without allocating.
pub struct Small {
    buf: [u8; 32],
    len: usize,
}

impl Small {
    pub fn new() -> Self {
        Self { buf: [0; 32], len: 0 }
    }

    pub fn as_str(&self) -> &str {
        // Only whole `str`s are written.
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    fn clear(&mut self) {
        self.len = 0;
    }
}

impl std::fmt::Write for Small {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        if end > self.buf.len() {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// `820 ms`, `12.4 s`, `3 m 05 s`, `2 h 07 m`.
pub fn duration(ms: u32, out: &mut Small) {
    out.clear();
    let tenths = (ms as u64 + 50) / 100;
    let _ = if ms < 1000 {
        write!(out, "{ms} ms")
    } else if tenths < 600 {
        write!(out, "{}.{} s", tenths / 10, tenths % 10)
    } else if ms < 3_600_000 - 500 {
        let s = (ms as u64 + 500) / 1000;
        write!(out, "{} m {:02} s", s / 60, s % 60)
    } else {
        let m = (ms as u64 + 30_000) / 60_000;
        write!(out, "{} h {:02} m", m / 60, m % 60)
    };
}

/// Draws a pane's cards into `scene`: the cards into `under`, clipped to
/// the pane, and their duration and exit code into `over`. `dock_top`: the
/// editor dock's first row, which covers the rows from it down.
#[allow(clippy::too_many_arguments)]
pub fn build(
    scene: &mut Scene,
    cards: &[Card],
    view: View,
    frame: &Frame,
    dock_top: Option<usize>,
    theme: &Theme,
    cell: CellMetrics,
    ui: UiMetrics,
    scale: f64,
) {
    if cards.is_empty() {
        return;
    }
    let g = Geom::of(frame, cell, scale);
    scene.under.push(Prim::Clip(Some(frame.rect)));
    for (i, c) in cards.iter().enumerate() {
        let sticky = i == 0 && view.sticky;
        let s = shape(c, view, &g, sticky);
        let r = s.card;
        // The stripe: the whole card in its color, then the card inset by
        // the stripe's width on the left, so the stripe follows the corners.
        scene.under.push(rounded(r, s.radius, stripe_color(c, theme)));
        let inner = Rect::new(r.x + s.stripe, r.y, r.w - s.stripe, r.h);
        let header_h = s.header_bottom - r.y;
        if s.header_bottom < r.y + r.h {
            scene.under.push(rounded(inner, s.radius, theme.block));
            scene.under.push(rounded(Rect::new(inner.x, r.y, inner.w, header_h), s.radius, theme.block_header));
            // Square corners where the header meets the body.
            let y0 = (s.header_bottom - s.radius).max(r.y + (s.radius).min(header_h / 2.0));
            if y0 < s.header_bottom {
                let strip = Rect::new(inner.x, y0, inner.w, s.header_bottom - y0);
                scene.under.push(Prim::Rect { rect: strip, color: theme.block_header.0 });
            }
        } else {
            scene.under.push(rounded(inner, s.radius, theme.block_header));
        }
        // The duration and exit code on the header's first row, if shown.
        let row = if sticky {
            Some(0)
        } else {
            c.first.checked_sub(view.top).map(|r| r as usize).filter(|&r| r < view.rows)
        };
        if let Some(row) = row.filter(|&r| dock_top.is_none_or(|d| r < d)) {
            meta(scene, c, row, sticky, frame, &g, theme, ui);
        }
    }
    scene.under.push(Prim::Clip(None));
}

/// The duration (in `block_meta`) and a failed exit code (in `error`) at
/// the right edge of view row `row`, on the header's color.
#[allow(clippy::too_many_arguments)]
fn meta(scene: &mut Scene, c: &Card, row: usize, sticky: bool, frame: &Frame, g: &Geom, theme: &Theme, ui: UiMetrics) {
    let mut time = Small::new();
    if let Some(ms) = c.duration_ms {
        duration(ms, &mut time);
    }
    let mut exit = Small::new();
    if let Some(code) = c.exit.filter(|&e| e != 0) {
        let _ = write!(exit, "exit {code}");
    }
    let (t, e) = (time.as_str(), exit.as_str());
    if t.is_empty() && e.is_empty() {
        return;
    }
    let adv = ui.advance as f32;
    let width = |s: &str| s.chars().count() as f32 * adv;
    let sep = if t.is_empty() || e.is_empty() { 0.0 } else { 2.0 * adv };
    let total = width(t) + sep + width(e);
    let right = frame.rect.x + frame.rect.w - frame.padding[0];
    let x = (right - total).round();
    let row_y = g.origin_y + row as f32 * g.cell_h;
    let y = (row_y + (g.cell_h - ui.height as f32) / 2.0).round();
    // Over the grid: a long command line goes under it.
    let top = row_y + if sticky { 0.0 } else { g.px(GAP) };
    let bg = Rect::new(x - adv, top, total + 2.0 * adv, row_y + g.cell_h - top);
    scene.over.push(Prim::Rect { rect: bg, color: theme.block_header.0 });
    if !t.is_empty() {
        let p = scene.text(t, x, y, width(t) + adv, theme.block_meta.0, false);
        scene.over.push(p);
    }
    if !e.is_empty() {
        let ex = x + width(t) + sep;
        let p = scene.text(e, ex, y, width(e) + adv, theme.error.0, false);
        scene.over.push(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brizna_theme::DARK;

    const A: &str = "\x1b]133;A\x07";
    const B: &str = "\x1b]133;B\x07";
    const C: &str = "\x1b]133;C\x07";

    /// A whole command as the shell integration prints it: the prompt,
    /// the command, `lines` output lines, `D` and a line break (the next
    /// prompt's line).
    fn command(t: &mut Term, cmd: &str, lines: usize, exit: i32) {
        t.advance(format!("{A}$ {B}{cmd}\r\n{C}").as_bytes());
        for i in 0..lines {
            t.advance(format!("{cmd} {i}\r\n").as_bytes());
        }
        t.advance(format!("\x1b]133;D;{exit}\x07").as_bytes());
    }

    fn prompt(t: &mut Term) {
        t.advance(format!("{A}$ {B}").as_bytes());
    }

    fn lines(blocks: &BlockList) -> Vec<(u64, u64, u64)> {
        (0..blocks.len()).filter_map(|i| card(blocks, i)).map(|c| (c.first, c.header_last, c.last)).collect()
    }

    #[test]
    fn card_extent() {
        let mut t = Term::new(20, 10, 100);
        command(&mut t, "a", 2, 0);
        command(&mut t, "b", 0, 1);
        prompt(&mut t);
        let blocks = t.blocks();
        // a: prompt 0, output 1-2, D at 3:0 (the next prompt's line).
        assert_eq!(lines(blocks), [(0, 0, 2), (3, 3, 3)]);
        let a = card(blocks, 0).unwrap();
        assert_eq!(a.exit, Some(0));
        let b = card(blocks, 1).unwrap();
        assert_eq!(b.exit, Some(1));
        // The open block has no card.
        assert!(card(blocks, 2).is_none());
        // Output without a final line break: D on its last line. A prompt
        // that moves itself to a new line (zsh's PROMPT_SP) starts its card
        // there; one that stays on the output's line shares it, and the
        // line goes to the new card.
        let mut t = Term::new(20, 10, 100);
        t.advance(format!("{A}$ {B}x\r\n{C}partial\x1b]133;D;0\x07").as_bytes());
        t.advance(format!("{A}\r\n$ {B}y\r\n{C}\x1b]133;D;0\x07").as_bytes());
        prompt(&mut t);
        assert_eq!(lines(t.blocks()), [(0, 0, 1), (2, 2, 2)]);
        let mut t = Term::new(20, 10, 100);
        t.advance(format!("{A}$ {B}x\r\n{C}partial\x1b]133;D;0\x07").as_bytes());
        command(&mut t, "y", 0, 0);
        prompt(&mut t);
        assert_eq!(lines(t.blocks()), [(0, 0, 0), (1, 1, 1)]);
        // A two-line prompt: the header takes both.
        let mut t = Term::new(20, 10, 100);
        t.advance(format!("{A}~/src\r\n> {B}ls\r\n{C}out\r\n\x1b]133;D;0\x07").as_bytes());
        prompt(&mut t);
        let c = card(t.blocks(), 0).unwrap();
        assert_eq!((c.first, c.header_last, c.last), (0, 1, 2));
    }

    #[test]
    fn visible_cards_and_the_sticky_header() {
        let mut t = Term::new(20, 5, 1000);
        for i in 0..30 {
            command(&mut t, &format!("c{i}"), 3, i % 3);
        }
        prompt(&mut t);
        let mut out = Vec::new();
        // At the bottom: block 29 (lines 116-119) and the prompt at 120.
        let v = collect(&t, &mut out);
        assert_eq!((v.top, v.rows), (116, 5));
        assert_eq!(out.iter().map(|c| c.first).collect::<Vec<_>>(), [116]);
        assert!(!v.sticky);
        // Scrolled into the middle of block 10 (lines 40-43): sticky, and
        // block 11 below it.
        t.scroll_to_line(41);
        let v = collect(&t, &mut out);
        assert_eq!(out.iter().map(|c| c.first).collect::<Vec<_>>(), [40, 44]);
        assert!(v.sticky);
        // Its header's line is written into row 0.
        let mut f = Frame::default();
        f.resize(20, 5);
        write_sticky(&mut f, &mut t, &out[0], &DARK);
        let text: String =
            f.row_mut(0).iter().map(|c| char::from_u32(c.ch).filter(|&c| c != '\0').unwrap_or(' ')).collect();
        assert_eq!(text.trim_end(), "$ c10");
        assert_eq!(f.row_mut(0)[0].bg, DARK.background.0, "the header shows through");
        // A prompt at the top row is not sticky.
        t.scroll_to_line(40);
        assert!(!collect(&t, &mut out).sticky);
        // Cold pages: every card found from a scrolled view at the top.
        t.scroll_to_line(0);
        let v = collect(&t, &mut out);
        assert_eq!((v.top, out.iter().map(|c| c.first).collect::<Vec<_>>()), (0, vec![0, 4]));
        // None on the alternate screen.
        t.advance(b"\x1b[?1049h");
        assert!(collect(&t, &mut out).rows == 5 && out.is_empty());
    }

    #[test]
    fn geometry() {
        let mut t = Term::new(20, 6, 100);
        command(&mut t, "a", 2, 0);
        command(&mut t, "b", 1, 2);
        prompt(&mut t);
        let mut out = Vec::new();
        let v = collect(&t, &mut out);
        // 1.25 scale, 20 px rows, the grid 12 px down.
        let g = Geom { rect: Rect::new(100.0, 50.0, 300.0, 140.0), origin_y: 62.0, cell_h: 20.0, scale: 1.25 };
        let s = shape(&out[0], v, &g, false);
        // Rows 0-2, 3 px (2 × 1.25 rounded) off the top.
        assert_eq!(s.card, Rect::new(100.0, 65.0, 300.0, 57.0));
        assert_eq!((s.header_bottom, s.radius, s.stripe), (82.0, 8.0, 4.0));
        // The next card starts 3 px below.
        let n = shape(&out[1], v, &g, false);
        assert_eq!((n.card.y - (s.card.y + s.card.h), n.card.h), (3.0, 37.0));
        // Pinned: the header reaches the bottom of row 0 whatever the card.
        let p = shape(&out[1], View { top: 4, ..v }, &g, true);
        assert_eq!((p.card.y < g.origin_y, p.header_bottom), (true, 82.0));
        // The scene: a clip, four shapes per card with a body, the meta.
        let mut scene = Scene::default();
        let mut frame = Frame { rect: g.rect, padding: [12.0, 12.0], ..Default::default() };
        frame.resize(20, 6);
        let cell =
            CellMetrics { width: 10, height: 20, baseline: 15, underline_pos: 17, underline_thickness: 1, strike_pos: 10 };
        let ui = UiMetrics { advance: 8, height: 16, baseline: 12 };
        build(&mut scene, &out, v, &frame, None, &DARK, cell, ui, 1.25);
        assert_eq!(scene.under.first(), Some(&Prim::Clip(Some(g.rect))));
        assert_eq!(scene.under.last(), Some(&Prim::Clip(None)));
        let fills: Vec<u32> = scene
            .under
            .iter()
            .filter_map(|p| match p {
                Prim::Rounded { fill, .. } => Some(*fill),
                Prim::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        let (ok, err, blk, hdr) = (DARK.success.0, DARK.error.0, DARK.block.0, DARK.block_header.0);
        assert_eq!(fills, [ok, blk, hdr, hdr, err, blk, hdr, hdr]);
        let texts: Vec<&str> =
            scene.over.iter().filter_map(|p| if let Prim::Text { range, .. } = p { Some(scene.text_of(range)) } else { None }).collect();
        assert_eq!(texts.len(), 3, "a duration each, and one exit code: {texts:?}");
        assert_eq!(texts[2], "exit 2");
        // Under the dock, no meta.
        let mut scene = Scene::default();
        build(&mut scene, &out, v, &frame, Some(0), &DARK, cell, ui, 1.25);
        assert!(!scene.over.iter().any(|p| matches!(p, Prim::Text { .. })));
    }

    #[test]
    fn durations() {
        let mut s = Small::new();
        let cases = [
            (0, "0 ms"),
            (820, "820 ms"),
            (999, "999 ms"),
            (1000, "1.0 s"),
            (12_449, "12.4 s"),
            (59_949, "59.9 s"),
            (59_950, "1 m 00 s"),
            (185_000, "3 m 05 s"),
            (3_599_499, "59 m 59 s"),
            (3_599_500, "1 h 00 m"),
            (7_620_000, "2 h 07 m"),
            (u32::MAX, "1193 h 03 m"),
        ];
        for (ms, want) in cases {
            duration(ms, &mut s);
            assert_eq!(s.as_str(), want, "{ms} ms");
        }
    }
}
