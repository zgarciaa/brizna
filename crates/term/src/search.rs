//! Literal text search over streamed lines: the query, case folding and a
//! streaming matcher. The scan that feeds it (the screen and the
//! scrollback, in chunks) and the matches it keeps are in
//! `term/search.rs`.
//!
//! Text reaches the matcher one char at a time with the line and column of
//! its cell (`Sink`), and a break at the end of each logical line: matches
//! run across soft wraps but not across hard newlines. A wide char is one
//! char in a cell two columns wide; a grapheme cluster gives all its chars
//! at its cell, so clusters match as their text. Empty cells are spaces;
//! trailing empty cells of a line are not part of it.
//!
//! Case-insensitive matching folds each char to the first char of its
//! lowercase mapping (simple folding: `İ` folds to `i`, `ß` stays `ß` and
//! does not match `ss`, `Σ` folds to `σ` but `ς` stays `ς`). The query is
//! folded once. Matches do not overlap: after one, matching starts again
//! after it (as `str::matches`).

use std::time::Instant;

/// Where a match starts and ends, in absolute lines (see `selection.rs`)
/// and columns. Ordered by its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    pub line: u64,
    pub col: u16,
    /// Further rows it reaches (a match across a soft wrap).
    pub rows: u16,
    /// Column after its last cell, on line `line + rows`.
    pub end_col: u16,
}

impl Match {
    #[inline]
    pub fn end_line(&self) -> u64 {
        self.line + self.rows as u64
    }

    /// Its start as one comparable key.
    #[inline]
    pub(crate) fn key(&self) -> (u64, u16) {
        (self.line, self.col)
    }
}

/// Receives streamed text (see the module docs).
pub(crate) trait Sink {
    /// A char of the cell at `line`, `col`, `width` columns wide.
    fn ch(&mut self, c: char, line: u64, col: u16, width: u16);
    /// A logical line ended; the next one starts at line `next`. `false`
    /// stops the scan here.
    fn brk(&mut self, next: u64) -> bool;
}

/// Places cells of one stored line (a scrollback segment) into rows of
/// `cols`, as `reflow::row_end` lays them out: a wide char that does not fit
/// the rest of a row starts the next one.
pub(crate) struct Layout {
    cols: u16,
    line: u64,
    col: u16,
}

impl Layout {
    pub(crate) fn new(cols: usize, line: u64) -> Self {
        Self { cols: cols.min(u16::MAX as usize) as u16, line, col: 0 }
    }

    /// The line and column of the next cell, `w` columns wide.
    #[inline]
    pub(crate) fn place(&mut self, w: u16) -> (u64, u16) {
        if self.col > 0 && self.col + w > self.cols {
            self.line += 1;
            self.col = 0;
        }
        let at = (self.line, self.col);
        self.col += w;
        at
    }
}

/// Folds a char for case-insensitive matching (see the module docs).
#[inline]
pub fn fold(c: char) -> char {
    if c.is_ascii() { c.to_ascii_lowercase() } else { c.to_lowercase().next().unwrap_or(c) }
}

/// A folded query and its KMP failure table.
#[derive(Default)]
pub(crate) struct Query {
    chars: Vec<char>,
    fail: Vec<u32>,
    pub(crate) case_sensitive: bool,
}

impl Query {
    /// Replaces the query, reusing the buffers.
    pub(crate) fn set(&mut self, text: &str, case_sensitive: bool) {
        self.case_sensitive = case_sensitive;
        self.chars.clear();
        self.chars.extend(text.chars().map(|c| if case_sensitive { c } else { fold(c) }));
        self.fail.clear();
        self.fail.resize(self.chars.len(), 0);
        let mut k = 0;
        for i in 1..self.chars.len() {
            while k > 0 && self.chars[i] != self.chars[k] {
                k = self.fail[k - 1] as usize;
            }
            if self.chars[i] == self.chars[k] {
                k += 1;
            }
            self.fail[i] = k as u32;
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// Chars in the query: a match spans at most this many rows.
    pub(crate) fn len(&self) -> usize {
        self.chars.len()
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.chars.capacity() * size_of::<char>() + self.fail.capacity() * size_of::<u32>()
    }
}

/// Logical lines between two looks at the clock.
const CLOCK_EVERY: u32 = 64;

/// Matches `query` in the streamed text and hands each match to `emit`.
/// `emit` returning `false` stops the scan at the end of the logical line;
/// so does `deadline`, looked at every `CLOCK_EVERY` lines.
pub(crate) struct Matcher<'a, E: FnMut(Match) -> bool> {
    query: &'a Query,
    /// Positions of the last `query.len()` chars, by char index modulo it.
    ring: &'a mut Vec<(u64, u16)>,
    /// Query chars matched so far.
    k: usize,
    /// Chars seen.
    i: usize,
    emit: E,
    deadline: Option<Instant>,
    lines: u32,
    stop: bool,
    /// The scan stopped for the deadline (not for `emit`).
    pub(crate) timed_out: bool,
}

impl<'a, E: FnMut(Match) -> bool> Matcher<'a, E> {
    pub(crate) fn new(query: &'a Query, ring: &'a mut Vec<(u64, u16)>, deadline: Option<Instant>, emit: E) -> Self {
        ring.clear();
        ring.resize(query.len().max(1), (0, 0));
        Self { query, ring, k: 0, i: 0, emit, deadline, lines: 0, stop: false, timed_out: false }
    }
}

impl<E: FnMut(Match) -> bool> Sink for Matcher<'_, E> {
    #[inline]
    fn ch(&mut self, c: char, line: u64, col: u16, width: u16) {
        let q = &self.query.chars;
        if q.is_empty() {
            return;
        }
        let c = if self.query.case_sensitive { c } else { fold(c) };
        while self.k > 0 && q[self.k] != c {
            self.k = self.query.fail[self.k - 1] as usize;
        }
        if q[self.k] == c {
            self.k += 1;
        }
        let m = q.len();
        self.ring[self.i % m] = (line, col);
        self.i += 1;
        if self.k == m {
            self.k = 0;
            let (l0, c0) = self.ring[self.i % m];
            let found =
                Match { line: l0, col: c0, rows: (line - l0).min(u16::MAX as u64) as u16, end_col: col + width };
            if !(self.emit)(found) {
                self.stop = true;
            }
        }
    }

