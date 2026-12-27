//! CPU side of the glyph atlases: space allocation and the glyph cache.
//! The GPU textures live in the backend.
//!
//! Glyphs are cached per font set (`text::FontId`): the same char at two
//! scales is two entries. Every set shares the atlases: the R8 one for
//! coverage masks, always there, and the RGBA one for color glyphs
//! (emoji), opened at the first one and closed by `reset` or
//! `drop_color`.

use crate::text::MAX_SETS;
use etagere::{BucketedAtlasAllocator, size2};
use std::collections::HashMap;

/// The R8 atlas: 256 KiB, growing to 4 MiB.
pub const INITIAL_SIZE: u32 = 512;
pub const MAX_SIZE: u32 = 2048;
/// The RGBA atlas: 256 KiB at its first glyph, growing to 4 MiB.
pub const RGBA_INITIAL_SIZE: u32 = 256;
pub const RGBA_MAX_SIZE: u32 = 1024;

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
    /// In the RGBA atlas (premultiplied color), else a mask in the R8 one.
    pub color: bool,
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

/// One square texture's free space.
struct Space {
    alloc: BucketedAtlasAllocator,
    size: u32,
    max: u32,
}

impl Space {
    fn new(size: u32, max: u32) -> Self {
        Self { alloc: BucketedAtlasAllocator::new(size2(size as i32, size as i32)), size, max }
    }

    fn allocate(&mut self, w: u32, h: u32) -> Alloc {
        match self.alloc.allocate(size2(w as i32 + 1, h as i32 + 1)) {
            Some(a) => Alloc::At(a.rectangle.min.x as u16, a.rectangle.min.y as u16),
            None if self.size < self.max => Alloc::Grow(self.size * 2),
            None => Alloc::Full,
        }
    }

    fn grow(&mut self, new_size: u32) {
        self.alloc.grow(size2(new_size as i32, new_size as i32));
        self.size = new_size;
    }
}

pub struct GlyphCache {
    /// Fast path for ASCII, per set (allocated on its first glyph): index =
    /// font * 128 + ch.
    ascii: [Option<Box<Ascii>>; MAX_SETS],
    /// Everything else, keyed by (char, font, set).
    other: HashMap<(u32, u8, u8), GlyphEntry>,
    r8: Space,
    /// `None` until the first color glyph (`open_rgba`).
    rgba: Option<Space>,
    /// A set was removed since the last `clear` or `reset`: its atlas space
    /// is still taken.
    stale: bool,
}

pub enum Alloc {
    At(u16, u16),
    /// No room: grow the texture to the given size and retry.
    Grow(u32),
    /// Already at its largest, or part of it is a removed set's: clear
    /// everything and start over.
    Full,
}

impl GlyphCache {
    pub fn new() -> Self {
        Self {
            ascii: [const { None }; MAX_SETS],
            other: HashMap::new(),
            r8: Space::new(INITIAL_SIZE, MAX_SIZE),
            rgba: None,
            stale: false,
        }
    }

    /// The R8 atlas' side.
    pub fn size(&self) -> u32 {
        self.r8.size
    }

    /// The RGBA atlas' side, `None` while it is closed.
    pub fn rgba_size(&self) -> Option<u32> {
        self.rgba.as_ref().map(|s| s.size)
    }

    /// Opens the RGBA atlas at `RGBA_INITIAL_SIZE` (the caller creates its
    /// texture). A no-op if it is open.
    pub fn open_rgba(&mut self) {
        self.rgba.get_or_insert_with(|| Space::new(RGBA_INITIAL_SIZE, RGBA_MAX_SIZE));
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
    /// atlas space comes back at the next `clear` or `reset`, at the latest
    /// when there is no room.
    pub fn remove_set(&mut self, set: u8) {
        if let Some(t) = self.ascii.get_mut(set as usize) {
            *t = None;
        }
        self.other.retain(|&(_, _, s), _| s != set);
        self.stale = true;
    }

    /// Closes the RGBA atlas and drops every color glyph; the masks stay.
    /// The caller drops the texture.
    pub fn drop_color(&mut self) {
        if self.rgba.take().is_some() {
            // Color glyphs are never ASCII: they are all in `other`.
            self.other.retain(|_, e| !e.color);
        }
    }

    /// Reserves `w`×`h` px (plus 1 px of padding to avoid bleeding) in the
    /// RGBA atlas for a color glyph, else in the R8 one. A closed RGBA
    /// atlas is `Full` (`open_rgba` first), and so is an R8 one with no room
    /// while a removed set's glyphs hold some: a text size changed notch by
    /// notch clears it instead of growing it. Only the live ones come back,
    /// and they grow it if they do not fit.
    pub fn allocate(&mut self, w: u32, h: u32, color: bool) -> Alloc {
        let stale = self.stale && !color;
        match self.space(color) {
            Some(s) => match s.allocate(w, h) {
                Alloc::Grow(_) if stale => Alloc::Full,
                a => a,
            },
            None => Alloc::Full,
        }
    }

    pub fn grow(&mut self, new_size: u32, color: bool) {
        if let Some(s) = self.space(color) {
            s.grow(new_size);
        }
    }

    fn space(&mut self, color: bool) -> Option<&mut Space> {
        if color { self.rgba.as_mut() } else { Some(&mut self.r8) }
    }

    /// Drops every glyph of every set (keeps both atlases and their sizes).
    pub fn clear(&mut self) {
        for t in self.ascii.iter_mut().flatten() {
            t.fill(None);
        }
        self.other.clear();
        self.r8.alloc.clear();
        if let Some(s) = self.rgba.as_mut() {
            s.alloc.clear();
        }
        self.stale = false;
    }

    /// Drops every glyph, takes the R8 atlas back to `INITIAL_SIZE` and
    /// closes the RGBA one, also giving back the map's capacity (no window
    /// visible). The caller recreates the R8 texture if its size changed
    /// and drops the RGBA one.
    pub fn reset(&mut self) {
        for t in self.ascii.iter_mut().flatten() {
            t.fill(None);
        }
        self.other = HashMap::new();
        self.r8 = Space::new(INITIAL_SIZE, MAX_SIZE);
        self.rgba = None;
        self.stale = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const E: GlyphEntry = GlyphEntry { x: 1, y: 2, w: 3, h: 4, left: 0, top: 5, color: false };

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
            match c.allocate(60, 60, false) {
                Alloc::At(..) => {}
                Alloc::Grow(n) => {
                    grew = true;
                    c.grow(n, false);
                }
                Alloc::Full => break,
            }
        }
        assert!(grew);
        assert_eq!(c.size(), MAX_SIZE);
    }

