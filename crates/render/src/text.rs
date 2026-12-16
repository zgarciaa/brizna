//! Embedded Hack fonts, cell metrics and glyph rasterization with swash.
//!
//! The TTFs are `include_bytes!`'d: they live in the image's read-only
//! section, which is shared and file-backed, so they don't count as private
//! memory.
//!
//! The faces are parsed once; each window draws with a font set (`FontId`):
//! the sizes for its scale and their metrics. Windows at the same scale
//! share a set.
//!
//! A char Hack lacks goes to the fallback faces (`fallback.rs`), and is
//! fitted into its one or two cells (`fit_scale`, `place`). A char in emoji
//! presentation (`EMOJI`, `UI_EMOJI`) is drawn in color from Segoe UI
//! Emoji: premultiplied RGBA instead of a mask.

use crate::fallback::{self, Fallback};
use swash::FontRef;
use swash::scale::{
    Render, ScaleContext, Source, StrikeWith,
    image::{Content, Image},
};
use swash::zeno::Format;
use unicode_width::UnicodeWidthChar;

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
/// UI text (tab titles): Hack at the UI size. Id 7 is reserved.
pub const UI_REGULAR: u8 = 4;
pub const UI_BOLD: u8 = 5;
/// An emoji in UI text, in color at the UI size.
pub const UI_EMOJI: u8 = 6;
/// Cache slot of the procedural glyphs (`sprite.rs`), drawn the same in
/// every style.
pub const SPRITE: u8 = 8;
/// A char in emoji presentation in a cell, in color, the same in every
/// style.
pub const EMOJI: u8 = 9;

/// The UI text's ellipsis (Hack has it).
pub const ELLIPSIS: char = '\u{2026}';

/// At most this many font sets (one per distinct scale) at once.
pub const MAX_SETS: usize = 4;

/// UI text geometry in physical px. Hack is monospaced, so every char is
/// one `advance` (a wide char two, see `cols`); a line box is `height` tall
/// with its baseline at `baseline` from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiMetrics {
    pub advance: u32,
    pub height: u32,
    pub baseline: u32,
}

/// Advances a char takes in UI text: 2 for a wide char (by
/// `unicode-width`, as the terminal's wcwidth), else 1.
pub fn cols(c: char) -> usize {
    c.width().unwrap_or(1).clamp(1, 2)
}

/// How much of `s` fits in `max_cols` advances: `(chars, ellipsis)`. All of
/// its chars if they fit, else as many as fit in `max_cols - 1` and an
/// ellipsis. Wide chars take two advances; control chars are skipped and
/// do not count.
pub fn fit(s: &str, max_cols: usize) -> (usize, bool) {
    let chars = || s.chars().filter(|c| !c.is_control());
    if chars().map(cols).sum::<usize>() <= max_cols {
        return (chars().count(), false);
    }
    if max_cols == 0 {
        return (0, false);
    }
    let mut used = 0;
    let n = chars().take_while(|&c| {
        used += cols(c);
        used < max_cols
    });
    (n.count(), true)
}

/// Where a fallback glyph goes: `width` px across (its cells), `height`
/// tall, the baseline `baseline` px from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub width: u32,
    pub height: u32,
    pub baseline: u32,
}

/// The size factor that fits a glyph's `w`×`h` ink box into `slot`: 1 when
/// it fits, else the largest ratio by which a side is over. The advance
/// does not count: symbol fonts (Segoe UI Symbol) give their glyphs wide
/// side bearings, and fitting those shrank a triangle to a third of the
/// cell.
pub fn fit_scale(w: u32, h: u32, slot: Slot) -> f32 {
    let (sw, sh) = (slot.width as f32, slot.height as f32);
    let mut s = 1.0f32;
    if w as f32 > sw {
        s = s.min(sw / w as f32);
    }
    if h as f32 > sh {
        s = s.min(sh / h as f32);
    }
    s
}

/// Where a `w`×`h` glyph whose ink starts `top` px above the baseline goes
/// in `slot`: `(left, top)`, `left` from the slot's left edge and `top`
/// above its baseline. Centered across; on the baseline, moved up or down
/// only as far as needed to stay inside.
pub fn place(w: u32, h: u32, top: i32, slot: Slot) -> (i32, i32) {
    let left = (slot.width as i32 - w as i32).max(0) / 2;
    let y = (slot.baseline as i32 - top).clamp(0, (slot.height as i32 - h as i32).max(0));
    (left, slot.baseline as i32 - y)
}

