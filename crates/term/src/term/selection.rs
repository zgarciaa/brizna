//! Text selection.
//!
//! Endpoints are kept in *absolute lines*: line `n` is the `n`-th row that
//! ever reached the top of the primary screen, so scrollback row `i` is
//! line `top_line - scrollback.len() + i` and screen row `r` is
//! `top_line + r`. Output that scrolls rows into the scrollback moves
//! `top_line`, not the selection, so it stays on the same text. It is
//! dropped when its first line is evicted, when the active screen changes,
//! on resize (rows are laid out again), on ED 2/3 and on RIS.
//!
//! The selected cells are resolved once per change (word and line
//! boundaries need the cells) and kept as an inclusive range, so drawing
//! only maps it to the view.

use super::{State, Term};
use crate::blocks::LinePos;
use crate::cell::Cell;
use crate::tables::Tables;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionKind {
    /// Cell by cell, following the text flow.
    Simple,
    /// Whole words (double click).
    Word,
    /// Whole logical lines (triple click).
    Line,
    /// A rectangle of columns (Alt + drag).
    Block,
}

/// Half of the cell under the pointer: a simple selection includes a cell
/// once the pointer crosses its middle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Point {
    line: u64,
    col: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Selection {
    anchor: (Point, Side),
    head: (Point, Side),
    kind: SelectionKind,
    /// Selected cells (inclusive, `start <= end`); `None` while empty.
    range: Option<(Point, Point)>,
}

/// The selection mapped to the view, for drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionView {
    /// First and last selected (row, col) of the view, inclusive.
    start: (usize, usize),
    end: (usize, usize),
    block: bool,
    cols: usize,
}

impl SelectionView {
    /// Selected columns of view row `row` (inclusive), if any.
    pub fn cols(&self, row: usize) -> Option<(usize, usize)> {
        if row < self.start.0 || row > self.end.0 {
            return None;
        }
        if self.block {
            return Some((self.start.1, self.end.1));
        }
        let a = if row == self.start.0 { self.start.1 } else { 0 };
        let b = if row == self.end.0 { self.end.1 } else { self.cols - 1 };
        (a <= b).then_some((a, b))
    }
}

/// Chars that end a word for double-click selection, besides blanks.
/// `:`, `\`, `/`, `.` and `-` are word chars so Windows paths and URLs
/// select whole.
pub const WORD_SEPARATORS: &str = ",;│`|\"'()[]{}<>";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Blank,
    Word,
    /// A separator selects only itself.
    Separator,
    /// The pad a wrapped wide char leaves in the last column: joins any
    /// word it sits in.
    Pad,
}

fn class_of(cell: Cell) -> Class {
    if cell.is_grapheme() {
        return Class::Word;
    }
    match cell.ch() {
        ' ' | '\t' | '\u{a0}' => Class::Blank,
        c if WORD_SEPARATORS.contains(c) => Class::Separator,
        _ => Class::Word,
    }
}

fn class_at(cells: &[Cell], col: usize) -> Class {
    match cells.get(col) {
        None => Class::Blank,
        Some(c) if c.is_spacer() => match col.checked_sub(1).map(|i| cells[i]) {
            Some(left) if left.is_wide() => class_of(left),
            _ => Class::Pad,
        },
        Some(&c) => class_of(c),
    }
}

impl State {
    /// First line that can be selected: the oldest scrollback row, or the
    /// top of the alternate screen (it has no scrollback).
    pub(super) fn first_line(&self) -> u64 {
        if self.alt { self.top_line } else { self.top_line - self.scrollback.len() as u64 }
    }

    pub(super) fn last_line(&self) -> u64 {
        self.top_line + self.lines as u64 - 1
    }

    /// The first line in view (`view_lines`).
    pub(super) fn view_top(&self) -> u64 {
        self.view_lines().0
    }

