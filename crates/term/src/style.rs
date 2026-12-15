//! Deduplicated styles. Each cell stores only a 16-bit `StyleId`.
//!
//! The terminal's table is garbage-collected by mark-and-sweep (see
//! `State::collect` in `term.rs`): once the live count reaches a threshold,
//! the owner marks every id still referenced and calls `sweep`, which frees
//! the rest for reuse. Writing a cell never touches a refcount.

use crate::hash::FastMap;
use std::hash::{Hash, Hasher};

pub type StyleId = u16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attrs(pub u16);

impl Attrs {
    pub const BOLD: u16 = 1 << 0;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const DOUBLE_UNDERLINE: u16 = 1 << 4;
    pub const CURLY_UNDERLINE: u16 = 1 << 5;
    pub const DOTTED_UNDERLINE: u16 = 1 << 6;
    pub const DASHED_UNDERLINE: u16 = 1 << 7;
    pub const BLINK: u16 = 1 << 8;
    pub const INVERSE: u16 = 1 << 9;
    pub const HIDDEN: u16 = 1 << 10;
    pub const STRIKE: u16 = 1 << 11;
    pub const ANY_UNDERLINE: u16 = Self::UNDERLINE
        | Self::DOUBLE_UNDERLINE
        | Self::CURLY_UNDERLINE
        | Self::DOTTED_UNDERLINE
        | Self::DASHED_UNDERLINE;

    #[inline]
    pub fn has(self, f: u16) -> bool {
        self.0 & f != 0
    }
    #[inline]
    pub fn set(&mut self, f: u16) {
        self.0 |= f;
    }
    #[inline]
    pub fn clear(&mut self, f: u16) {
        self.0 &= !f;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Color,
    pub attrs: Attrs,
}

impl Style {
    /// Style of an erased cell: keeps only the background (BCE).
    pub fn blank_of(&self) -> Style {
        Style { bg: self.bg, ..Style::default() }
    }
}

impl Color {
    /// `kind:2 | payload:24`, distinct for every color.
    #[inline]
    fn packed(self) -> u64 {
        match self {
            Color::Default => 0,
            Color::Indexed(i) => 1 << 24 | i as u64,
            Color::Rgb(r, g, b) => 2 << 24 | (r as u64) << 16 | (g as u64) << 8 | b as u64,
        }
    }
}

/// Two words instead of a field at a time (see `hash.rs`); consistent with
/// `Eq`, as the packing is one-to-one.
impl Hash for Style {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.fg.packed() | self.bg.packed() << 32);
        state.write_u64(self.underline_color.packed() | (self.attrs.0 as u64) << 32);
    }
}

/// Live count at which the first collection runs.
const MIN_GC_AT: usize = 256;
const CAPACITY: usize = StyleId::MAX as usize + 1;

/// Next collection threshold after a sweep left `live` entries: twice the
/// survivors, so collections stay amortized O(1) per insert.
pub(crate) fn next_gc_at(live: usize, min: usize, max: usize) -> usize {
    (live * 2).clamp(min, max)
}

pub struct StyleTable {
    /// Slot 0 is the default style. Freed slots are listed in `free`.
    styles: Vec<Style>,
    lookup: FastMap<Style, StyleId>,
    free: Vec<StyleId>,
    gc_at: usize,
}

impl Default for StyleTable {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleTable {
    pub fn new() -> Self {
        Self { styles: vec![Style::default()], lookup: FastMap::default(), free: Vec::new(), gc_at: MIN_GC_AT }
    }

    /// Id of an already interned style.
    #[inline]
    pub fn find(&self, style: &Style) -> Option<StyleId> {
        if *style == Style::default() { Some(0) } else { self.lookup.get(style).copied() }
    }

    /// Returns the style id, inserting it if needed. Id 0 is always the
    /// default style. Returns 0 when the table is full.
    pub fn intern(&mut self, style: Style) -> StyleId {
        if let Some(id) = self.find(&style) {
            return id;
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.styles[id as usize] = style;
                id
            }
            None if self.styles.len() < CAPACITY => {
                self.styles.push(style);
                (self.styles.len() - 1) as StyleId
            }
            None => return 0,
        };
        self.lookup.insert(style, id);
        id
    }

