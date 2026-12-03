//! Procedural glyphs: alpha masks drawn on the CPU at the exact cell size,
//! so box drawing, block elements and Powerline join their neighbors without
//! gaps or seams at any font size and line height. Also the one-cell
//! sprites of the curly, dotted and dashed underlines.
//!
//! Sprites go into the glyph atlas like any glyph, under the font slot
//! `text::SPRITE`. Axis-aligned parts are whole-pixel rects; arcs,
//! diagonals, triangles and curves get 1 px of anti-aliasing from the
//! distance to their edge.

use crate::text::CellMetrics;

/// Pseudo-codepoints of the underline sprites: above Unicode, so they can
/// never collide with a char in the cache.
pub const CURLY: u32 = 0x11_0000;
pub const DOTTED: u32 = 0x11_0001;
pub const DASHED: u32 = 0x11_0002;

/// Where a drawn sprite goes: a `w`×`h` mask whose top row is `y` px below
/// the cell's top (the left edge is the cell's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub w: u32,
    pub h: u32,
    pub y: u32,
}

/// Whether `ch` is drawn as a sprite instead of a font glyph.
#[inline]
pub fn covers(ch: u32) -> bool {
    matches!(ch, 0x2500..=0x259f | 0xe0b0..=0xe0b7 | 0x23ba..=0x23bd)
}

/// Draws `ch` (a covered char or an underline pseudo-codepoint) into `buf`
/// (resized to `w * h`, row-major). `None` if it is neither.
pub fn draw(ch: u32, m: &CellMetrics, buf: &mut Vec<u8>) -> Option<Sprite> {
    let (w, h) = (m.width.max(1) as i32, m.height.max(1) as i32);
    let t = m.underline_thickness.max(1) as i32;
    let (y, bh) = match ch {
        CURLY => curly_band(m),
        DOTTED | DASHED => (m.underline_pos as i32, t),
        _ if covers(ch) => (0, h),
        _ => return None,
    };
    buf.clear();
    buf.resize((w * bh) as usize, 0);
    let mut c = Canvas { w, h: bh, px: buf };
    match ch {
        CURLY => curly(&mut c, t, m.underline_pos as i32 - y),
        DOTTED => dotted(&mut c, t),
        DASHED => dashed(&mut c),
        0x2500..=0x257f => box_drawing(&mut c, ch, t),
        0x2580..=0x259f => block(&mut c, ch),
        0xe0b0..=0xe0b7 => powerline(&mut c, ch, t),
        _ => scan_line(&mut c, ch, t),
    }
    Some(Sprite { w: w as u32, h: bh as u32, y: y as u32 })
}

struct Canvas<'a> {
    w: i32,
    h: i32,
    px: &'a mut [u8],
}

impl Canvas<'_> {
    /// Fills `[x0, x1) × [y0, y1)`, clipped to the canvas.
    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let (x0, x1) = (x0.max(0), x1.min(self.w));
        let (y0, y1) = (y0.max(0), y1.min(self.h));
        for y in y0..y1 {
            let row = (y * self.w) as usize;
            self.px[row + x0 as usize..row + x1.max(x0) as usize].fill(255);
        }
    }

    /// Keeps the larger of the current alpha and `coverage(x, y)` (0..1,
    /// sampled at pixel centers) over the whole canvas.
    fn cover(&mut self, coverage: impl Fn(f32, f32) -> f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let a = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
                let p = &mut self.px[(y * self.w + x) as usize];
                *p = (*p).max((a * 255.0).round() as u8);
            }
        }
    }
}

/// Coverage of a stroke `t` px wide at distance `d` from its centerline.
#[inline]
fn stroke(d: f32, t: i32) -> f32 {
    t as f32 / 2.0 + 0.5 - d
}

/// Distance from `p` to the segment `a`–`b`.
fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let k = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    let (qx, qy) = (a.0 + k * dx - p.0, a.1 + k * dy - p.1);
    (qx * qx + qy * qy).sqrt()
}

// ---- box drawing -----------------------------------------------------------

const N: u8 = 0;
const L: u8 = 1;
const H: u8 = 2;
const D: u8 = 3;

