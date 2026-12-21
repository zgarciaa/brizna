//! Which absolute line each view row shows.
//!
//! The plain view is a window of `rows` consecutive lines that ends at the
//! screen's last row, moved up by the display offset, as a terminal draws
//! it. `Term::anchor_view` lays out another one (`ViewLayout`), as a
//! sequence of rows read bottom up:
//!
//! - `reserve` blank rows (the dock's rows beyond the live prompt's) on a
//!   view anchored at the bottom; on one anchored at the top, the rows the
//!   screen's lines leave free;
//! - the screen's rows from its last used one (the cursor's or the last
//!   with text, whichever is lower) up to its first, with `padding` blank
//!   rows below and above every finished block's card
//!   (`BlockList::card_rows`);
//! - at the bottom, blank rows up to the view's height when the rows below
//!   are shorter than the view (the screen's empty rows, drawn above it: a
//!   cleared screen stays blank above the prompt instead of showing older
//!   scrollback there);
//! - the scrollback, from its newest line up, padded the same way.
//!
//! The lines a shell wrote then sit on the pane's bottom (the editor's
//! dock) and new ones push them up, the way a chat stacks messages. The
//! display offset counts rows of that sequence from its bottom, so the
//! scroll moves evenly over padding; while it is scrolled back, the view
//! keeps its first line where it was as rows come and go below it. Each
//! layout fills a table of the view's rows, which every row ↔ line
//! conversion reads (blank rows show no line).

use super::State;
use crate::blocks::{BlockList, CardRows};
use crate::cell::trimmed_len;
use std::ops::ControlFlow;

/// How `Term::anchor_view` lays the view out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewLayout {
    /// Lines sit on the view's bottom (else they start at its top).
    pub bottom: bool,
    /// Blank rows kept below the last line, at the bottom.
    pub reserve: usize,
    /// Blank rows above and below every finished block's card.
    pub padding: usize,
}

impl ViewLayout {
    /// The plain view, as a terminal draws it.
    fn is_plain(&self) -> bool {
        !self.bottom && self.padding == 0
    }
}

/// The laid-out view: which line each row shows.
#[derive(Debug, Default)]
pub(super) struct ViewTable {
    /// The table is in use (a layout other than the plain one).
    on: bool,
    layout: ViewLayout,
    /// The line each view row shows, top to bottom, with `margin` rows
    /// out of view above and below (a card's edge just past the view's).
    pub(super) rows: Vec<Option<u64>>,
    pub(super) margin: usize,
    /// The previous layout's table, reused for the next one.
    spare: Vec<Option<u64>>,
    /// How far the view scrolls back, in rows.
    range: usize,
    /// The offset was set by a scroll since the last layout.
    pub(super) scrolled: bool,
    /// `layout_gen` when it was laid out.
    seen_gen: u64,
}

impl ViewTable {
    /// Back to the plain view until the next layout (resize, RIS).
    pub(super) fn reset(&mut self) {
        self.on = false;
    }

    /// The rows in view.
    pub(super) fn visible(&self) -> &[Option<u64>] {
        let m = self.margin.min(self.rows.len() / 2);
        &self.rows[m..self.rows.len() - m]
    }
}

impl State {
    /// The table is what the view shows.
    pub(super) fn laid_out(&self) -> bool {
        self.vt.on && !self.alt
    }

    /// The plain view's top line.
    fn plain_top(&self) -> u64 {
        self.top_line - self.view_offset() as u64
    }

    /// The absolute line at view row `row`, `None` on a blank row.
    pub(super) fn view_line(&self, row: usize) -> Option<u64> {
        if row >= self.lines {
            None
        } else if self.laid_out() {
            self.vt.visible().get(row).copied().flatten()
        } else {
            Some(self.plain_top() + row as u64)
        }
    }

    /// The view row of absolute line `line`, if it is in view.
    pub(super) fn view_row_in(&self, line: u64) -> Option<usize> {
        if self.laid_out() {
            self.vt.visible().iter().position(|&l| l == Some(line))
        } else {
            line.checked_sub(self.plain_top()).map(|r| r as usize).filter(|&r| r < self.lines)
        }
    }

    /// The lines in view: the first one and the one after the last.
    pub(super) fn view_lines(&self) -> (u64, u64) {
        if !self.laid_out() {
            let top = self.plain_top();
            return (top, top + self.lines as u64);
        }
        let mut lines = self.vt.visible().iter().flatten();
        match (lines.next(), lines.next_back()) {
            (Some(&a), Some(&b)) => (a, b + 1),
            (Some(&a), None) => (a, a + 1),
            _ => (self.top_line, self.top_line),
        }
    }