    /// Cells of `line`, the tables that resolve them and whether the line
    /// continues on the next row. Scrollback rows may be shorter than
    /// `cols` (the rest is empty).
    pub(super) fn line(&mut self, line: u64) -> Option<(&[Cell], Tables<'_>, bool)> {
        if line < self.first_line() || line > self.last_line() {
            return None;
        }
        if line < self.top_line {
            let idx = (line - (self.top_line - self.scrollback.len() as u64)) as usize;
            return self.scrollback.row_wrapped(idx);
        }
        let row = &self.screens[self.alt as usize].rows[(line - self.top_line) as usize];
        Some((&row.cells, Tables::new(&self.styles, &self.graphemes, &self.links), row.wrapped))
    }

    fn wrapped(&mut self, line: u64) -> bool {
        self.line(line).is_some_and(|(_, _, w)| w)
    }

    fn class(&mut self, p: Point) -> Class {
        self.line(p.line).map_or(Class::Blank, |(cells, _, _)| class_at(cells, p.col))
    }

    fn cell(&mut self, p: Point) -> Cell {
        self.line(p.line).and_then(|(cells, _, _)| cells.get(p.col).copied()).unwrap_or(Cell::EMPTY)
    }

    /// The cell before `p` in the text flow (across soft wraps).
    fn prev(&mut self, p: Point) -> Option<Point> {
        if p.col > 0 {
            Some(Point { col: p.col - 1, ..p })
        } else if p.line > self.first_line() && self.wrapped(p.line - 1) {
            Some(Point { line: p.line - 1, col: self.cols - 1 })
        } else {
            None
        }
    }

    /// The cell after `p` in the text flow (across soft wraps).
    fn next(&mut self, p: Point) -> Option<Point> {
        if p.col + 1 < self.cols {
            Some(Point { col: p.col + 1, ..p })
        } else if p.line < self.last_line() && self.wrapped(p.line) {
            Some(Point { line: p.line + 1, col: 0 })
        } else {
            None
        }
    }

    fn word_bound(&mut self, p: Point, forward: bool) -> Point {
        let class = match self.class(p) {
            Class::Pad => Class::Word,
            c => c,
        };
        let mut cur = p;
        if class != Class::Separator {
            while let Some(n) = if forward { self.next(cur) } else { self.prev(cur) } {
                match self.class(n) {
                    c if c == class || c == Class::Pad => cur = n,
                    _ => break,
                }
            }
        }
        cur
    }

    fn line_bound(&mut self, line: u64, forward: bool) -> u64 {
        let mut l = line;
        if forward {
            while l < self.last_line() && self.wrapped(l) {
                l += 1;
            }
        } else {
            while l > self.first_line() && self.wrapped(l - 1) {
                l -= 1;
            }
        }
        l
    }

    /// Selected cells for the given endpoints.
    fn resolve(&mut self, anchor: (Point, Side), head: (Point, Side), kind: SelectionKind) -> Option<(Point, Point)> {
        let (lo, hi) = if head < anchor { (head, anchor) } else { (anchor, head) };
        let cols = self.cols;
        let (mut start, mut end) = match kind {
            SelectionKind::Simple => {
                if lo == hi {
                    return None;
                }
                // A cell counts once the pointer is past its middle.
                let start = match lo.1 {
                    Side::Left => lo.0,
                    Side::Right if lo.0.col + 1 < cols => Point { col: lo.0.col + 1, ..lo.0 },
                    Side::Right => Point { line: lo.0.line + 1, col: 0 },
                };
                let end = match hi.1 {
                    Side::Right => hi.0,
                    Side::Left if hi.0.col > 0 => Point { col: hi.0.col - 1, ..hi.0 },
                    Side::Left => Point { line: hi.0.line.checked_sub(1)?, col: cols - 1 },
                };
                if start > end {
                    return None;
                }
                (start, end)
            }
            SelectionKind::Word => (self.word_bound(lo.0, false), self.word_bound(hi.0, true)),
            SelectionKind::Line => (
                Point { line: self.line_bound(lo.0.line, false), col: 0 },
                Point { line: self.line_bound(hi.0.line, true), col: cols - 1 },
            ),
            SelectionKind::Block => {
                if lo == hi {
                    return None;
                }
                let (a, b) = (lo.0.col.min(hi.0.col), lo.0.col.max(hi.0.col));
                return Some((Point { line: lo.0.line, col: a }, Point { line: hi.0.line, col: b }));
            }
        };
        // Never cut a wide char in half.
        if start.col > 0 && self.cell(start).is_spacer() && self.cell(Point { col: start.col - 1, ..start }).is_wide() {
            start.col -= 1;
        }
        if end.col + 1 < cols && self.cell(end).is_wide() {
            end.col += 1;
        }
        Some((start, end))
    }

