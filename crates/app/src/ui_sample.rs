//! The UI sample (`BRIZNA_BENCH` only, turned on by the title
//! `bench:ui-sample`): a fixed set of UI primitives in the theme's chrome
//! tokens, drawn over the pane, for reviewing the renderer's SDF kinds and
//! UI text before the title bar and tabs use them
//! (`cargo xtask screenshot --sample ui`).
//!
//! The pane's `rect` is narrowed to end in the middle of a column, so the
//! terminal text that `xtask ui-sample` prints across it shows the pane's
//! scissor; one outline straddles the edge to show that `over` is not
//! clipped. Everything goes into the window's reused `Scene`, so a frame
//! allocates nothing once the buffers have grown.

use brizna_render::{CellMetrics, Frame, Prim, Rect, Scene, UiMetrics};
use brizna_theme::Theme;

/// The pane ends in the middle of this column (0-based column 60 is cut in
/// half); `xtask ui-sample` draws across it.
pub const CLIP_COL: f32 = 60.5;

const WHITE: u32 = 0xffff_ffff;

fn rect(scene: &mut Scene, r: Rect, color: u32) {
    scene.over.push(Prim::Rect { rect: r, color });
}

fn rounded(scene: &mut Scene, r: Rect, radius: f32, fill: u32, border: u32, border_width: f32) {
    scene.over.push(Prim::Rounded { rect: r, radius, fill, border, border_width });
}

fn segment(scene: &mut Scene, a: [f32; 2], b: [f32; 2], width: f32, color: u32) {
    scene.over.push(Prim::Segment { a, b, width, color });
}

/// A line of text centered vertically in `r`, `inset` px from its left
/// edge and cut at its right edge minus `inset`.
fn label(scene: &mut Scene, um: UiMetrics, r: Rect, inset: f32, s: &str, color: u32, bold: bool) {
    let y = r.y + ((r.h - um.height as f32) / 2.0).round();
    let p = scene.text(s, r.x + inset, y, r.w - 2.0 * inset, color, bold);
    scene.over.push(p);
}

/// A ✕ of side `k` centered on (cx, cy).
fn cross(scene: &mut Scene, cx: f32, cy: f32, k: f32, width: f32, color: u32) {
    let h = k / 2.0;
    segment(scene, [cx - h, cy - h], [cx + h, cy + h], width, color);
    segment(scene, [cx - h, cy + h], [cx + h, cy - h], width, color);
}