/// Arms of U+2500–257F as (up, right, down, left). `None` marks the
/// dashes, arcs and diagonals, drawn by their own code.
const BOX: [Option<[u8; 4]>; 128] = {
    const X: Option<[u8; 4]> = None;
    const fn a(up: u8, right: u8, down: u8, left: u8) -> Option<[u8; 4]> {
        Some([up, right, down, left])
    }
    [
        // 2500 ─ ━ │ ┃ ┄ ┅ ┆ ┇ ┈ ┉ ┊ ┋ ┌ ┍ ┎ ┏
        a(N, L, N, L),
        a(N, H, N, H),
        a(L, N, L, N),
        a(H, N, H, N),
        X,
        X,
        X,
        X,
        X,
        X,
        X,
        X,
        a(N, L, L, N),
        a(N, H, L, N),
        a(N, L, H, N),
        a(N, H, H, N),
        // 2510 ┐ ┑ ┒ ┓ └ ┕ ┖ ┗ ┘ ┙ ┚ ┛ ├ ┝ ┞ ┟
        a(N, N, L, L),
        a(N, N, L, H),
        a(N, N, H, L),
        a(N, N, H, H),
        a(L, L, N, N),
        a(L, H, N, N),
        a(H, L, N, N),
        a(H, H, N, N),
        a(L, N, N, L),
        a(L, N, N, H),
        a(H, N, N, L),
        a(H, N, N, H),
        a(L, L, L, N),
        a(L, H, L, N),
        a(H, L, L, N),
        a(L, L, H, N),
        // 2520 ┠ ┡ ┢ ┣ ┤ ┥ ┦ ┧ ┨ ┩ ┪ ┫ ┬ ┭ ┮ ┯
        a(H, L, H, N),
        a(H, H, L, N),
        a(L, H, H, N),
        a(H, H, H, N),
        a(L, N, L, L),
        a(L, N, L, H),
        a(H, N, L, L),
        a(L, N, H, L),
        a(H, N, H, L),
        a(H, N, L, H),
        a(L, N, H, H),
        a(H, N, H, H),
        a(N, L, L, L),
        a(N, L, L, H),
        a(N, H, L, L),
        a(N, H, L, H),
        // 2530 ┰ ┱ ┲ ┳ ┴ ┵ ┶ ┷ ┸ ┹ ┺ ┻ ┼ ┽ ┾ ┿
        a(N, L, H, L),
        a(N, L, H, H),
        a(N, H, H, L),
        a(N, H, H, H),
        a(L, L, N, L),
        a(L, L, N, H),
        a(L, H, N, L),
        a(L, H, N, H),
        a(H, L, N, L),
        a(H, L, N, H),
        a(H, H, N, L),
        a(H, H, N, H),
        a(L, L, L, L),
        a(L, L, L, H),
        a(L, H, L, L),
        a(L, H, L, H),
        // 2540 ╀ ╁ ╂ ╃ ╄ ╅ ╆ ╇ ╈ ╉ ╊ ╋ ╌ ╍ ╎ ╏
        a(H, L, L, L),
        a(L, L, H, L),
        a(H, L, H, L),
        a(H, L, L, H),
        a(H, H, L, L),
        a(L, L, H, H),
        a(L, H, H, L),
        a(H, H, L, H),
        a(L, H, H, H),
        a(H, L, H, H),
        a(H, H, H, L),
        a(H, H, H, H),
        X,
        X,
        X,
        X,
        // 2550 ═ ║ ╒ ╓ ╔ ╕ ╖ ╗ ╘ ╙ ╚ ╛ ╜ ╝ ╞ ╟
        a(N, D, N, D),
        a(D, N, D, N),
        a(N, D, L, N),
        a(N, L, D, N),
        a(N, D, D, N),
        a(N, N, L, D),
        a(N, N, D, L),
        a(N, N, D, D),
        a(L, D, N, N),
        a(D, L, N, N),
        a(D, D, N, N),
        a(L, N, N, D),
        a(D, N, N, L),
        a(D, N, N, D),
        a(L, D, L, N),
        a(D, L, D, N),
        // 2560 ╠ ╡ ╢ ╣ ╤ ╥ ╦ ╧ ╨ ╩ ╪ ╫ ╬ ╭ ╮ ╯
        a(D, D, D, N),
        a(L, N, L, D),
        a(D, N, D, L),
        a(D, N, D, D),
        a(N, D, L, D),
        a(N, L, D, L),
        a(N, D, D, D),
        a(L, D, N, D),
        a(D, L, N, L),
        a(D, D, N, D),
        a(L, D, L, D),
        a(D, L, D, L),
        a(D, D, D, D),
        X,
        X,
        X,
        // 2570 ╰ ╱ ╲ ╳ ╴ ╵ ╶ ╷ ╸ ╹ ╺ ╻ ╼ ╽ ╾ ╿
        X,
        X,
        X,
        X,
        a(N, N, N, L),
        a(L, N, N, N),
        a(N, L, N, N),
        a(N, N, L, N),
        a(N, N, N, H),
        a(H, N, N, N),
        a(N, H, N, N),
        a(N, N, H, N),
        a(N, H, N, L),
        a(L, N, H, N),
        a(N, L, N, H),
        a(H, N, L, N),
    ]
};

