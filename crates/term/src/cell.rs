//! A cell packed into 8 bytes.
//!
//! ```text
//!  63      56 55          40 39          24 23 21 20               0
//! ┌──────────┬──────────────┬──────────────┬─────┬──────────────────┐
//! │ reserved │   link_id    │   style_id   │flags│    codepoint     │
//! └──────────┴──────────────┴──────────────┴─────┴──────────────────┘
//! ```
//! `codepoint == 0` -> empty cell (drawn as a space).

use crate::style::StyleId;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Cell(u64);

const CP_MASK: u64 = (1 << 21) - 1;
const FLAG_SHIFT: u32 = 21;
const FLAG_MASK: u64 = 0b111;
const STYLE_SHIFT: u32 = 24;
const LINK_SHIFT: u32 = 40;
const U16: u64 = 0xffff;

/// Double-width char (occupies this cell and the next one).
pub const WIDE: u8 = 0b001;
/// Second half of a wide char.
pub const SPACER: u8 = 0b010;
/// `codepoint` is an index into the grapheme table (`GraphemeTable`).
pub const GRAPHEME: u8 = 0b100;

impl Cell {
    pub const EMPTY: Cell = Cell(0);

    /// A space is stored as an empty cell (codepoint 0): it renders the same
    /// and gets trimmed when the row moves to the scrollback.
    #[inline]
    pub const fn new(ch: char, style: StyleId) -> Self {
        let cp = if ch == ' ' { 0 } else { ch as u64 };
        Self(cp | (style as u64) << STYLE_SHIFT)
    }

    /// Empty cell with a style (e.g. colored background after an erase, BCE).
    #[inline]
    pub const fn blank(style: StyleId) -> Self {
        Self((style as u64) << STYLE_SHIFT)
    }

    /// Cell holding grapheme cluster `id` (see `GraphemeTable`). `id` must be
    /// non-zero and fit in 21 bits.
    #[inline]
    pub const fn cluster(id: u32, style: StyleId) -> Self {
        Self((id as u64 & CP_MASK) | (GRAPHEME as u64) << FLAG_SHIFT | (style as u64) << STYLE_SHIFT)
    }

    #[inline]
    pub const fn with_flags(self, flags: u8) -> Self {
        Self(self.0 & !(FLAG_MASK << FLAG_SHIFT) | ((flags as u64 & FLAG_MASK) << FLAG_SHIFT))
    }

    #[inline]
    pub const fn with_style(self, style: StyleId) -> Self {
        Self(self.0 & !(U16 << STYLE_SHIFT) | (style as u64) << STYLE_SHIFT)
    }

    #[inline]
    pub const fn with_link(self, link: u16) -> Self {
        Self(self.0 & !(U16 << LINK_SHIFT) | (link as u64) << LINK_SHIFT)
    }

    /// The codepoint, or the cluster index for `GRAPHEME` cells (resolve
    /// those through `Tables`).
    #[inline]
    pub const fn codepoint(self) -> u32 {
        (self.0 & CP_MASK) as u32
    }

    /// Char to draw (`' '` when empty). Not meaningful for `GRAPHEME` cells:
    /// use `Tables::base` / `Tables::push_text`.
    #[inline]
    pub fn ch(self) -> char {
        match self.codepoint() {
            0 => ' ',
            cp => char::from_u32(cp).unwrap_or('\u{fffd}'),
        }
    }

    #[inline]
    pub const fn flags(self) -> u8 {
        ((self.0 >> FLAG_SHIFT) & FLAG_MASK) as u8
    }

    #[inline]
    pub const fn style(self) -> StyleId {
        ((self.0 >> STYLE_SHIFT) & U16) as StyleId
    }

    #[inline]
    pub const fn link(self) -> u16 {
        ((self.0 >> LINK_SHIFT) & U16) as u16
    }

    #[inline]
    pub const fn is_wide(self) -> bool {
        self.flags() & WIDE != 0
    }

    #[inline]
    pub const fn is_spacer(self) -> bool {
        self.flags() & SPACER != 0
    }

    #[inline]
    pub const fn is_grapheme(self) -> bool {
        self.flags() & GRAPHEME != 0
    }

    /// Flags, style and link: equal for two cells that differ only in their
    /// char (a whole run of text at once).
    #[inline]
    pub(crate) const fn attr_bits(self) -> u64 {
        self.0 >> FLAG_SHIFT
    }

    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Reinterprets a word written with `raw` (the scrollback stores its
    /// segment headers in the same buffer as its cells).
    #[inline]
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

impl std::fmt::Debug for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cell({:?} s{} f{:03b})", self.ch(), self.style(), self.flags())
    }
}

/// Length without the trailing `EMPTY` cells.
pub fn trimmed_len(cells: &[Cell]) -> usize {
    cells.iter().rposition(|c| *c != Cell::EMPTY).map_or(0, |i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_is_8_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 8);
    }

    #[test]
    fn roundtrip() {
        let c = Cell::new('é', 1234).with_flags(WIDE).with_link(777);
        assert_eq!(c.ch(), 'é');
        assert_eq!(c.style(), 1234);
        assert_eq!(c.link(), 777);
        assert!(c.is_wide() && !c.is_spacer());
        let c = c.with_flags(SPACER);
        assert!(!c.is_wide() && c.is_spacer());
        assert_eq!((c.ch(), c.style(), c.link()), ('é', 1234, 777));
    }

    #[test]
    fn max_codepoint_and_ids() {
        let c = Cell::new('\u{10ffff}', u16::MAX).with_link(u16::MAX).with_flags(0b111);
        assert_eq!(c.codepoint(), 0x10ffff);
        assert_eq!(c.style(), u16::MAX);
        assert_eq!(c.link(), u16::MAX);
        assert_eq!(c.flags(), 0b111);
    }

    #[test]
    fn cluster_cell() {
        let c = Cell::cluster(0x1f_ffff, 9).with_flags(WIDE | GRAPHEME);
        assert!(c.is_grapheme() && c.is_wide());
        assert_eq!(c.codepoint(), 0x1f_ffff);
        assert_eq!(c.style(), 9);
        assert_ne!(Cell::cluster(1, 0), Cell::EMPTY);
    }

    #[test]
    fn empty() {
        assert_eq!(Cell::EMPTY.ch(), ' ');
        assert_eq!(Cell::blank(0), Cell::EMPTY);
        assert_ne!(Cell::blank(3), Cell::EMPTY);
        let row = [Cell::new('a', 0), Cell::blank(2), Cell::EMPTY, Cell::EMPTY];
        assert_eq!(trimmed_len(&row), 2);
        assert_eq!(trimmed_len(&[Cell::EMPTY; 4]), 0);
    }
}
