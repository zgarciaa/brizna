# Phase 2, milestone 9 — Tab drag and overflow

[Phase 2](README.md) · Done 2026-11-20

## Goal

Tab drag-reorder and overflow: `TabDrag`, the strip's scroll and
`ensure_visible`, the edge autoscroll while dragging, `Prim::Clip`,
frozen widths after a ✕ close. Done when: the `chrome.rs` and WARP tests
pass; `cargo xtask chrome-check` passes with the drag (order acked), the
cancelled drag and the 20-tab overflow (the active tab visible, nothing
drawn past the strip), captures reviewed in *Results*; 0 allocations per
frame while dragging and scrolling the strip; checklist: drag a tab to
both ends of an overflowing strip, wheel and touchpad scrolling, Esc
cancels, closing a row of tabs with repeated clicks on one spot.
**Done 2026-11-20** (see *Results*; no touchpad was tried).

## Design

After milestone 8 a press activates a tab, the strip has a fixed
order, and a strip with more tabs than fit leaves the extra ones undrawn.
`Scene::under` and `over` are not clipped, so nothing can draw a tab cut at
the strip's edge.

- Drag to reorder:
  - A left press on a tab (not on its ✕) activates it and records
    `TabDrag { index, press_x, grab_dx, active: false }`. More than 4
    logical px of horizontal motion with the button held makes it active.
    winit captures the pointer while a button is held, so motion outside
    the window keeps arriving.
  - While active, the dragged tab is drawn at `pointer_x − grab_dx`,
    clamped to the strip, last (over its neighbours). Its slot is
    `round((x − tab_x0 + scroll) / tab_pitch)`, clamped to the tabs; the
    other tabs are laid out in order with the dragged one taken out and
    put back at that slot, so they move one slot at a time. Positions are
    computed per frame from the pointer; there is no animation.
  - Moving the pointer out of the bar vertically keeps the drag (no
    tear-off, see [*Scope*](README.md#scope)).
  - Release commits: `tabs.remove(index)` and `tabs.insert(slot, …)`, which
    reuse the `Vec`; `active` follows the dragged tab. Esc (taken by the
    keymap only while a drag is active), a right press or losing focus
    cancels it and the order stays.
  - With `BRIZNA_BENCH` a commit logs `bench op=tabs order=<pane ids>`.
- Overflow:
  - When the tabs at 120 logical px do not fit in `avail`, the strip
    scrolls: `scroll` in physical px, clamped to `[0, content − avail]`.
  - The wheel over the strip scrolls it by one `tab_pitch` per notch; a
    horizontal wheel and a touchpad's pixel deltas (x or y) scroll it by
    their px.
  - Activating, opening or closing a tab, and a resize, scroll the strip so
    that the active tab is fully visible (`ensure_visible`, the least
    movement that does it).
  - The new-tab button stays right after the visible strip, so it never
    scrolls away; the drag area keeps its 40 logical px.
  - While a dragged tab is within 24 logical px of either end of the
    visible strip, the strip scrolls 8 logical px every 40 ms toward it
    (the `AUTOSCROLL_EVERY` deadline of the selection drag, through
    `about_to_wait`).
- Clipping: `Prim::Clip(Option<Rect>)` in `Scene`. In a layer it closes the
  current draw range and sets the scissor for the primitives after it, up
  to the next `Clip` or the layer's end (`None` is the whole surface). The
  strip's pills, titles and ✕s go between `Clip(Some(strip))` and
  `Clip(None)`, so a tab at either end is cut cleanly. It costs one or two
  more draws per frame.
- Closing with the ✕: the tab widths are frozen (`ChromeLayout` gets a
  `frozen_w`) while the pointer stays in the strip, so the next tab's ✕
  lands under the pointer and a row of tabs can be closed with repeated
  clicks; they are laid out again when the pointer leaves the strip.
- Tests (`chrome.rs`): the slot for pointer positions at both ends, between
  two slots and past the strip; the reorder as a pure function over a list
  of ids (to the left, to the right, back to its own slot); the scroll
  clamp and `ensure_visible` for the first, the last and a middle tab; hits
  with a scroll offset (a tab cut at the edge is hit only in its visible
  part); the frozen width. WARP (`d3d11.rs`): a rect half outside a
  `Clip` leaves the outside clear, and the primitives after `Clip(None)`
  are not clipped.
- `cargo xtask chrome-check` adds a drag of the first tab to the third slot
  with the real mouse (`SendInput` down, `point_at` steps, up, as
  milestone 7's clicks), checked against `bench op=tabs order=`, a
  cancelled drag (Esc), and an overflow step: 20 tabs through
  `bench:tab-new`, wheel notches over the strip, then a capture with the
  last tab active and visible and pixel checks that nothing of a tab is
  drawn past the strip's end.
- Memory and allocations: the drag state and the scroll are a few fields;
  the reorder moves elements of the existing `Vec`. 0 allocations per frame
  while dragging and while scrolling the strip.

## Results

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %; 1400×800 logical windows (1750×1000 physical: a 45 px bar, the
strip from 10 px, 1476 px for the tabs, 150 px tabs at a 155 px pitch once
they overflow, 1619 px of scroll with 20 tabs).

| Done when | Result |
|---|---|
| `chrome.rs` tests | **Pass**: the slot at both ends, between two slots and past the strip, also scrolled; the shifted slots against `tabs::move_tab` for every move of 5 tabs; the scroll clamp; `ensure_visible` for the first, the last and a middle tab from four scrolls; hits with a scroll (a tab cut at either end is hit only in its visible part, its ✕ past the end is not); the edge autoscroll direction; the frozen width (the next ✕ in the same place); the widths at 125 % now `(300, 300, 0)`, `(300, 1215, 0)`, `(159, 1471, 0)`, `(150, 1476, 69)`, `(150, 1476, 3169)` (width, strip, scroll range) for 1, 4, 9, 10 and 30 tabs |
| `tabs.rs`, `keymap.rs` | **Pass**: the reorder to the left, the right, both ends and its own slot, reusing the `Vec`; Esc only while dragging |
| WARP (`d3d11.rs`) | **Pass**: a rect and a rounded rect half outside a `Clip` leave the outside clear, the primitives after `Clip(None)` are drawn whole, and a clip left open in `under` reaches neither the panes nor `over` |
| `chrome-check` | **Pass** in both themes in one run: the drag of tab 0 to the third slot (`order=1,2,0`), the drag cancelled with Esc (no `order` line), the 20-tab overflow (the last tab active and whole, nothing drawn left of the strip or between it and the new-tab button), wheel notches, a tab cut at the strip's end hovered and cut cleanly, a drag to each end of the overflowing strip, three closes by clicks on one spot. Later runs: every milestone 9 step passed each time; milestone 7 and 8 caption and hover checks failed in some of them (below) |
| Captures reviewed | Below |
| 0 allocations per frame | **Pass** (below) |
| Checklist | **Pass**, driven by `chrome-check` (below); touchpad not tried |

Capture review (`target\screenshots\chrome-<theme>-125-<state>.bmp`):

- `drag`: the dragged tab is the `tab_active` pill at its slot, drawn over
  its neighbours, which moved one slot each to make room for it.
- `drag-cancelled`: tab 1 is back in its slot and active; tab 0, under the
  pointer, is the hovered pill.
- `overflow`: the tab cut at the strip's start ends at x = 10 with a
  vertical edge, with no part of its title to the left; the last tab is
  active and whole at the strip's end, and the + follows it.
- `overflow-cut`: the hovered tab cut at the strip's end shows its
  `tab_hover` pill and title cut at the same column; the 5 px gap before
  the + is plain `titlebar`.
- `frozen`: after three closes the three tabs kept 241 px (6 tabs' width);
  the + follows the narrower strip.

Allocations, with `--features alloc-count` and `chrome-check --verbose`
(the `alloc-count` lines read in order among the steps): no frame allocated
during the two drags at 3 tabs, the wheel notches (more than 20 frames),
the two drags with autoscroll across the 20-tab strip (about 350 frames),
the 14 closes and the three frozen closes. The frames that allocated were
the one of each press that activates a tab (1 allocation: winit's
`set_title`, as in milestone 8), each tab opening (1 and 4–5), a maximize
(1) and the restore after a minimize (9).

Memory: idle **9.2 MB**, first frame 141 ms; `--scenario tabs` 0.24 MB per
tab, 0.25 MB per pane, 0.2 MB above idle after closing, the `tab-next`
round 0.00 MB, the hidden tab under output 0 frames, 14 ticks, 0 ms of UI
thread CPU, `pty-*` threads 2 → 18 → 2. No change from milestone 8.

Checklist:

- A drag to both ends of an overflowing strip: held past the strip's end
  the dragged tab stops at it and the strip scrolls to the last slot
  (`slot=19`); back at the start it scrolls to slot 0; the orders were
  acked: **pass**.
- Wheel: a notch scrolls one tab (1619 → 1464), more stop at 0, a notch
  down scrolls one tab on: **pass**. On Windows winit reports both wheels,
  and precision touchpads, as `LineDelta` in notches (fractions from
  touchpads), so a horizontal notch scrolls one tab like a vertical one
  rather than "by its px"; `PixelDelta` is handled but never arrives. No
  touchpad was tried.
- Esc cancels a drag and the order stays: **pass**.
- Three closes by clicks on one spot: each closed tab 2, the widths stayed
  at 241 px and the next ✕ came under the pointer (hover acked); moving to
  the pane laid them out again at 300 px: **pass**.

Implementation notes, beyond *Design*:

- A middle click freezes the widths too, the same as the ✕.
- While the widths are frozen, a close only keeps the scroll in range. The
  `ensure_visible` that *Design* gives every close would move the strip
  when a tab left of the active one closes, so the next ✕ would no longer
  be under the pointer. Closing the active tab still shows the next one.
- The strip's gaps and the drag area are non-client. The subclass sends
  `UserEvent::StripLeft` when the pointer leaves the strip there with the
  widths frozen, and `CursorLeft` checks the real cursor position.
- The wheel decides "over the bar" from `GetCursorPos`, because the last
  client position is stale over the non-client gaps. After a close, a
  scroll or the end of a drag, the hover is taken again at the pointer, so
  the next tab's ✕ shows without moving the mouse.
- The dragged tab's pill goes in `over`, before its title, so it covers the
  titles of the tabs it passes. The others' pills stay in `under`.
- `bench op=layout` adds `strip_w= scroll= max_scroll= frozen=`; `bench
  op=close` adds `tab=`; drags log `bench op=tab-drag state=<active|move|cancel>
  tab= slot=`; `chrome-check` gains `--verbose`, which prints every line
  the terminal logged, matched ones marked `=>`.
- Found while running `chrome-check`: winit sends no `CursorMoved` when
  the pointer comes back to the last position it reported, after a
  `CursorLeft`. The hover stays cleared until the pointer moves. The check
  avoids that point. The app does not handle it yet (a hover from
  `CursorEntered` would be stale whenever the position changed).

`chrome-check` on this machine today: the full run passed once in both
themes, and once in dark with the `alloc-count` build. In the other five
runs every milestone 9 step passed, but a milestone 7 or 8 check failed:
the hovered maximize button not lit (Snap Layouts opens over a button
hovered for the hover time and takes its hover), the inactive state, or a
window of class `Chrome_WidgetWin_1` (another app) coming over the
terminal mid-run. The unmodified milestone 8 build fails the same way
here, so these failures come from the desktop. `chrome-check` now raises
the window again after the restore, captures the maximize hover after
150 ms instead of 400 ms, and names the class of a window that covers the
terminal.

Left open: the stale hover after a `CursorEntered` at the same position;
a touchpad check on real hardware.