    #[inline]
    pub fn get(&self, id: StyleId) -> &Style {
        self.styles.get(id as usize).unwrap_or(&self.styles[0])
    }

    /// Live styles, the default one included.
    pub fn len(&self) -> usize {
        self.lookup.len() + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// Every slot, indexed by id (freed slots hold stale styles).
    pub(crate) fn as_slice(&self) -> &[Style] {
        &self.styles
    }

    /// Number of slots (live + free): the size a mark bitset must cover.
    pub(crate) fn slots(&self) -> usize {
        self.styles.len()
    }

    /// The live count reached the threshold: collect before inserting more.
    #[inline]
    pub(crate) fn needs_gc(&self) -> bool {
        self.len() >= self.gc_at
    }

    /// Frees every id whose bit in `marked` is clear (id 0 always stays),
    /// returns trailing free slots to the allocator and resets the threshold.
    pub(crate) fn sweep(&mut self, marked: &[u64]) {
        let is_marked = |id: usize| marked.get(id / 64).is_some_and(|w| w & (1 << (id % 64)) != 0);
        for id in 1..self.styles.len() {
            let st = self.styles[id];
            if !is_marked(id) && self.lookup.get(&st) == Some(&(id as StyleId)) {
                self.lookup.remove(&st);
            }
        }
        // Rebuild the slot list: drop trailing dead slots, list the rest as free.
        let live = |t: &Self, id: usize| t.lookup.get(&t.styles[id]) == Some(&(id as StyleId));
        while self.styles.len() > 1 && !live(self, self.styles.len() - 1) {
            self.styles.pop();
        }
        self.free.clear();
        for id in (1..self.styles.len()).rev() {
            if !live(self, id) {
                self.free.push(id as StyleId);
            }
        }
        if self.styles.capacity() > 2 * self.styles.len() + 64 {
            self.styles.shrink_to_fit();
            self.free.shrink_to_fit();
        }
        self.lookup.shrink_to_fit();
        self.gc_at = next_gc_at(self.len(), MIN_GC_AT, CAPACITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red(i: u8) -> Style {
        Style { fg: Color::Rgb(i, 0, 0), ..Default::default() }
    }

    #[test]
    fn dedup() {
        let mut t = StyleTable::new();
        let red = Style { fg: Color::Indexed(1), ..Default::default() };
        let a = t.intern(red);
        let b = t.intern(red);
        assert_eq!(a, b);
        assert_ne!(a, 0);
        assert_eq!(t.intern(Style::default()), 0);
        assert_eq!(*t.get(a), red);
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn sweep_frees_unmarked_and_reuses_ids() {
        let mut t = StyleTable::new();
        let ids: Vec<_> = (0..10).map(|i| t.intern(red(i))).collect();
        assert_eq!(t.len(), 11);
        // Keep ids[2] and ids[9] only.
        let mut marked = vec![0u64; 1];
        marked[0] |= 1 << ids[2] | 1 << ids[9];
        t.sweep(&marked);
        assert_eq!(t.len(), 3);
        assert_eq!(*t.get(ids[2]), red(2));
        assert_eq!(*t.get(ids[9]), red(9));
        assert_eq!(t.find(&red(3)), None);
        // A new style reuses a freed slot instead of growing.
        let n = t.intern(red(100));
        assert!(n < ids[9]);
        assert_eq!(t.slots(), 11);
    }

    #[test]
    fn sweep_trims_trailing_slots() {
        let mut t = StyleTable::new();
        let a = t.intern(red(1));
        for i in 2..50 {
            t.intern(red(i));
        }
        let marked = [1u64 << a];
        t.sweep(&marked);
        assert_eq!(t.slots(), 2);
        assert_eq!(t.len(), 2);
    }
}
