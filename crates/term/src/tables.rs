//! Read-only view used to resolve a cell's style id and grapheme index.
//! Rows handed out by `Term` come with the `Tables` their ids belong to:
//! the terminal's own for screen rows, the page's for scrollback rows.

use crate::cell::Cell;
use crate::grapheme::GraphemeTable;
use crate::style::{Style, StyleTable};

#[derive(Clone, Copy)]
enum Clusters<'a> {
    Table(&'a GraphemeTable),
    /// Cluster `id` is `text[ends[id - 1]..ends[id]]`.
    Arena {
        text: &'a str,
        ends: &'a [u32],
    },
}

#[derive(Clone, Copy)]
pub struct Tables<'a> {
    /// Indexed by style id; never empty (`[0]` is the default style).
    styles: &'a [Style],
    clusters: Clusters<'a>,
}

impl<'a> Tables<'a> {
    pub(crate) fn new(styles: &'a StyleTable, graphemes: &'a GraphemeTable) -> Self {
        Self { styles: styles.as_slice(), clusters: Clusters::Table(graphemes) }
    }

    /// Tables of a scrollback page.
    pub(crate) fn arena(styles: &'a [Style], text: &'a str, ends: &'a [u32]) -> Self {
        debug_assert!(!styles.is_empty() && ends.first() == Some(&0));
        Self { styles, clusters: Clusters::Arena { text, ends } }
    }

    #[inline]
    pub fn style(&self, cell: Cell) -> &'a Style {
        self.styles.get(cell.style() as usize).unwrap_or(&self.styles[0])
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
        if !cell.is_grapheme() {
            return "";
        }
        let id = cell.codepoint() as usize;
        match self.clusters {
            Clusters::Table(t) => t.get(id as u32),
            Clusters::Arena { text, ends } => match (id.checked_sub(1).and_then(|i| ends.get(i)), ends.get(id)) {
                (Some(&a), Some(&b)) => text.get(a as usize..b as usize).unwrap_or(""),
                _ => "",
            },
        }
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
