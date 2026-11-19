//! Rendering: a backend-neutral `Frame` description plus the `Renderer`
//! trait, with a direct Direct3D 11 backend.
//!
//! The app fills a `Frame` (resolved colors, one entry per cell) while
//! holding the terminal lock for as short as possible, then hands it to the
//! renderer outside the lock.

mod atlas;
pub mod d3d11;
mod sprite;
pub mod text;

pub use d3d11::D3D11Renderer;
pub use text::CellMetrics;

/// Per-cell flags in `FrameCell::flags`.
pub mod cell_flags {
    pub const BOLD: u16 = 1 << 0;
    pub const ITALIC: u16 = 1 << 1;
    pub const UNDERLINE: u16 = 1 << 2;
    pub const DOUBLE_UNDERLINE: u16 = 1 << 3;
    pub const STRIKE: u16 = 1 << 4;
    /// First half of a double-width char.
    pub const WIDE: u16 = 1 << 5;
    /// Second half of a double-width char (draw nothing).
    pub const SPACER: u16 = 1 << 6;
    pub const CURLY: u16 = 1 << 7;
    pub const DOTTED: u16 = 1 << 8;
    pub const DASHED: u16 = 1 << 9;
}

/// A cell with fully resolved colors (packed RGBA, see `brizna_theme::Rgba`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameCell {
    /// Unicode scalar; 0 = nothing to draw.
    pub ch: u32,
    pub fg: u32,
    pub bg: u32,
    /// Underline color (all underline styles; strikethrough uses `fg`).
    pub ul: u32,
    pub flags: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Bar,
    Block,
    Underline,
    /// Outline, used while the window is unfocused.
    HollowBlock,
}

#[derive(Clone, Copy, Debug)]
pub struct FrameCursor {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    pub color: u32,
    /// Glyph color under a block cursor.
    pub text_color: u32,
}

/// Everything needed to draw one pane.
#[derive(Default)]
pub struct Frame {
    pub cols: usize,
    pub rows: usize,
    /// Row-major, `cols * rows` entries.
    pub cells: Vec<FrameCell>,
    pub default_bg: u32,
    /// Glyph coverage contrast boost of the theme (0 = linear).
    pub text_contrast: f32,
    pub cursor: Option<FrameCursor>,
    /// Padding in physical px (x, y).
    pub padding: [f32; 2],
}

impl Frame {
    /// Resizes the cell buffer. Returns `true` if the size changed (callers
    /// must then refill every row).
    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        if cols == self.cols && rows == self.rows {
            return false;
        }
        self.cols = cols;
        self.rows = rows;
        self.cells.clear();
        self.cells.resize(cols * rows, FrameCell { bg: self.default_bg, ..Default::default() });
        true
    }

    #[inline]
    pub fn row_mut(&mut self, row: usize) -> &mut [FrameCell] {
        &mut self.cells[row * self.cols..(row + 1) * self.cols]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GpuPreference {
    #[default]
    LowPower,
    HighPerformance,
    System,
}

#[derive(Debug)]
pub enum RenderError {
    /// The GPU device was removed or reset; recreate the renderer.
    DeviceLost,
    Backend(String),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::DeviceLost => f.write_str("GPU device lost"),
            RenderError::Backend(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for RenderError {}

pub type Result<T> = std::result::Result<T, RenderError>;

/// Whether a presented frame (or a test present) can be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    Shown,
    /// The window is occluded (`DXGI_STATUS_OCCLUDED`): stop drawing and
    /// `probe` until it is shown again.
    Occluded,
}

pub trait Renderer {
    fn cell_metrics(&self) -> CellMetrics;
    /// New backbuffer size in physical px. Zero sizes are ignored.
    fn resize(&mut self, width: u32, height: u32) -> Result<()>;
    /// New font size in physical px (e.g. after a DPI change).
    fn set_font(&mut self, px: f32, line_height: f32) -> Result<()>;
    fn render(&mut self, frame: &Frame) -> Result<Presented>;
    /// Asks whether a frame would be seen now, without drawing one.
    fn probe(&mut self) -> Result<Presented>;
    /// Releases what a minimized window does not need: the instance buffer,
    /// the back buffers (the swapchain shrinks to 1×1 until the next
    /// `resize`) and an atlas grown past its initial size.
    fn trim(&mut self);
}