    fn set_selection(&mut self, sel: Option<Selection>) {
        let old = self.selection.and_then(|s| s.range);
        let new = sel.and_then(|s| s.range);
        self.selection = sel;
        if old != new {
            self.full_damage = true;
        }
    }

    pub(super) fn drop_selection(&mut self) {
        self.set_selection(None);
    }

    /// Drops the selection if part of it left the scrollback. Called after
    /// rows were pushed into it (they may have evicted the oldest ones).
    pub(super) fn check_selection(&mut self) {
        let Some(sel) = self.selection else { return };
        // The screen rows moved up a line under the selection.
        self.full_damage = true;
        let first = self.first_line();
        let low = sel.range.map_or(u64::MAX, |r| r.0.line);
        if sel.anchor.0.line < first || sel.head.0.line < first || low < first {
            self.drop_selection();
        }
    }

    /// The point at view cell (`row`, `col`); a blank row of a laid-out
    /// view (`view.rs`) is the start of the next line below it, or the end
    /// of the last line above it when none is below.
    fn point(&self, row: usize, col: usize) -> Point {
        let row = row.min(self.lines - 1);
        if let Some(line) = self.view_line(row) {
            return Point { line, col: col.min(self.cols - 1) };
        }
        if let Some(line) = (row + 1..self.lines).find_map(|r| self.view_line(r)) {
            return Point { line, col: 0 };
        }
        match (0..row).rev().find_map(|r| self.view_line(r)) {
            Some(line) => Point { line, col: self.cols - 1 },
            None => Point { line: self.top_line, col: 0 },
        }
    }

    fn selection_text(&mut self, (start, end): (Point, Point), block: bool) -> String {
        let cols = self.cols;
        let mut out = String::new();
        // Start of the current logical line in `out` (for trimming).
        let mut line_start = 0;
        for line in start.line..=end.line {
            let (c0, c1) = if block {
                (start.col, end.col)
            } else {
                (if line == start.line { start.col } else { 0 }, if line == end.line { end.col } else { cols - 1 })
            };
            let wrapped = match self.line(line) {
                Some((cells, tables, wrapped)) => {
                    // Cells past a scrollback row's end are empty.
                    for &c in cells.iter().take(c1 + 1).skip(c0) {
                        tables.push_text(c, &mut out);
                    }
                    wrapped
                }
                None => false,
            };
            let joins = !block && wrapped && line != end.line && c1 == cols - 1;
            if !joins {
                let kept = out[line_start..].trim_end_matches(' ').len();
                out.truncate(line_start + kept);
                if line != end.line {
                    out.push_str("\r\n");
                }
                line_start = out.len();
            }
        }
        out
    }
}

impl Term {
    /// Starts a selection at view cell (`row`, `col`); a simple or block
    /// one is empty until the pointer moves. Replaces any previous one.
    pub fn start_selection(&mut self, row: usize, col: usize, side: Side, kind: SelectionKind) {
        let s = &mut self.s;
        let p = (s.point(row, col), side);
        let range = s.resolve(p, p, kind);
        s.set_selection(Some(Selection { anchor: p, head: p, kind, range }));
    }