pub fn build(scene: &mut Scene, frame: &mut Frame, theme: &Theme, m: CellMetrics, um: UiMetrics, scale: f64) {
    let s = |v: f32| (v * scale as f32).round();
    // Physical px for strokes: 1 px at 100 and 125 %, 2 px at 150 %.
    let line = (scale as f32).round().max(1.0);
    let clip = (frame.rect.x + frame.padding[0] + CLIP_COL * m.width as f32).round();
    frame.rect.w = frame.rect.w.min(clip - frame.rect.x);
    let x0 = clip + s(24.0);
    let mut y = s(16.0);

    // A title bar: an active tab, a hovered one with its ✕, and the
    // caption buttons (minimize hovered, close hovered).
    let bar = Rect::new(x0, y, s(560.0), s(36.0));
    rect(scene, bar, theme.titlebar.0);
    let tab = Rect::new(bar.x + s(8.0), bar.y + s(5.0), s(180.0), bar.h - s(10.0));
    rounded(scene, tab, tab.h / 2.0, theme.tab_active.0, 0, 0.0);
    label(scene, um, tab, s(14.0), "pwsh — C:\\Users\\dev\\src\\brizna", theme.tab_text.0, false);
    let hover = Rect::new(tab.x + tab.w + s(6.0), tab.y, s(150.0), tab.h);
    rounded(scene, hover, s(6.0), theme.tab_hover.0, 0, 0.0);
    let close_x = hover.x + hover.w - s(14.0);
    label(scene, um, Rect { w: hover.w - s(20.0), ..hover }, s(10.0), "a long inactive tab title", theme.tab_text_inactive.0, false);
    cross(scene, close_x, hover.y + hover.h / 2.0, s(8.0), line, theme.tab_text_inactive.0);

    let bw = s(46.0);
    let k = s(10.0);
    let cy = bar.y + bar.h / 2.0;
    let icon = theme.tab_text.0;
    for i in 0..4 {
        let b = Rect::new(bar.x + bar.w - (4 - i) as f32 * bw, bar.y, bw, bar.h);
        let cx = b.x + (bw / 2.0).round();
        // The icon's box, on whole pixels so its 1 px outlines stay crisp.
        let (ix, iy) = ((cx - k / 2.0).round(), (cy - k / 2.0).round());
        match i {
            // Minimize, hovered: a line centered on a pixel row.
            0 => {
                rect(scene, b, theme.button_hover.0);
                let ly = (cy - line / 2.0).round() + line / 2.0;
                segment(scene, [ix, ly], [ix + k, ly], line, icon);
            }
            // Maximize.
            1 => rounded(scene, Rect::new(ix, iy, k, k), line, 0, icon, line),
            // Restore: the back window, then the front one filled to hide
            // the overlap.
            2 => {
                let o = s(2.0);
                rounded(scene, Rect::new(ix + o, iy, k - o, k - o), line, 0, icon, line);
                rounded(scene, Rect::new(ix, iy + o, k - o, k - o), line, theme.titlebar.0, icon, line);
            }
            // Close, hovered.
            _ => {
                rect(scene, b, theme.close_hover.0);
                cross(scene, cx, cy, k, line, WHITE);
            }
        }
    }
    y += bar.h + s(20.0);

    // Rounded rects: radius 0, 4, 8 and a pill (rows); filled, with a 1
    // and a 2 px border, outline only (columns). On a title bar panel, where
    // `tab_active` fills are meant to sit.
    let (w, h) = (s(56.0), s(32.0));
    let (gx, gy) = (s(12.0), s(10.0));
    let pad = s(8.0);
    let panel = Rect::new(x0 - pad, y - pad, 4.0 * (w + gx) - gx + 2.0 * pad, 4.0 * (h + gy) - gy + 2.0 * pad);
    rect(scene, panel, theme.titlebar.0);
    for (row, radius) in [Some(0.0), Some(4.0), Some(8.0), None].into_iter().enumerate() {
        let r = radius.map_or(h / 2.0, s);
        let yy = y + row as f32 * (h + gy);
        for col in 0..4 {
            let rr = Rect::new(x0 + col as f32 * (w + gx), yy, w, h);
            match col {
                0 => rounded(scene, rr, r, theme.accent.0, 0, 0.0),
                1 => rounded(scene, rr, r, theme.tab_active.0, theme.accent.0, 1.0),
                2 => rounded(scene, rr, r, theme.tab_active.0, theme.accent.0, 2.0),
                _ => rounded(scene, rr, r, 0, theme.accent.0, 1.0),
            }
        }
    }
    y += 4.0 * (h + gy) + s(14.0);

    // Segments at 0°, 90°, 45° and 30°, each 1, 1.5 and 2 px wide.
    let len = s(36.0);
    let pitch = s(48.0);
    let mut i = 0;
    for angle in [0.0f32, 90.0, 45.0, 30.0] {
        let (sin, cos) = angle.to_radians().sin_cos();
        for width in [1.0, 1.5, 2.0] {
            let c = [x0 + i as f32 * pitch + len / 2.0, y + len / 2.0];
            let d = [cos * len / 2.0, -sin * len / 2.0];
            segment(scene, [c[0] - d[0], c[1] - d[1]], [c[0] + d[0], c[1] + d[1]], width, theme.foreground.0);
            i += 1;
        }
    }
    y += len + s(20.0);

    // UI text, regular and bold, then a long title cut at three widths: on
    // title bar strips that show the width, and in `tab_active` pills on
    // a title bar column.
    let row = s(24.0);
    let sample = "UI text 13 px: The quick brown fox jumps over the lazy dog 0123456789";
    for bold in [false, true] {
        label(scene, um, Rect::new(x0, y, s(560.0), row), 0.0, sample, theme.foreground.0, bold);
        y += row;
    }
    y += s(8.0);
    let title = "nvim ~/src/brizna/crates/render/src/d3d11.rs (a title that does not fit)";
    rect(scene, Rect::new(x0 + s(252.0), y - s(4.0), s(256.0), 3.0 * s(36.0)), theme.titlebar.0);
    for width in [240.0, 160.0, 80.0] {
        let strip = Rect::new(x0, y, s(width), s(28.0));
        rect(scene, strip, theme.titlebar.0);
        label(scene, um, strip, s(8.0), title, theme.tab_text_inactive.0, false);
        let pill = Rect::new(x0 + s(260.0), y, s(width), s(28.0));
        rounded(scene, pill, pill.h / 2.0, theme.tab_active.0, 0, 0.0);
        label(scene, um, pill, s(12.0), title, theme.tab_text.0, true);
        y += s(36.0);
    }

    // Straddling the pane's edge: `over` is not clipped.
    let edge = Rect::new(clip - s(60.0), y + s(8.0), s(120.0), s(30.0));
    rounded(scene, edge, s(8.0), 0, theme.accent.0, 2.0);
    label(scene, um, edge, s(12.0), "over", theme.accent.0, false);
}
