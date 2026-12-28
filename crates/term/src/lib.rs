//! Terminal state: compact cells, deduplicated styles, grid, scrollback and
//! the VT parser.

pub mod blocks;
pub mod cell;
pub mod corpus;
pub mod grapheme;
pub mod grid;
mod hash;
mod hints;
pub mod link;
mod osc52;
mod reflow;
pub mod scrollback;
pub mod search;
pub mod style;
mod tables;
mod term;
pub mod url;

pub use blocks::{Block, BlockEvents, BlockList, CardRows, LinePos, Mark};
pub use cell::Cell;
pub use grapheme::GraphemeTable;
pub use link::{Link, LinkTable};
pub use search::Match;
pub use style::{Attrs, Color, Style, StyleId, StyleTable};
pub use tables::Tables;
pub use term::{
    CursorStyle, Cwd, CwdKind, Finished, Hint, Hints, LinkHit, LinkSpan, MATCH_CAP, Modes, MouseMode, Notices,
    PromptInfo, SearchHit, SearchStatus, SearchStep, SelectionKind, SelectionView, Side, Term, ViewLayout,
    WORD_SEPARATORS,
};
