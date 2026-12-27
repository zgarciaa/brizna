//! Line layout shared by the screen and the scrollback, and the rewrap of
//! the primary screen on resize.
//!
//! A *logical line* is the run of cells of consecutive soft-wrapped rows.
//! Its content is every cell of its wrapped rows plus the last row without
//! its trailing empty cells. When a wide char does not fit in the last
//! column it wraps and leaves a *pad* there: a `SPACER` cell whose left
//! neighbor is not `WIDE`. Pads are layout, not content: they are dropped
//! when a line is collected and recreated when it is laid out again.
//!
//! Layout is greedy: a row takes `cols` cells, one less when the next cell
//! is the left half of a wide char (its spacer would be cut). Laying out
//! the content of rows written at `cols` gives back the same rows.

use crate::cell::{Cell, SPACER, trimmed_len};
use crate::grid::Row;

/// `cells[i]` is a pad (see the module docs).
#[inline]
fn is_pad(cells: &[Cell], i: usize) -> bool {
    cells[i].is_spacer() && (i == 0 || !cells[i - 1].is_wide())
}

/// Content length of a row: all cells but a trailing pad if the row is
/// soft-wrapped, else without its trailing empty cells.
pub(crate) fn content_len(cells: &[Cell], wrapped: bool) -> usize {
    if !wrapped {
        return trimmed_len(cells);
    }
    match cells.len() {
        0 => 0,
        n if is_pad(cells, n - 1) => n - 1,
        n => n,
    }
}

/// End of the row that starts at `start` in `cells`, laid out at `cols`.
/// Always makes progress (a wide char wider than the row still takes it).
#[inline]
pub(crate) fn row_end(cells: &[Cell], start: usize, cols: usize) -> usize {
    let len = cells.len();
    let end = (start + cols).min(len);
    if end < len && cells[end - 1].is_wide() {
        // The spacer at `end` would land on the next row.
        if end - 1 > start { end - 1 } else { (end + 1).min(len) }
    } else {
        end
    }
}

/// Rows `cells` take at `cols` (at least one). `wide` says whether they may
/// hold wide chars; without them this is a division.
pub(crate) fn count_rows(cells: &[Cell], cols: usize, wide: bool) -> usize {
    if !wide {
        return cells.len().div_ceil(cols).max(1);
    }
    let (mut rows, mut pos) = (0, 0);
    while pos < cells.len() {
        pos = row_end(cells, pos, cols);
        rows += 1;
    }
    rows.max(1)
}

/// Content of a line (or scrollback segment) for mapping positions: its
/// cells when they may hold wide chars, else only its length (a cold page
/// without wide chars is mapped from its headers).
#[derive(Clone, Copy)]
pub(crate) enum Content<'a> {
    Plain(usize),
    Wide(&'a [Cell]),
}

impl Content<'_> {
    fn len(self) -> usize {
        match self {
            Self::Plain(n) => n,
            Self::Wide(c) => c.len(),
        }
    }

    fn row_end(self, pos: usize, cols: usize) -> usize {
        match self {
            Self::Plain(n) => (pos + cols).min(n),
            Self::Wide(c) => row_end(c, pos, cols),
        }
    }
}

/// Content offset of column `col` of row `j` of `c` laid out at `cols`.
pub(crate) fn offset_at(c: Content<'_>, j: usize, col: usize, cols: usize) -> usize {
    let start = match c {
        Content::Plain(n) => (j * cols).min(n),
        Content::Wide(_) => (0..j).fold(0, |pos, _| c.row_end(pos, cols)),
    };
    start + col
}

/// Row and column of content offset `off` of `c` laid out at `cols`. Past
/// the content it stays on the last row; the column may be `cols` (right
/// after a full last row).
pub(crate) fn pos_at(c: Content<'_>, off: usize, cols: usize) -> (usize, usize) {
    let len = c.len();
    if let Content::Plain(_) = c {
        let last = len.saturating_sub(1) / cols;
        let row = (off / cols).min(last);
        return (row, (off - row * cols).min(cols));
    }
    let (mut row, mut pos) = (0, 0);
    loop {
        let end = c.row_end(pos, cols);
        if end >= len || off < end {
            return (row, (off - pos).min(cols));
        }
        pos = end;
        row += 1;
    }
}

/// A position followed through a relayout (the marks of the command
/// blocks), from where it was to where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    /// Scrollback row and column.
    Scrollback(usize, usize),
    /// Content offset in the scrollback line popped back onto the screen.
    Head(usize),
    /// Logical line and content offset (inside `rewrap`).
    Line(usize, usize),
    /// Primary screen row and column: before `rewrap` the old rows, after it
    /// the laid-out rows *including* the overflow (row `overflow.len()` is
    /// the new screen's first).
    Screen(usize, usize),
    /// Evicted.
    Gone,
}

