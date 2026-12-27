//! Rendering: a backend-neutral `Frame` per pane and `Scene` per window,
//! plus the `Renderer` trait, with a direct Direct3D 11 backend.
//!
//! The app fills each pane's `Frame` (resolved colors, one entry per cell)
//! while holding the terminal lock for as short as possible, and the
//! window's `Scene` (UI primitives), then hands both to the renderer
//! outside the lock.

mod atlas;
pub mod d3d11;
pub mod emoji;
mod fallback;
mod scene;
mod sprite;
pub mod text;

pub use d3d11::{D3D11Gpu, D3D11Surface};
pub use scene::{Prim, Rect, Scene};
pub use text::{CellMetrics, FontId, UiMetrics};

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
    /// The char is followed by U+FE0F in its cluster: emoji presentation.
    pub const EMOJI_VS: u16 = 1 << 10;
    /// The char is followed by U+FE0E in its cluster: text presentation.
    pub const TEXT_VS: u16 = 1 << 11;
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
    pub cursor: Option<FrameCursor>,
    /// The pane's area in physical px: nothing it draws leaves it, and it
    /// is filled with `default_bg` where that differs from the scene's
    /// clear color.
    pub rect: Rect,
    /// Offset of the first cell from `rect`'s top-left, physical px (x, y).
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
        // Small text leaves room for many times the cells of large one.
        if self.cells.capacity() > 2 * cols * rows {
            self.cells = Vec::new();
        }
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

/// Bytes of GPU texture each glyph atlas holds (`mem-bench`'s
/// `bench:atlas`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtlasBytes {
    /// The coverage masks, one byte per texel.
    pub r8: usize,
    /// Color glyphs (emoji), four bytes per texel; 0 until the first one.
    pub rgba: usize,
}

/// A GPU shared by every window of the process; each window draws into its
/// own `Surface`. Construction is backend specific (`D3D11Gpu::new`,
/// `D3D11Gpu::create_surface`).
pub trait Renderer {
    type Surface;
    /// A font set for these sizes in physical px (the terminal font with
    /// its line height, and the UI text): the existing one for equal sizes,
    /// else a new one. At most `text::MAX_SETS` exist; past that the set
    /// nearest in size is shared (logged). Each call takes a reference that
    /// `release_font` gives back.
    fn font(&mut self, px: f32, line_height: f32, ui_px: f32) -> Result<FontId>;
    /// Gives back a reference to set `id`; the last one removes the set and
    /// its cached glyphs (their atlas space comes back when there is no room
    /// left, or at `trim`) and the color atlas, whose glyphs every live set
    /// draws again on demand.
    fn release_font(&mut self, id: FontId);
    /// The font families asked, in order, for a char Hack lacks before the
    /// system fallback (`font.fallback`). A change drops every cached
    /// glyph; the same list is a no-op. Nothing is loaded until a char
    /// needs it.
    fn set_fallback(&mut self, families: &[String]);
    /// Whether emoji are drawn in color (`font.color_emoji`, on by
    /// default). Off, they are drawn as monochrome masks and the color
    /// atlas is never created; turning it off drops the atlas.
    fn set_color_emoji(&mut self, on: bool);
    fn cell_metrics(&self, id: FontId) -> CellMetrics;
    fn ui_metrics(&self, id: FontId) -> UiMetrics;
    /// New backbuffer size in physical px. Zero sizes are ignored.
    fn resize(&mut self, surface: &mut Self::Surface, width: u32, height: u32) -> Result<()>;
    /// Draws `scene.under`, then each pane clipped to its `rect`, then
    /// `scene.over`, all with the font set `scene.font`, into the surface's
    /// back buffer. `panes` is walked again if the atlas has to be reset
    /// midway.
    fn draw<'f, I>(&mut self, surface: &mut Self::Surface, scene: &Scene, panes: I) -> Result<()>
    where
        I: Iterator<Item = &'f Frame> + Clone;
    /// Presents what `draw` drew; waits for the display (vsync).
    fn present(&mut self, surface: &mut Self::Surface) -> Result<Presented>;
    /// Asks whether a frame would be seen now, without drawing one.
    fn probe(&mut self, surface: &mut Self::Surface) -> Result<Presented>;
    /// Releases a closing window's surface now: its swapchain is freed
    /// once nothing is bound to it and the context has flushed.
    fn drop_surface(&mut self, surface: Self::Surface);
    /// Releases what a minimized window does not need: its back buffers
    /// (the swapchain shrinks to 1×1 until the next `resize`).
    fn trim_surface(&mut self, surface: &mut Self::Surface);
    /// Releases what no window needs while none is visible: the instance
    /// buffer, the color atlas, an R8 atlas grown past its initial size (or
    /// holding a removed set's glyphs) and the driver's transient memory.
    fn trim(&mut self);
    /// The size of every glyph atlas texture.
    fn atlas_bytes(&self) -> AtlasBytes;
}
