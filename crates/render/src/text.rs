//! Embedded Hack fonts, cell metrics and glyph rasterization with swash.
//!
//! The TTFs are `include_bytes!`'d: they live in the image's read-only
//! section, which is shared and file-backed, so they don't count as private
//! memory.

use swash::scale::{Render, ScaleContext, Source, image::Image};
use swash::zeno::{Format, Placement};
use swash::FontRef;

static HACK: [&[u8]; 4] = [
    include_bytes!("../../../assets/fonts/Hack-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Hack-Bold.ttf"),
    include_bytes!("../../../assets/fonts/Hack-Italic.ttf"),
    include_bytes!("../../../assets/fonts/Hack-BoldItalic.ttf"),
];

pub const REGULAR: u8 = 0;
pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const BOLD_ITALIC: u8 = 3;
/// UI text (tab titles): Hack at the UI size. Ids 6–7 are reserved.
pub const UI_REGULAR: u8 = 4;
pub const UI_BOLD: u8 = 5;
/// Cache slot of the procedural glyphs (`sprite.rs`), drawn the same in
/// every style.
pub const SPRITE: u8 = 8;

/// The UI text's ellipsis (Hack has it).
pub const ELLIPSIS: char = '\u{2026}';

/// UI text geometry in physical px. Hack is monospaced, so every char is
/// one `advance`; a line box is `height` tall with its baseline at
/// `baseline` from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiMetrics {
    pub advance: u32,
    pub height: u32,
    pub baseline: u32,
}

/// How much of `s` fits in `max_cols` advances: `(chars, ellipsis)`. All of
/// its chars if they fit, else the first `max_cols - 1` and an ellipsis.
/// Control chars are skipped and do not count.
pub fn fit(s: &str, max_cols: usize) -> (usize, bool) {
    let n = s.chars().filter(|c| !c.is_control()).count();
    if n <= max_cols { (n, false) } else { (max_cols.saturating_sub(1), max_cols > 0) }
}

/// Cell geometry in physical px (all relative to the cell's top-left).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellMetrics {
    pub width: u32,
    pub height: u32,
    pub baseline: u32,
    pub underline_pos: u32,
    pub underline_thickness: u32,
    pub strike_pos: u32,
}

pub struct Text {
    fonts: [FontRef<'static>; 4],
    ctx: ScaleContext,
    image: Image,
    px: f32,
    ui_px: f32,
    metrics: CellMetrics,
    ui_metrics: UiMetrics,
}

impl Text {
    /// `px` is the terminal font size, `ui_px` the UI text's, both physical.
    pub fn new(px: f32, line_height: f32, ui_px: f32) -> Self {
        let fonts = HACK.map(|data| FontRef::from_index(data, 0).expect("embedded Hack font is valid"));
        let metrics = compute_metrics(&fonts[0], px, line_height);
        let ui_metrics = compute_ui_metrics(&fonts[0], ui_px);
        Self { fonts, ctx: ScaleContext::new(), image: Image::new(), px, ui_px, metrics, ui_metrics }
    }

    pub fn set_size(&mut self, px: f32, line_height: f32, ui_px: f32) {
        self.px = px;
        self.ui_px = ui_px;
        self.metrics = compute_metrics(&self.fonts[0], px, line_height);
        self.ui_metrics = compute_ui_metrics(&self.fonts[0], ui_px);
    }

    pub fn metrics(&self) -> CellMetrics {
        self.metrics
    }

    pub fn ui_metrics(&self) -> UiMetrics {
        self.ui_metrics
    }

