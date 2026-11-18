//! Deduplicated styles. Each cell stores only a 16-bit `StyleId`.
//!
//! Phase 0: one table per terminal, never collected. Phase 1 moves to a
//! per-page table with refcounts so styles no cell uses anymore are freed.

use std::collections::HashMap;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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

pub struct StyleTable {
    styles: Vec<Style>,
    lookup: HashMap<Style, StyleId>,
}

impl Default for StyleTable {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleTable {
    pub fn new() -> Self {
        Self { styles: vec![Style::default()], lookup: HashMap::new() }
    }

    /// Returns the style id, inserting it if needed. Id 0 is always the
    /// default style. Returns 0 when the table is full.
    pub fn intern(&mut self, style: Style) -> StyleId {
        if style == Style::default() {
            return 0;
        }
        if let Some(&id) = self.lookup.get(&style) {
            return id;
        }
        if self.styles.len() > StyleId::MAX as usize {
            return 0;
        }
        let id = self.styles.len() as StyleId;
        self.styles.push(style);
        self.lookup.insert(style, id);
        id
    }

    #[inline]
    pub fn get(&self, id: StyleId) -> &Style {
        self.styles.get(id as usize).unwrap_or(&self.styles[0])
    }

    pub fn len(&self) -> usize {
        self.styles.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