/// A rasterized glyph: `w`×`h` px, `left` px right of the pen and `top` px
/// above the baseline. Its pixels are `Text::mask`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raster {
    pub w: u32,
    pub h: u32,
    pub left: i32,
    pub top: i32,
    /// Premultiplied RGBA, 4 bytes a pixel; else an 8-bit mask.
    pub color: bool,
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
    /// For the chars Hack lacks; DirectWrite is set up on the first one.
    fallback: Fallback,
}

impl Default for Text {
    fn default() -> Self {
        Self::new()
    }
}

impl Text {
    pub fn new() -> Self {
        let fonts = HACK.map(|data| FontRef::from_index(data, 0).expect("embedded Hack font is valid"));
        Self {
            fonts,
            ctx: ScaleContext::new(),
            image: Image::new(),
            sets: [None; MAX_SETS],
            fallback: Fallback::new(&[]),
        }
    }

    /// The families asked before the system fallback (`font.fallback`).
    /// Returns `true` if they changed: the fallback state starts over, and
    /// the caller must drop the glyphs it cached.
    pub fn set_fallback(&mut self, families: &[String]) -> bool {
        if self.fallback.names() == families {
            return false;
        }
        self.fallback = Fallback::new(families);
        true
    }

    /// Whether a char has needed the fallback (DirectWrite is loaded).
    pub fn fallback_active(&self) -> bool {
        self.fallback.active()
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

    /// Rasterizes `ch` at set `id`'s sizes into an 8-bit alpha mask
    /// (`mask`), at the UI size for the `UI_*` ids. The first face with the
    /// char draws it: the styled Hack face, Hack Regular, then the fallback
    /// faces, whose glyph is fitted into `span` cells (UI advances); none
    /// draws Hack's `.notdef`. For `EMOJI` and `UI_EMOJI`, Segoe UI Emoji
    /// (`fallback::COLOR`) draws it in color, fitted the same way; a char
    /// no fallback face has is drawn as a mask from Hack.
    pub fn rasterize(&mut self, id: FontId, font: u8, ch: char, span: u32) -> Option<Raster> {
        let color = font == EMOJI || font == UI_EMOJI;
        let style = if color { REGULAR } else { font & 3 };
        let ui = (UI_REGULAR..SPRITE).contains(&font);
        let set = *self.set(id);
        let px = if ui { set.ui_px } else { set.px };
        let mut face = self.fonts[style as usize];
        let mut gid = face.charmap().map(ch);
        if gid == 0 && style != REGULAR {
            face = self.fonts[0];
            gid = face.charmap().map(ch);
        }
        if gid == 0 || color {
            let span = span.clamp(1, 2);
            let slot = if ui {
                let m = set.ui_metrics;
                Slot { width: m.advance * span, height: m.height, baseline: m.baseline }
            } else {
                let m = set.metrics;
                Slot { width: m.width * span, height: m.height, baseline: m.baseline }
            };
            let style = if color { style | fallback::COLOR } else { style };
            let Self { fallback, ctx, image, .. } = self;
            if let Some(r) = rasterize_fallback(fallback, ctx, image, ch, style, px, slot) {
                return Some(r);
            }
        }
        render(&mut self.ctx, &mut self.image, face, gid, px, false)
    }

    /// The pixels of the last `rasterize`, row-major: `w * h` bytes of
    /// mask, or `w * h * 4` of premultiplied RGBA for a color glyph.
    pub fn mask(&self) -> &[u8] {
        &self.image.data
    }

    #[cfg(test)]
    pub(crate) fn fallback_mut(&mut self) -> &mut Fallback {
        &mut self.fallback
    }
}

/// What a color glyph is drawn from, in order: the COLR layers with the
/// font's first palette, an embedded color bitmap, else a plain mask.
const COLOR_SOURCES: [Source; 3] = [Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline];

/// Renders glyph `gid` of `face` at `px` into `image`: a mask, or with
/// `color` premultiplied RGBA when the face has a color form of it.
fn render(
    ctx: &mut ScaleContext,
    image: &mut Image,
    face: FontRef<'_>,
    gid: u16,
    px: f32,
    color: bool,
) -> Option<Raster> {
    // Hinting moves each COLR layer on its own: the layers would drift
    // apart by a pixel.
    let mut scaler = ctx.builder(face).size(px).hint(!color).build();
    image.clear();
    let sources: &[Source] = if color { &COLOR_SOURCES } else { &COLOR_SOURCES[2..] };
    let ok = Render::new(sources).format(Format::Alpha).render_into(&mut scaler, gid, image);
    let is_color = image.content == Content::Color;
    // The layers are composited premultiplied; a bitmap comes straight.
    if is_color && matches!(image.source, Source::ColorBitmap(_)) {
        for px in image.data.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    let p = image.placement;
    ok.then_some(Raster { w: p.width, h: p.height, left: p.left, top: p.top, color: is_color })
}

/// Rasterizes `ch` with the fallback face that has it, at `px` or smaller
/// so that it fits `slot`, placed in it, in color with `fallback::COLOR`
/// in `style`. `None` if no face has it.
fn rasterize_fallback(
    fallback: &mut Fallback,
    ctx: &mut ScaleContext,
    image: &mut Image,
    ch: char,
    style: u8,
    px: f32,
    slot: Slot,
) -> Option<Raster> {
    let id = fallback.face_for(ch, style)?;
    let (data, index) = fallback.data(id)?;
    let face = FontRef::from_index(data, index as usize)?;
    let gid = face.charmap().map(ch);
    if gid == 0 {
        return None;
    }
    let mut size = px;
    let color = style & fallback::COLOR != 0;
    let mut r = render(ctx, image, face, gid, size, color)?;
    // The ink's middle at full size, in px above the baseline (doubled).
    let middle2 = 2 * r.top - r.h as i32;
    // Hinting can round the smaller glyph up by a pixel: try again.
    for _ in 0..4 {
        let s = fit_scale(r.w, r.h, slot);
        if s >= 1.0 {
            break;
        }
        size *= s * 0.98;
        r = render(ctx, image, face, gid, size, color)?;
    }
    // A glyph scaled down keeps its middle where it was, instead of
    // shrinking toward the baseline (an arrow or a triangle would sit low
    // next to the text).
    let top = if size < px { (middle2 + r.h as i32 + 1).div_euclid(2) } else { r.top };
    let (left, top) = place(r.w, r.h, top, slot);
    Some(Raster { left, top, ..r })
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
    fn fit_counts_wide_chars_as_two() {
        assert_eq!(cols('a'), 1);
        assert_eq!(cols('漢'), 2);
        assert_eq!(cols('😀'), 2);
        // Combining marks still take an advance of their own.
        assert_eq!(cols('\u{301}'), 1);
        assert_eq!(fit("漢字", 4), (2, false));
        assert_eq!(fit("漢字", 3), (1, true));
        assert_eq!(fit("漢字", 2), (0, true));
        assert_eq!(fit("a漢字", 4), (2, true));
        assert_eq!(fit("ab漢", 3), (2, true));
        assert_eq!(fit("한국어 탭", 9), (5, false));
    }

    /// The cell sizes of the sprite tests (milestone 5), with a baseline at
    /// about 4/5 of the height.
    const SIZES: [(u32, u32); 6] = [(8, 16), (9, 19), (10, 20), (11, 26), (13, 31), (17, 41)];

    fn slot(w: u32, h: u32, span: u32) -> Slot {
        Slot { width: w * span, height: h, baseline: h * 4 / 5 }
    }

    /// Asserts that a `w`×`h` glyph at `(left, top)` stays inside `s` and
    /// is centered across it.
    fn assert_inside(w: u32, h: u32, (left, top): (i32, i32), s: Slot) {
        let y = s.baseline as i32 - top;
        assert!(left >= 0 && left + w as i32 <= s.width as i32, "{w}x{h} at x {left} in {s:?}");
        assert!(y >= 0 && y + h as i32 <= s.height as i32, "{w}x{h} at y {y} in {s:?}");
        assert!((2 * left + w as i32 - s.width as i32).abs() <= 1, "{w}x{h} at x {left} not centered in {s:?}");
    }

    #[test]
    fn fallback_glyphs_fit_their_cells() {
        for (w, h) in SIZES {
            let (one, two) = (slot(w, h, 1), slot(w, h, 2));
            // A narrow glyph that fits is not scaled, and is centered on
            // the baseline.
            let ink = (w - 2, h / 2);
            assert_eq!(fit_scale(ink.0, ink.1, one), 1.0);
            let at = place(ink.0, ink.1, ink.1 as i32, one);
            assert_eq!(at.1, ink.1 as i32, "moved off the baseline");
            assert_inside(ink.0, ink.1, at, one);
            // A CJK glyph: an ink box of 1.5 cells fits two cells
            // unscaled, one only scaled down.
            let (ink_w, ink_h) = (w * 3 / 2, h * 3 / 4);
            assert_eq!(fit_scale(ink_w, ink_h, two), 1.0);
            assert_inside(ink_w, ink_h, place(ink_w, ink_h, ink_h as i32 * 7 / 8, two), two);
            let s = fit_scale(ink_w, ink_h, one);
            assert!((s - w as f32 / ink_w as f32).abs() < 1e-6, "{s}");
            let (sw, sh) = ((ink_w as f32 * s) as u32, (ink_h as f32 * s) as u32);
            assert_inside(sw, sh, place(sw, sh, sh as i32, one), one);
            // Taller than the cell: scaled by the height.
            let s = fit_scale(w, h + h / 2, one);
            assert!((s - h as f32 / (h + h / 2) as f32).abs() < 1e-6, "{s}");
            // A glyph that fits but sits too high or too low is moved
            // inside, never past the cell.
            for top in [-(h as i32), 0, h as i32 / 2, 2 * h as i32] {
                assert_inside(w, h / 2, place(w, h / 2, top, one), one);
            }
            assert_inside(2 * w, h, place(2 * w, h, h as i32, two), two);
        }
    }

    /// Asserts that the last fallback raster is inside its cells (`span` of
    /// set `id`) and centered across them.
    fn assert_raster_inside(t: &Text, id: FontId, r: Raster, span: u32) {
        let m = t.metrics(id);
        assert!(r.w > 0 && r.h > 0, "empty raster");
        assert_eq!(t.mask().len(), (r.w * r.h) as usize);
        assert_inside(
            r.w,
            r.h,
            (r.left, r.top),
            Slot { width: m.width * span, height: m.height, baseline: m.baseline },
        );
    }

    #[test]
    fn fallback_chars_draw_in_their_cells() {
        let mut t = Text::new();
        assert!(!t.fallback_active(), "DirectWrite set up before any char needed it");
        // Hack's own glyphs never reach the fallback.
        let (f, _) = t.acquire(17.0, 1.2, 13.0);
        t.rasterize(f, REGULAR, 'A', 1).unwrap();
        t.rasterize(f, BOLD, '─', 1).unwrap();
        assert!(!t.fallback_active());
        for px in [13.0, 15.0, 17.0, 21.25, 25.5, 34.0] {
            let (id, _) = t.acquire(px, 1.2, 13.0);
            let m = t.metrics(id);
            // Hiragana, wide: unscaled, so taller than in one cell.
            let wide = t.rasterize(id, REGULAR, 'あ', 2).unwrap();
            assert_raster_inside(&t, id, wide, 2);
            assert!(wide.h as f32 >= 0.6 * px, "{px} px: あ {wide:?} was scaled");
            let narrow = t.rasterize(id, REGULAR, 'あ', 1).unwrap();
            assert_raster_inside(&t, id, narrow, 1);
            assert!(narrow.h < wide.h && narrow.w <= m.width, "{px} px: {narrow:?} vs {wide:?}");
            // Korean, the control pictures and an emoji (as a mask).
            for (ch, span) in [('한', 2), ('\u{2409}', 1), ('\u{2424}', 1), ('😀', 2)] {
                let r = t.rasterize(id, REGULAR, ch, span).unwrap_or_else(|| panic!("{ch:?} not rasterized"));
                assert_raster_inside(&t, id, r, span);
                assert!(t.mask().iter().any(|&a| a > 128), "{px} px: {ch:?} has no ink");
            }
            // Bold asks for the bold face; it still fits.
            let r = t.rasterize(id, BOLD, 'あ', 2).unwrap();
            assert_raster_inside(&t, id, r, 2);
            t.release(id);
        }
        assert!(t.fallback_active());
        // UI text: placed in its own advances.
        let p = t.rasterize(f, UI_REGULAR, '漢', 2).unwrap();
        let um = t.ui_metrics(f);
        let s = Slot { width: um.advance * 2, height: um.height, baseline: um.baseline };
        assert_inside(p.w, p.h, (p.left, p.top), s);
    }

    /// Whether a premultiplied RGBA image has a pixel whose channels differ
    /// (a mask tinted by one color would not).
    fn has_hue(rgba: &[u8]) -> bool {
        rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 128 && (p[0].abs_diff(p[1]) > 40 || p[1].abs_diff(p[2]) > 40))
    }

    #[test]
    fn emoji_are_drawn_in_color_in_their_cells() {
        let mut t = Text::new();
        for px in [13.0, 17.0, 21.25, 25.5, 34.0] {
            let (id, _) = t.acquire(px, 1.2, 13.0);
            // Default emoji in their two cells, a text symbol asked in
            // color (U+FE0F) in its one.
            for (ch, span) in [('😀', 2), ('🚀', 2), ('✅', 2), ('\u{2764}', 1), ('\u{26a0}', 1)] {
                let r = t.rasterize(id, EMOJI, ch, span).unwrap_or_else(|| panic!("{ch:?} not rasterized"));
                assert!(r.color, "{px} px: {ch:?} is a mask");
                assert_eq!(t.mask().len(), (r.w * r.h * 4) as usize);
                assert!(has_hue(t.mask()), "{px} px: {ch:?} has no color");
                // Premultiplied: no channel above the alpha.
                assert!(t.mask().as_chunks::<4>().0.iter().all(|p| p[..3].iter().all(|&c| c <= p[3])));
                let m = t.metrics(id);
                let s = Slot { width: m.width * span, height: m.height, baseline: m.baseline };
                assert_inside(r.w, r.h, (r.left, r.top), s);
                // Not shrunk to nothing: at least half the cells' height.
                assert!(r.h * 2 >= m.height.min(m.width * span), "{px} px: {ch:?} {r:?} in {s:?}");
            }
            t.release(id);
        }
        // The text form of the same char is still a mask.
        let (f, _) = t.acquire(17.0, 1.2, 13.0);
        let r = t.rasterize(f, REGULAR, '\u{2764}', 1).unwrap();
        assert!(!r.color);
        assert_eq!(t.mask().len(), (r.w * r.h) as usize);
        // UI text: in color at the UI size, inside its advances.
        let r = t.rasterize(f, UI_EMOJI, '🚀', 2).unwrap();
        assert!(r.color);
        let um = t.ui_metrics(f);
        let s = Slot { width: um.advance * 2, height: um.height, baseline: um.baseline };
        assert_inside(r.w, r.h, (r.left, r.top), s);
    }

    #[test]
    fn changing_the_fallback_families_starts_over() {
        let (mut t, f) = text();
        assert!(!t.set_fallback(&[]));
        t.rasterize(f, REGULAR, 'あ', 2).unwrap();
        assert!(t.fallback_active());
        assert!(!t.set_fallback(&[]), "same families");
        let names = ["No Such Family 1234".to_string()];
        assert!(t.set_fallback(&names));
        assert!(!t.fallback_active(), "the new state is created on the next miss");
        assert!(!t.set_fallback(&names));
        // A family that is not installed is skipped.
        t.rasterize(f, REGULAR, 'あ', 2).unwrap();
        assert!(t.fallback_active());
    }

    #[test]
    fn a_char_nobody_has_draws_notdef_and_is_looked_up_once() {
        let (mut t, f) = text();
        let a = t.rasterize(f, REGULAR, '\u{f115}', 1).unwrap();
        let notdef = t.mask().to_vec();
        let n = t.fallback_mut().lookups();
        assert_eq!(n, 1);
        let b = t.rasterize(f, REGULAR, '\u{f115}', 1).unwrap();
        assert_eq!((a, &notdef[..]), (b, t.mask()));
        assert_eq!(t.fallback_mut().lookups(), n);
        assert!(a.w > 0 && a.h > 0, "Hack's .notdef is a box");
    }

    #[test]
    fn ui_text_has_its_own_size() {
        let (mut t, f) = text();
        let um = t.ui_metrics(f);
        assert!((7..=9).contains(&um.advance), "{um:?}");
        assert!((14..=17).contains(&um.height) && um.baseline < um.height, "{um:?}");
        let term_h = t.rasterize(f, REGULAR, 'H', 1).unwrap().h;
        let ui_h = t.rasterize(f, UI_REGULAR, 'H', 1).unwrap().h;
        assert!(ui_h < term_h, "UI {ui_h} vs terminal {term_h}");
        let p = t.rasterize(f, UI_REGULAR, ELLIPSIS, 1).unwrap();
        assert!(p.w > 0 && p.h > 0, "Hack has no ellipsis");
        assert!(t.rasterize(f, UI_BOLD, 'a', 1).is_some());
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
        let p = t.rasterize(f, REGULAR, 'A', 1).unwrap();
        assert!(p.w > 0 && p.h > 0);
        assert_eq!(t.mask().len(), (p.w * p.h) as usize);
        assert!(t.rasterize(f, BOLD, '─', 1).is_some());
        let p = t.rasterize(f, REGULAR, ' ', 1).unwrap();
        assert_eq!(p.w * p.h, 0);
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
        let ha = t.rasterize(a, REGULAR, 'H', 1).unwrap().h;
        let hb = t.rasterize(b, REGULAR, 'H', 1).unwrap().h;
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
