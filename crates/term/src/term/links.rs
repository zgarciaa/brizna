//! The link under a cell, for the pointer: an OSC 8 link with every cell
//! of it in the view (equal id and URI, across rows), or else a plain URL
//! found in the cell's logical line (see `crate::url`). Plain URLs are not
//! stored: they are looked for when asked. The `LinkHit` keeps its buffers,
//! so asking again allocates nothing once they have grown.

use super::{State, Term};
use crate::url;
use std::ops::Range;

/// Most rows a logical line is followed, each way from the cell's row,
/// when looking for a plain URL.
const MAX_ROWS: u64 = 32;

/// Cells of a link on one view row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    pub row: usize,
    pub cols: Range<usize>,
}

/// What `Term::link_at` found.
#[derive(Default)]
pub struct LinkHit {
    pub uri: String,
    /// The link's cells in the view, row by row.
    pub spans: Vec<LinkSpan>,
    /// An OSC 8 link (else a plain URL).
    pub explicit: bool,
    /// Scratch: the OSC 8 link's key.
    key: String,
    /// Scratch: the logical line's text, and for each of its cells the
    /// first byte, line, column and width.
    text: String,
    cells: Vec<(u32, u64, u16, u8)>,
}

impl LinkHit {
    pub fn clear(&mut self) {
        self.uri.clear();
        self.spans.clear();
        self.explicit = false;
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// View cell (`row`, `col`) is one of the link's.
    pub fn covers(&self, row: usize, col: usize) -> bool {
        self.spans.iter().any(|s| s.row == row && s.cols.contains(&col))
    }
}

impl Term {
    /// The link at view cell (`row`, `col`), into `hit` (left empty for
    /// none). OSC 8 links win over plain URLs on the same cells.
    pub fn link_at(&mut self, row: usize, col: usize, hit: &mut LinkHit) -> bool {
        hit.clear();
        let s = &mut self.s;
        if row >= s.lines || col >= s.cols {
            return false;
        }
        let Some(line) = s.view_line(row) else { return false };
        s.explicit_link(line, col, hit) || s.plain_url(line, col, hit)
    }
}

impl State {
    fn explicit_link(&mut self, line: u64, col: usize, hit: &mut LinkHit) -> bool {
        let Some((cells, t, _)) = self.line(line) else { return false };
        let Some(link) = cells.get(col).and_then(|&c| t.link(c)) else { return false };
        hit.uri.push_str(link.uri);
        hit.key.clear();
        hit.key.push_str(t.link_key(cells[col]));
        hit.explicit = true;
        for r in 0..self.lines {
            let Some(l) = self.view_line(r) else { continue };
            let Some((cells, t, _)) = self.line(l) else { continue };
            // Neighbor cells share a link id: compare its key once per run.
            let mut last = (0, false);
            let mut run = None;
            for (i, &c) in cells.iter().enumerate() {
                let on = match c.link() {
                    0 => false,
                    id if id == last.0 => last.1,
                    id => {
                        last = (id, t.link_key(c) == hit.key);
                        last.1
                    }
                };
                match (on, run) {
                    (true, None) => run = Some(i),
                    (false, Some(a)) => {
                        hit.spans.push(LinkSpan { row: r, cols: a..i });
                        run = None;
                    }
                    _ => {}
                }
            }
            if let Some(a) = run {
                hit.spans.push(LinkSpan { row: r, cols: a..cells.len() });
            }
        }
        true
    }

