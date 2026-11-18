//! Terminal state: compact cells, deduplicated styles, grid, scrollback and
//! the VT parser.

pub mod cell;
pub mod corpus;
pub mod grid;
pub mod style;
mod term;

pub use cell::Cell;
pub use style::{Attrs, Color, Style, StyleId, StyleTable};
pub use term::{CursorStyle, Modes, MouseMode, Term};
