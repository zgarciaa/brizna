//! CPU side of the glyph atlas: space allocation and the glyph cache.
//! The GPU texture lives in the backend.
//!
//! Glyphs are cached per font set (`text::FontId`): the same char at two
//! scales is two entries. Every set shares the one atlas.

use crate::text::MAX_SETS;
use etagere::{BucketedAtlasAllocator, size2};
use std::collections::HashMap;

pub const INITIAL_SIZE: u32 = 512;
pub const MAX_SIZE: u32 = 2048;

/// Where a glyph lives in the atlas and how to place it in a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphEntry {
    pub x: u16,
    pub y: u16,
    /// 0 = nothing to draw (e.g. space).
    pub w: u16,
    pub h: u16,
    /// Offset from the pen position: `left` to the right, `top` above the baseline.
    pub left: i16,
    pub top: i16,
}

/// Font ids with an ASCII fast path: Hack 0–3 and the UI text 4–7
/// (sprites, id 8, are never ASCII).
const ASCII_FONTS: usize = 8;
/// Per set: 1024 entries, ~14 KB.
const ASCII_SLOTS: usize = 128 * ASCII_FONTS;

type Ascii = [Option<GlyphEntry>; ASCII_SLOTS];

#[inline]
fn ascii_slot(ch: u32, font: u8) -> Option<usize> {
    (ch < 128 && (font as usize) < ASCII_FONTS).then(|| font as usize * 128 + ch as usize)
}

pub struct GlyphCache {
    /// Fast path for ASCII, per set (allocated on its first glyph): index =
    /// font * 128 + ch.
    ascii: [Option<Box<Ascii>>; MAX_SETS],
    /// Everything else, keyed by (char, font, set).
    other: HashMap<(u32, u8, u8), GlyphEntry>,
    alloc: BucketedAtlasAllocator,
    size: u32,
    /// A set was removed since the last `clear` or `reset`: its atlas space
    /// is still taken.
    stale: bool,
}

pub enum Alloc {
    At(u16, u16),
    /// No room: grow the texture to the given size and retry.
    Grow(u32),
    /// Already at `MAX_SIZE`: clear everything and start over.
    Full,
}

