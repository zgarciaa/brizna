//! What quick select offers in the view (`crate::hints`), with the cells to
//! label: OSC 8 links by their address, then the URLs, paths and hashes of
//! the text, read by logical lines so that a match which wraps is one.

use super::links::{LineCell, LinkSpan, MAX_ROWS};
use super::{State, Term};
use crate::hints;
use std::ops::Range;

/// One match in the view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    text: Range<u32>,
    spans: Range<u32>,
}

/// What `Term::hints` found, in one buffer for the texts and one for the
/// cells.
#[derive(Default)]
pub struct Hints {
    pub list: Vec<Hint>,
    texts: String,
    spans: Vec<LinkSpan>,
    /// Scratch: a link's key, a logical line, its cells and its matches.
    key: String,
    line: String,
    cells: Vec<LineCell>,
    found: Vec<Range<usize>>,
}

impl Hints {
    /// The text `h` copies.
    pub fn text(&self, h: &Hint) -> &str {
        &self.texts[h.text.start as usize..h.text.end as usize]
    }

    /// The cells of `h` in the view, row by row; never empty.
    pub fn spans(&self, h: &Hint) -> &[LinkSpan] {
        &self.spans[h.spans.start as usize..h.spans.end as usize]
    }

    /// Gives back the buffers only `Term::hints` uses.
    pub fn shrink(&mut self) {
        (self.key, self.line) = (String::new(), String::new());
        (self.cells, self.found) = (Vec::new(), Vec::new());
        self.list.shrink_to_fit();
        self.texts.shrink_to_fit();
        self.spans.shrink_to_fit();
    }

    pub fn heap_bytes(&self) -> usize {
        self.list.capacity() * size_of::<Hint>()
            + self.spans.capacity() * size_of::<LinkSpan>()
            + self.cells.capacity() * size_of::<LineCell>()
            + self.found.capacity() * size_of::<Range<usize>>()
            + self.texts.capacity()
            + self.key.capacity()
            + self.line.capacity()
    }

    fn clear(&mut self) {
        self.list.clear();
        self.texts.clear();
        self.spans.clear();
    }

    /// Adds a match of `text` over the spans from `first` on.
    fn push(&mut self, text: &str, first: usize) {
        let at = self.texts.len() as u32;
        self.texts.push_str(text);
        self.list.push(Hint { text: at..self.texts.len() as u32, spans: first as u32..self.spans.len() as u32 });
    }
}

impl Term {
    /// Everything quick select can copy from the view, into `out`: the links
    /// first, then the text's matches, each from the top down.
    pub fn hints(&mut self, out: &mut Hints) {
        out.clear();
        self.s.link_hints(out);
        self.s.text_hints(out);
    }
}

impl State {
    /// Each run of an OSC 8 link; one that goes on at the start of the next
    /// row is the same match.
    fn link_hints(&mut self, out: &mut Hints) {
        let cols = self.cols;
        for r in 0..self.lines {
            let Some(l) = self.view_line(r) else { continue };
            let Some((cells, t, _)) = self.line(l) else { continue };
            let mut i = 0;
            while i < cells.len() {
                let Some(link) = t.link(cells[i]) else {
                    i += 1;
                    continue;
                };
                let key = t.link_key(cells[i]);
                let n = cells[i..].iter().take_while(|&&c| c.link() == cells[i].link()).count();
                let span = LinkSpan { row: r, cols: i..i + n };
                let goes_on =
                    i == 0 && out.key == key && out.spans.last().is_some_and(|s| s.row + 1 == r && s.cols.end == cols);
                out.spans.push(span);
                if let Some(h) = out.list.last_mut().filter(|_| goes_on) {
                    h.spans.end += 1;
                } else {
                    let first = out.spans.len() - 1;
                    out.push(link.uri, first);
                    out.key.clear();
                    out.key.push_str(key);
                }
                i += n;
            }
        }
    }

