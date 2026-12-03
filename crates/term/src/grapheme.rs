//! Grapheme clusters: a base char plus the zero-width codepoints that follow
//! it (combining marks, ZWJ, variation selectors). A cell with the
//! `GRAPHEME` flag stores an index into this table instead of a codepoint.
//!
//! Only zero-width codepoints join a cluster, so a cluster is exactly as wide
//! as its base char. Everything reaches us through ConPTY, which lays text
//! out per codepoint (wcwidth style); widening a cluster (VS16, flags,
//! skin tones) would make the cursor drift from where the shell thinks it is.
//! Alacritty follows the same rule.
//!
//! Collected by mark-and-sweep together with the style table.

use crate::style::next_gc_at;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use unicode_width::UnicodeWidthChar;

/// Columns `c` takes in the grid: 0 for a zero-width char (it joins the
/// cluster before it), 1 or 2; `None` for a control char.
pub fn char_width(c: char) -> Option<usize> {
    c.width()
}

/// Joins the cluster before it.
fn joins(c: char) -> bool {
    char_width(c) == Some(0)
}

/// The end of the cluster that starts at byte `i` of `s`, with the grid's
/// clustering: a char with a width and the zero-width chars after it. A
/// control char stands alone, and so do zero-width chars with no such char
/// before them. `i` must be a cluster start; at the end it stays there.
pub fn next_cluster(s: &str, i: usize) -> usize {
    let mut chars = s[i..].char_indices();
    let Some((_, first)) = chars.next() else { return i };
    if char_width(first).is_none() {
        return i + first.len_utf8();
    }
    for (o, c) in chars {
        if !joins(c) {
            return i + o;
        }
    }
    s.len()
}

/// The start of the cluster that ends at byte `i` of `s` (see
/// `next_cluster`); at the start it stays there.
pub fn prev_cluster(s: &str, i: usize) -> usize {
    let mut start = i;
    for (o, c) in s[..i].char_indices().rev() {
        if joins(c) {
            start = o;
            continue;
        }
        if start == i {
            // The cluster's own base char, or a control char.
            return o;
        }
        return if char_width(c).is_some_and(|w| w > 0) { o } else { start };
    }
    start
}

/// Longest cluster kept, in UTF-8 bytes; further zero-width codepoints are
/// dropped (e.g. "zalgo" text).
pub const MAX_CLUSTER_BYTES: usize = 64;

const MIN_GC_AT: usize = 64;
/// Indices must fit in the 21-bit codepoint field of a `Cell`.
const CAPACITY: usize = 1 << 21;

pub(crate) fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

pub struct GraphemeTable {
    /// Slot 0 is never used (a zero codepoint field means "empty cell").
    /// Freed slots hold `""` and are listed in `free`.
    entries: Vec<Box<str>>,
    /// Content hash -> index. On a (rare) hash collision the second cluster
    /// is stored without deduplication.
    lookup: HashMap<u64, u32>,
    free: Vec<u32>,
    gc_at: usize,
    /// Most slots (ids must fit their cell field).
    cap: usize,
}

impl Default for GraphemeTable {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphemeTable {
    pub fn new() -> Self {
        Self::with_cap(CAPACITY)
    }

    /// A table of at most `cap` slots (slot 0 included).
    pub(crate) fn with_cap(cap: usize) -> Self {
        Self { entries: vec![Box::from("")], lookup: HashMap::new(), free: Vec::new(), gc_at: MIN_GC_AT, cap }
    }

    /// Index of `cluster`, inserting it if needed. `None` when full.
    pub fn intern(&mut self, cluster: &str) -> Option<u32> {
        debug_assert!(!cluster.is_empty());
        let h = hash(cluster);
        if let Some(&id) = self.lookup.get(&h)
            && *self.entries[id as usize] == *cluster
        {
            return Some(id);
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.entries[id as usize] = cluster.into();
                id
            }
            None if self.entries.len() < self.cap => {
                self.entries.push(cluster.into());
                (self.entries.len() - 1) as u32
            }
            None => return None,
        };
        self.lookup.entry(h).or_insert(id);
        Some(id)
    }

    /// The cluster text (`""` for an unknown index).
    #[inline]
    pub fn get(&self, id: u32) -> &str {
        self.entries.get(id as usize).map_or("", |s| s)
    }

