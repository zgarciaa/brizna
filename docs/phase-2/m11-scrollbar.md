# Phase 2, milestone 11 — Scrollbar overlay

[Phase 2](README.md) · Done 2026-11-23

## Goal

Scrollbar overlay: `ScrollInfo`, `scrollbar.rs`, show and hide rules
with the 1 s deadline, thumb drag and track paging,
`bench:scroll-page` / `scroll-end`. Done when: the `scrollbar.rs` tests
pass; `cargo xtask chrome-check` shows the thumb and its removal in both
themes, captures reviewed; 0 allocations per frame with `alloc-count`
while dragging the thumb through 100k lines of cold pages (recorded in
*Results*); no wakeups or frames while the thumb is hidden and nothing
changes; idle Private Bytes unchanged. **Done 2026-11-23** (see
*Results*).

## Design

Today the scrollback is only reachable with the wheel,
Shift+PageUp/PageDown and the selection's autoscroll; nothing shows where the
view is. `Term` has `display_offset()`, `scrollback_len()`, `is_alt_screen()`
and `scroll_display(delta)`.

- Per pane `ScrollInfo { offset, len, alt }`, copied under the snapshot's
  lock, and `scroll_until: Option<Instant>`.
- Geometry (`crates/app/src/scrollbar.rs`, pure, physical px):
  - The track is 6 logical px wide, its right edge 3 logical px inside the
    pane's right edge, so with the default 12 px padding it sits in the
    padding with 3 px on each side (with less padding it overlaps the last
    column, translucent). It runs from 3 logical px below the pane's top to
    3 above its bottom.
  - The thumb is `max(24 logical, track · rows / (rows + len))` tall (at
    most the track), at `track_y + (track − thumb) · (len − offset) / len`:
    offset 0 is at the bottom, `len` at the top.
  - Drawn as a pill (`ROUNDED`, radius 3 logical) in `scrollbar` into
    `over`, after the panes and their dim.