    /// The view row of absolute line `line`, counted on past the view's
    /// edges (negative above it) for a line out of view.
    pub(super) fn view_row_of(&self, line: u64) -> i64 {
        if !self.laid_out() {
            return line as i64 - self.plain_top() as i64;
        }
        // Exact in view and in the margins, counted on past them.
        let (table, m) = (&self.vt.rows, self.vt.margin as i64);
        let row = |t: usize| t as i64 - m;
        if let Some(t) = table.iter().position(|&l| l == Some(line)) {
            return row(t);
        }
        let first = table.iter().enumerate().find_map(|(t, l)| l.map(|l| (t, l)));
        let last = table.iter().enumerate().rev().find_map(|(t, l)| l.map(|l| (t, l)));
        match (first, last) {
            (Some((t, l)), _) if line < l => row(t) - (l - line) as i64,
            (_, Some((t, l))) if line > l => row(t) + (line - l) as i64,
            _ if line < self.top_line => -m - 1,
            _ => self.lines as i64 + m,
        }
    }

    /// The padding rows around each card in the view.
    pub(super) fn view_padding(&self) -> usize {
        if self.laid_out() { self.vt.layout.padding } else { 0 }
    }

    /// How far the view scrolls back, in rows.
    pub(super) fn max_offset(&self) -> usize {
        if self.laid_out() { self.vt.range } else { self.scrollback.len() }
    }

    /// The display offset that puts absolute line `line` at the view's top
    /// row, with the padding rows right above it, as far as the range
    /// allows.
    pub(super) fn offset_for_top(&self, line: u64) -> usize {
        if !self.laid_out() {
            return (self.top_line.saturating_sub(line) as usize).min(self.scrollback.len());
        }
        let layout = self.vt.layout;
        let top = match self.row_index(layout, self.head_len(layout), line) {
            Some((at, pad)) => at + pad,
            None if line >= self.top_line => return 0,
            None => usize::MAX,
        };
        top.saturating_add(1).saturating_sub(self.lines).min(self.vt.range)
    }

    /// Where line `line`'s row is in `layout`'s sequence (`head`: its
    /// `head_len`), and how many blank rows (up to the padding) come right
    /// above it; `None` for a line not in it. Visits the screen's lines
    /// for one of them, a few blocks for a scrollback line.
    fn row_index(&self, layout: ViewLayout, head: usize, line: u64) -> Option<(usize, usize)> {
        let (p, first) = (layout.padding, self.first_line());
        if line < first || line > self.bottom_line() {
            return None;
        }
        if line >= self.top_line {
            let (mut at, mut idx, mut pad) = (None, 0usize, 0);
            self.walk(layout, None, |l| {
                match (at, l) {
                    (None, Some(l)) if l == line => at = Some(idx),
                    (Some(_), None) if pad < p => pad += 1,
                    (Some(_), _) => return ControlFlow::Break(()),
                    _ => {}
                }
                idx += 1;
                ControlFlow::Continue(())
            });
            return at.map(|a| (a, pad));
        }
        if p == 0 {
            return Some((self.group_start(layout, head, line), 0));
        }
        // Above it: its own padding, else the one below the line above.
        let (below, above) = self.blocks.pads_at(line);
        let after = above || (line > first && self.blocks.pads_at(line - 1).0);
        Some((self.group_start(layout, head, line) + p * usize::from(below), p * usize::from(after)))
    }

    /// Where the rows of scrollback line `line` (its padding below it
    /// first) start in `layout`'s sequence: after the `head` rows and the
    /// lines from the screen's first up to it, with their padding.
    fn group_start(&self, layout: ViewLayout, head: usize, line: u64) -> usize {
        let pads = if layout.padding > 0 { self.blocks.pad_sides(line + 1, self.top_line) } else { 0 };
        head + (self.top_line - 1 - line) as usize + layout.padding * pads
    }

