//! Command blocks in the UI: each finished block drawn as a card
//! (milestone 5 of Phase 3) and the moves between them (milestone 6).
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
use brizna_term::{Block, BlockList, CardRows, LinePos, Term};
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
    /// What a click on its header selects: the output lines, or the input
    /// line when there is no output.
    pub select: (u64, u64),
    pub exit: Option<i32>,
    pub duration_ms: Option<u32>,
    /// Its selection is the grid's (the stripe takes the accent).
    pub selected: bool,
    /// Where it is in the view it was collected for.
    pub rows: Rows,
}

/// Where a card is in the view, in rows (counted on past the view's edges,
/// padding not included).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// Its first line's row.
    pub first: i64,
    /// The row after its header.
    pub header_end: i64,
    /// The row after its last line.
    pub end: i64,
}

/// The block a header click selected, to tell later whether the grid's
/// selection is still exactly that block's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSel {
    /// The block's prompt line.
    pub prompt: u64,
    /// The selected lines as the terminal resolved them.
    pub lines: (u64, u64),
}

/// The view a pane's cards were collected for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The first absolute line in view (`Term::view_lines`).
    pub top: u64,
    pub rows: usize,
    /// Blank rows above and below every card (`Term::view_padding`),
    /// inside it.
    pub padding: usize,
    /// The first card's header is pinned at the top row.
    pub sticky: bool,
}

/// The card of block `i`, if it finished.
pub fn card(blocks: &BlockList, i: usize) -> Option<Card> {
    let b = blocks.get(i)?;
    let CardRows { first, header_last, last } = blocks.card_rows(i)?;
    let input = b.input().unwrap_or(b.prompt());
    Some(Card {
        first,
        header_last,
        last,
        select: select_range(b, input, last),
        exit: b.exit(),
        duration_ms: b.duration_ms(),
        selected: false,
        rows: Rows::default(),
    })
}

/// A block's first row (`Block::first_row`).
fn first_row(b: &Block) -> u64 {
    b.first_row()
}

/// The output lines of a block ending at `last` (`C`'s line, or the next
/// one when `C` came after the command on its line), or its input line
/// when it printed nothing.
fn select_range(b: &Block, input: LinePos, last: u64) -> (u64, u64) {
    let out = b.output().map(|c| c.line + u64::from(c.line == input.line && c.col > 0));
    match out {
        Some(first) if first <= last && first > input.line => (first, last),
        _ => (input.line, input.line),
    }
}

/// The index of the first block whose first row (`first_row`) is not before
/// `line`.
fn first_from(blocks: &BlockList, line: u64) -> usize {
    blocks.first_from(line)
}

/// The card covering absolute line `line`, if any: its index and the card.
pub fn card_at(blocks: &BlockList, line: u64) -> Option<(usize, Card)> {
    // The last block starting at or before `line`.
    let i = first_from(blocks, line + 1).checked_sub(1)?;
    card(blocks, i).filter(|c| c.last >= line).map(|c| (i, c))
}

/// Copies the cards visible in `term`'s view into `out` (oldest first) and
/// returns the view. None on the alternate screen or a reversed screen (the
/// pane fills its own background there). `sel` is the block a header click
/// selected, if any.
pub fn collect(term: &Term, sel: Option<BlockSel>, out: &mut Vec<Card>) -> View {
    out.clear();
    let rows = term.lines();
    let (top, end) = term.view_lines();
    let padding = term.view_padding();
    let view = View { top, rows, padding, sticky: false };
    if term.is_alt_screen() || term.modes().reverse_screen || rows == 0 {
        return view;
    }
    let blocks = term.blocks();
    let selected = term.selected_lines();
    // Cards whose rows, padding included, reach into the view.
    let pad = padding as i64;
    let mut i = first_from(blocks, top.saturating_sub(padding as u64) + 1).saturating_sub(1);
    while let Some(b) = blocks.get(i) {
        if first_row(b) > end {
            break;
        }
        if let Some(mut c) = card(blocks, i) {
            c.rows = Rows {
                first: term.view_row_of(c.first),
                header_end: term.view_row_of(c.header_last) + 1,
                end: term.view_row_of(c.last) + 1,
            };
            if c.rows.end + pad > 0 && c.rows.first - pad < rows as i64 {
                c.selected = sel.is_some_and(|s| s.prompt == c.first && Some(s.lines) == selected);
                out.push(c);
            }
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
        Self {
            rect: frame.rect,
            origin_y: frame.rect.y + frame.padding[1],
            cell_h: cell.height as f32,
            scale: scale as f32,
        }
    }

    fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).round().max(1.0)
    }

    /// The top of view row `row`.
    fn row_y(&self, row: i64) -> f32 {
        self.origin_y + row as f32 * self.cell_h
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
    // The padding rows are the card's, above its header and below its
    // last line.
    let pad = view.padding as i64;
    let top = g.row_y(card.rows.first - pad) + g.px(GAP);
    let bottom = g.row_y(card.rows.end + pad);
    let header = if sticky { g.origin_y + g.cell_h } else { g.row_y(card.rows.header_end) };
    Shape {
        card: Rect::new(g.rect.x, top, g.rect.w, bottom - top),
        header_bottom: header.min(bottom),
        radius: g.px(RADIUS),
        stripe: g.px(STRIPE),
    }
}

