//! Embedded Hack fonts, cell metrics and glyph rasterization with swash.
//!
//! The TTFs are `include_bytes!`'d: they live in the image's read-only
//! section, which is shared and file-backed, so they don't count as private
//! memory.
//!
//! The faces are parsed once; each window draws with a font set (`FontId`):
//! the sizes for its scale and their metrics. Windows at the same scale
//! share a set.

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

/// At most this many font sets (one per distinct scale) at once.
pub const MAX_SETS: usize = 4;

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

/// One set of font sizes (the terminal font with its line height, and the
/// UI text) in physical px: what a window at one scale draws with.
/// Returned by `Renderer::font`, valid until `Renderer::release_font`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FontId(u8);

impl FontId {
    pub fn index(self) -> u8 {
        self.0
    }
}

/// The sizes of a set and their metrics.
#[derive(Clone, Copy, Debug)]
struct FontSet {
    px: f32,
    line_height: f32,
    ui_px: f32,
    metrics: CellMetrics,
    ui_metrics: UiMetrics,
    /// Holders (windows): the set goes when the last one releases it.
    refs: u32,
}

/// What `Text::acquire` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acquired {
    /// A set with these sizes existed.
    Shared,
    /// A new set.
    New,
    /// Every slot is taken: the set nearest in size is shared.
    Nearest,
}

pub struct Text {
    /// The faces, once for every set.
    fonts: [FontRef<'static>; 4],
    ctx: ScaleContext,
    image: Image,
    sets: [Option<FontSet>; MAX_SETS],
}

impl Default for Text {
    fn default() -> Self {
        Self::new()
    }
}

impl Text {
    pub fn new() -> Self {
        let fonts = HACK.map(|data| FontRef::from_index(data, 0).expect("embedded Hack font is valid"));
        Self { fonts, ctx: ScaleContext::new(), image: Image::new(), sets: [None; MAX_SETS] }
    }

    /// The set for these sizes (`px` the terminal font, `ui_px` the UI
    /// text's, both physical): the existing one for equal sizes, else a new
    /// one, else (all `MAX_SETS` taken) the one nearest in `px`. Each call
    /// takes a reference that `release` gives back.
    pub fn acquire(&mut self, px: f32, line_height: f32, ui_px: f32) -> (FontId, Acquired) {
        let same = |s: &FontSet| s.px == px && s.line_height == line_height && s.ui_px == ui_px;
        let (i, how) = if let Some(i) = self.sets.iter().position(|s| s.as_ref().is_some_and(same)) {
            (i, Acquired::Shared)
        } else if let Some(i) = self.sets.iter().position(Option::is_none) {
            let metrics = compute_metrics(&self.fonts[0], px, line_height);
            let ui_metrics = compute_ui_metrics(&self.fonts[0], ui_px);
            self.sets[i] = Some(FontSet { px, line_height, ui_px, metrics, ui_metrics, refs: 0 });
            (i, Acquired::New)
        } else {
            let dist = |i: usize| self.sets[i].map_or(f32::INFINITY, |s| (s.px - px).abs());
            let i = (0..MAX_SETS).min_by(|&a, &b| dist(a).total_cmp(&dist(b))).unwrap_or(0);
            (i, Acquired::Nearest)
        };
        if let Some(s) = self.sets[i].as_mut() {
            s.refs += 1;
        }
        (FontId(i as u8), how)
    }

    /// Gives back a reference taken by `acquire`. Returns `true` when that
    /// was the last one and the set is gone (its glyphs must go too).
    pub fn release(&mut self, id: FontId) -> bool {
        let Some(slot) = self.sets.get_mut(id.0 as usize) else { return false };
        let Some(s) = slot.as_mut() else { return false };
        s.refs = s.refs.saturating_sub(1);
        if s.refs > 0 {
            return false;
        }
        *slot = None;
        true
    }

    /// Live sets.
    pub fn sets(&self) -> usize {
        self.sets.iter().flatten().count()
    }

    /// The set `id`, or any live one if it is gone (a stale id draws at the
    /// wrong size rather than failing).
    fn set(&self, id: FontId) -> &FontSet {
        self.sets
            .get(id.0 as usize)
            .and_then(Option::as_ref)
            .or_else(|| self.sets.iter().flatten().next())
            .expect("no font set: `Renderer::font` was never called")
    }

    /// Terminal font size of set `id`, physical px.
    pub fn px(&self, id: FontId) -> f32 {
        self.set(id).px
    }

    pub fn metrics(&self, id: FontId) -> CellMetrics {
        self.set(id).metrics
    }

    pub fn ui_metrics(&self, id: FontId) -> UiMetrics {
        self.set(id).ui_metrics
    }