    /// The scrollback line whose rows hold `layout`'s sequence row `row`
    /// (one past the head: at least `head`), by a binary search.
    fn group_of(&self, layout: ViewLayout, head: usize, row: usize) -> u64 {
        let (mut lo, mut hi) = (self.first_line(), self.top_line - 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.group_start(layout, head, mid) <= row {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    }

    /// The screen's last used row: the cursor's or the last with text,
    /// whichever is lower.
    fn last_used_row(&self) -> usize {
        let scr = &self.screens[0];
        (self.cursor.row + 1..self.lines)
            .rev()
            .find(|&r| trimmed_len(&scr.rows[r].cells) > 0)
            .unwrap_or(self.cursor.row)
    }

    /// The screen's last used line.
    fn bottom_line(&self) -> u64 {
        self.top_line + self.last_used_row() as u64
    }

    /// The sequence's rows from its bottom up to the screen's first line
    /// (bounded by the screen): the reserve, the screen's lines with their
    /// padding, and the gap. The room the lines leave goes below them at the
    /// top, above them at the bottom.
    fn head(&self, layout: ViewLayout) -> (usize, usize, usize) {
        let (rows, p) = (self.lines, layout.padding);
        let bottom = self.bottom_line();
        let mut pads = Pads::new(&self.blocks, bottom, p);
        let screen: usize = (self.top_line..=bottom).rev().map(|l| 1 + p * pads.count(l)).sum();
        if layout.bottom {
            let reserve = layout.reserve.min(rows - 1);
            (reserve, screen, rows.saturating_sub(reserve + screen))
        } else {
            (rows.saturating_sub(screen), screen, 0)
        }
    }

    /// The head's rows (`head`).
    fn head_len(&self, layout: ViewLayout) -> usize {
        let (reserve, screen, gap) = self.head(layout);
        reserve + screen + gap
    }

    /// The sequence's length, without visiting the scrollback's lines: its
    /// padding is counted from the blocks (`BlockList::pad_sides`).
    fn sequence_len(&self, layout: ViewLayout) -> usize {
        let first = self.first_line();
        let older = (self.top_line - first) as usize;
        let pads = if layout.padding > 0 { self.blocks.pad_sides(first, self.top_line) } else { 0 };
        self.head_len(layout) + older + layout.padding * pads
    }

    /// Visits the rows of `layout`'s sequence from its bottom up (see the
    /// module docs) until `f` breaks; with `from = Some((line, skip))`,
    /// from scrollback line `line`'s rows on (`group_start`), less the
    /// first `skip` of them.
    fn walk(&self, layout: ViewLayout, from: Option<(u64, usize)>, mut f: impl FnMut(Option<u64>) -> ControlFlow<()>) {
        let mut skip = 0;
        macro_rules! emit {
            ($x:expr) => {
                if skip > 0 {
                    skip -= 1;
                } else if f($x).is_break() {
                    return;
                }
            };
        }
        let (p, first) = (layout.padding, self.first_line());
        let (mut line, gap) = match from {
            Some((line, s)) => {
                skip = s;
                (line, 0)
            }
            None => {
                let (reserve, _, gap) = self.head(layout);
                for _ in 0..reserve {
                    emit!(None);
                }
                (self.bottom_line(), gap)
            }
        };
        let mut pads = Pads::new(&self.blocks, line, p);
        loop {
            let (below, above) = pads.at(line);
            for _ in 0..p * below as usize {
                emit!(None);
            }
            emit!(Some(line));
            for _ in 0..p * above as usize {
                emit!(None);
            }
            if line == self.top_line {
                for _ in 0..gap {
                    emit!(None);
                }
            }
            if line <= first {
                return;
            }
            line -= 1;
        }
    }

    /// Scrolls the view to `offset` (in range). A laid-out view is laid out
    /// again at once, so what reads it next (another prompt jump before the
    /// frame) sees the new rows. Back at the bottom, the decoded cold pages
    /// are freed.
    pub(super) fn set_offset(&mut self, offset: usize) {
        if offset == self.display_offset {
            return;
        }
        self.display_offset = offset;
        self.full_damage = true;
        if self.laid_out() {
            self.vt.scrolled = true;
            let layout = self.vt.layout;
            self.lay_out_view(layout);
        }
        if self.display_offset == 0 {
            // The rows above the screen are in hot pages: the decoded cold
            // ones are of no use until the view goes back up.
            self.scrollback.release_cache();
        }
    }

    /// Lays the view out (`Term::anchor_view`): visits the screen's lines
    /// and the view's, and finds the scrollback's by a binary search, so
    /// its cost hardly grows with the scrollback or the offset.
    fn lay_out_view(&mut self, layout: ViewLayout) {
        let rows = self.lines;
        // While scrolled back (not by a scroll since the last layout), the
        // first line in view stays on its row.
        let keep = (self.vt.on
            && self.display_offset > 0
            && !self.vt.scrolled
            && self.vt.seen_gen == self.layout_gen
            && self.vt.visible().len() == rows)
            .then(|| self.vt.visible().iter().enumerate().find_map(|(r, l)| l.map(|l| (r, l))))
            .flatten();
        let head = self.head_len(layout);
        let kept = keep.and_then(|(_, line)| self.row_index(layout, head, line)).map(|(at, _)| at);
        let range = self.sequence_len(layout).saturating_sub(rows);
        let offset = match (keep, kept) {
            (Some((r, _)), Some(at)) => (at + r + 1).saturating_sub(rows),
            _ => self.display_offset,
        }
        .min(range);
        let mut table = std::mem::take(&mut self.vt.spare);
        table.clear();
        let m = layout.padding + 1;
        table.resize(rows + 2 * m, None);
        // Table index `t` holds sequence row `rows - 1 + m + offset - t`:
        // the walk starts at its lowest one (in the scrollback, at the line
        // whose rows hold it).
        let low = offset.saturating_sub(m);
        let (from, mut idx) = if low < head || self.top_line == self.first_line() {
            (None, 0)
        } else {
            let line = self.group_of(layout, head, low);
            (Some((line, low - self.group_start(layout, head, line))), low)
        };
        self.walk(layout, from, |l| {
            if let Some(t) = (rows - 1 + m + offset).checked_sub(idx) {
                if t < table.len() {
                    table[t] = l;
                }
                if t == 0 {
                    return ControlFlow::Break(());
                }
            }
            idx += 1;
            ControlFlow::Continue(())
        });
        let changed = !self.vt.on || table != self.vt.rows;
        self.vt.spare = std::mem::replace(&mut self.vt.rows, table);
        self.vt.on = true;
        self.vt.margin = m;
        self.vt.layout = layout;
        self.vt.range = range;
        self.vt.seen_gen = self.layout_gen;
        self.vt.scrolled = false;
        self.display_offset = offset;
        if changed {
            self.full_damage = true;
        }
    }
}

/// Which lines get padding rows, asked line by line from the bottom up:
/// the last row of a finished block's card (below it) and its first (above
/// it).
struct Pads<'a> {
    blocks: &'a BlockList,
    /// The blocks before this index start at or before the line asked.
    next: usize,
    card: Option<(usize, Option<CardRows>)>,
    on: bool,
}

impl<'a> Pads<'a> {
    fn new(blocks: &'a BlockList, bottom: u64, padding: usize) -> Self {
        let on = padding > 0;
        Self { blocks, next: if on { blocks.first_from(bottom + 1) } else { 0 }, card: None, on }
    }