/// The stripe's color: the accent while selected, else by exit status.
fn stripe_color(card: &Card, theme: &Theme) -> Rgba {
    match card.exit {
        _ if card.selected => theme.accent,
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
        let row = if sticky { Some(0) } else { usize::try_from(c.rows.first).ok().filter(|&r| r < view.rows) };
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

/// The card whose header is at view row `row` of `term`: the pinned header
/// at row 0 (the card covering the top row, its prompt above the view), or
/// the card whose header rows include that row.
pub fn header_at(term: &Term, row: usize) -> Option<(usize, Card)> {
    if term.is_alt_screen() || row >= term.lines() {
        return None;
    }
    let top = term.view_top_line();
    let line = term.view_line(row)?;
    let blocks = term.blocks();
    if row == 0
        && let Some((i, c)) = card_at(blocks, top)
        && c.first < top
    {
        return Some((i, c));
    }
    card_at(blocks, line).filter(|(_, c)| line <= c.header_last)
}

/// Selects `card`'s output (or its input line) as whole lines, and returns
/// what to remember of it.
pub fn select(term: &mut Term, card: &Card) -> Option<BlockSel> {
    term.select_lines(card.select.0, card.select.1);
    term.selected_lines().map(|lines| BlockSel { prompt: card.first, lines })
}

/// The block selected by a header click, if the grid's selection is still
/// exactly its.
pub fn selected_block(term: &Term, sel: Option<BlockSel>) -> Option<usize> {
    let sel = sel.filter(|s| Some(s.lines) == term.selected_lines())?;
    let blocks = term.blocks();
    let i = first_from(blocks, sel.prompt);
    blocks.get(i).filter(|b| first_row(b) == sel.prompt).map(|_| i)
}

/// The nearest prompt line above `from`, or below it (`up` false).
pub fn prompt_from(blocks: &BlockList, from: u64, up: bool) -> Option<u64> {
    let i = if up { first_from(blocks, from).checked_sub(1)? } else { first_from(blocks, from + 1) };
    blocks.get(i).map(first_row)
}

/// Ctrl+Shift+Up / Down: scrolls the view so the previous / next prompt is
/// its top row, from the view's top row or from the selected block (which
/// the selection then follows to the new one, so the next press moves on).
/// Down past the last prompt goes to the bottom; Up at the oldest stays.
/// Returns the new block selection, and whether the view moved.
pub fn jump(term: &mut Term, sel: Option<BlockSel>, up: bool) -> (Option<BlockSel>, bool) {
    if term.is_alt_screen() {
        return (sel, false);
    }
    let selected = selected_block(term, sel);
    let from = match selected {
        Some(i) => term.blocks().get(i).map_or(term.view_top_line(), first_row),
        None => term.view_top_line(),
    };
    let before = term.display_offset();
    let target = prompt_from(term.blocks(), from, up);
    match target {
        Some(line) => term.scroll_to_line(line),
        None if !up => term.scroll_to_bottom(),
        None => {}
    }
    let mut sel = sel;
    if selected.is_some()
        && let Some(line) = target
    {
        sel = card_at(term.blocks(), line).filter(|(_, c)| c.first == line).and_then(|(_, c)| select(term, &c));
        if sel.is_none() {
            term.clear_selection();
        }
    }
    (sel, term.display_offset() != before)
}

/// The newest finished block's card.
fn last_finished(blocks: &BlockList) -> Option<(usize, Card)> {
    (0..blocks.len()).rev().find_map(|i| card(blocks, i).map(|c| (i, c)))
}

/// "Copy last command": the input of the newest finished block, from `B`
/// to `C`.
pub fn last_command(term: &mut Term) -> Option<String> {
    let (i, _) = last_finished(term.blocks())?;
    let b = term.blocks().get(i)?;
    let (start, end) = (b.input()?, b.output()?);
    Some(term.text_between(start, end)).filter(|s| !s.is_empty())
}

/// "Copy last output": the output lines of the newest finished block.
pub fn last_output(term: &mut Term) -> Option<String> {
    let (i, c) = last_finished(term.blocks())?;
    let b = term.blocks().get(i)?;
    // A block with no output has none to copy (not its input line).
    let input = b.input().unwrap_or(b.prompt()).line;
    if c.select == (input, input) {
        return None;
    }
    let text = term.text_between(LinePos::new(c.select.0, 0), LinePos::new(c.select.1 + 1, 0));
    Some(text).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brizna_term::ViewLayout;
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
    fn cards_follow_a_bottom_anchored_view() {
        let mut t = Term::new(20, 8, 100);
        command(&mut t, "a", 2, 0);
        prompt(&mut t);
        // The prompt on line 3 goes to the last row: 4 blank rows above.
        t.anchor_view(ViewLayout { bottom: true, ..Default::default() });
        let mut out = Vec::new();
        let v = collect(&t, None, &mut out);
        assert_eq!((v.top, v.sticky, out.len()), (0, false, 1));
        let g = Geom { rect: Rect::new(0.0, 0.0, 200.0, 160.0), origin_y: 0.0, cell_h: 20.0, scale: 1.0 };
        let s = shape(&out[0], v, &g, false);
        // Rows 4-6, 2 px off the top.
        assert_eq!((s.card.y, s.card.h, s.header_bottom), (82.0, 58.0, 100.0));
        assert_eq!(header_at(&t, 4).map(|(i, _)| i), Some(0));
        assert!(header_at(&t, 0).is_none() && header_at(&t, 5).is_none());
    }

    #[test]
    fn cards_cover_their_padding() {
        let mut t = Term::new(20, 10, 100);
        command(&mut t, "a", 1, 0);
        command(&mut t, "b", 0, 0);
        prompt(&mut t);
        t.anchor_view(ViewLayout { bottom: true, reserve: 0, padding: 1 });
        let mut out = Vec::new();
        let v = collect(&t, None, &mut out);
        // `$ a` on row 3, `a 0` on 4, `$ b` on 7: a blank row around each.
        assert_eq!((v.padding, out.len()), (1, 2));
        assert_eq!(out[0].rows, Rows { first: 3, header_end: 4, end: 5 });
        assert_eq!(out[1].rows, Rows { first: 7, header_end: 8, end: 8 });
        let g = Geom { rect: Rect::new(0.0, 0.0, 200.0, 200.0), origin_y: 0.0, cell_h: 20.0, scale: 1.0 };
        // The card reaches from its top padding row to its bottom one; the
        // header keeps its rows.
        let a = shape(&out[0], v, &g, false);
        assert_eq!((a.card.y, a.card.h, a.header_bottom), (42.0, 78.0, 80.0));
        let b = shape(&out[1], v, &g, false);
        assert_eq!((b.card.y, b.card.h, b.header_bottom), (122.0, 58.0, 160.0));
        // Still 2 px between two cards.
        assert_eq!(b.card.y - (a.card.y + a.card.h), 2.0);
        assert_eq!(header_at(&t, 3).map(|(i, _)| i), Some(0));
        assert!(header_at(&t, 2).is_none(), "a padding row is no header");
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
        assert_eq!((a.select, a.exit), ((1, 2), Some(0)));
        let b = card(blocks, 1).unwrap();
        // No output: the input line.
        assert_eq!((b.select, b.exit), ((3, 3), Some(1)));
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
        assert_eq!((c.first, c.header_last, c.last, c.select), (0, 1, 2, (2, 2)));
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
        let v = collect(&t, None, &mut out);
        assert_eq!((v.top, v.rows), (116, 5));
        assert_eq!(out.iter().map(|c| c.first).collect::<Vec<_>>(), [116]);
        assert!(!v.sticky);
        // Scrolled into the middle of block 10 (lines 40-43): sticky, and
        // block 11 below it.
        t.scroll_to_line(41);
        let v = collect(&t, None, &mut out);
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
        assert!(!collect(&t, None, &mut out).sticky);
        // Cold pages: every card found from a scrolled view at the top.
        t.scroll_to_line(0);
        let v = collect(&t, None, &mut out);
        assert_eq!((v.top, out.iter().map(|c| c.first).collect::<Vec<_>>()), (0, vec![0, 4]));
        // None on the alternate screen.
        t.advance(b"\x1b[?1049h");
        assert!(collect(&t, None, &mut out).rows == 5 && out.is_empty());
    }

    #[test]
    fn geometry() {
        let mut t = Term::new(20, 6, 100);
        command(&mut t, "a", 2, 0);
        command(&mut t, "b", 1, 2);
        prompt(&mut t);
        let mut out = Vec::new();
        let v = collect(&t, None, &mut out);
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
        let scrolled = Card { rows: Rows { first: -1, header_end: 0, end: 1 }, ..out[1] };
        let p = shape(&scrolled, View { top: 4, ..v }, &g, true);
        assert_eq!((p.card.y < g.origin_y, p.header_bottom), (true, 82.0));
        // The scene: a clip, four shapes per card with a body, the meta.
        let mut scene = Scene::default();
        let mut frame = Frame { rect: g.rect, padding: [12.0, 12.0], ..Default::default() };
        frame.resize(20, 6);
        let cell = CellMetrics {
            width: 10,
            height: 20,
            baseline: 15,
            underline_pos: 17,
            underline_thickness: 1,
            strike_pos: 10,
        };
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
        let texts: Vec<&str> = scene
            .over
            .iter()
            .filter_map(|p| if let Prim::Text { range, .. } = p { Some(scene.text_of(range)) } else { None })
            .collect();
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

    /// 40 blocks of 1 + 3 lines on a 20×5 terminal: block `i`'s prompt is
    /// line `4 i`, the open prompt line 160.
    fn history() -> Term {
        let mut t = Term::new(20, 5, 1000);
        for i in 0..40 {
            command(&mut t, &format!("c{i}"), 3, 0);
        }
        prompt(&mut t);
        t
    }

    #[test]
    fn jumps() {
        let mut t = history();
        assert_eq!(t.view_top_line(), 156);
        // From the bottom up, prompt by prompt, each at the top row.
        let mut tops = Vec::new();
        loop {
            let (_, moved) = jump(&mut t, None, true);
            if !moved {
                break;
            }
            tops.push(t.view_top_line());
        }
        assert_eq!(tops, (0..39).rev().map(|i| i * 4).collect::<Vec<_>>());
        // Past the oldest: it stays.
        assert_eq!((jump(&mut t, None, true).1, t.view_top_line()), (false, 0));
        // Down from the middle: the next prompt.
        t.scroll_to_line(42);
        jump(&mut t, None, false);
        assert_eq!(t.view_top_line(), 44);
        // A prompt in the top row is passed over by Up.
        jump(&mut t, None, true);
        assert_eq!(t.view_top_line(), 40);
        // Down to the end: prompts on the last page leave the view at the
        // bottom, then nothing moves.
        let mut n = 0;
        while jump(&mut t, None, false).1 {
            n += 1;
        }
        assert_eq!((t.display_offset(), n), (0, 29));
        // With a prompt in the last row (line 160 is the screen's last).
        assert_eq!(prompt_from(t.blocks(), 157, false), Some(160));
        assert_eq!(prompt_from(t.blocks(), 160, false), None);
        assert_eq!(prompt_from(t.blocks(), 0, true), None);
        assert_eq!(prompt_from(t.blocks(), 1, true), Some(0));
        // Not on the alternate screen.
        t.scroll_to_line(40);
        t.advance(b"\x1b[?1049h");
        assert!(!jump(&mut t, None, true).1);
    }

    #[test]
    fn jumps_from_a_selected_block() {
        let mut t = history();
        t.scroll_to_line(40);
        // Click on block 10's header.
        let (i, c) = header_at(&t, 0).unwrap();
        assert_eq!((i, c.first), (10, 40));
        let sel = select(&mut t, &c);
        assert_eq!(sel, Some(BlockSel { prompt: 40, lines: (41, 43) }));
        assert_eq!(selected_block(&t, sel), Some(10));
        // The view moves elsewhere; Up goes from the block, and the
        // selection follows.
        t.scroll_to_line(100);
        let (sel, moved) = jump(&mut t, sel, true);
        assert!(moved);
        assert_eq!((t.view_top_line(), sel.map(|s| s.prompt)), (36, Some(36)));
        assert_eq!(t.selected_lines(), Some((37, 39)));
        let (sel, _) = jump(&mut t, sel, false);
        assert_eq!((t.view_top_line(), t.selected_lines()), (40, Some((41, 43))));
        // Another selection: no block is selected any more.
        t.select_lines(41, 42);
        assert_eq!(selected_block(&t, sel), None);
    }

    #[test]
    fn header_clicks_and_selection_ranges() {
        let mut t = Term::new(20, 8, 100);
        command(&mut t, "a", 2, 0);
        command(&mut t, "b", 0, 0);
        prompt(&mut t);
        // Rows: 0 `$ a`, 1-2 output, 3 `$ b`, 4 the open prompt.
        assert_eq!(header_at(&t, 0).map(|(i, _)| i), Some(0));
        assert!(header_at(&t, 1).is_none(), "output is not a header");
        assert_eq!(header_at(&t, 3).map(|(i, _)| i), Some(1));
        assert!(header_at(&t, 4).is_none(), "the open prompt has no card");
        let (_, a) = header_at(&t, 0).unwrap();
        select(&mut t, &a);
        assert_eq!(t.selection_text().as_deref(), Some("a 0\r\na 1"));
        // Without output: the input line.
        let (_, b) = header_at(&t, 3).unwrap();
        select(&mut t, &b);
        assert_eq!(t.selection_text().as_deref(), Some("$ b"));
        // The pinned header at row 0 selects its block.
        let mut t = history();
        t.scroll_to_line(42);
        let (i, c) = header_at(&t, 0).unwrap();
        assert_eq!((i, c.select), (10, (41, 43)));
        assert!(header_at(&t, 1).is_none());
    }

    #[test]
    fn a_block_whose_first_lines_were_evicted() {
        // 3 lines of scrollback: block 0's prompt and first output lines go.
        let mut t = Term::new(20, 4, 3);
        t.advance(format!("{A}$ {B}big\r\n{C}").as_bytes());
        for i in 0..8 {
            t.advance(format!("out {i}\r\n").as_bytes());
        }
        t.advance(b"\x1b]133;D;0\x07");
        prompt(&mut t);
        // Lines 0-9 of the block; 3 scrollback + 4 screen rows hold 3-9.
        assert_eq!(t.first_line(), 3);
        let c = card(t.blocks(), 0).unwrap();
        assert_eq!((c.first, c.select), (0, (1, 8)));
        select(&mut t, &c);
        assert_eq!(t.selected_lines(), Some((3, 8)));
        assert!(t.selection_text().unwrap().starts_with("out 2\r\n"));
        // Its header is above everything held: pinned at the top.
        t.scroll_to_line(0);
        assert_eq!(t.view_top_line(), 3);
        assert_eq!(header_at(&t, 0).map(|(i, _)| i), Some(0));
    }

    #[test]
    fn copy_last_command_and_output() {
        let mut t = Term::new(30, 8, 100);
        assert_eq!(last_command(&mut t), None);
        command(&mut t, "git status", 2, 0);
        command(&mut t, "true", 0, 0);
        prompt(&mut t);
        assert_eq!(last_command(&mut t).as_deref(), Some("true"));
        // The newest block printed nothing.
        assert_eq!(last_output(&mut t), None);
        let mut t = Term::new(30, 8, 100);
        command(&mut t, "ls", 2, 0);
        prompt(&mut t);
        t.advance(b"running");
        assert_eq!(last_command(&mut t).as_deref(), Some("ls"));
        assert_eq!(last_output(&mut t).as_deref(), Some("ls 0\r\nls 1"));
    }
}