    /// Rasterizes `ch` at set `id`'s sizes into an 8-bit alpha mask, at the
    /// UI size for the `UI_*` ids. Falls back to the regular face if the
    /// styled one lacks the glyph; uses `.notdef` when no face has it
    /// (DirectWrite fallback comes later). The returned slice is only valid
    /// until the next call.
    pub fn rasterize(&mut self, id: FontId, font: u8, ch: char) -> Option<(Placement, &[u8])> {
        let style = font as usize & 3;
        let mut face = self.fonts[style];
        let mut gid = face.charmap().map(ch);
        if gid == 0 && style != REGULAR as usize {
            face = self.fonts[0];
            gid = face.charmap().map(ch);
        }
        let set = self.set(id);
        let px = if (UI_REGULAR..SPRITE).contains(&font) { set.ui_px } else { set.px };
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

    fn text() -> (Text, FontId) {
        let mut t = Text::new();
        let (f, _) = t.acquire(17.0, 1.2, 13.0);
        (t, f)
    }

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
        let (mut t, f) = text();
        let um = t.ui_metrics(f);
        assert!((7..=9).contains(&um.advance), "{um:?}");
        assert!((14..=17).contains(&um.height) && um.baseline < um.height, "{um:?}");
        let term_h = t.rasterize(f, REGULAR, 'H').unwrap().0.height;
        let ui_h = t.rasterize(f, UI_REGULAR, 'H').unwrap().0.height;
        assert!(ui_h < term_h, "UI {ui_h} vs terminal {term_h}");
        let (p, _) = t.rasterize(f, UI_REGULAR, ELLIPSIS).unwrap();
        assert!(p.width > 0 && p.height > 0, "Hack has no ellipsis");
        assert!(t.rasterize(f, UI_BOLD, 'a').is_some());
    }

    #[test]
    fn metrics_are_sane() {
        let (t, f) = text();
        let m = t.metrics(f);
        assert!((9..=12).contains(&m.width), "{m:?}");
        assert!((19..=22).contains(&m.height), "{m:?}");
        assert!(m.baseline < m.height && m.underline_pos < m.height);
    }

    #[test]
    fn rasterizes_ascii_and_box_drawing() {
        let (mut t, f) = text();
        let (p, data) = t.rasterize(f, REGULAR, 'A').unwrap();
        assert!(p.width > 0 && p.height > 0);
        assert_eq!(data.len(), (p.width * p.height) as usize);
        assert!(t.rasterize(f, BOLD, '─').is_some());
        let (p, _) = t.rasterize(f, REGULAR, ' ').unwrap();
        assert_eq!(p.width * p.height, 0);
    }

    #[test]
    fn sets_are_shared_by_size_and_released() {
        let (mut t, a) = text();
        // Equal sizes share the set; another scale gets its own.
        assert_eq!(t.acquire(17.0, 1.2, 13.0), (a, Acquired::Shared));
        let (b, how) = t.acquire(21.25, 1.2, 16.25);
        assert_eq!(how, Acquired::New);
        assert_ne!(a, b);
        assert!(t.metrics(b).height > t.metrics(a).height);
        assert!(t.ui_metrics(b).advance > t.ui_metrics(a).advance);
        let ha = t.rasterize(a, REGULAR, 'H').unwrap().0.height;
        let hb = t.rasterize(b, REGULAR, 'H').unwrap().0.height;
        assert!(hb > ha, "{hb} vs {ha}");
        // A line height of its own is another set.
        assert_eq!(t.acquire(17.0, 1.5, 13.0).1, Acquired::New);
        assert_eq!(t.sets(), 3);
        // Two references to `a`: the first release keeps it.
        assert!(!t.release(a));
        assert_eq!(t.metrics(a), cell_metrics(17.0, 1.2));
        assert!(t.release(a));
        assert_eq!(t.sets(), 2);
        // Its slot is free again.
        assert_eq!(t.acquire(34.0, 1.2, 26.0), (a, Acquired::New));
        // A stale id falls back to a live set; releasing it again is a no-op.
        assert!(t.release(b));
        assert!(!t.release(b));
        assert!(t.metrics(b).width > 0);
    }

    #[test]
    fn a_fifth_size_shares_the_nearest_set() {
        let mut t = Text::new();
        let ids: Vec<_> = [10.0, 20.0, 30.0, 40.0].iter().map(|&px| t.acquire(px, 1.2, 13.0).0).collect();
        assert_eq!(t.sets(), MAX_SETS);
        let (id, how) = t.acquire(28.0, 1.2, 13.0);
        assert_eq!((id, how), (ids[2], Acquired::Nearest));
        assert_eq!(t.px(id), 30.0);
        // It holds a reference: the set's first holder leaving keeps it.
        assert!(!t.release(ids[2]));
        assert!(t.release(id));
    }
}