    /// Padding below and above `line` (asked in descending order).
    fn at(&mut self, line: u64) -> (bool, bool) {
        if !self.on {
            return (false, false);
        }
        while self.next > 0 && self.blocks.get(self.next - 1).is_some_and(|b| b.first_row() > line) {
            self.next -= 1;
        }
        let Some(i) = self.next.checked_sub(1) else { return (false, false) };
        if self.card.map(|c| c.0) != Some(i) {
            self.card = Some((i, self.blocks.card_rows(i)));
        }
        let c = self.card.and_then(|c| c.1);
        (c.is_some_and(|c| c.last == line), c.is_some_and(|c| c.first == line))
    }

    /// How many sides of `line` are padded (asked in descending order).
    fn count(&mut self, line: u64) -> usize {
        let (below, above) = self.at(line);
        below as usize + above as usize
    }
}

impl super::Term {
    /// The absolute line at view row `row`, `None` on a blank row.
    pub fn view_line(&self, row: usize) -> Option<u64> {
        self.s.view_line(row)
    }

    /// The lines in view: the first one and the one after the last.
    pub fn view_lines(&self) -> (u64, u64) {
        self.s.view_lines()
    }

    /// The view row of absolute line `line`, counted on past the view's
    /// edges (negative above it) for a line out of view.
    pub fn view_row_of(&self, line: u64) -> i64 {
        self.s.view_row_of(line)
    }

    /// The padding rows around each card in the view.
    pub fn view_padding(&self) -> usize {
        self.s.view_padding()
    }

    /// How far the view scrolls back (`scroll_display`), in rows.
    pub fn scroll_range(&self) -> usize {
        self.s.max_offset()
    }

