//! Read-only view used to resolve a cell's style id and grapheme index.
//! Rows handed out by `Term` come with the `Tables` their ids belong to
//! (today the terminal's own; scrollback pages will bring their own).

use crate::cell::Cell;
use crate::grapheme::GraphemeTable;
use crate::style::{Style, StyleTable};

#[derive(Clone, Copy)]
pub struct Tables<'a> {
    styles: &'a StyleTable,
    graphemes: &'a GraphemeTable,
}

impl<'a> Tables<'a> {
    pub(crate) fn new(styles: &'a StyleTable, graphemes: &'a GraphemeTable) -> Self {
        Self { styles, graphemes }
    }

    #[inline]
    pub fn style(&self, cell: Cell) -> &'a Style {
        self.styles.get(cell.style())
    }

    /// Codepoint to draw: the cluster's base char for `GRAPHEME` cells,
    /// `0` for empty cells.
    #[inline]
    pub fn base(&self, cell: Cell) -> u32 {
        if cell.is_grapheme() {
            self.cluster(cell).chars().next().map_or(0, |c| if c == ' ' { 0 } else { c as u32 })
        } else {
            cell.codepoint()
        }
    }

    /// Full cluster text of a `GRAPHEME` cell (`""` otherwise).
    #[inline]
    pub fn cluster(&self, cell: Cell) -> &'a str {
        if cell.is_grapheme() { self.graphemes.get(cell.codepoint()) } else { "" }
    }

    /// Appends the cell's text (a space for empty cells, nothing for the
    /// right half of a wide char).
    pub fn push_text(&self, cell: Cell, out: &mut String) {
        if cell.is_spacer() {
            return;
        }
        if cell.is_grapheme() {
            out.push_str(self.cluster(cell));
        } else {
            out.push(cell.ch());
        }
    }
}