/// Thickness of a light or heavy line.
#[inline]
fn thick(weight: u8, t: i32) -> i32 {
    if weight == H { 2 * t } else { t }
}

/// Start of a line `s` px thick, centered in `len` px. Every cell puts it
/// on the same pixels, so lines join across cells.
#[inline]
fn center(len: i32, s: i32) -> i32 {
    (len - s).div_euclid(2)
}

fn box_drawing(c: &mut Canvas, ch: u32, t: i32) {
    let i = (ch - 0x2500) as usize;
    if let Some([up, right, down, left]) = BOX[i] {
        // The horizontal arms, then the vertical ones on the transposed
        // canvas: the same rules with the axes swapped.
        arms(c, false, [left, right, up, down], t);
        arms(c, true, [up, down, left, right], t);
        return;
    }
    match ch {
        0x2504..=0x250b | 0x254c..=0x254f => {
            let (n, heavy, vertical) = match ch {
                0x2504..=0x2507 => (3, ch & 1 == 1, ch >= 0x2506),
                0x2508..=0x250b => (4, ch & 1 == 1, ch >= 0x250a),
                _ => (2, ch & 1 == 1, ch >= 0x254e),
            };
            dashes(c, n, if heavy { 2 * t } else { t }, vertical);
        }
        0x256d..=0x2570 => {
            // ╭ ╮ ╯ ╰: which edges the arc goes to.
            let (sx, sy) = match ch {
                0x256d => (1.0, 1.0),
                0x256e => (-1.0, 1.0),
                0x256f => (-1.0, -1.0),
                _ => (1.0, -1.0),
            };
            arc(c, t, sx, sy);
        }
        _ => {
            let (w, h) = (c.w as f32, c.h as f32);
            if ch != 0x2572 {
                c.cover(|x, y| stroke(segment_distance((x, y), (w, 0.0), (0.0, h)), t));
            }
            if ch != 0x2571 {
                c.cover(|x, y| stroke(segment_distance((x, y), (0.0, 0.0), (w, h)), t));
            }
        }
    }
}

/// Draws the arms along the x axis of the (maybe transposed) canvas:
/// `[left, right, up, down]`, where up and down are the crossing arms.
fn arms(c: &mut Canvas, transpose: bool, [left, right, up, down]: [u8; 4], t: i32) {
    // Length along the arms and across them.
    let (along, across) = if transpose { (c.h, c.w) } else { (c.w, c.h) };
    let mut rect = |x0: i32, y0: i32, x1: i32, y1: i32| {
        if transpose { c.rect(y0, x0, y1, x1) } else { c.rect(x0, y0, x1, y1) }
    };
    let mid = along / 2;
    // The crossing lines, along this axis: a single one at `cx`, or a
    // double pair at `dl` and `dr`.
    let cross_double = up == D || down == D;
    let cross = thick(up, t).max(thick(down, t)) * i32::from(up != N || down != N);
    let dl = center(along, 3 * t);
    let dr = dl + 2 * t;
    let cx = center(along, cross);

    for (weight, is_left, opposite) in [(left, true, right), (right, false, left)] {
        if weight == N {
            continue;
        }
        // An arm runs from its edge to `end` (left arm) or from `start`
        // (right arm) to its edge.
        let span = |end_left: i32, start_right: i32| if is_left { (0, end_left) } else { (start_right, along) };
        if weight == D {
            // Two light lines, one light thickness apart.
            let top = center(across, 3 * t);
            for (y, crossed) in [(top, up == D), (top + 2 * t, down == D)] {
                let (x0, x1) = if cross_double {
                    // Inner lines stop at the crossing arm's inner line,
                    // outer ones at its outer line.
                    if crossed { span(dl + t, dr) } else { span(dr + t, dl) }
                } else if cross > 0 {
                    span(cx + cross, cx)
                } else {
                    span(mid, mid)
                };
                rect(x0, y, x1, y + t);
            }
        } else {
            let s = thick(weight, t);
            let y = center(across, s);
            let (x0, x1) = if cross_double {
                if opposite != N {
                    // A straight single line crosses the double one.
                    span(mid, mid)
                } else if up == D && down == D {
                    span(dl + t, dr)
                } else {
                    span(dr + t, dl)
                }
            } else if cross > 0 {
                span(cx + cross, cx)
            } else {
                span(mid, mid)
            };
            rect(x0, y, x1, y + s);
        }
    }
}