    /// The absolute line of the cursor's row (of the current screen).
    pub fn cursor_line(&self) -> u64 {
        self.s.top_line + self.s.cursor.row as u64
    }

    /// Lays the view out (see the module docs); the default layout is the
    /// plain one, as a terminal draws it, and so is any on the alternate
    /// screen. Called before each frame, it follows the screen's content
    /// and blocks: the view shows what the last call laid out, and a
    /// change damages every row.
    pub fn anchor_view(&mut self, layout: ViewLayout) {
        let s = &mut self.s;
        if layout.is_plain() || s.alt {
            if s.vt.on {
                s.vt.on = false;
                s.display_offset = s.display_offset.min(s.scrollback.len());
                s.full_damage = true;
            }
            s.vt.scrolled = false;
            return;
        }
        s.lay_out_view(layout);
    }
}

#[cfg(test)]
mod tests {
    use super::ViewLayout;
    use crate::term::{LinkHit, SearchHit, SelectionKind, Side, Term};
    use std::time::Duration;

    /// Every view row's text, top to bottom (a full redraw).
    fn rows(t: &mut Term) -> Vec<String> {
        t.mark_all_dirty();
        let mut out = vec![String::new(); t.lines()];
        t.for_each_dirty_row(|r, cells, _| {
            let text: String = cells.iter().map(|c| if c.ch() == '\0' { ' ' } else { c.ch() }).collect();
            out[r] = text.trim_end().to_string();
        });
        out
    }

    fn bottom(reserve: usize) -> ViewLayout {
        ViewLayout { bottom: true, reserve, padding: 0 }
    }

    fn padded(bottom: bool, padding: usize) -> ViewLayout {
        ViewLayout { bottom, reserve: 0, padding }
    }

    /// Scrolls by `delta` rows and lays the view out again, as a frame does.
    fn scroll(t: &mut Term, delta: isize, layout: ViewLayout) {
        t.scroll_display(delta);
        t.anchor_view(layout);
    }

    #[test]
    fn a_bottom_anchored_view_stacks_lines_above_the_bottom() {
        let mut t = Term::new(10, 6, 100);
        t.advance(b"a\r\nb\r\n$ ");
        t.anchor_view(bottom(0));
        // The cursor's row is the last one; the empty rows went above.
        assert_eq!(rows(&mut t), ["", "", "", "a", "b", "$"]);
        assert_eq!(t.cursor(), Some((5, 2)));
        assert_eq!((t.view_row(0), t.view_row(2), t.view_row(3)), (Some(3), Some(5), None));
        // A new line pushes them up, damaging every row.
        t.clear_damage();
        t.advance(b"c\r\n$ ");
        t.anchor_view(bottom(0));
        let mut dirty = 0;
        t.for_each_dirty_row(|_, _, _| dirty += 1);
        assert_eq!(dirty, 6);
        assert_eq!(rows(&mut t), ["", "", "a", "b", "$ c", "$"]);
        // Once the screen is full nothing moves: as the plain view.
        t.advance(b"1\r\n2\r\n3\r\n4\r\n$ ");
        t.anchor_view(bottom(0));
        assert_eq!((t.cursor(), t.scroll_range()), (Some((5, 2)), 2));
        // A cleared screen: the prompt on the bottom row.
        t.advance(b"\x1b[2J\x1b[Hx");
        t.anchor_view(bottom(0));
        assert_eq!(t.cursor(), Some((5, 1)));
        t.anchor_view(ViewLayout::default());
        assert_eq!(t.cursor(), Some((0, 1)));
    }

    #[test]
    fn text_below_the_cursor_and_the_reserve_stay_in_view() {
        let mut t = Term::new(10, 6, 0);
        // A list written below the line, the cursor back up on it.
        t.advance(b"$ ls\r\none\r\ntwo\x1b[1;5H");
        t.anchor_view(bottom(0));
        assert_eq!(rows(&mut t), ["", "", "", "$ ls", "one", "two"]);
        assert_eq!(t.cursor(), Some((3, 4)));
        // Two rows kept free below (a taller dock).
        t.anchor_view(bottom(2));
        assert_eq!(rows(&mut t), ["", "$ ls", "one", "two", "", ""]);
        // More than the room left: the lines go up past the top.
        t.anchor_view(bottom(9));
        assert_eq!(
            (rows(&mut t), t.scroll_range()),
            (vec!["two".to_string(), "".into(), "".into(), "".into(), "".into(), "".into()], 2)
        );
    }

