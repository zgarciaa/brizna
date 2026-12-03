//! What a window draws besides its panes: UI primitives in two layers
//! around them. The app owns one `Scene` per window and refills it every
//! frame; `reset` keeps the buffers' capacity, so a steady-state frame
//! allocates nothing.

use crate::text::FontId;
use std::ops::Range;

/// A rectangle in physical px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
}

/// A UI primitive. Colors are straight RGBA (`brizna_theme::Rgba`);
/// coordinates are physical px, snapped to whole pixels by the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Rect {
        rect: Rect,
        color: u32,
    },
    /// Rounded rect from an SDF with 1 px of anti-aliasing. The radius is
    /// clamped to half the shorter side (`h / 2` gives a pill); the border
    /// is drawn inside the rect, and a transparent fill gives an outline.
    Rounded {
        rect: Rect,
        radius: f32,
        fill: u32,
        border: u32,
        border_width: f32,
    },
    /// A capsule from `a` to `b`, `width` px thick.
    Segment {
        a: [f32; 2],
        b: [f32; 2],
        width: f32,
        color: u32,
    },
    /// Clips the primitives after it in its layer to a rect (physical px,
    /// out to whole pixels), up to the next `Clip` or the layer's end;
    /// `None` is the whole surface. Each change of clip costs one draw.
    Clip(Option<Rect>),
    /// One line of UI text: `x`, `y` is the top-left of its line box (see
    /// `UiMetrics`). Text wider than `max_width` is cut with an ellipsis.
    Text {
        x: f32,
        y: f32,
        max_width: f32,
        color: u32,
        bold: bool,
        range: Range<u32>,
    },
}

#[derive(Default)]
pub struct Scene {
    /// Clear color of the surface.
    pub clear: u32,
    /// Glyph coverage contrast boost of the theme (0 = linear).
    pub text_contrast: f32,
    /// The window's font set: its panes and UI text are drawn with it.
    pub font: FontId,
    /// Drawn before the panes, unclipped unless a `Prim::Clip` says so
    /// (title bar, tab strip).
    pub under: Vec<Prim>,
    /// Drawn after the panes, unclipped unless a `Prim::Clip` says so
    /// (dividers, dim overlays, scrollbars, tabs, caption buttons, UI text).
    pub over: Vec<Prim>,
    /// The bytes of every `Prim::Text`.
    pub text: String,
}

impl Scene {
    /// Empties the scene for a new frame, keeping the capacity.
    pub fn reset(&mut self, clear: u32, text_contrast: f32, font: FontId) {
        self.clear = clear;
        self.text_contrast = text_contrast;
        self.font = font;
        self.under.clear();
        self.over.clear();
        self.text.clear();
    }

    /// Stores `s` and returns the `Prim::Text` that draws it; the caller
    /// pushes it into `under` or `over`.
    pub fn text(&mut self, s: &str, x: f32, y: f32, max_width: f32, color: u32, bold: bool) -> Prim {
        let start = self.text.len() as u32;
        self.text.push_str(s);
        Prim::Text { x, y, max_width, color, bold, range: start..self.text.len() as u32 }
    }

    pub fn text_of(&self, range: &Range<u32>) -> &str {
        &self.text[range.start as usize..range.end as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_ranges_and_reset() {
        let mut s = Scene::default();
        let a = s.text("tab one", 0.0, 0.0, 100.0, 0, false);
        let b = s.text("two", 0.0, 0.0, 100.0, 0, true);
        s.over.push(a.clone());
        s.over.push(b.clone());
        let (Prim::Text { range: ra, .. }, Prim::Text { range: rb, .. }) = (a, b) else { unreachable!() };
        assert_eq!(s.text_of(&ra), "tab one");
        assert_eq!(s.text_of(&rb), "two");
        let cap = s.text.capacity();
        s.reset(1, 0.5, FontId::default());
        assert!(s.over.is_empty() && s.text.is_empty());
        assert_eq!(s.text.capacity(), cap);
        assert_eq!((s.clear, s.text_contrast), (1, 0.5));
    }
}