/// `n` dashes along the cell, with half a gap at each edge so a run of
/// cells keeps one rhythm.
fn dashes(c: &mut Canvas, n: i32, s: i32, vertical: bool) {
    let len = if vertical { c.h } else { c.w };
    let period = len as f32 / n as f32;
    let gap = (period * 0.35).round().max(1.0);
    let at = center(if vertical { c.w } else { c.h }, s);
    for i in 0..n {
        let a = (i as f32 * period + gap / 2.0).round() as i32;
        let b = ((i + 1) as f32 * period - gap / 2.0).round() as i32;
        if vertical { c.rect(at, a, at + s, b) } else { c.rect(a, at, b, at + s) }
    }
}

/// A rounded corner: a quarter circle from the line's center to the
/// edges `sx` (right if positive) and `sy` (down if positive).
fn arc(c: &mut Canvas, t: i32, sx: f32, sy: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let (lx, ly) = (center(c.w, t), center(c.h, t));
    let (xc, yc) = (lx as f32 + t as f32 / 2.0, ly as f32 + t as f32 / 2.0);
    let rx = if sx > 0.0 { w - xc } else { xc };
    let ry = if sy > 0.0 { h - yc } else { yc };
    let r = rx.min(ry);
    let (ox, oy) = (xc + sx * r, yc + sy * r);
    c.cover(|x, y| {
        let (dx, dy) = (x - ox, y - oy);
        let before_x = dx * sx < 0.0;
        let before_y = dy * sy < 0.0;
        if before_x && before_y {
            stroke(((dx * dx + dy * dy).sqrt() - r).abs(), t)
        } else if (!before_x && (y - yc).abs() < t as f32 / 2.0) || (!before_y && (x - xc).abs() < t as f32 / 2.0) {
            1.0 // the straight runs to the edges
        } else {
            0.0
        }
    });
}

// ---- block elements --------------------------------------------------------

fn block(c: &mut Canvas, ch: u32) {
    let (w, h) = (c.w, c.h);
    // The boundary at `n` eighths: complementary blocks share it, so they
    // cover the cell exactly once.
    let by = |n: i32| (h as f32 * n as f32 / 8.0).round() as i32;
    let bx = |n: i32| (w as f32 * n as f32 / 8.0).round() as i32;
    match ch {
        0x2580 => c.rect(0, 0, w, by(4)),
        0x2581..=0x2588 => c.rect(0, by(8 - (ch - 0x2580) as i32), w, h),
        0x2589..=0x258f => c.rect(0, 0, bx(8 - (ch - 0x2588) as i32), h),
        0x2590 => c.rect(bx(4), 0, w, h),
        0x2591..=0x2593 => c.px.fill([64, 128, 191][(ch - 0x2591) as usize]),
        0x2594 => c.rect(0, 0, w, by(1)),
        0x2595 => c.rect(bx(7), 0, w, h),
        _ => {
            // Quadrants: upper left, upper right, lower left, lower right.
            const Q: [u8; 10] = [0b0100, 0b1000, 0b0001, 0b1101, 0b1001, 0b0111, 0b1011, 0b0010, 0b0110, 0b1110];
            let q = Q[(ch - 0x2596) as usize];
            let (mx, my) = (bx(4), by(4));
            if q & 1 != 0 {
                c.rect(0, 0, mx, my);
            }
            if q & 2 != 0 {
                c.rect(mx, 0, w, my);
            }
            if q & 4 != 0 {
                c.rect(0, my, mx, h);
            }
            if q & 8 != 0 {
                c.rect(mx, my, w, h);
            }
        }
    }
}