- When it shows:
  - While `offset > 0`; for 1 s after any change of `offset`, whatever
    caused it (wheel, keys, the selection's autoscroll, a drag of the
    thumb, a resize); and while the pointer is in the hit zone (12 logical
    px at the pane's right edge) and the scrollback is not empty.
  - Never on the alternate screen or with an empty scrollback.
  - The 1 s is `scroll_until`; `about_to_wait` merges the earliest
    deadline into `ControlFlow::WaitUntil` and the redraw at it removes the
    thumb. No fade, no animation loop.
- Pointer, while the thumb is shown (the hit zone takes the press before the
  selection and the mouse reports):
  - A press on the thumb drags it: the pointer's offset in the thumb is
    kept, and each move converts the thumb's top back into an offset and
    applies the difference with `scroll_display`. `Term` does not change.
  - A press on the track above or below the thumb scrolls one page (`rows
    − 1`, as Shift+PageUp).
- With `BRIZNA_BENCH`, `bench:scroll-page` scrolls the focused pane one page
  up and `bench:scroll-end` back to the bottom.
- Tests (`scrollbar.rs`): the minimum height, the thumb at both ends and in
  the middle, proportional sizes, the round trip from a thumb position to an
  offset and back within one line at several track and history sizes, and
  hidden on the alternate screen, with an empty scrollback and after the
  timeout.
- `cargo xtask chrome-check` adds a scrollbar step: `bench-shell` prints a
  few screens, `bench:scroll-page` shows the thumb (pixel check of its
  color over the background, captures in both themes), then
  `bench:scroll-end` and a capture 1.5 s later without it.
- Memory and allocations: a few fields per pane and one primitive per shown
  thumb. A drag through cold pages decodes them through the scrollback's
  two hot slots (Phase 1); 0 allocations per frame is checked by hand with
  `alloc-count` on 100k lines of `emit-corpus` while dragging the thumb from
  the bottom to the top, recorded in *Results*.

## Results

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %; 1400×800 logical windows (1750×1000 physical, 132×35 cells of
13×26 px, padding 15 px). At 125 % the track is 8 px wide, 4 px inside the
pane's edges, 3 px clear of the last column; the minimum thumb is 30 px,
the radius 4 px, the hit zone 15 px.

| Done when | Result |
|---|---|
| `scrollbar.rs` tests | **Pass**: the track in the padding at 100, 125, 150 and 200 %; the minimum height (and never past the track); proportional sizes (half the track for one screen of history, a quarter for three, whole px); the thumb at both ends, past the end and in the middle; the round trip at 3 scales, 4 pane heights and 1 to 100k lines (a position to an offset and back within one line or one px, an offset to a position and back exact while every line has a px of its own, clamps past both ends); hidden on the alternate screen, with an empty scrollback and after the timeout; the hit zone and the thumb, above and below hits |
| `chrome-check` | **Pass** in both themes in one run (below) |
| Captures reviewed | Below |
| 0 allocations per frame | **Pass** (below) |
| No wakeups or frames while hidden | **Pass**: the thumb goes 1000 ms after `bench:scroll-end` in both themes; then 1 frame in 1013 ms between two `bench:stats`, the second title's own |
| Idle | **9.2 MB** in three runs (unchanged), first frame 204, 147 and 122 ms (the first run's device creation took 160 ms) |

`chrome-check`, after the split state, in the driver's pane (focused, 60
columns): five screens printed (231 scrollback lines), then
`bench:scroll-page` (offset 34 = `rows − 1`) shows the thumb, `#515358`
dark and `#b5b6ba` light at its center (`scrollbar` over `background`);
with the real mouse, the pointer in the hit zone (`bench
op=scrollbar-hover`), a press on the thumb and a drag up past the track
(the thumb at the top, offset 231 of 231, its color checked), the release,
and a press on the track below the thumb (offset 197, one page on); with
the pointer away, `bench:scroll-end`, the thumb gone 1000 ms later, the
background where it was 1.5 s after the scroll, and no frames while
nothing changes.

Capture review (`target\screenshots\chrome-<theme>-125-scrollbar*.bmp`):

- `scrollbar`: the pill near the bottom of the driver's pane, in its right
  padding with a gap before the text, one page above the bottom; the
  dividers and the dimmed right panes unchanged beside it.
- `scrollbar-drag`: the pill at the top of the track, at the pane's top
  inset.
- `scrollbar-hidden`: no pill; the padding is the plain background.

Allocations, with `--features alloc-count`: 100k lines of `emit-corpus`
(99,966 in the scrollback, cold pages but the newest), the thumb dragged
with the real mouse (a script, 300 steps of 16 ms) from the bottom to the
top, back to the bottom and to the top again: 292, 293 and 291 frames moved
the thumb. The first drag had two frames with 4 allocations each, the
scrollback's two decode slots created on the first cold reads (an earlier
run also had one frame with 1, a slot's table growing past its first
capacity); the drag down and the second drag up allocated nothing.

Implementation notes, beyond *Design*:

- `Pane::new` builds a pane for a new session (start, `open_tab`,
  `split`); `Pane::release` drops a pending timeout and the drawn thumb.
- A press in the hit zone does not change the pane focus (as the wheel);
  only the left button acts there, the others are swallowed. Dividers'
  zones win over it at a split's edge. A held thumb keeps the thumb shown,
  ends with the release, a tab switch, a focus loss or its pane closing.
- The thumb redraw at the timeout is skipped when the thumb stays anyway
  (scrolled back, hovered or held). A hidden window drops the timeouts; the
  repaint when shown decides again.
- Bench logs: `bench op=scrollbar tab=<t> pane=<id> offset=<n> len=<n>
  thumb=<x>,<y>,<w>,<h>|none` whenever a pane's drawn thumb appears, moves
  or goes; `bench op=scrollbar-hover pane=<id|none>`; `bench op=thumb
  state=<press|release>`; `scroll-page` and `scroll-end` ack with `pane=
  offset= len= rows=`.
- `chrome-check` presses the track halfway between the thumb and the
  pane's bottom: the 1000 px client area runs under the taskbar on a
  1080 px screen, and a first try near the bottom clicked the taskbar.