    /// Live clusters.
    pub fn len(&self) -> usize {
        self.entries.len() - 1 - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn slots(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub(crate) fn needs_gc(&self) -> bool {
        self.len() >= self.gc_at
    }

    /// Frees every index whose bit in `marked` is clear.
    pub(crate) fn sweep(&mut self, marked: &[u64]) {
        let is_marked = |id: usize| marked.get(id / 64).is_some_and(|w| w & (1 << (id % 64)) != 0);
        for id in 1..self.entries.len() {
            if !is_marked(id) && !self.entries[id].is_empty() {
                let h = hash(&self.entries[id]);
                if self.lookup.get(&h) == Some(&(id as u32)) {
                    self.lookup.remove(&h);
                }
                self.entries[id] = Box::from("");
            }
        }
        while self.entries.len() > 1 && self.entries.last().is_some_and(|s| s.is_empty()) {
            self.entries.pop();
        }
        self.free.clear();
        for id in (1..self.entries.len()).rev() {
            if self.entries[id].is_empty() {
                self.free.push(id as u32);
            }
        }
        if self.entries.capacity() > 2 * self.entries.len() + 16 {
            self.entries.shrink_to_fit();
            self.free.shrink_to_fit();
        }
        self.lookup.shrink_to_fit();
        self.gc_at = next_gc_at(self.len(), MIN_GC_AT, self.cap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clusters of `s`, walking forward and backward (they must agree).
    fn clusters(s: &str) -> Vec<&str> {
        let mut fwd = Vec::new();
        let mut i = 0;
        while i < s.len() {
            let j = next_cluster(s, i);
            fwd.push(&s[i..j]);
            i = j;
        }
        let mut back = Vec::new();
        let mut j = s.len();
        while j > 0 {
            let i = prev_cluster(s, j);
            back.push(&s[i..j]);
            j = i;
        }
        back.reverse();
        assert_eq!(fwd, back, "{s:?}");
        fwd
    }

    #[test]
    fn clusters_as_the_grid_makes_them() {
        assert_eq!(clusters("ab"), ["a", "b"]);
        // Combining marks and variation selectors join the char before.
        assert_eq!(clusters("e\u{301}x"), ["e\u{301}", "x"]);
        assert_eq!(clusters("\u{2764}\u{fe0f}"), ["\u{2764}\u{fe0f}"]);
        // Wide chars are one cluster each.
        assert_eq!(clusters("日本"), ["日", "本"]);
        // A ZWJ sequence is one cluster per wide emoji, the ZWJ on the one
        // before it: the grid lays it out per codepoint, as ConPTY does.
        assert_eq!(clusters("👨\u{200d}👩\u{200d}👧"), ["👨\u{200d}", "👩\u{200d}", "👧"]);
        // Control chars stand alone, and zero-width chars after one (or at
        // the start) form their own cluster.
        assert_eq!(clusters("a\nb"), ["a", "\n", "b"]);
        assert_eq!(clusters("\u{301}\u{301}a"), ["\u{301}\u{301}", "a"]);
        assert_eq!(clusters("\n\u{301}a"), ["\n", "\u{301}", "a"]);
        assert_eq!(clusters(""), Vec::<&str>::new());
        assert_eq!(
            (char_width('a'), char_width('日'), char_width('\u{301}'), char_width('\n')),
            (Some(1), Some(2), Some(0), None)
        );
    }

    #[test]
    fn dedup_and_get() {
        let mut t = GraphemeTable::new();
        let a = t.intern("e\u{301}").unwrap();
        let b = t.intern("e\u{301}").unwrap();
        let c = t.intern("a\u{308}").unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, 0);
        assert_eq!(t.get(a), "e\u{301}");
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn sweep_frees_and_reuses() {
        let mut t = GraphemeTable::new();
        let ids: Vec<_> =
            (0..20u32).map(|i| t.intern(&format!("{}\u{301}", char::from(b'a' + i as u8))).unwrap()).collect();
        let marked = [1u64 << ids[3]];
        t.sweep(&marked);
        assert_eq!(t.len(), 1);
        assert_eq!(t.get(ids[3]), "d\u{301}");
        assert_eq!(t.slots(), ids[3] as usize + 1);
        let n = t.intern("z\u{302}").unwrap();
        assert!(n < ids[3]);
        // Re-interning a freed cluster gets a fresh, valid id.
        let again = t.intern("a\u{301}").unwrap();
        assert_eq!(t.get(again), "a\u{301}");
    }
}
