# Phase 6, milestone 3 — Text size

[Phase 6](README.md) · Proposed 2026-12-27 · For 0.3.0

## Goal

Ctrl and the wheel, or the keyboard, make the text of a window larger or
smaller. Done when: going from 6 to 72 and back leaves the text and a full
scrollback as they were; vim refits at each size; and the memory is within
2.5 MB of before (proposed as 1 MB; the owner raised it on 2026-12-27, after
measuring at 100, 125 and 150 %).

## Design

### Controls

| Action | Default | Wheel over a pane |
|---|---|---|
| `larger_text` | `ctrl+plus` | Ctrl, up |
| `smaller_text` | `ctrl+minus` | Ctrl, down |
| `reset_text_size` | `ctrl+0` | — |

All three are in the palette. One step is 1 logical pixel, between the 6 and 72
of `[font] size`.

- With Ctrl, the wheel no longer scrolls the pane nor reaches a program that
  reads the mouse. With Ctrl+Shift it still scrolls. Over the title bar and in
  the open palette it does what it did. The wheel is not in `[keys]`.
- The digit is a position and `plus` is a character, as for every chord. On a US
  keyboard `+` needs Shift, so there it is Ctrl+Shift+`=`.
- `docs/config.md` says that `"ctrl+minus" = "none"` gives the key back to a
  program that uses it.

### Reach and duration

`WindowState` gains `text_size: Option<f32>`, `None` for the configured one. It
covers every tab of the window and goes with it: `config.toml` is not written,
and a new window starts at the configured size. Saving another `font.size` sets
it to `None` in every window, as a saved theme ends the palette's.

`take_font` and `font_px` read `cfg.font.size` today; they read the window's size
instead. The rest is there: `relayout` already changes the font of a window and
refits its grids. The interface's text keeps its size.

### One change per frame

The notches add up in the window, and the change is applied once, before the next
frame. A fast wheel then costs one refit per frame, and ConPTY and the shell get
one resize for all its notches.

### The glyph atlas does not grow

`release_font` drops the entries of a size nobody uses, but
[their space](../../crates/render/src/atlas.rs) comes back only when no window is
visible, and an atlas with no room doubles, up to 2048×2048. Turning the wheel
would fill it with dead sizes.

When there is no room and the atlas is `stale`, it is cleared instead of grown.
That is what happens already when it is full at its largest size: the frame
starts over and the live glyphs are drawn again.

### The scrollback is not lost

Larger text means fewer columns, so lines wrap into more rows, and today a refit
[evicts the rows past the cap](../phase-1/m05-reflow.md) for good. A turn of the
wheel by mistake would cost history.

- A refit caused by the text size raises the cap by the rows it adds. The text is
  the same, so what grows is the count of rows, not the cells.
- New output evicts at the raised cap, as usual.
- Each later change of size computes it again, and back at the configured size it
  is `scrollback.lines`.
- A refit caused by a window's width evicts as today. That is another question,
  and not this milestone's.

### Four sizes at once

The renderer holds four font sets (`MAX_SETS`). A fifth window at a fifth size
gets the nearest of them, as already happens with monitor scales. Its size is
still its own, and it gets its set when it changes size with one free.

## Tests

- Unit (`brizna-term`): a full scrollback of long lines, refitted to a quarter of
  the columns and back, is the same row by row, with its blocks; new output in
  between evicts only the oldest.
- Unit (`brizna-render`): with a stale atlas and no room, it is cleared and keeps
  its size; with live glyphs only, it grows as today.
- Unit (`brizna-app`): steps and limits, the notches of a frame, a saved size.
- `mem-bench --scenario text-size`, new: a full 10,000-line scrollback, from 6 to
  72 and back, and the same with four more tabs as full; memory, the size of the atlas, the longest frame, the number of
  resizes against frames.
- `alloc-count`: 0 allocations per frame once the size settles.
- By hand: vim, `less` and Claude Code while the size changes; a touchpad; two
  windows at different sizes; a monitor at another scale.

## Checked and assumed

- Checked in the code: the wheel ignores Ctrl today, except in what it reports to
  a program that reads the mouse; the three chords are free; when the atlas gives
  space back; that `set_width_following` evicts at the cap.
- Assumed: that a refit of every pane fits in a frame with full scrollbacks. The
  recount reads headers and copies nothing, but nobody has measured it at this
  rate. If it does not, the hidden tabs refit when the size settles.

## Results

Measured 2026-12-27 on the release build, with the machine idle, at 125 % where no
other scale is given.

| Check | Result |
|---|---|
| Unit tests | **Pass**: a full scrollback there and back with its blocks, output in between, the cap; the stale atlas; steps, limits and notches |
| Text and scrollback, 17 to 6 to 72 to 17 | every row there: 10,031 of 10,000 (24,490 at 72) |
| Memory after it, full 10,000-line scrollback | **Pass** (budget 2.5): +1.19 to +1.39 MB at 100 and 125 %, +2.19 to +2.38 MB at 150 % |
| Glyph atlas | 256 KiB throughout at 100 and 125 %; at 150 %, 72 px needs 1 MiB, and it stays until no window is visible |
| Longest frame | 8.5 ms (budget 16), of which the refit is 1.9 ms at most |
| The same with five full tabs | 9.6 to 13.5 ms, at the three scales; the refit is 5.9 ms, 8.7 at most |
| Bursts of 11, 66 and 30 notches | one change each |
| Bundled ConPTY | the same figures |
| Allocations | once settled, 0 in 292 of 296 frames with output; before any change, in 293 of 295 |
| First frame, 20 launches against 0.2.1 | median 102.5 ms against 104 ms |
| By hand | **pending** |

- **The memory.** It is not a leak: the first pass leaves it and more passes add
  nothing, at 125 and at 150 %. Bursts leave under 0.1 MB; going size by size leaves the rest. brizna's
  own live allocations account for under 0.2 MB of it. Minimizing gave back about
  0.5 MB in one run and 0.4 MB in another, so part is the graphics driver's.
- **At 150 %** part of the rest is the atlas, 0.75 MB. Shrinking it on the way back
  was tried and dropped: at every size it made it worse (+3.3 MB, the driver holds on
  to old textures), and once per trip it gave +1.9 to +2.7 MB, no clear gain.
- What grew with the 6 px grid and stayed (+2.1 MB at first) now shrinks: the
  instance buffer when a font set goes, and the cells of the panes and of the
  screens when more than half is spare.
- **Hidden tabs refit with the visible one**, about 1.2 ms for each full pane. Five
  fit in a frame; many more would not, and then the change takes longer than one.
- Back at the configured size, up to a screen of rows may stay past
  `scrollback.lines` until the next row is pushed: they are the ones the shorter
  screen gave up.
- A window gives its font set back before taking the new one. With four sets in use
  it gets the one it leaves, instead of the nearest.