    fn text_hints(&mut self, out: &mut Hints) {
        let links = out.spans.len();
        let (_, end) = self.view_lines();
        let mut next = 0;
        for r in 0..self.lines {
            // The rows of a logical line already read are skipped.
            let Some(l) = self.view_line(r).filter(|&l| l >= next) else { continue };
            next = self.logical_line(l, end + MAX_ROWS, &mut out.line, &mut out.cells);
            out.found.clear();
            hints::find(&out.line, &mut out.found);
            for k in 0..out.found.len() {
                let range = out.found[k].clone();
                let first = out.spans.len();
                self.push_spans(&out.cells, &range, &mut out.spans);
                // Out of the view, or over a link, which wins.
                let (before, new) = out.spans.split_at(first);
                let over = new.iter().any(|s| {
                    before[..links]
                        .iter()
                        .any(|l| l.row == s.row && l.cols.start < s.cols.end && s.cols.start < l.cols.end)
                });
                if new.is_empty() || over {
                    out.spans.truncate(first);
                    continue;
                }
                let line = std::mem::take(&mut out.line);
                out.push(&line[range], first);
                out.line = line;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A match: its text and its spans as (row, cols).
    type Found = (String, Vec<(usize, Range<usize>)>);

    fn hints(t: &mut Term) -> Vec<Found> {
        let mut h = Hints::default();
        t.hints(&mut h);
        let all: Vec<_> = h
            .list
            .iter()
            .map(|x| (h.text(x).to_owned(), h.spans(x).iter().map(|s| (s.row, s.cols.clone())).collect()))
            .collect();
        // Asked again, with the same buffers: the same answer.
        t.hints(&mut h);
        assert_eq!(h.list.len(), all.len());
        h.shrink();
        assert!(h.list.iter().zip(&all).all(|(x, a)| h.text(x) == a.0));
        all
    }

    fn one(text: &str, spans: &[(usize, Range<usize>)]) -> Found {
        (text.into(), spans.to_vec())
    }

    #[test]
    fn every_kind_with_its_cells() {
        let mut t = Term::new(40, 5, 100);
        t.advance(b"719d159 (src/a.rs:3:4), https://x.org.\r\n");
        t.advance(b"\x1b]8;;http://docs\x1b\\the docs\x1b]8;;\x1b\\ C:\\a\\b.txt\r\n");
        assert_eq!(
            hints(&mut t),
            [
                one("http://docs", &[(1, 0..8)]),
                one("719d159", &[(0, 0..7)]),
                one("src/a.rs:3:4", &[(0, 9..21)]),
                one("https://x.org", &[(0, 24..37)]),
                one("C:\\a\\b.txt", &[(1, 9..19)]),
            ]
        );
    }

    #[test]
    fn a_match_that_wraps_is_one() {
        let mut t = Term::new(12, 5, 100);
        t.advance(b"see /usr/share/doc/x ok\r\n");
        assert_eq!(hints(&mut t), [one("/usr/share/doc/x", &[(0, 4..12), (1, 0..8)])]);
        // A hard line break does not join.
        let mut t = Term::new(12, 5, 100);
        t.advance(b"see /usr/sha\r\nre/doc/x");
        assert_eq!(hints(&mut t), [one("/usr/sha", &[(0, 4..12)]), one("re/doc/x", &[(1, 0..8)])]);
    }

    #[test]
    fn wide_chars_take_their_cells() {
        // `例` does not fit in the last column: the row ends in a pad, which
        // is not part of the text.
        let mut t = Term::new(8, 4, 100);
        t.advance("/a/bcde例/x".as_bytes());
        assert_eq!(hints(&mut t), [one("/a/bcde例/x", &[(0, 0..7), (1, 0..4)])]);
        let mut t = Term::new(20, 4, 100);
        t.advance("例え ~/例.md".as_bytes());
        assert_eq!(hints(&mut t), [one("~/例.md", &[(0, 5..12)])]);
    }

    #[test]
    fn a_link_wins_over_the_text_under_it() {
        let mut t = Term::new(30, 4, 100);
        t.advance(b"\x1b]8;;file:///C:/a.rs\x1b\\src/a.rs\x1b]8;;\x1b\\ src/b.rs");
        assert_eq!(hints(&mut t), [one("file:///C:/a.rs", &[(0, 0..8)]), one("src/b.rs", &[(0, 9..17)])]);
    }

    #[test]
    fn links_one_per_run_and_one_across_a_wrap() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"\x1b]8;id=1;http://x\x1b\\one\x1b]8;;\x1b\\ \x1b]8;id=1;http://x\x1b\\two\x1b]8;;\x1b\\\r\n");
        t.advance(b"1234\x1b]8;;http://y\x1b\\567890ab\x1b]8;;\x1b\\");
        assert_eq!(
            hints(&mut t),
            [one("http://x", &[(0, 0..3)]), one("http://x", &[(0, 4..7)]), one("http://y", &[(1, 4..10), (2, 0..2)]),]
        );
    }

    #[test]
    fn a_line_cut_by_the_top_of_the_view_is_read_whole() {
        let mut t = Term::new(10, 2, 100);
        t.advance(b"/usr/share/doc/readme\r\nx");
        // Rows: `/usr/share`, `/doc/readm`, `e`, `x`; the last two in view.
        assert_eq!(hints(&mut t), [one("/usr/share/doc/readme", &[(0, 0..1)])]);
        t.scroll_display(2);
        assert_eq!(hints(&mut t), [one("/usr/share/doc/readme", &[(0, 0..10), (1, 0..10)])]);
    }

    #[test]
    fn the_alternate_screen_too() {
        let mut t = Term::new(20, 3, 100);
        t.advance(b"/primary/x\x1b[?1049h\x1b[Hsrc/less.c");
        assert_eq!(hints(&mut t), [one("src/less.c", &[(0, 0..10)])]);
    }
}
