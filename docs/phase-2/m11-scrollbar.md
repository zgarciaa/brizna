# Phase 2, milestone 11 — Scrollbar overlay

[Phase 2](README.md) · Proposed

## Goal

Scrollbar overlay: `ScrollInfo`, `scrollbar.rs`, show and hide rules
with the 1 s deadline, thumb drag and track paging,
`bench:scroll-page` / `scroll-end`. Done when: the `scrollbar.rs` tests
pass; `cargo xtask chrome-check` shows the thumb and its removal in both
themes, captures reviewed; 0 allocations per frame with `alloc-count`
while dragging the thumb through 100k lines of cold pages (recorded in
*Results*); no wakeups or frames while the thumb is hidden and nothing
changes; idle Private Bytes unchanged.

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
