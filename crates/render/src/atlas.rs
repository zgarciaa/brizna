//! CPU side of the glyph atlas: space allocation and the glyph cache.
//! The GPU texture lives in the backend.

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
const ASCII_SLOTS: usize = 128 * ASCII_FONTS;

#[inline]
fn ascii_slot(ch: u32, font: u8) -> Option<usize> {
    (ch < 128 && (font as usize) < ASCII_FONTS).then(|| font as usize * 128 + ch as usize)
}

pub struct GlyphCache {
    /// Fast path for ASCII: index = font * 128 + ch.
    ascii: Box<[Option<GlyphEntry>; ASCII_SLOTS]>,
    other: HashMap<(u32, u8), GlyphEntry>,
    alloc: BucketedAtlasAllocator,
    size: u32,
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
            ascii: Box::new([None; ASCII_SLOTS]),
            other: HashMap::new(),
            alloc: BucketedAtlasAllocator::new(size2(INITIAL_SIZE as i32, INITIAL_SIZE as i32)),
            size: INITIAL_SIZE,
        }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    #[inline]
    pub fn get(&self, ch: u32, font: u8) -> Option<GlyphEntry> {
        match ascii_slot(ch, font) {
            Some(i) => self.ascii[i],
            None => self.other.get(&(ch, font)).copied(),
        }
    }

    pub fn insert(&mut self, ch: u32, font: u8, entry: GlyphEntry) {
        match ascii_slot(ch, font) {
            Some(i) => self.ascii[i] = Some(entry),
            None => {
                self.other.insert((ch, font), entry);
            }
        }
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

    /// Drops every glyph (keeps the current texture size).
    pub fn clear(&mut self) {
        self.ascii.fill(None);
        self.other.clear();
        self.alloc.clear();
    }

    /// Drops every glyph and goes back to `INITIAL_SIZE`, also giving back
    /// the map's capacity (minimized window). The caller recreates the
    /// texture at that size.
    pub fn reset(&mut self) {
        self.ascii.fill(None);
        self.other = HashMap::new();
        self.alloc = BucketedAtlasAllocator::new(size2(INITIAL_SIZE as i32, INITIAL_SIZE as i32));
        self.size = INITIAL_SIZE;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_roundtrip() {
        let mut c = GlyphCache::new();
        let e = GlyphEntry { x: 1, y: 2, w: 3, h: 4, left: 0, top: 5 };
        c.insert('a' as u32, 1, e);
        c.insert('─' as u32, 0, e);
        c.insert('a' as u32, 5, e);
        c.insert('a' as u32, 8, e);
        assert_eq!(c.get('a' as u32, 1), Some(e));
        assert_eq!(c.get('a' as u32, 5), Some(e));
        assert_eq!(c.get('a' as u32, 8), Some(e));
        assert_eq!(c.get('a' as u32, 0), None);
        assert_eq!(c.get('a' as u32, 4), None);
        assert_eq!(c.get('─' as u32, 0), Some(e));
        c.clear();
        assert_eq!(c.get('a' as u32, 1), None);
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
        let e = GlyphEntry { x: 1, y: 2, w: 3, h: 4, left: 0, top: 5 };
        c.insert('a' as u32, 0, e);
        c.insert('─' as u32, 0, e);
        c.grow(INITIAL_SIZE * 2);
        c.reset();
        assert_eq!(c.size(), INITIAL_SIZE);
        assert_eq!(c.get('a' as u32, 0), None);
        assert_eq!(c.get('─' as u32, 0), None);
        // The allocator matches the size again: a glyph that only fits after
        // growing asks to grow.
        assert!(matches!(c.allocate(INITIAL_SIZE, 10), Alloc::Grow(n) if n == INITIAL_SIZE * 2));
        assert!(matches!(c.allocate(60, 60), Alloc::At(..)));
    }
}