    /// Moves the selection's moving end to view cell (`row`, `col`).
    /// Returns whether the selected cells changed.
    pub fn extend_selection(&mut self, row: usize, col: usize, side: Side) -> bool {
        let s = &mut self.s;
        let Some(sel) = s.selection else { return false };
        let head = (s.point(row, col), side);
        if head == sel.head {
            return false;
        }
        let old = sel.range;
        let range = s.resolve(sel.anchor, head, sel.kind);
        s.set_selection(Some(Selection { head, range, ..sel }));
        old != range
    }

    pub fn clear_selection(&mut self) {
        self.s.drop_selection();
    }

    /// Some cells are selected.
    pub fn has_selection(&self) -> bool {
        self.s.selection.is_some_and(|s| s.range.is_some())
    }

    /// The selection clipped to the view, if any of it is visible.
    pub fn selection_view(&self) -> Option<SelectionView> {
        let s = &self.s;
        let sel = s.selection?;
        let (start, end) = sel.range?;
        let block = sel.kind == SelectionKind::Block;
        let (top, bottom) = s.view_lines();
        if end.line < top || start.line >= bottom {
            return None;
        }
        let start = if start.line < top {
            (0, if block { start.col } else { 0 })
        } else {
            (s.view_row_of(start.line) as usize, start.col)
        };
        let end = if end.line >= bottom {
            (s.lines - 1, if block { end.col } else { s.cols - 1 })
        } else {
            (s.view_row_of(end.line) as usize, end.col)
        };
        Some(SelectionView { start, end, block, cols: s.cols })
    }

    /// Selected text: soft-wrapped rows are joined, trailing blanks
    /// trimmed, grapheme clusters expanded, lines separated by `\r\n`.
    pub fn selection_text(&mut self) -> Option<String> {
        let sel = self.s.selection?;
        let range = sel.range?;
        Some(self.s.selection_text(range, sel.kind == SelectionKind::Block))
    }

    /// The first absolute line in view (see the module docs): the top
    /// row's, or below the blank rows of a bottom-anchored view
    /// (`Term::view_lines`). On the alternate screen, the top of that screen.
    pub fn view_top_line(&self) -> u64 {
        self.s.view_top()
    }

    /// The oldest absolute line still held: the first scrollback row (the
    /// top of the alternate screen while it is active).
    pub fn first_line(&self) -> u64 {
        self.s.first_line()
    }

    /// Scrolls the view so absolute line `line` is its top row, as far as
    /// the scrollback allows (a line on the screen's last page leaves the
    /// view at the bottom). Ignored on the alternate screen.
    pub fn scroll_to_line(&mut self, line: u64) {
        let s = &self.s;
        if s.alt {
            return;
        }
        let offset = s.offset_for_top(line) as isize;
        self.scroll_display(offset - s.display_offset as isize);
    }

    /// The cells of absolute line `line` of the primary screen or the
    /// scrollback (decoding a cold page if needed), with the tables that
    /// resolve them. Scrollback rows may be shorter than `cols`. `None` on
    /// the alternate screen and for lines not held.
    pub fn line_cells(&mut self, line: u64) -> Option<(&[Cell], Tables<'_>)> {
        if self.s.alt {
            return None;
        }
        self.s.line(line).map(|(cells, tables, _)| (cells, tables))
    }

    /// Selects whole absolute lines `first..=last` of the primary screen
    /// and the scrollback (a `Line` selection, as a triple click makes),
    /// clamped to the lines still held. Ignored on the alternate screen.
    pub fn select_lines(&mut self, first: u64, last: u64) {
        let s = &mut self.s;
        if s.alt {
            return;
        }
        let (lo, hi) = (s.first_line(), s.last_line());
        let (first, last) = (first.clamp(lo, hi), last.clamp(lo, hi));
        let anchor = (Point { line: first.min(last), col: 0 }, Side::Left);
        let head = (Point { line: first.max(last), col: s.cols - 1 }, Side::Right);
        let range = s.resolve(anchor, head, SelectionKind::Line);
        s.set_selection(Some(Selection { anchor, head, kind: SelectionKind::Line, range }));
    }

