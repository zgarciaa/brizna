//! Terminal state: compact cells, deduplicated styles, grid, scrollback and
//! the VT parser.

pub mod blocks;
pub mod cell;
pub mod corpus;
pub mod grapheme;
pub mod grid;
mod osc52;
mod reflow;
pub mod scrollback;
pub mod style;
mod tables;
mod term;

pub use blocks::{Block, BlockEvents, BlockList, LinePos, Mark};
pub use cell::Cell;
pub use grapheme::GraphemeTable;
pub use style::{Attrs, Color, Style, StyleId, StyleTable};
pub use tables::Tables;
pub use term::{
    CursorStyle, Cwd, CwdKind, Modes, MouseMode, PromptInfo, SelectionKind, SelectionView, Side, Term, WORD_SEPARATORS,
};