    /// Fills the R8 atlas with 60×60 glyphs until it asks for something.
    fn fill(c: &mut GlyphCache) -> Alloc {
        loop {
            match c.allocate(60, 60, false) {
                Alloc::At(..) => {}
                a => return a,
            }
        }
    }

    #[test]
    fn a_removed_sets_space_is_cleared_before_growing() {
        let mut c = GlyphCache::new();
        c.insert('a' as u32, 0, 0, E);
        c.insert('a' as u32, 0, 1, E);
        c.remove_set(0);
        assert!(matches!(fill(&mut c), Alloc::Full));
        c.clear();
        assert_eq!((c.size(), c.stale()), (INITIAL_SIZE, false));
        assert!(matches!(c.allocate(60, 60, false), Alloc::At(..)));
        // Live glyphs only: it grows.
        assert!(matches!(fill(&mut c), Alloc::Grow(n) if n == INITIAL_SIZE * 2));
        // The RGBA atlas closes with the set, so its space is all live.
        c.open_rgba();
        c.remove_set(1);
        assert!(matches!(c.allocate(RGBA_INITIAL_SIZE, 10, true), Alloc::Grow(_)));
    }

    #[test]
    fn reset_goes_back_to_the_initial_size() {
        let mut c = GlyphCache::new();
        c.insert('a' as u32, 0, 0, E);
        c.insert('─' as u32, 0, 0, E);
        c.grow(INITIAL_SIZE * 2, false);
        c.reset();
        assert_eq!(c.size(), INITIAL_SIZE);
        assert_eq!(c.get('a' as u32, 0, 0), None);
        assert_eq!(c.get('─' as u32, 0, 0), None);
        // The allocator matches the size again: a glyph that only fits after
        // growing asks to grow.
        assert!(matches!(c.allocate(INITIAL_SIZE, 10, false), Alloc::Grow(n) if n == INITIAL_SIZE * 2));
        assert!(matches!(c.allocate(60, 60, false), Alloc::At(..)));
    }

    #[test]
    fn the_rgba_atlas_opens_on_demand_and_grows_apart() {
        let mut c = GlyphCache::new();
        // Closed: nothing to allocate in.
        assert_eq!(c.rgba_size(), None);
        assert!(matches!(c.allocate(20, 20, true), Alloc::Full));
        c.open_rgba();
        assert_eq!(c.rgba_size(), Some(RGBA_INITIAL_SIZE));
        let mut grew = false;
        for _ in 0..10_000 {
            match c.allocate(60, 60, true) {
                Alloc::At(..) => {}
                Alloc::Grow(n) => {
                    grew = true;
                    c.grow(n, true);
                }
                Alloc::Full => break,
            }
        }
        assert!(grew);
        assert_eq!(c.rgba_size(), Some(RGBA_MAX_SIZE));
        // The R8 atlas did not move.
        assert_eq!(c.size(), INITIAL_SIZE);
        // `clear` keeps it open at its size, `reset` closes it.
        c.clear();
        assert_eq!(c.rgba_size(), Some(RGBA_MAX_SIZE));
        assert!(matches!(c.allocate(60, 60, true), Alloc::At(..)));
        c.reset();
        assert_eq!(c.rgba_size(), None);
        c.open_rgba();
        assert_eq!(c.rgba_size(), Some(RGBA_INITIAL_SIZE));
    }

    #[test]
    fn drop_color_keeps_the_masks() {
        let mut c = GlyphCache::new();
        let color = GlyphEntry { color: true, ..E };
        c.open_rgba();
        c.insert('😀' as u32, 9, 0, color);
        c.insert('😀' as u32, 9, 1, color);
        c.insert('❤' as u32, 0, 0, E);
        c.insert('a' as u32, 0, 0, E);
        c.drop_color();
        assert_eq!(c.rgba_size(), None);
        assert_eq!(c.get('😀' as u32, 9, 0), None);
        assert_eq!(c.get('😀' as u32, 9, 1), None);
        assert_eq!(c.get('❤' as u32, 0, 0), Some(E));
        assert_eq!(c.get('a' as u32, 0, 0), Some(E));
    }
}