    /// The first and last absolute lines of a `Line` selection.
    pub fn selected_lines(&self) -> Option<(u64, u64)> {
        let sel = self.s.selection.filter(|s| s.kind == SelectionKind::Line)?;
        sel.range.map(|(a, b)| (a.line, b.line))
    }

    /// The text from `start` up to `end` (exclusive) on the primary screen
    /// and the scrollback, as a selection copies it: soft-wrapped rows
    /// joined, trailing blanks trimmed, lines separated by `\r\n`. Empty
    /// when the range is empty, on the alternate screen, or evicted.
    pub fn text_between(&mut self, start: LinePos, end: LinePos) -> String {
        let s = &mut self.s;
        if s.alt || end <= start {
            return String::new();
        }
        let cols = s.cols;
        let start = Point { line: start.line.max(s.first_line()), col: (start.col as usize).min(cols - 1) };
        // The last cell before `end`: the previous row's last column when
        // `end` is at a row's start.
        let end = match end.col as usize {
            0 => match end.line.checked_sub(1) {
                Some(line) => Point { line, col: cols - 1 },
                None => return String::new(),
            },
            c => Point { line: end.line, col: (c - 1).min(cols - 1) },
        };
        let end = Point { line: end.line.min(s.last_line()), ..end };
        if end < start {
            return String::new();
        }
        s.selection_text((start, end), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(cols: usize, lines: usize, text: &str) -> Term {
        let mut t = Term::new(cols, lines, 100);
        t.advance(text.as_bytes());
        t
    }

    fn select(
        t: &mut Term,
        from: (usize, usize, Side),
        to: (usize, usize, Side),
        kind: SelectionKind,
    ) -> Option<String> {
        t.start_selection(from.0, from.1, from.2, kind);
        t.extend_selection(to.0, to.1, to.2);
        t.selection_text()
    }

    use SelectionKind::*;
    use Side::{Left as L, Right as R};

    #[test]
    fn click_without_drag_selects_nothing() {
        let mut t = term(10, 3, "hello");
        t.start_selection(0, 1, L, Simple);
        assert!(!t.has_selection());
        assert_eq!(t.selection_text(), None);
        assert_eq!(t.selection_view(), None);
    }

    #[test]
    fn simple_selection_uses_cell_halves() {
        let mut t = term(10, 3, "hello");
        assert_eq!(select(&mut t, (0, 1, L), (0, 3, R), Simple).as_deref(), Some("ell"));
        assert_eq!(select(&mut t, (0, 1, R), (0, 3, L), Simple).as_deref(), Some("l"));
        // Same cell, both halves.
        assert_eq!(select(&mut t, (0, 4, L), (0, 4, R), Simple).as_deref(), Some("o"));
        assert_eq!(select(&mut t, (0, 1, R), (0, 2, L), Simple), None);
        // Backwards.
        assert_eq!(select(&mut t, (0, 3, R), (0, 1, L), Simple).as_deref(), Some("ell"));
    }

    #[test]
    fn copy_trims_lines_and_uses_crlf() {
        let mut t = term(10, 3, "ab   \r\ncd\r\nef");
        let text = select(&mut t, (0, 0, L), (2, 9, R), Simple);
        assert_eq!(text.as_deref(), Some("ab\r\ncd\r\nef"));
    }

    #[test]
    fn soft_wrapped_rows_are_joined() {
        let mut t = term(4, 3, "abcdefg\r\nxy");
        assert_eq!(select(&mut t, (0, 1, L), (2, 3, R), Simple).as_deref(), Some("bcdefg\r\nxy"));
        // A selection that stops before the row's end does not join.
        assert_eq!(select(&mut t, (0, 0, L), (1, 1, R), Simple).as_deref(), Some("abcdef"));
        assert_eq!(select(&mut t, (0, 0, L), (0, 2, R), Simple).as_deref(), Some("abc"));
    }

    #[test]
    fn wide_chars_are_never_cut() {
        let mut t = term(10, 2, "a日本b");
        // Starting on the right half of 日 takes the whole char.
        assert_eq!(select(&mut t, (0, 2, L), (0, 3, R), Simple).as_deref(), Some("日本"));
        // Ending past the middle of 本's left half too.
        assert_eq!(select(&mut t, (0, 0, L), (0, 3, R), Simple).as_deref(), Some("a日本"));
        assert_eq!(select(&mut t, (0, 0, L), (0, 3, L), Simple).as_deref(), Some("a日"));
    }

    #[test]
    fn graphemes_are_expanded() {
        let mut t = term(10, 2, "e\u{301}x");
        assert_eq!(select(&mut t, (0, 0, L), (0, 1, R), Simple).as_deref(), Some("e\u{301}x"));
    }

    #[test]
    fn word_selection() {
        let mut t = term(40, 2, "cd C:\\Users\\me (\"quoted\")  end");
        t.start_selection(0, 6, L, Word);
        assert_eq!(t.selection_text().as_deref(), Some("C:\\Users\\me"));
        t.start_selection(0, 18, R, Word);
        assert_eq!(t.selection_text().as_deref(), Some("quoted"));
        // A separator selects only itself, a blank run selects the run.
        t.start_selection(0, 15, L, Word);
        assert_eq!(t.selection_text().as_deref(), Some("("));
        t.start_selection(0, 25, L, Word);
        assert!(t.has_selection());
        assert_eq!(t.selection_view().and_then(|v| v.cols(0)), Some((25, 26)));
        // Dragging extends by whole words.
        t.start_selection(0, 1, L, Word);
        t.extend_selection(0, 8, L);
        assert_eq!(t.selection_text().as_deref(), Some("cd C:\\Users\\me"));
    }

    #[test]
    fn word_selection_crosses_soft_wraps() {
        let mut t = term(5, 3, "ab cdefgh ij");
        t.start_selection(1, 1, L, Word);
        assert_eq!(t.selection_text().as_deref(), Some("cdefgh"));
    }

    #[test]
    fn word_selection_spans_a_wrapped_wide_char_pad() {
        let mut t = term(4, 3, "a日本");
        // Row 0 = a 日 pad, row 1 = 本.
        assert!(t.s.screens[0].rows[0].cells[3].is_spacer());
        t.start_selection(1, 0, L, Word);
        assert_eq!(t.selection_text().as_deref(), Some("a日本"));
    }

    #[test]
    fn line_selection_takes_the_logical_line() {
        let mut t = term(4, 4, "x\r\nabcdefg\r\ny");
        t.start_selection(2, 0, L, Line);
        assert_eq!(t.selection_text().as_deref(), Some("abcdefg"));
        t.extend_selection(3, 0, L);
        assert_eq!(t.selection_text().as_deref(), Some("abcdefg\r\ny"));
    }

    #[test]
    fn block_selection() {
        let mut t = term(10, 3, "abcdef\r\nghijkl\r\nmn");
        let text = select(&mut t, (0, 1, L), (2, 3, R), Block);
        assert_eq!(text.as_deref(), Some("bcd\r\nhij\r\nn"));
        let v = t.selection_view().unwrap();
        assert_eq!((v.cols(0), v.cols(2)), (Some((1, 3)), Some((1, 3))));
    }

    #[test]
    fn selection_follows_its_text_into_the_scrollback() {
        let mut t = term(10, 3, "one\r\ntwo\r\nthree");
        select(&mut t, (1, 0, L), (1, 2, R), Simple);
        t.advance(b"\r\nfour\r\nfive");
        assert_eq!(t.selection_text().as_deref(), Some("two"));
        // `two` is now the newest scrollback row, above the view.
        assert_eq!(t.selection_view(), None);
        t.scroll_display(1);
        assert_eq!(t.selection_view().and_then(|v| v.cols(0)), Some((0, 2)));
    }

    #[test]
    fn wrapped_line_in_the_scrollback_is_joined() {
        let mut t = term(4, 3, "abcdefghij\r\nx\r\ny\r\nz");
        t.scroll_display(3);
        assert_eq!(select(&mut t, (0, 0, L), (2, 3, R), Simple).as_deref(), Some("abcdefghij"));
        t.start_selection(1, 2, L, Line);
        assert_eq!(t.selection_text().as_deref(), Some("abcdefghij"));
    }

    #[test]
    fn the_bottom_frees_the_decoded_pages() {
        let mut t = Term::new(100, 24, 50_000);
        for i in 0..20_000 {
            t.advance(format!("{i:0>90}\r\n").as_bytes());
        }
        t.scroll_display(isize::MAX / 2);
        let mut rows = 0;
        t.for_each_dirty_row(|_, _, _| rows += 1);
        assert_eq!(rows, 24);
        let decoded = t.scrollback_heap_bytes();
        t.scroll_to_bottom();
        let bottom = t.scrollback_heap_bytes();
        assert!(bottom + 64 * 1024 <= decoded, "{decoded} B, then {bottom} B");
    }

    #[test]
    fn selection_spans_scrollback_and_screen() {
        let mut t = term(10, 2, "aa\r\nbb\r\ncc\r\ndd");
        t.scroll_display(2);
        select(&mut t, (0, 0, L), (1, 1, R), Simple);
        t.scroll_to_bottom();
        t.extend_selection(1, 1, R);
        assert_eq!(t.selection_text().as_deref(), Some("aa\r\nbb\r\ncc\r\ndd"));
        let v = t.selection_view().unwrap();
        assert_eq!((v.cols(0), v.cols(1)), (Some((0, 9)), Some((0, 1))));
    }

    #[test]
    fn selection_is_dropped_when_its_line_is_evicted() {
        let mut t = Term::new(10, 2, 2);
        t.advance(b"a\r\nb\r\nc");
        t.scroll_display(1);
        select(&mut t, (0, 0, L), (0, 0, R), Simple);
        assert_eq!(t.selection_text().as_deref(), Some("a"));
        t.advance(b"\r\nd");
        assert_eq!(t.selection_text().as_deref(), Some("a"));
        t.advance(b"\r\ne");
        assert!(!t.has_selection());
    }

    #[test]
    fn selection_is_dropped_on_screen_switch_resize_and_clear() {
        let mut t = term(10, 3, "hello");
        select(&mut t, (0, 0, L), (0, 2, R), Simple);
        t.advance(b"\x1b[?1049h");
        assert!(!t.has_selection());
        t.advance(b"\x1b[?1049l");
        select(&mut t, (0, 0, L), (0, 2, R), Simple);
        t.resize(8, 3);
        assert!(!t.has_selection());
        select(&mut t, (0, 0, L), (0, 2, R), Simple);
        t.advance(b"\x1b[2J");
        assert!(!t.has_selection());
    }

    #[test]
    fn selection_change_damages_the_view() {
        let mut t = term(10, 3, "hello");
        t.clear_damage();
        t.start_selection(0, 0, L, Simple);
        assert!(!t.s.full_damage);
        t.extend_selection(0, 2, R);
        assert!(t.s.full_damage);
        t.clear_damage();
        assert!(!t.extend_selection(0, 2, R));
        assert!(!t.s.full_damage);
    }

    #[test]
    fn alt_screen_selection_stays_on_its_rows() {
        let mut t = term(10, 3, "\x1b[?1049h\x1b[Hab\r\ncd");
        select(&mut t, (0, 0, L), (0, 1, R), Simple);
        assert_eq!(t.selection_text().as_deref(), Some("ab"));
        // The alt screen has no scrollback: lines above it are not reachable.
        t.start_selection(0, 0, L, Line);
        assert_eq!(t.selection_text().as_deref(), Some("ab"));
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    /// A 10×3 terminal with lines `l0` … `l<n-1>` (the last without a
    /// line break), so line `i` holds `l<i>`.
    fn numbered(n: usize) -> Term {
        let mut t = Term::new(10, 3, 100);
        for i in 0..n {
            if i > 0 {
                t.advance(b"\r\n");
            }
            t.advance(format!("l{i}").as_bytes());
        }
        t
    }

    fn top_text(t: &mut Term) -> String {
        let line = t.view_top_line();
        let (cells, tables) = t.line_cells(line).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| tables.push_text(c, &mut s));
        s.trim_end().to_string()
    }

    #[test]
    fn view_top_and_scroll_to_line() {
        let mut t = numbered(10);
        // Lines 0..7 went to the scrollback; the screen shows 7..10.
        assert_eq!((t.first_line(), t.view_top_line()), (0, 7));
        t.scroll_to_line(2);
        assert_eq!((t.display_offset(), t.view_top_line(), top_text(&mut t)), (5, 2, "l2".into()));
        // Past the oldest line: as far as the scrollback goes.
        t.scroll_to_line(0);
        assert_eq!(t.display_offset(), 7);
        // A line of the screen's last page: the bottom.
        t.scroll_to_line(8);
        assert_eq!(t.display_offset(), 0);
        t.scroll_to_line(4);
        t.clear_damage();
        t.scroll_to_line(4);
        assert!(!t.s.full_damage, "the same line again changes nothing");
        // On the alternate screen nothing moves.
        t.advance(b"\x1b[?1049h");
        t.scroll_to_line(1);
        assert_eq!(t.display_offset(), 0);
        assert!(t.line_cells(3).is_none());
    }

    #[test]
    fn line_cells_reads_cold_scrollback_rows() {
        let mut t = Term::new(10, 3, 5000);
        for i in 0..3000 {
            t.advance(format!("row {i}\r\n").as_bytes());
        }
        let (cells, tables) = t.line_cells(17).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| tables.push_text(c, &mut s));
        assert_eq!(s.trim_end(), "row 17");
        assert!(t.line_cells(10_000).is_none());
    }

    #[test]
    fn select_lines_and_read_them_back() {
        let mut t = numbered(10);
        t.select_lines(3, 5);
        assert_eq!(t.selected_lines(), Some((3, 5)));
        assert_eq!(t.selection_text().as_deref(), Some("l3\r\nl4\r\nl5"));
        // Reversed and past the ends: clamped to the lines held.
        t.select_lines(12, 8);
        assert_eq!(t.selected_lines(), Some((8, 9)));
        // A simple selection is not a line selection.
        t.start_selection(0, 0, Side::Left, SelectionKind::Simple);
        t.extend_selection(0, 1, Side::Right);
        assert_eq!(t.selected_lines(), None);
        // A selected line that soft-wraps takes its whole logical line.
        let mut t = Term::new(4, 3, 100);
        t.advance(b"abcdefgh\r\nij");
        t.select_lines(1, 1);
        assert_eq!(t.selected_lines(), Some((0, 1)));
        assert_eq!(t.selection_text().as_deref(), Some("abcdefgh"));
    }

    #[test]
    fn text_between_marks() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"$ ls -la\r\nout\r\n");
        let p = LinePos::new;
        assert_eq!(t.text_between(p(0, 2), p(1, 0)), "ls -la");
        assert_eq!(t.text_between(p(0, 2), p(0, 4)), "ls");
        assert_eq!(t.text_between(p(0, 0), p(2, 0)), "$ ls -la\r\nout");
        // Empty and reversed ranges.
        assert_eq!(t.text_between(p(1, 0), p(1, 0)), "");
        assert_eq!(t.text_between(p(1, 0), p(0, 3)), "");
        // A soft-wrapped command comes back on one line.
        let mut t = Term::new(6, 4, 100);
        t.advance(b"$ echo hello\r\n");
        assert_eq!(t.text_between(p(0, 2), p(2, 0)), "echo hello");
    }
}