// ---- Powerline -------------------------------------------------------------

fn powerline(c: &mut Canvas, ch: u32, t: i32) {
    let (w, h) = (c.w as f32, c.h as f32);
    // Solid shapes point right; left-pointing ones are mirrored in x.
    let left = matches!(ch, 0xe0b2 | 0xe0b3 | 0xe0b6 | 0xe0b7);
    let fx = move |x: f32| if left { w - x } else { x };
    match ch {
        0xe0b0 | 0xe0b2 => {
            // Inside both slanted edges: from the flat edge's ends to the
            // tip at mid-height of the other edge.
            let n = (h / 2.0).hypot(w);
            c.cover(|x, y| {
                let x = fx(x);
                let top = (y * w - x * h / 2.0) / n;
                let bottom = ((h - y) * w - x * h / 2.0) / n;
                0.5 + top.min(bottom)
            });
        }
        0xe0b1 | 0xe0b3 => c.cover(|x, y| {
            let p = (fx(x), y);
            let d = segment_distance(p, (0.0, 0.0), (w, h / 2.0)).min(segment_distance(p, (0.0, h), (w, h / 2.0)));
            stroke(d, t)
        }),
        _ => {
            // Half an ellipse on the flat edge, reaching the other edge.
            let solid = matches!(ch, 0xe0b4 | 0xe0b6);
            let (rx, ry) = (w, h / 2.0);
            c.cover(|x, y| {
                let (dx, dy) = (fx(x), y - ry);
                let q = ((dx / rx).powi(2) + (dy / ry).powi(2)).sqrt();
                let grad = ((dx / (rx * rx)).powi(2) + (dy / (ry * ry)).powi(2)).sqrt() / q.max(1e-6);
                let d = (1.0 - q) / grad.max(1e-6);
                if solid { 0.5 + d } else { stroke(d.abs(), t) }
            });
        }
    }
}

// ---- scan lines ------------------------------------------------------------

/// ⎺ ⎻ ⎼ ⎽: scan lines 1, 3, 7 and 9 of xterm's 9-scan-line cell. Scan 5
/// is ─, so the integer division matches `center`.
fn scan_line(c: &mut Canvas, ch: u32, t: i32) {
    let k = [1, 3, 7, 9][(ch - 0x23ba) as usize];
    let y = (c.h - t) * (k - 1) / 8;
    c.rect(0, y, c.w, y + t);
}

// ---- underlines ------------------------------------------------------------

/// Peak-to-peak height of the curly underline's centerline.
fn curly_amplitude(t: i32) -> i32 {
    (3 * t).max(3)
}

/// Rows of the curly sprite: the wave around the underline, with a pixel
/// of anti-aliasing on each side, moved up if it would leave the cell.
fn curly_band(m: &CellMetrics) -> (i32, i32) {
    let t = m.underline_thickness.max(1) as i32;
    let h = m.height.max(1) as i32;
    let bh = (curly_amplitude(t) + t + 2).min(h);
    let mid = m.underline_pos as i32 + t / 2;
    let y = (mid - bh / 2).clamp(0, h - bh);
    (y, bh)
}

/// One sine period per cell, starting and ending on its midline.
fn curly(c: &mut Canvas, t: i32, underline_y: i32) {
    let a = curly_amplitude(t) as f32 / 2.0;
    let k = std::f32::consts::TAU / c.w as f32;
    // The midline is the underline's center, kept far enough from the
    // band's edges for the wave.
    let lo = a + t as f32 / 2.0;
    let mid =
        (underline_y as f32 + t as f32 / 2.0).clamp(lo.min(c.h as f32 / 2.0), (c.h as f32 - lo).max(c.h as f32 / 2.0));
    c.cover(|x, y| {
        let cy = mid - a * (k * x).sin();
        let slope = a * k * (k * x).cos();
        stroke((y - cy).abs() / (1.0 + slope * slope).sqrt(), t)
    });
}