/// Cursor as `(row, col, pending_wrap)`.
pub(crate) type CursorPos = (usize, usize, bool);

/// Result of `rewrap`.
pub(crate) struct Rewrapped {
    /// Rows that no longer fit above the screen, oldest first: they belong
    /// in the scrollback.
    pub overflow: Vec<Row>,
    pub cursor: Option<CursorPos>,
}

/// Rewraps `rows` at `cols` and fits them in `lines` rows. `head` is the
/// start of the logical line that continues in `rows[0]` (popped from the
/// scrollback), `cursor` the position to follow. The cursor stays visible:
/// rows leave from the top only as needed, the rest is cut at the bottom or
/// padded with empty rows (content stays at the top, as ConPTY keeps it).
/// `spots` are followed like the cursor: `Head` and `Screen` ones (in
/// order) come out as `Screen` rows of the layout, the overflow included;
/// one in a row cut at the bottom stays on the last row.
pub(crate) fn rewrap(
    rows: &mut Vec<Row>,
    head: &[Cell],
    cursor: Option<CursorPos>,
    spots: &mut [Spot],
    cols: usize,
    lines: usize,
) -> Rewrapped {
    let mut spots: Vec<&mut Spot> =
        spots.iter_mut().filter(|s| matches!(s, Spot::Head(_) | Spot::Screen(..))).collect();
    for s in spots.iter_mut() {
        if let Spot::Head(off) = **s {
            **s = Spot::Line(0, off);
        }
    }
    // Collect content and line bounds; the cursor becomes (line, offset).
    let mut content: Vec<Cell> = Vec::with_capacity(head.len() + rows.len() * cols);
    let mut bounds: Vec<(usize, usize)> = Vec::with_capacity(rows.len());
    content.extend_from_slice(head);
    let mut start = 0;
    let mut continues = !head.is_empty();
    let mut at: Option<(usize, usize)> = None;
    let mut k = 0;
    for (r, row) in rows.iter().enumerate() {
        let n = content_len(&row.cells, row.wrapped);
        if continues && !row.wrapped && n == 0 {
            // An empty last row stays a row of its own: it would otherwise
            // vanish into the line it follows.
            bounds.push((start, content.len()));
            start = content.len();
        }
        if let Some((cr, cc, pending)) = cursor
            && cr == r
        {
            at = Some((bounds.len(), content.len() - start + cc + pending as usize));
        }
        let line_off = content.len() - start;
        while let Some(s) = spots.get_mut(k) {
            match **s {
                Spot::Line(..) => {}
                Spot::Screen(sr, sc) if sr <= r => **s = Spot::Line(bounds.len(), line_off + sc),
                _ => break,
            }
            k += 1;
        }
        content.extend_from_slice(&row.cells[..n]);
        continues = row.wrapped;
        if !row.wrapped {
            bounds.push((start, content.len()));
            start = content.len();
        }
    }
    if continues {
        bounds.push((start, content.len()));
    }
    // Past the old rows (cannot happen for marks taken at the cursor).
    for s in &mut spots[k..] {
        if let Spot::Screen(..) = **s {
            **s = Spot::Line(bounds.len() - 1, usize::MAX / 2);
        }
    }
    k = 0;

    // Lay the lines out again, reusing the old rows' buffers.
    let mut pool = std::mem::take(rows);
    let mut take = |cells: &[Cell], wrapped: bool| {
        let mut row = pool.pop().unwrap_or_else(|| Row::new(0));
        row.cells.clear();
        if row.cells.capacity() > 2 * cols {
            // Much wider before: not worth keeping.
            row.cells = Vec::with_capacity(cols);
        }
        row.cells.extend_from_slice(cells);
        if wrapped && cells.len() < cols {
            // Broken before a wide char: mark the pad.
            row.cells.push(Cell::EMPTY.with_flags(SPACER));
        }
        row.cells.resize(cols, Cell::EMPTY);
        row.wrapped = wrapped;
        row
    };
    let mut out: Vec<Row> = Vec::with_capacity(lines.max(bounds.len()));
    let mut new_cursor = None;
    for (li, &(a, b)) in bounds.iter().enumerate() {
        let line = &content[a..b];
        let first = out.len();
        let mut pos = 0;
        loop {
            let end = row_end(line, pos, cols);
            let last = end >= line.len();
            out.push(take(&line[pos..end], !last));
            if last {
                break;
            }
            pos = end;
        }
        while let Some(s) = spots.get_mut(k) {
            let Spot::Line(sl, off) = **s else { break };
            if sl > li {
                break;
            }
            let (row, col, pending) = place(line, off.min(line.len() + cols), cols, first);
            **s = Spot::Screen(row, col + pending as usize);
            k += 1;
        }
        if let Some((cl, off)) = at
            && cl == li
        {
            new_cursor = Some(place(line, off, cols, first));
        }
    }

    // Fit to `lines`.
    let skip = new_cursor.map_or(0, |(r, _, _)| (r + 1).saturating_sub(lines));
    let overflow: Vec<Row> = out.drain(..skip).collect();
    out.truncate(lines);
    for s in spots.iter_mut() {
        if let Spot::Screen(r, c) = **s
            && r >= skip + lines
        {
            **s = Spot::Screen(skip + lines - 1, c);
        }
    }
    while out.len() < lines {
        out.push(take(&[], false));
    }
    *rows = out;
    Rewrapped { overflow, cursor: new_cursor.map(|(r, c, p)| (r - skip, c, p)) }
}