impl GlyphCache {
    pub fn new() -> Self {
        Self {
            ascii: [const { None }; MAX_SETS],
            other: HashMap::new(),
            alloc: BucketedAtlasAllocator::new(size2(INITIAL_SIZE as i32, INITIAL_SIZE as i32)),
            size: INITIAL_SIZE,
            stale: false,
        }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// A removed set's glyphs still take atlas space.
    pub fn stale(&self) -> bool {
        self.stale
    }

    #[inline]
    pub fn get(&self, ch: u32, font: u8, set: u8) -> Option<GlyphEntry> {
        match (ascii_slot(ch, font), self.ascii.get(set as usize)) {
            (Some(i), Some(table)) => table.as_ref()?[i],
            _ => self.other.get(&(ch, font, set)).copied(),
        }
    }

    pub fn insert(&mut self, ch: u32, font: u8, set: u8, entry: GlyphEntry) {
        match (ascii_slot(ch, font), self.ascii.get_mut(set as usize)) {
            (Some(i), Some(table)) => table.get_or_insert_with(|| Box::new([None; ASCII_SLOTS]))[i] = Some(entry),
            _ => {
                self.other.insert((ch, font, set), entry);
            }
        }
    }

    /// Drops the glyphs of a set that is gone (its ASCII table too). Their
    /// atlas space comes back at the next `clear` or `reset`.
    pub fn remove_set(&mut self, set: u8) {
        if let Some(t) = self.ascii.get_mut(set as usize) {
            *t = None;
        }
        self.other.retain(|&(_, _, s), _| s != set);
        self.stale = true;
    }

    /// Reserves `w`×`h` px (plus 1 px of padding to avoid bleeding).
    pub fn allocate(&mut self, w: u32, h: u32) -> Alloc {
        match self.alloc.allocate(size2(w as i32 + 1, h as i32 + 1)) {
            Some(a) => Alloc::At(a.rectangle.min.x as u16, a.rectangle.min.y as u16),
            None if self.size < MAX_SIZE => Alloc::Grow(self.size * 2),
            None => Alloc::Full,
        }
    }

    pub fn grow(&mut self, new_size: u32) {
        self.alloc.grow(size2(new_size as i32, new_size as i32));
        self.size = new_size;
    }

    /// Drops every glyph of every set (keeps the current texture size).
    pub fn clear(&mut self) {
        for t in self.ascii.iter_mut().flatten() {
            t.fill(None);
        }
        self.other.clear();
        self.alloc.clear();
        self.stale = false;
    }

    /// Drops every glyph and goes back to `INITIAL_SIZE`, also giving back
    /// the map's capacity (no window visible). The caller recreates the
    /// texture if its size changed.
    pub fn reset(&mut self) {
        for t in self.ascii.iter_mut().flatten() {
            t.fill(None);
        }
        self.other = HashMap::new();
        self.alloc = BucketedAtlasAllocator::new(size2(INITIAL_SIZE as i32, INITIAL_SIZE as i32));
        self.size = INITIAL_SIZE;
        self.stale = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const E: GlyphEntry = GlyphEntry { x: 1, y: 2, w: 3, h: 4, left: 0, top: 5 };

    #[test]
    fn cache_roundtrip() {
        let mut c = GlyphCache::new();
        c.insert('a' as u32, 1, 0, E);
        c.insert('─' as u32, 0, 0, E);
        c.insert('a' as u32, 5, 0, E);
        c.insert('a' as u32, 8, 0, E);
        assert_eq!(c.get('a' as u32, 1, 0), Some(E));
        assert_eq!(c.get('a' as u32, 5, 0), Some(E));
        assert_eq!(c.get('a' as u32, 8, 0), Some(E));
        assert_eq!(c.get('a' as u32, 0, 0), None);
        assert_eq!(c.get('a' as u32, 4, 0), None);
        assert_eq!(c.get('─' as u32, 0, 0), Some(E));
        c.clear();
        assert_eq!(c.get('a' as u32, 1, 0), None);
        // Out-of-range sets are kept apart and never panic.
        c.insert('a' as u32, 0, 9, E);
        assert_eq!(c.get('a' as u32, 0, 9), Some(E));
    }

    #[test]
    fn sets_have_their_own_entries() {
        let mut c = GlyphCache::new();
        let f = GlyphEntry { w: 7, ..E };
        // The same chars in two sets: two entries each, ASCII and not.
        for (set, e) in [(0, E), (1, f)] {
            c.insert('H' as u32, 0, set, e);
            c.insert('─' as u32, 8, set, e);
            c.insert('…' as u32, 4, set, e);
        }
        for (set, e) in [(0, E), (1, f)] {
            assert_eq!(c.get('H' as u32, 0, set), Some(e));
            assert_eq!(c.get('─' as u32, 8, set), Some(e));
            assert_eq!(c.get('…' as u32, 4, set), Some(e));
        }
        assert_eq!(c.get('H' as u32, 0, 2), None);
        // Removing a set removes its entries only.
        assert!(!c.stale());
        c.remove_set(0);
        assert!(c.stale());
        assert_eq!(c.get('H' as u32, 0, 0), None);
        assert_eq!(c.get('─' as u32, 8, 0), None);
        assert_eq!(c.get('…' as u32, 4, 0), None);
        assert_eq!(c.get('H' as u32, 0, 1), Some(f));
        assert_eq!(c.get('─' as u32, 8, 1), Some(f));
        assert_eq!(c.get('…' as u32, 4, 1), Some(f));
        // The slot takes a new set from scratch.
        c.insert('H' as u32, 1, 0, E);
        assert_eq!(c.get('H' as u32, 1, 0), Some(E));
        assert_eq!(c.get('H' as u32, 0, 0), None);
        c.reset();
        assert!(!c.stale());
    }

    #[test]
    fn grows_then_fills() {
        let mut c = GlyphCache::new();
        let mut grew = false;
        for _ in 0..10_000 {
            match c.allocate(60, 60) {
                Alloc::At(..) => {}
                Alloc::Grow(n) => {
                    grew = true;
                    c.grow(n);
                }
                Alloc::Full => break,
            }
        }
        assert!(grew);
        assert_eq!(c.size(), MAX_SIZE);
    }

    #[test]
    fn reset_goes_back_to_the_initial_size() {
        let mut c = GlyphCache::new();
        c.insert('a' as u32, 0, 0, E);
        c.insert('─' as u32, 0, 0, E);
        c.grow(INITIAL_SIZE * 2);
        c.reset();
        assert_eq!(c.size(), INITIAL_SIZE);
        assert_eq!(c.get('a' as u32, 0, 0), None);
        assert_eq!(c.get('─' as u32, 0, 0), None);
        // The allocator matches the size again: a glyph that only fits after
        // growing asks to grow.
        assert!(matches!(c.allocate(INITIAL_SIZE, 10), Alloc::Grow(n) if n == INITIAL_SIZE * 2));
        assert!(matches!(c.allocate(60, 60), Alloc::At(..)));
    }
}