/// Square dots in evenly spaced slots.
fn dotted(c: &mut Canvas, t: i32) {
    // Rounding down keeps every gap, the one across the join included, at
    // least a dot wide.
    let n = (c.w / (2 * t)).max(1);
    let slot = c.w as f32 / n as f32;
    for i in 0..n {
        let x = (i as f32 * slot + (slot - t as f32) / 2.0).round() as i32;
        c.rect(x, 0, x + t, c.h);
    }
}

/// One centered dash of half the cell.
fn dashed(c: &mut Canvas) {
    let len = (c.w as f32 / 2.0).round() as i32;
    let x = (c.w - len) / 2;
    c.rect(x, 0, x + len, c.h);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cell sizes with odd and even widths and heights, and line
    /// thicknesses of 1 to 3 px.
    const SIZES: [(u32, u32, u32); 6] = [(8, 16, 1), (9, 19, 1), (10, 20, 1), (11, 26, 2), (13, 31, 2), (17, 41, 3)];

    fn metrics(w: u32, h: u32, t: u32) -> CellMetrics {
        let baseline = h * 3 / 4;
        CellMetrics {
            width: w,
            height: h,
            baseline,
            underline_pos: (baseline + t).min(h - t),
            underline_thickness: t,
            strike_pos: baseline - h / 5,
        }
    }

    struct Mask {
        w: usize,
        h: usize,
        px: Vec<u8>,
    }

    impl Mask {
        fn at(&self, x: usize, y: usize) -> u8 {
            self.px[y * self.w + x]
        }
        fn col(&self, x: usize) -> Vec<u8> {
            (0..self.h).map(|y| self.at(x, y)).collect()
        }
        fn row(&self, y: usize) -> Vec<u8> {
            (0..self.w).map(|x| self.at(x, y)).collect()
        }
    }

    fn mask(ch: u32, m: &CellMetrics) -> Mask {
        let mut buf = Vec::new();
        let s = draw(ch, m, &mut buf).unwrap_or_else(|| panic!("U+{ch:04X} is not a sprite"));
        assert_eq!(buf.len(), (s.w * s.h) as usize);
        assert!(s.y + s.h <= m.height, "U+{ch:04X} leaves the cell");
        Mask { w: s.w as usize, h: s.h as usize, px: buf }
    }

    /// The pixels a line of `weight` covers across an edge `len` px long.
    fn profile(len: i32, weight: u8, t: i32) -> Vec<u8> {
        let mut v = vec![0u8; len as usize];
        let mut fill = |a: i32, s: i32| v[a as usize..(a + s) as usize].fill(255);
        match weight {
            N => {}
            D => {
                let a = center(len, 3 * t);
                fill(a, t);
                fill(a + 2 * t, t);
            }
            _ => fill(center(len, thick(weight, t)), thick(weight, t)),
        }
        v
    }

    #[test]
    fn covers_the_ranges() {
        for ch in [0x2500, 0x257f, 0x2580, 0x259f, 0xe0b0, 0xe0b7, 0x23ba, 0x23bd] {
            assert!(covers(ch), "U+{ch:04X}");
        }
        for ch in ['A' as u32, 0x24ff, 0x25a0, 0xe0a0, 0xe0b8, 0x23b9, 0x23be, CURLY] {
            assert!(!covers(ch), "U+{ch:04X}");
        }
    }

    #[test]
    fn arms_reach_their_edges() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for (i, arms) in BOX.iter().enumerate() {
                let Some([up, right, down, left]) = *arms else { continue };
                let ch = 0x2500 + i as u32;
                let s = mask(ch, &m);
                let (w, h, t) = (w as i32, h as i32, t as i32);
                assert_eq!(s.row(0), profile(w, up, t), "U+{ch:04X} top edge at {w}x{h}");
                assert_eq!(s.row(h as usize - 1), profile(w, down, t), "U+{ch:04X} bottom edge at {w}x{h}");
                assert_eq!(s.col(0), profile(h, left, t), "U+{ch:04X} left edge at {w}x{h}");
                assert_eq!(s.col(w as usize - 1), profile(h, right, t), "U+{ch:04X} right edge at {w}x{h}");
            }
        }
    }

    #[test]
    fn neighbors_join() {
        // Every pair whose arms meet has matching edge pixels: follows from
        // `arms_reach_their_edges`, checked directly on a few pairs and on
        // the arcs, whose anti-aliased ends may differ slightly.
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            let pairs = [('─', '┼'), ('┌', '┐'), ('═', '╬'), ('╔', '╗'), ('━', '┿'), ('╭', '─'), ('─', '╮')];
            for (a, b) in pairs {
                let (a, b) = (mask(a as u32, &m), mask(b as u32, &m));
                let (ra, lb) = (a.col(a.w - 1), b.col(0));
                let close = ra.iter().zip(&lb).all(|(x, y)| x.abs_diff(*y) <= 16);
                assert!(close, "{w}x{h}: {ra:?} vs {lb:?}");
            }
            let vertical = [('│', '┼'), ('╭', '│'), ('│', '╰'), ('║', '╬')];
            for (a, b) in vertical {
                let (a, b) = (mask(a as u32, &m), mask(b as u32, &m));
                let (ba, tb) = (a.row(a.h - 1), b.row(0));
                let close = ba.iter().zip(&tb).all(|(x, y)| x.abs_diff(*y) <= 16);
                assert!(close, "{w}x{h}: {ba:?} vs {tb:?}");
            }
        }
    }

    #[test]
    fn dashes_keep_one_rhythm() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for ch in [0x2504u32, 0x2508, 0x254c] {
                let s = mask(ch, &m);
                let row = s.row(center(h as i32, t as i32) as usize);
                // Gaps inside and across the join (half at each edge).
                let lead = row.iter().take_while(|&&p| p == 0).count();
                let trail = row.iter().rev().take_while(|&&p| p == 0).count();
                let mut gaps = Vec::new();
                let mut run = 0;
                for &p in &row[lead..row.len() - trail] {
                    if p == 0 {
                        run += 1;
                    } else if run > 0 {
                        gaps.push(run);
                        run = 0;
                    }
                }
                gaps.push(lead + trail);
                let (lo, hi) = (gaps.iter().min().unwrap(), gaps.iter().max().unwrap());
                assert!(hi - lo <= 1 && *lo >= 1, "U+{ch:04X} at {w}x{h}: gaps {gaps:?}");
            }
        }
    }

    #[test]
    fn arcs_and_diagonals_stay_thin() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for ch in 0x256d..=0x2573u32 {
                let s = mask(ch, &m);
                let ink: u32 = s.px.iter().map(|&p| p as u32).sum();
                let ink = ink as f32 / 255.0;
                // About the length of the stroke times its thickness.
                let max = (w + h) as f32 * 2.0 * t as f32;
                assert!(ink > 0.0 && ink < max, "U+{ch:04X} at {w}x{h}: {ink}");
            }
        }
    }

    #[test]
    fn shades_and_blocks() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for (ch, want) in [(0x2591u32, 0.25f32), (0x2592, 0.5), (0x2593, 0.75)] {
                let s = mask(ch, &m);
                let mean = s.px.iter().map(|&p| p as f32).sum::<f32>() / s.px.len() as f32 / 255.0;
                assert!((mean - want).abs() <= 1.0 / 255.0, "U+{ch:04X}: {mean}");
            }
            // Complementary pairs cover every pixel exactly once.
            let pairs = [(0x2580u32, 0x2584u32), (0x258c, 0x2590), (0x2594, 0x2587), (0x2589, 0x2595)];
            for (a, b) in pairs {
                let (a, b) = (mask(a, &m), mask(b, &m));
                for (x, y) in a.px.iter().zip(&b.px) {
                    assert_eq!(*x as u32 + *y as u32, 255, "{w}x{h}");
                }
            }
            let full = mask(0x2588, &m);
            assert!(full.px.iter().all(|&p| p == 255));
            // Quadrants add up to the full block.
            let (ul, ur, ll, lr) = (mask(0x2598, &m), mask(0x259d, &m), mask(0x2596, &m), mask(0x2597, &m));
            for i in 0..full.px.len() {
                let sum = [&ul, &ur, &ll, &lr].iter().map(|q| q.px[i] as u32).sum::<u32>();
                assert_eq!(sum, 255);
            }
            let three = mask(0x259b, &m); // ▛ = UL + UR + LL
            for i in 0..full.px.len() {
                assert_eq!(three.px[i], ul.px[i].max(ur.px[i]).max(ll.px[i]));
            }
        }
    }

    #[test]
    fn scan_lines() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            let first_row = |ch: u32| mask(ch, &m).px.chunks(w as usize).position(|r| r[0] == 255).unwrap();
            let rows: Vec<_> = (0x23ba..=0x23bd).map(first_row).collect();
            assert_eq!(rows[0], 0);
            assert_eq!(rows[3] + t as usize, h as usize);
            assert!(rows[0] < rows[1] && rows[1] < first_row('─' as u32) && first_row('─' as u32) < rows[2]);
            assert!(rows[2] < rows[3]);
            // ─ is scan 5.
            assert_eq!(first_row('─' as u32) as u32, (h - t) * 4 / 8);
        }
    }

    #[test]
    fn powerline_solids_meet_their_backgrounds() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for (ch, flat) in [(0xe0b0u32, 0usize), (0xe0b4, 0), (0xe0b2, w as usize - 1), (0xe0b6, w as usize - 1)] {
                let s = mask(ch, &m);
                let col = s.col(flat);
                assert!(col[1..col.len() - 1].iter().all(|&p| p == 255), "U+{ch:04X} at {w}x{h}: {col:?}");
                // The tip reaches the other edge at mid-height.
                let other = s.col(w as usize - 1 - flat);
                assert!(other[h as usize / 2] > 0, "U+{ch:04X} at {w}x{h}");
            }
            for ch in [0xe0b1u32, 0xe0b3, 0xe0b5, 0xe0b7] {
                let s = mask(ch, &m);
                assert!(s.px.iter().any(|&p| p >= 200) && s.px.contains(&0), "U+{ch:04X}");
            }
        }
    }

    #[test]
    fn dotted_and_dashed_tile() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for ch in [DOTTED, DASHED] {
                let s = mask(ch, &m);
                assert_eq!(s.h, t as usize);
                // Two cells in a row: every gap, the one across the join
                // included, is within 1 px of the others.
                let mut row = s.row(0);
                row.extend(s.row(0));
                let mut gaps = Vec::new();
                let mut dashes = Vec::new();
                let (mut gap, mut dash) = (0, 0);
                for &p in &row {
                    if p == 0 {
                        if dash > 0 {
                            dashes.push(dash);
                            dash = 0;
                        }
                        gap += 1;
                    } else {
                        if gap > 0 {
                            gaps.push(gap);
                            gap = 0;
                        }
                        dash += 1;
                    }
                }
                // The first and last gaps are cut by the ends of the row.
                let inner = &gaps[1..];
                let (lo, hi) = (inner.iter().min().unwrap(), inner.iter().max().unwrap());
                assert!(hi - lo <= 1, "{ch:x} at {w}x{h}: {row:?}");
                assert!(dashes.iter().all(|&d| d >= t as usize));
            }
        }
    }

    #[test]
    fn curly_has_no_break() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            let mut buf = Vec::new();
            let sprite = draw(CURLY, &m, &mut buf).unwrap();
            assert!(sprite.y + sprite.h <= h);
            let s = mask(CURLY, &m);
            let centroid = |x: usize| {
                let col = s.col(x);
                let ink: f32 = col.iter().map(|&p| p as f32).sum();
                assert!(ink > 0.0, "curly column {x} empty at {w}x{h}");
                col.iter().enumerate().map(|(y, &p)| y as f32 * p as f32).sum::<f32>() / ink
            };
            // Across the join and inside: no jump wider than the stroke.
            let cols: Vec<f32> = (0..s.w).chain(0..1).map(centroid).collect();
            for pair in cols.windows(2) {
                assert!((pair[0] - pair[1]).abs() <= t as f32 + 1.0, "{w}x{h}: {cols:?}");
            }
        }
    }

    #[test]
    fn not_a_sprite() {
        let mut buf = Vec::new();
        assert!(draw('A' as u32, &metrics(10, 20, 1), &mut buf).is_none());
    }
}
