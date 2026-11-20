# Phase 2, milestone 9 — Tab drag and overflow

[Phase 2](README.md) · Proposed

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