/// Screen position of content offset `off` of `line`, whose first row is
/// screen row `first`. Past the content the cursor stays on the last row;
/// right after a full last row it is a pending wrap.
fn place(line: &[Cell], off: usize, cols: usize, first: usize) -> CursorPos {
    let (mut row, mut pos) = (first, 0);
    loop {
        let end = row_end(line, pos, cols);
        if end >= line.len() {
            let col = off - pos;
            return if col >= cols { (row, cols - 1, col == cols && off == line.len()) } else { (row, col, false) };
        }
        if off < end {
            return (row, off - pos, false);
        }
        pos = end;
        row += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::WIDE;

    fn cells(s: &str) -> Vec<Cell> {
        let mut v = Vec::new();
        for c in s.chars() {
            if c == '#' {
                // Stand-in for a wide char.
                v.push(Cell::new('W', 0).with_flags(WIDE));
                v.push(Cell::EMPTY.with_flags(SPACER));
            } else {
                v.push(Cell::new(c, 0));
            }
        }
        v
    }

    fn row(s: &str, cols: usize, wrapped: bool) -> Row {
        let mut cells = cells(s);
        if s.ends_with('|') {
            // `|` marks a pad in the last column.
            cells.pop();
            cells.push(Cell::EMPTY.with_flags(SPACER));
        }
        cells.resize(cols, Cell::EMPTY);
        Row { cells, wrapped }
    }

    fn text(r: &Row) -> String {
        let mut s: String = r
            .cells
            .iter()
            .enumerate()
            .map(|(i, c)| match () {
                _ if c.is_wide() => '#',
                _ if is_pad(&r.cells, i) => '|',
                _ if c.is_spacer() => '\0',
                _ => c.ch(),
            })
            .filter(|&c| c != '\0')
            .collect();
        s.truncate(s.trim_end_matches(' ').len());
        if r.wrapped {
            s.push('+');
        }
        s
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter().map(text).collect()
    }

    #[test]
    fn layout_keeps_wide_chars_whole() {
        let c = cells("ab#cd");
        assert_eq!(row_end(&c, 0, 3), 2);
        assert_eq!(row_end(&c, 2, 3), 5);
        assert_eq!(row_end(&c, 0, 4), 4);
        // "ab", "#c", "d"; a division would say two.
        assert_eq!(count_rows(&c, 3, true), 3);
        assert_eq!(count_rows(&c, 3, false), 2);
        // Too narrow for a wide char: it still takes a row.
        assert_eq!(row_end(&cells("#"), 0, 1), 2);
        assert_eq!(count_rows(&[], 80, false), 1);
    }

    #[test]
    fn content_drops_pads_and_trailing_blanks() {
        assert_eq!(content_len(&row("ab|", 3, true).cells, true), 2);
        assert_eq!(content_len(&row("a#", 3, true).cells, true), 3);
        assert_eq!(content_len(&row("ab", 4, false).cells, false), 2);
        assert_eq!(content_len(&row("ab", 4, true).cells, true), 4);
    }

    #[test]
    fn narrowing_wraps_and_widening_joins() {
        let mut rows = vec![row("abcdef", 6, false), row("gh", 6, false), row("", 6, false)];
        let r = rewrap(&mut rows, &[], Some((1, 2, false)), &mut [], 4, 3);
        assert_eq!(texts(&rows), ["abcd+", "ef", "gh"]);
        assert_eq!(r.cursor, Some((2, 2, false)));
        assert!(r.overflow.is_empty());
        let r = rewrap(&mut rows, &[], r.cursor, &mut [], 6, 3);
        assert_eq!(texts(&rows), ["abcdef", "gh", ""]);
        assert_eq!(r.cursor, Some((1, 2, false)));
    }

    #[test]
    fn rows_leave_from_the_top_to_keep_the_cursor() {
        let mut rows = vec![row("abcdefgh", 8, false), row("ij", 8, false)];
        let r = rewrap(&mut rows, &[], Some((1, 2, false)), &mut [], 4, 2);
        assert_eq!(texts(&r.overflow), ["abcd+"]);
        assert_eq!(texts(&rows), ["efgh", "ij"]);
        assert_eq!(r.cursor, Some((1, 2, false)));
    }

    #[test]
    fn wide_char_at_the_edge_leaves_a_pad() {
        let mut rows = vec![row("ab#c", 5, false)];
        let r = rewrap(&mut rows, &[], Some((0, 4, false)), &mut [], 3, 2);
        assert_eq!(texts(&rows), ["ab|+", "#c"]);
        assert_eq!(r.cursor, Some((1, 2, false)));
        // The pad goes away when there is room again.
        rewrap(&mut rows, &[], None, &mut [], 5, 2);
        assert_eq!(texts(&rows), ["ab#c", ""]);
    }

    #[test]
    fn head_from_the_scrollback_joins_the_first_line() {
        let head = cells("abcd");
        let mut rows = vec![row("ef", 4, false), row("", 4, false)];
        let r = rewrap(&mut rows, &head, Some((0, 2, false)), &mut [], 6, 2);
        assert_eq!(texts(&rows), ["abcdef", ""]);
        assert_eq!(r.cursor, Some((0, 6 - 1, true)));
    }

    #[test]
    fn cursor_after_a_full_row_is_a_pending_wrap() {
        let mut rows = vec![row("abcd", 8, false), row("", 8, false)];
        let r = rewrap(&mut rows, &[], Some((0, 4, false)), &mut [], 4, 2);
        assert_eq!(r.cursor, Some((0, 3, true)));
        // And back: the pending wrap becomes a plain column.
        let r = rewrap(&mut rows, &[], r.cursor, &mut [], 8, 2);
        assert_eq!(r.cursor, Some((0, 4, false)));
    }

    #[test]
    fn cursor_past_the_content_is_clamped() {
        let mut rows = vec![row("ab", 10, false)];
        let r = rewrap(&mut rows, &[], Some((0, 8, false)), &mut [], 5, 1);
        assert_eq!(r.cursor, Some((0, 4, false)));
    }

    #[test]
    fn offsets_and_positions_round_trip() {
        let plain = Content::Plain(10);
        assert_eq!(offset_at(plain, 2, 1, 4), 9);
        assert_eq!(pos_at(plain, 9, 4), (2, 1));
        // Past the content: the last row, the column may be `cols`.
        assert_eq!(pos_at(plain, 14, 4), (2, 4));
        assert_eq!(pos_at(Content::Plain(0), 3, 4), (0, 3));
        // "ab#cd" at 3: "ab", "#c", "d".
        let c = cells("ab#cd");
        let wide = Content::Wide(&c);
        assert_eq!(offset_at(wide, 1, 1, 3), 3);
        assert_eq!(pos_at(wide, 3, 3), (1, 1));
        assert_eq!(pos_at(wide, 5, 3), (2, 0));
        for off in 0..c.len() {
            let (j, col) = pos_at(wide, off, 3);
            assert_eq!(offset_at(wide, j, col, 3), off);
        }
    }

    #[test]
    fn spots_follow_the_text() {
        let mut rows = vec![row("abcdef", 6, false), row("gh", 6, false), row("", 6, false)];
        let mut spots = [Spot::Head(1), Spot::Screen(0, 5), Spot::Screen(1, 1), Spot::Screen(2, 0)];
        let head = cells("xy");
        let r = rewrap(&mut rows, &head, Some((2, 0, false)), &mut spots, 4, 2);
        // "xyabcdef" over two rows, "gh", "": two rows overflow.
        assert_eq!(texts(&r.overflow), ["xyab+", "cdef"]);
        assert_eq!(texts(&rows), ["gh", ""]);
        assert_eq!(spots, [Spot::Screen(0, 1), Spot::Screen(1, 3), Spot::Screen(2, 1), Spot::Screen(3, 0)]);
    }

    #[test]
    fn empty_last_row_of_a_wrapped_line_is_kept() {
        let mut rows = vec![row("abcd", 4, true), row("", 4, false), row("x", 4, false)];
        rewrap(&mut rows, &[], None, &mut [], 4, 3);
        assert_eq!(texts(&rows), ["abcd", "", "x"]);
    }
}
