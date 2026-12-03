//! Read-only view used to resolve a cell's style id, grapheme index and
//! link id. Rows handed out by `Term` come with the `Tables` their ids
//! belong to: the terminal's own for screen rows, the page's for scrollback
//! rows.

use crate::cell::Cell;
use crate::grapheme::GraphemeTable;
use crate::link::{Link, LinkStore, LinkTable};
use crate::style::{Style, StyleTable};

/// Strings by id: a table's, or a page's arena.
#[derive(Clone, Copy)]
enum Strs<'a> {
    Table(&'a GraphemeTable),
    Links(&'a LinkTable),
    /// String `id` is `text[ends[id - 1]..ends[id]]`.
    Arena {
        text: &'a str,
        ends: &'a [u32],
    },
    /// String `id` is the store's `map[id - 1]`.
    Mapped {
        store: &'a LinkStore,
        map: &'a [u32],
    },
    /// No strings.
    Empty,
}

impl<'a> Strs<'a> {
    #[inline]
    fn get(self, id: usize) -> &'a str {
        match self {
            Strs::Table(t) => t.get(id as u32),
            Strs::Links(t) => t.key(id as u16),
            Strs::Arena { text, ends } => match (id.checked_sub(1).and_then(|i| ends.get(i)), ends.get(id)) {
                (Some(&a), Some(&b)) => text.get(a as usize..b as usize).unwrap_or(""),
                _ => "",
            },
            Strs::Mapped { store, map } => id.checked_sub(1).and_then(|i| map.get(i)).map_or("", |&g| store.key(g)),
            Strs::Empty => "",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Tables<'a> {
    /// Indexed by style id; never empty (`[0]` is the default style).
    styles: &'a [Style],
    clusters: Strs<'a>,
    links: Strs<'a>,
}

impl<'a> Tables<'a> {
    pub(crate) fn new(styles: &'a StyleTable, graphemes: &'a GraphemeTable, links: &'a LinkTable) -> Self {
        Self { styles: styles.as_slice(), clusters: Strs::Table(graphemes), links: Strs::Links(links) }
    }

    /// Tables of a scrollback page: its styles, its clusters as an arena
    /// (`text`, `ends`) and its links as slots of the scrollback's store
    /// (`None`: links are not resolved).
    pub(crate) fn arena(
        styles: &'a [Style],
        clusters: (&'a str, &'a [u32]),
        links: Option<(&'a LinkStore, &'a [u32])>,
    ) -> Self {
        debug_assert!(!styles.is_empty() && clusters.1.first() == Some(&0));
        Self {
            styles,
            clusters: Strs::Arena { text: clusters.0, ends: clusters.1 },
            links: links.map_or(Strs::Empty, |(store, map)| Strs::Mapped { store, map }),
        }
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
        self.clusters.get(cell.codepoint() as usize)
    }

    /// The cell's hyperlink, if it has one.
    #[inline]
    pub fn link(&self, cell: Cell) -> Option<Link<'a>> {
        match cell.link() {
            0 => None,
            id => Link::from_key(self.links.get(id as usize)),
        }
    }

    /// The stored key of the cell's link (`""` without one): equal keys are
    /// the same link.
    #[inline]
    pub(crate) fn link_key(&self, cell: Cell) -> &'a str {
        match cell.link() {
            0 => "",
            id => self.links.get(id as usize),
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