    #[inline]
    fn brk(&mut self, _next: u64) -> bool {
        self.k = 0;
        if self.stop {
            return false;
        }
        self.lines += 1;
        if self.lines.is_multiple_of(CLOCK_EVERY)
            && let Some(d) = self.deadline
            && Instant::now() >= d
        {
            self.timed_out = true;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Matches of `query` in `lines` (each a logical line, one row each).
    fn find(query: &str, case_sensitive: bool, lines: &[&str]) -> Vec<(u64, u16, u16)> {
        let mut q = Query::default();
        q.set(query, case_sensitive);
        let mut ring = Vec::new();
        let mut out = Vec::new();
        let mut m = Matcher::new(&q, &mut ring, None, |m: Match| {
            out.push((m.line, m.col, m.end_col));
            true
        });
        for (i, l) in lines.iter().enumerate() {
            for (col, c) in l.chars().enumerate() {
                m.ch(c, i as u64, col as u16, 1);
            }
            m.brk(i as u64 + 1);
        }
        out
    }

    #[test]
    fn literal_and_non_overlapping() {
        assert_eq!(find("ab", false, &["xxabyab", "ab"]), [(0, 2, 4), (0, 5, 7), (1, 0, 2)]);
        // "aaaa" holds two "aa", not three.
        assert_eq!(find("aa", false, &["aaaa"]), [(0, 0, 2), (0, 2, 4)]);
        // KMP falls back inside a partial match.
        assert_eq!(find("abab", false, &["abababab"]), [(0, 0, 4), (0, 4, 8)]);
        assert_eq!(find("aab", false, &["aaab"]), [(0, 1, 4)]);
        // Not across a line break.
        assert_eq!(find("ab", false, &["xa", "bx"]), []);
        assert_eq!(find("", false, &["abc"]), []);
    }

    #[test]
    fn case_folding_is_simple() {
        assert_eq!(find("hello", false, &["HeLLo"]).len(), 1);
        assert_eq!(find("hello", true, &["HeLLo"]).len(), 0);
        // İ folds to i (the first char of "i̇").
        assert_eq!(find("i", false, &["İ"]).len(), 1);
        assert_eq!(find("İ", false, &["i"]).len(), 1);
        // ß is its own lowercase: it does not match "ss"; ẞ folds to ß.
        assert_eq!(find("ß", false, &["ss"]).len(), 0);
        assert_eq!(find("ss", false, &["ß"]).len(), 0);
        assert_eq!(find("ß", false, &["ẞ"]).len(), 1);
        // Σ folds to σ; the final ς is a char of its own.
        assert_eq!(find("σ", false, &["Σ"]).len(), 1);
        assert_eq!(find("Σ", false, &["σ"]).len(), 1);
        assert_eq!(find("Σ", false, &["ς"]).len(), 0);
    }

    #[test]
    fn layout_wraps_wide_chars_like_row_end() {
        let mut l = Layout::new(3, 10);
        assert_eq!(l.place(1), (10, 0));
        assert_eq!(l.place(1), (10, 1));
        // A wide char does not fit the last column.
        assert_eq!(l.place(2), (11, 0));
        assert_eq!(l.place(1), (11, 2));
        assert_eq!(l.place(1), (12, 0));
        // Wider than the row: it still takes one.
        let mut l = Layout::new(1, 0);
        assert_eq!(l.place(2), (0, 0));
        assert_eq!(l.place(1), (1, 0));
    }
}
