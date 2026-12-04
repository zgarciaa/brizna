//! The scrollbar overlay: where a pane's thumb is, when it shows and what a
//! press on it does.
//!
//! Pure, in physical px (whole pixels) from logical sizes at the window's
//! scale. The thumb is a pill drawn over the pane's right padding; there is
//! no track drawn, only the thumb. Offset 0 (the bottom of the scrollback,
//! the live screen) puts the thumb at the bottom of the track, `len` (the
//! oldest line) at its top.

use brizna_render::Rect;
use std::time::{Duration, Instant};

/// What a pane's scrollbar needs from its terminal, copied under the
/// snapshot's lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollInfo {
    /// Lines scrolled back from the bottom (`Term::display_offset`).
    pub offset: usize,
    /// How far the view scrolls back (`Term::scroll_range`).
    pub len: usize,
    /// The alternate screen is shown.
    pub alt: bool,
}

/// How long the thumb stays after the offset changes.
pub const SHOW_FOR: Duration = Duration::from_secs(1);

/// Logical px.
const TRACK_W: f64 = 6.0;
/// Between the track and the pane's right, top and bottom edges.
const INSET: f64 = 3.0;
const MIN_THUMB: f64 = 24.0;
const RADIUS: f64 = 3.0;
/// The hit zone's width at the pane's right edge.
const ZONE_W: f64 = 12.0;

fn px(logical: f64, scale: f64) -> f32 {
    (logical * scale).round() as f32
}

/// The thumb's corner radius.
pub fn radius(scale: f64) -> f32 {
    px(RADIUS, scale)
}

/// The track: `TRACK_W` wide, its right edge `INSET` inside the pane's, from
/// `INSET` below the pane's top to `INSET` above its bottom.
pub fn track(pane: Rect, scale: f64) -> Rect {
    let (w, inset) = (px(TRACK_W, scale), px(INSET, scale));
    let x = pane.x + pane.w - inset - w;
    Rect::new(x, pane.y + inset, w, (pane.h - 2.0 * inset).max(0.0))
}

/// The thumb's height: its share of the track, `rows` of `rows + len`, at
/// least `MIN_THUMB` and at most the track.
pub fn thumb_h(track: Rect, rows: usize, len: usize, scale: f64) -> f32 {
    let share = (track.h as f64 * rows as f64 / (rows + len).max(1) as f64).round() as f32;
    share.max(px(MIN_THUMB, scale)).min(track.h)
}

/// The thumb in `track` for a pane of `rows` rows at `info`.
pub fn thumb(track: Rect, rows: usize, info: ScrollInfo, scale: f64) -> Rect {
    let h = thumb_h(track, rows, info.len, scale);
    let travel = track.h - h;
    let from_top = if info.len == 0 {
        travel
    } else {
        let offset = info.offset.min(info.len);
        (travel as f64 * (info.len - offset) as f64 / info.len as f64).round() as f32
    };
    Rect::new(track.x, track.y + from_top, track.w, h)
}

/// The offset that puts a thumb `thumb_h` tall with its top at `top` (any
/// y, clamped to the track). `None` when the thumb cannot move (it fills
/// the track).
pub fn offset_at(track: Rect, thumb_h: f32, top: f32, len: usize) -> Option<usize> {
    let travel = (track.h - thumb_h) as f64;
    if travel <= 0.0 {
        return None;
    }
    let f = ((top - track.y) as f64 / travel).clamp(0.0, 1.0);
    Some(len - (f * len as f64).round() as usize)
}

/// Whether the thumb shows: never on the alternate screen or with an empty
/// scrollback; else while scrolled back, until `until` (set when the offset
/// changes) and while the pointer is in the hit zone.
pub fn shown(info: ScrollInfo, until: Option<Instant>, now: Instant, hovered: bool) -> bool {
    !info.alt && info.len > 0 && (info.offset > 0 || hovered || until.is_some_and(|u| now < u))
}

/// The pointer at (`x`, `y`) is in the hit zone of the pane at `pane`:
/// `ZONE_W` at its right edge, its whole height.
pub fn in_zone(pane: Rect, scale: f64, x: f32, y: f32) -> bool {
    let right = pane.x + pane.w;
    x >= right - px(ZONE_W, scale) && x < right && y >= pane.y && y < pane.y + pane.h
}