    /// Rasterizes `ch` into an 8-bit alpha mask, at the UI size for the
    /// `UI_*` ids. Falls back to the regular face if the styled one lacks
    /// the glyph; uses `.notdef` when no face has it (DirectWrite fallback
    /// comes later). The returned slice is only valid until the next call.
    pub fn rasterize(&mut self, font: u8, ch: char) -> Option<(Placement, &[u8])> {
        let style = font as usize & 3;
        let mut face = self.fonts[style];
        let mut gid = face.charmap().map(ch);
        if gid == 0 && style != REGULAR as usize {
            face = self.fonts[0];
            gid = face.charmap().map(ch);
        }
        let px = if (UI_REGULAR..SPRITE).contains(&font) { self.ui_px } else { self.px };
        let mut scaler = self.ctx.builder(face).size(px).hint(true).build();
        self.image.clear();
        let ok = Render::new(&[Source::Outline]).format(Format::Alpha).render_into(&mut scaler, gid, &mut self.image);
        if !ok {
            return None;
        }
        Some((self.image.placement, &self.image.data))
    }
}

/// Cell metrics for the embedded font, without creating a renderer (lets
/// the app size the grid and spawn the shell while the GPU initializes).
pub fn cell_metrics(px: f32, line_height: f32) -> CellMetrics {
    let font = FontRef::from_index(HACK[0], 0).expect("embedded Hack font is valid");
    compute_metrics(&font, px, line_height)
}

fn compute_metrics(font: &FontRef<'_>, px: f32, line_height: f32) -> CellMetrics {
    let m = font.metrics(&[]).scale(px);
    let gm = font.glyph_metrics(&[]).scale(px);
    let advance = gm.advance_width(font.charmap().map('M'));
    let content = m.ascent + m.descent;
    let width = advance.round().max(1.0) as u32;
    let height = (px * line_height).max(content).round().max(1.0) as u32;
    let baseline = ((height as f32 - content) / 2.0 + m.ascent).round() as u32;
    let underline_thickness = m.stroke_size.round().max(1.0) as u32;
    // OpenType underline offsets are negative (below the baseline).
    let underline_pos = (baseline as f32 - m.underline_offset).round() as u32;
    let underline_pos = underline_pos.min(height.saturating_sub(underline_thickness));
    let strike_pos = (baseline as f32 - m.x_height / 2.0).round() as u32;
    CellMetrics { width, height, baseline, underline_pos, underline_thickness, strike_pos }
}

fn compute_ui_metrics(font: &FontRef<'_>, px: f32) -> UiMetrics {
    let m = font.metrics(&[]).scale(px);
    let gm = font.glyph_metrics(&[]).scale(px);
    let advance = gm.advance_width(font.charmap().map('M')).round().max(1.0) as u32;
    UiMetrics { advance, height: (m.ascent + m.descent).round().max(1.0) as u32, baseline: m.ascent.round() as u32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_cuts_with_an_ellipsis() {
        assert_eq!(fit("pwsh", 10), (4, false));
        assert_eq!(fit("pwsh", 4), (4, false));
        assert_eq!(fit("pwsh", 3), (2, true));
        assert_eq!(fit("pwsh", 1), (0, true));
        assert_eq!(fit("pwsh", 0), (0, false));
        assert_eq!(fit("", 0), (0, false));
        // Controls are skipped and do not count.
        assert_eq!(fit("a\u{7}b\u{9b}c", 3), (3, false));
        assert_eq!(fit("ñandú — ok", 6), (5, true));
    }

    #[test]
    fn ui_text_has_its_own_size() {
        let mut t = Text::new(17.0, 1.2, 13.0);
        let um = t.ui_metrics();
        assert!((7..=9).contains(&um.advance), "{um:?}");
        assert!((14..=17).contains(&um.height) && um.baseline < um.height, "{um:?}");
        let term_h = t.rasterize(REGULAR, 'H').unwrap().0.height;
        let ui_h = t.rasterize(UI_REGULAR, 'H').unwrap().0.height;
        assert!(ui_h < term_h, "UI {ui_h} vs terminal {term_h}");
        let (p, _) = t.rasterize(UI_REGULAR, ELLIPSIS).unwrap();
        assert!(p.width > 0 && p.height > 0, "Hack has no ellipsis");
        assert!(t.rasterize(UI_BOLD, 'a').is_some());
    }

    #[test]
    fn metrics_are_sane() {
        let t = Text::new(17.0, 1.2, 13.0);
        let m = t.metrics();
        assert!((9..=12).contains(&m.width), "{m:?}");
        assert!((19..=22).contains(&m.height), "{m:?}");
        assert!(m.baseline < m.height && m.underline_pos < m.height);
    }

    #[test]
    fn rasterizes_ascii_and_box_drawing() {
        let mut t = Text::new(17.0, 1.2, 13.0);
        let (p, data) = t.rasterize(REGULAR, 'A').unwrap();
        assert!(p.width > 0 && p.height > 0);
        assert_eq!(data.len(), (p.width * p.height) as usize);
        assert!(t.rasterize(BOLD, '─').is_some());
        let (p, _) = t.rasterize(REGULAR, ' ').unwrap();
        assert_eq!(p.width * p.height, 0);
    }
}