    fn plain_url(&mut self, line: u64, col: usize, hit: &mut LinkHit) -> bool {
        // The logical line, from the row its first row is.
        let first = self.first_line();
        let mut start = line;
        while start > first && line - start < MAX_ROWS && self.line(start - 1).is_some_and(|(_, _, w)| w) {
            start -= 1;
        }
        hit.text.clear();
        hit.cells.clear();
        let mut target = None;
        let mut l = start;
        while let Some((cells, t, wrapped)) = self.line(l) {
            for (i, &c) in cells.iter().enumerate() {
                if l == line && i == col {
                    // A wide char's right half is the char.
                    target = if c.is_spacer() { hit.cells.len().checked_sub(1) } else { Some(hit.cells.len()) };
                }
                if c.is_spacer() {
                    continue;
                }
                hit.cells.push((hit.text.len() as u32, l, i as u16, 1 + c.is_wide() as u8));
                t.push_text(c, &mut hit.text);
            }
            if !wrapped || l >= line + MAX_ROWS {
                break;
            }
            l += 1;
        }
        let Some(at) = target.map(|k| hit.cells[k].0 as usize) else { return false };
        let Some(r) = url::find_at(&hit.text, at) else { return false };
        hit.uri.push_str(&hit.text[r.clone()]);
        // The URL's cells, run by run on each view row.
        let view_row = |l| self.view_row_in(l);
        let mut push = |run: Option<(u64, usize, usize)>| {
            if let Some((l, a, e)) = run
                && let Some(row) = view_row(l)
            {
                hit.spans.push(LinkSpan { row, cols: a..e });
            }
        };
        let mut run = None;
        for &(b, l, c, w) in &hit.cells {
            if !r.contains(&(b as usize)) {
                continue;
            }
            let (c, w) = (c as usize, w as usize);
            run = match run {
                Some((rl, a, e)) if rl == l && e == c => Some((rl, a, c + w)),
                _ => {
                    push(run);
                    Some((l, c, c + w))
                }
            };
        }
        push(run);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// URI, explicit, and spans as (row, cols).
    type Found = (String, bool, Vec<(usize, Range<usize>)>);

    fn hit_at(t: &mut Term, row: usize, col: usize) -> Option<Found> {
        let mut hit = LinkHit::default();
        t.link_at(row, col, &mut hit)
            .then(|| (hit.uri.clone(), hit.explicit, hit.spans.iter().map(|s| (s.row, s.cols.clone())).collect()))
    }

    #[test]
    fn osc8_link_under_a_cell_with_all_its_cells() {
        let mut t = Term::new(20, 4, 100);
        // The same id and URI on two rows, another link between them.
        t.advance(b"a \x1b]8;id=1;http://x\x1b\\one\x1b]8;;\x1b\\ b\r\n");
        t.advance(b"\x1b]8;;http://y\x1b\\other\x1b]8;;\x1b\\\r\n");
        t.advance(b"\x1b]8;id=1;http://x\x1b\\two\x1b]8;;\x1b\\");
        let (uri, explicit, spans) = hit_at(&mut t, 2, 1).unwrap();
        assert_eq!((uri.as_str(), explicit), ("http://x", true));
        assert_eq!(spans, [(0, 2..5), (2, 0..3)]);
        assert_eq!(hit_at(&mut t, 1, 0).map(|h| h.2), Some(vec![(1, 0..5)]));
        assert_eq!(hit_at(&mut t, 0, 0), None);
        assert_eq!(hit_at(&mut t, 9, 0), None);
    }

    #[test]
    fn plain_url_across_a_wrap_and_wide_chars() {
        let mut t = Term::new(12, 4, 100);
        t.advance("see https://例.jp/abc), ok".as_bytes());
        // `see https://` (12 cells), then `例` (2 cells) `.jp/abc` on row 1.
        let (uri, explicit, spans) = hit_at(&mut t, 1, 1).unwrap();
        assert_eq!((uri.as_str(), explicit), ("https://例.jp/abc", false));
        assert_eq!(spans, [(0, 4..12), (1, 0..9)]);
        assert_eq!(hit_at(&mut t, 0, 5).map(|h| h.0).as_deref(), Some("https://例.jp/abc"));
        // The `)` and `,` after it, and the text before it, are not.
        assert_eq!(hit_at(&mut t, 1, 9), None);
        assert_eq!(hit_at(&mut t, 0, 1), None);
        // Past the row's text.
        assert_eq!(hit_at(&mut t, 3, 5), None);
    }

    #[test]
    fn osc8_wins_and_scrolled_views_use_view_rows() {
        let mut t = Term::new(30, 2, 100);
        t.advance(b"\x1b]8;;http://real\x1b\\https://shown\x1b]8;;\x1b\\\r\n");
        assert_eq!(hit_at(&mut t, 0, 3).map(|h| (h.0, h.1)), Some(("http://real".into(), true)));
        t.advance(b"https://a.io\r\n\r\n");
        // Scrolled back by one: view row 0 is the scrollback's newest row.
        t.scroll_display(1);
        assert_eq!(hit_at(&mut t, 0, 2).map(|h| (h.0, h.2)), Some(("https://a.io".into(), vec![(0, 0..12)])));
    }
}