    #[test]
    fn a_full_screen_is_lifted_over_the_reserve() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"1\r\n2\r\n3\r\n4\r\n5\r\n$ ");
        assert_eq!(t.scrollback_len(), 2);
        t.anchor_view(bottom(1));
        // The screen's first row went up; a blank row is kept at the bottom.
        assert_eq!(rows(&mut t), ["4", "5", "$", ""]);
        assert_eq!((t.cursor(), t.view_lines(), t.view_line(3)), (Some((2, 2)), (3, 6), None));
        // The lifted row is reached by scrolling back, then the scrollback.
        assert_eq!(t.scroll_range(), 3);
        scroll(&mut t, 1, bottom(1));
        assert_eq!(rows(&mut t), ["3", "4", "5", "$"]);
        scroll(&mut t, 10, bottom(1));
        assert_eq!((t.display_offset(), rows(&mut t)), (3, vec!["1".to_string(), "2".into(), "3".into(), "4".into()]));
        // A line is put at the top as far as the range allows.
        t.scroll_to_line(1);
        t.anchor_view(bottom(1));
        assert_eq!(rows(&mut t)[0], "2");
        t.scroll_to_line(4);
        t.anchor_view(bottom(1));
        assert_eq!((t.display_offset(), rows(&mut t)[0].as_str()), (0, "4"));
        // While scrolled back, a change below keeps the view on its lines.
        scroll(&mut t, 2, bottom(1));
        assert_eq!(rows(&mut t)[0], "2");
        t.anchor_view(bottom(0));
        assert_eq!((t.display_offset(), rows(&mut t)[0].as_str()), (1, "2"));
        t.anchor_view(bottom(1));
        assert_eq!((t.display_offset(), rows(&mut t)[0].as_str()), (2, "2"));
        // Back to the plain view: the offset fits the scrollback.
        scroll(&mut t, 10, bottom(1));
        t.anchor_view(ViewLayout::default());
        assert_eq!((t.display_offset(), t.scroll_range()), (2, 2));
        assert_eq!(rows(&mut t), ["1", "2", "3", "4"]);
    }

    #[test]
    fn a_selection_dragged_into_the_rows_below_ends_at_the_screen() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"1\r\n2\r\n3\r\nab");
        t.anchor_view(bottom(1));
        assert_eq!(rows(&mut t), ["2", "3", "ab", ""]);
        t.start_selection(1, 0, Side::Left, SelectionKind::Simple);
        t.extend_selection(3, 5, Side::Right);
        assert_eq!(t.selection_text().as_deref(), Some("3\r\nab"));
    }

    #[test]
    fn a_cleared_screen_stays_blank_above_and_the_scrollback_beyond() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        assert_eq!(t.scrollback_len(), 2);
        // Ctrl+L: the screen is erased, the scrollback kept.
        t.advance(b"\x1b[H\x1b[2J$ ");
        t.anchor_view(bottom(0));
        assert_eq!(rows(&mut t), ["", "", "", "$"]);
        assert_eq!((t.view_lines(), t.view_line(0), t.view_line(3)), ((2, 3), None, Some(2)));
        // Scrolling back shows the scrollback above the blank rows.
        scroll(&mut t, 1, bottom(0));
        assert_eq!(rows(&mut t), ["2", "", "", ""]);
        assert_eq!((t.cursor(), t.view_row(1), t.view_row(2)), (None, Some(0), None));
        scroll(&mut t, 10, bottom(0));
        assert_eq!(t.display_offset(), 2);
        assert_eq!(rows(&mut t), ["1", "2", "", ""]);
        assert_eq!((t.view_lines(), t.view_row(2)), ((0, 2), None));
        // Rows and lines map back and forth.
        scroll(&mut t, -1, bottom(0));
        for row in 0..4 {
            if let Some(line) = t.view_line(row) {
                assert_eq!(t.view_row(line), Some(row));
            }
        }
        assert_eq!(t.view_line(1), None);
    }

    #[test]
    fn the_alternate_screen_is_never_laid_out() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"$ vim");
        t.anchor_view(bottom(0));
        assert_eq!(t.cursor(), Some((3, 5)));
        t.advance(b"\x1b[?1049h\x1b[Hfull");
        assert_eq!(t.cursor(), Some((0, 4)));
        t.anchor_view(bottom(0));
        assert_eq!(rows(&mut t), ["full", "", "", ""]);
        t.advance(b"\x1b[?1049l");
        t.anchor_view(bottom(0));
        assert_eq!(rows(&mut t), ["", "", "", "$ vim"]);
    }

    #[test]
    fn a_resize_waits_for_the_next_layout() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"$ ");
        t.anchor_view(bottom(0));
        t.resize(10, 6);
        assert_eq!(t.cursor(), Some((0, 2)));
        t.anchor_view(bottom(0));
        assert_eq!(t.cursor(), Some((5, 2)));
    }

    #[test]
    fn selection_search_and_links_use_the_laid_out_rows() {
        let mut t = Term::new(30, 6, 100);
        t.advance(b"see http://x.io now\r\n$ ");
        t.anchor_view(bottom(0));
        // Row 4 shows line 0.
        t.start_selection(4, 0, Side::Left, SelectionKind::Line);
        assert_eq!(t.selection_text().as_deref(), Some("see http://x.io now"));
        let sel = t.selection_view().unwrap();
        assert_eq!((sel.cols(3), sel.cols(4).is_some(), sel.cols(5)), (None, true, None));
        // From a blank row: the start of the next line below.
        t.start_selection(1, 7, Side::Left, SelectionKind::Simple);
        t.extend_selection(4, 2, Side::Right);
        assert_eq!(t.selection_text().as_deref(), Some("see"));
        t.clear_selection();
        let mut hit = LinkHit::default();
        assert!(t.link_at(4, 6, &mut hit));
        assert_eq!((hit.uri.as_str(), hit.spans[0].row), ("http://x.io", 4));
        assert!(!t.link_at(0, 6, &mut hit));
        t.search_start("now", false);
        while t.search_pending() {
            t.search_step(Duration::from_millis(100));
        }
        let mut hits = Vec::new();
        t.search_hits(&mut hits);
        assert_eq!(hits, [SearchHit { row: 4, start: 16, end: 19, current: true }]);
    }

    const A: &str = "\x1b]133;A\x07";
    const B: &str = "\x1b]133;B\x07";

    /// A finished block: `$ cmd`, `lines` lines of output, exit 0.
    fn command(t: &mut Term, cmd: &str, lines: usize) {
        t.advance(format!("{A}$ {B}{cmd}\r\n\x1b]133;C\x07").as_bytes());
        for i in 0..lines {
            t.advance(format!("{cmd} {i}\r\n").as_bytes());
        }
        t.advance(b"\x1b]133;D;0\x07");
    }

    fn prompt(t: &mut Term) {
        t.advance(format!("{A}$ {B}").as_bytes());
    }

    #[test]
    fn padding_rows_go_around_every_card() {
        let mut t = Term::new(20, 10, 100);
        command(&mut t, "a", 1);
        command(&mut t, "b", 0);
        prompt(&mut t);
        t.anchor_view(padded(true, 1));
        // A blank row above each header and below each card's last row;
        // none around the live prompt (no card yet).
        assert_eq!(rows(&mut t), ["", "", "", "$ a", "a 0", "", "", "$ b", "", "$"]);
        assert_eq!((t.view_padding(), t.view_row(0), t.cursor()), (1, Some(3), Some((9, 2))));
        // Without padding, as before.
        t.anchor_view(bottom(0));
        assert_eq!(rows(&mut t), ["", "", "", "", "", "", "$ a", "a 0", "$ b", "$"]);
        // At the top: the lines start on the first row, the room left below.
        t.anchor_view(padded(false, 1));
        assert_eq!(rows(&mut t), ["", "$ a", "a 0", "", "", "$ b", "", "$", "", ""]);
    }

    #[test]
    fn the_scroll_counts_padding_rows() {
        let mut t = Term::new(20, 6, 100);
        command(&mut t, "a", 1);
        command(&mut t, "b", 0);
        prompt(&mut t);
        let lay = padded(true, 1);
        t.anchor_view(lay);
        // 4 lines and 4 padding rows: 2 rows past the top.
        assert_eq!(rows(&mut t), ["a 0", "", "", "$ b", "", "$"]);
        assert_eq!(t.scroll_range(), 2);
        scroll(&mut t, 1, lay);
        assert_eq!(rows(&mut t), ["$ a", "a 0", "", "", "$ b", ""]);
        // A line just out of view keeps its exact row (past the padding).
        assert_eq!((t.view_row_of(3), t.view_row(3)), (6, None));
        // A prompt jump puts the header at the top with its padding above,
        // seen before the next layout.
        t.scroll_to_line(0);
        assert_eq!((t.view_top_line(), t.view_row(0)), (0, Some(1)));
        t.anchor_view(lay);
        assert_eq!(
            (t.display_offset(), rows(&mut t)),
            (2, vec!["".to_string(), "$ a".into(), "a 0".into(), "".into(), "".into(), "$ b".into()])
        );
        // A padding row selects from the next line.
        t.start_selection(3, 4, Side::Left, SelectionKind::Simple);
        t.extend_selection(5, 2, Side::Right);
        assert_eq!(t.selection_text().as_deref(), Some("$ b"));
        t.clear_selection();
        // While scrolled back, a block finishing below keeps the view where
        // it was.
        scroll(&mut t, -1, lay);
        assert_eq!(rows(&mut t)[0], "$ a");
        t.advance(b"c\r\n\x1b]133;C\x07c 0\r\n\x1b]133;D;0\x07");
        prompt(&mut t);
        t.anchor_view(lay);
        assert_eq!((t.display_offset(), rows(&mut t)[0].as_str()), (5, "$ a"));
        // Back at the bottom: the new card and the prompt.
        t.scroll_to_bottom();
        t.anchor_view(lay);
        assert_eq!(rows(&mut t), ["", "", "$ c", "c 0", "", "$"]);
    }

    /// The sequence's length by walking every row of it.
    fn walked_len(t: &Term, layout: ViewLayout) -> usize {
        walked(t, layout).len()
    }

    fn walked(t: &Term, layout: ViewLayout) -> Vec<Option<u64>> {
        let mut rows = Vec::new();
        t.s.walk(layout, None, |l| {
            rows.push(l);
            std::ops::ControlFlow::Continue(())
        });
        rows
    }

    /// Every line's row and every row's line found without the full walk
    /// are the walk's.
    fn check_search(t: &Term, layout: ViewLayout) {
        let (s, full) = (&t.s, walked(t, layout));
        let head = s.head_len(layout);
        for line in s.first_line()..=s.bottom_line() {
            let at = full.iter().position(|&l| l == Some(line));
            assert_eq!(s.row_index(layout, head, line).map(|r| r.0), at, "line {line} {layout:?}");
        }
        for (row, &want) in full.iter().enumerate().skip(head) {
            let line = s.group_of(layout, head, row);
            let mut got = None;
            s.walk(layout, Some((line, row - s.group_start(layout, head, line))), |l| {
                got = Some(l);
                std::ops::ControlFlow::Break(())
            });
            assert_eq!(got, Some(want), "row {row} {layout:?}");
        }
    }

    #[test]
    fn the_length_counted_from_the_blocks_is_the_walked_one() {
        // A scrollback of 40 lines: the oldest block partly evicted.
        let mut t = Term::new(20, 6, 40);
        for (i, n) in [45, 0, 2, 1, 0].into_iter().enumerate() {
            command(&mut t, &format!("c{i}"), n);
        }
        // Two blocks starting on one row (one-line output, no newline):
        // the first has no card of its own.
        t.advance(format!("{A}$ {B}x\x1b]133;C\x07\x1b]133;D;0\x07{A}$ {B}y\r\n\x1b]133;C\x07").as_bytes());
        t.advance(b"y 0\r\n\x1b]133;D;1\x07");
        for i in 0..3 {
            command(&mut t, &format!("d{i}"), i % 3);
        }
        prompt(&mut t);
        assert!(t.blocks().get(0).unwrap().first_row() < t.s.first_line(), "the oldest block is cut");
        for layout in [padded(true, 1), padded(false, 1), padded(true, 0), ViewLayout { reserve: 3, ..padded(true, 1) }]
        {
            assert_eq!(t.s.sequence_len(layout), walked_len(&t, layout), "{layout:?}");
            check_search(&t, layout);
        }
        // A block more (the count of padded cards is counted again).
        command(&mut t, "e", 1);
        prompt(&mut t);
        assert_eq!(t.s.sequence_len(padded(true, 1)), walked_len(&t, padded(true, 1)));
        // Also with the screen cleared.
        t.advance(b"\x1b[2J\x1b[H$ ");
        assert_eq!(t.s.sequence_len(padded(true, 1)), walked_len(&t, padded(true, 1)));
    }
}