/// What a press in the hit zone is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// The thumb: a drag, keeping the pointer's distance to its top.
    Thumb { grab: f32 },
    /// The track above the thumb: a page back.
    Above,
    /// The track below it: a page on.
    Below,
}

/// A press at height `y` in the hit zone of a pane whose thumb is `thumb`.
pub fn hit(thumb: Rect, y: f32) -> Hit {
    if y < thumb.y {
        Hit::Above
    } else if y >= thumb.y + thumb.h {
        Hit::Below
    } else {
        Hit::Thumb { grab: y - thumb.y }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pane of `h` px with 12 logical px of padding at `scale`, 26 px rows
    /// at 125 % (scaled for the others).
    fn pane(h: f32) -> Rect {
        Rect::new(100.0, 45.0, 800.0, h)
    }

    fn info(offset: usize, len: usize) -> ScrollInfo {
        ScrollInfo { offset, len, alt: false }
    }

    #[test]
    fn track_sits_in_the_padding() {
        // 125 %: 8 px wide, 4 px from the right, top and bottom edges; with
        // 15 px of padding it leaves 3 px to the cells.
        let t = track(pane(955.0), 1.25);
        assert_eq!(t, Rect::new(100.0 + 800.0 - 4.0 - 8.0, 49.0, 8.0, 947.0));
        assert_eq!(t.x - (100.0 + 800.0 - 15.0), 3.0);
        for (scale, w, inset) in [(1.0, 6.0, 3.0), (1.5, 9.0, 5.0), (2.0, 12.0, 6.0)] {
            let t = track(pane(600.0), scale);
            assert_eq!((t.w, t.x + t.w, t.y, t.h), (w, 900.0 - inset, 45.0 + inset, 600.0 - 2.0 * inset), "{scale}");
        }
        // A pane shorter than the insets: an empty track, nothing negative.
        assert_eq!(track(pane(4.0), 1.25).h, 0.0);
    }

    #[test]
    fn minimum_height() {
        for scale in [1.0, 1.25, 1.5] {
            let t = track(pane(900.0), scale);
            let min = px(MIN_THUMB, scale);
            // 100k lines would give it less than a pixel.
            assert_eq!(thumb_h(t, 35, 100_000, scale), min, "{scale}");
            assert_eq!(thumb(t, 35, info(50_000, 100_000), scale).h, min);
            // Never taller than the track, even when the minimum is.
            let tiny = Rect { h: min - 5.0, ..t };
            assert_eq!(thumb_h(tiny, 35, 100_000, scale), tiny.h);
            assert_eq!(thumb_h(tiny, 3, 1, scale), tiny.h);
        }
    }

    #[test]
    fn proportional_sizes() {
        let t = Rect::new(0.0, 0.0, 8.0, 1000.0);
        // One screen of history: half the track; three: a quarter.
        assert_eq!(thumb_h(t, 35, 35, 1.25), 500.0);
        assert_eq!(thumb_h(t, 35, 105, 1.25), 250.0);
        assert_eq!(thumb_h(t, 10, 0, 1.25), 1000.0);
        // Rounded to whole px.
        assert_eq!(thumb_h(t, 35, 70, 1.25), 333.0);
        // Shrinks as the history grows, down to the minimum.
        let mut last = f32::MAX;
        for len in (0..20_000).step_by(97) {
            let h = thumb_h(t, 35, len, 1.25);
            assert!(h <= last && h >= 30.0, "{len}: {h}");
            last = h;
        }
        assert_eq!(last, 30.0);
    }

    #[test]
    fn thumb_at_both_ends_and_in_the_middle() {
        let t = track(pane(955.0), 1.25);
        for len in [1, 34, 35, 1000, 100_000] {
            let bottom = thumb(t, 35, info(0, len), 1.25);
            assert_eq!(bottom.y + bottom.h, t.y + t.h, "{len}");
            let top = thumb(t, 35, info(len, len), 1.25);
            assert_eq!(top.y, t.y, "{len}");
            // Past the end (a stale offset) stays at the top.
            assert_eq!(thumb(t, 35, info(len + 5, len), 1.25).y, t.y);
            assert_eq!((top.x, top.w), (t.x, t.w));
        }
        let mid = thumb(t, 35, info(500, 1000), 1.25);
        let travel = t.h - mid.h;
        assert!((mid.y - t.y - travel / 2.0).abs() <= 0.5, "{mid:?}");
        // An empty scrollback: the thumb fills the track.
        assert_eq!(thumb(t, 35, info(0, 0), 1.25), t);
        // Whole pixels.
        for o in (0..=1000).step_by(7) {
            let r = thumb(t, 35, info(o, 1000), 1.25);
            assert_eq!((r.y, r.h), (r.y.round(), r.h.round()));
        }
    }

    #[test]
    fn round_trip_within_one_line() {
        for scale in [1.0, 1.25, 1.5] {
            for h in [160.0, 400.0, 955.0, 2000.0] {
                let t = track(pane(h), scale);
                for len in [1, 2, 7, 35, 100, 999, 5_000, 100_000] {
                    let th = thumb_h(t, 35, len, scale);
                    let travel = t.h - th;
                    if travel <= 0.0 {
                        assert_eq!(offset_at(t, th, t.y, len), None);
                        continue;
                    }
                    // Px of thumb movement per line.
                    let line = travel / len as f32;
                    // A thumb position to an offset and back: within one
                    // line (or one px, when a line is less than a px).
                    let mut y = t.y;
                    while y <= t.y + travel {
                        let o = offset_at(t, th, y, len).unwrap();
                        let back = thumb(t, 35, info(o, len), scale).y;
                        assert!((back - y).abs() <= line.max(1.0), "{scale} {h} {len}: {y} → {o} → {back}");
                        y += 1.0;
                    }
                    // An offset to a position and back, when every line has
                    // a px of its own: the same line.
                    if line >= 1.0 {
                        for o in 0..=len {
                            let r = thumb(t, 35, info(o, len), scale);
                            assert_eq!(offset_at(t, th, r.y, len), Some(o), "{scale} {h} {len}");
                        }
                    }
                    // Past either end: clamped.
                    assert_eq!(offset_at(t, th, t.y - 50.0, len), Some(len));
                    assert_eq!(offset_at(t, th, t.y + travel + 50.0, len), Some(0));
                }
            }
        }
    }

    #[test]
    fn when_it_shows() {
        let now = Instant::now();
        let later = Some(now + SHOW_FOR);
        let past = Some(now - Duration::from_millis(1));
        // Scrolled back, within the timeout or hovered.
        assert!(shown(info(3, 100), None, now, false));
        assert!(shown(info(0, 100), later, now, false));
        assert!(shown(info(0, 100), None, now, true));
        // At the bottom, after the timeout and not hovered: hidden.
        assert!(!shown(info(0, 100), past, now, false));
        assert!(!shown(info(0, 100), Some(now), now, false));
        assert!(!shown(info(0, 100), None, now, false));
        // Never on the alternate screen or with an empty scrollback.
        let alt = ScrollInfo { alt: true, ..info(3, 100) };
        assert!(!shown(alt, later, now, true));
        assert!(!shown(info(0, 0), later, now, true));
    }

    #[test]
    fn zone_and_hits() {
        let p = pane(955.0);
        // 15 px at 125 %, the pane's whole height.
        assert!(in_zone(p, 1.25, 885.0, 45.0));
        assert!(in_zone(p, 1.25, 899.9, 999.0));
        assert!(!in_zone(p, 1.25, 884.9, 500.0));
        assert!(!in_zone(p, 1.25, 900.0, 500.0));
        assert!(!in_zone(p, 1.25, 890.0, 44.9));
        assert!(!in_zone(p, 1.25, 890.0, 1000.0));
        let th = Rect::new(888.0, 300.0, 8.0, 100.0);
        assert_eq!(hit(th, 299.0), Hit::Above);
        assert_eq!(hit(th, 300.0), Hit::Thumb { grab: 0.0 });
        assert_eq!(hit(th, 399.0), Hit::Thumb { grab: 99.0 });
        assert_eq!(hit(th, 400.0), Hit::Below);
        assert_eq!(radius(1.25), 4.0);
    }
}
