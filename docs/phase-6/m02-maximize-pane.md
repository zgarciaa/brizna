# Phase 6, milestone 2 — Maximize pane

[Phase 6](README.md) · Implemented 2026-12-27; the checks by hand are pending · For 0.3.0

## Goal

The focused pane takes its whole tab for a while, and gives it back. Done when:
maximizing and restoring leaves every pane with the grid, the scrollback and the
place it had; a flood in a covered pane draws 0 frames; `mem-bench --scenario
tabs` stays within its budget with a maximized pane.

## Design

### The action

`toggle_maximize_pane`, by default `ctrl+shift+z`, and *Maximize or restore
pane* in the palette. WezTerm calls it pane zoom; here *zoom* is left out, so
that nobody takes it for the [text size](m03-text-size.md).

It ends with:

- the same key;
- a focus move with the keyboard: the panes are restored, then the focus moves
  ([decision 1](README.md#decisions)), because "the pane to the left" needs the
  places of all of them;
- a split: restored first, then the split, which can still be refused for lack of
  room;
- the maximized pane closing.

In a tab with one pane the key does nothing. Each tab has its own state, kept
while another tab is active.

### The layout

`Tab` gains `maximized: bool`; the pane is always the focused one. With it on,
`Tab::lay_out` gives one rect, the whole area, and no dividers, without asking
the tree, which does not change. A covered pane has no rect, so it is not
resized: its program sees nothing and its lines do not wrap again. A window or
text size that changed meanwhile reaches it when the panes are restored.

### Panes that are not drawn

Today "drawn" is a property of a tab: `WindowState::drawn(t)` and the loops of
`build_frame`, `draw_scene`, `mark_drawn_dirty` and the scrollbars take every
pane of the active tab. A covered pane keeps the rect of its last layout in its
frame, so any loop that forgets this would paint its dim, its cards or its dock
over the maximized one.

- `Tab::shown()` goes over the panes that have a rect, and those loops use it.
- `drawn` takes the pane too. Output in a covered pane goes to
  `background_tick`, at most 4 times a second, as in a hidden tab.
- Maximizing calls `Pane::release` on the covered ones; restoring marks them
  dirty, as switching tabs does.

This goes in a commit of its own, before the action:
[notices](m05-notices.md) and [quick select](m06-quick-select.md) use it too.

### What the user sees

A small outline of a window before the title of the tab, as long as a pane is
maximized in it. Without it the other panes look lost. It is drawn as
the maximize icon of the caption is (a `Prim::Rounded` with no fill), with a line
for its title bar, and the title moves to its right.

## Tests

- Unit (`tabs.rs`): one rect and no dividers; the covered panes keep `cols` and
  `rows`; restoring after the area changed; closing the maximized pane; a tab
  with one pane.
- `mem-bench --scenario tabs`: with four panes, maximize, a flood in a covered
  one (0 frames of its own, ticks only), restore, and memory as before.
- `alloc-count`: 0 allocations per frame with output in both the maximized and a
  covered pane.
- `cargo xtask screenshot`: a sample with the outline, on the active tab and on
  another.
- By hand: vim and a build side by side, maximize each; a window resize and a
  config reload while maximized; every way to end it.

## Checked and assumed

- Checked in the code: `lay_out` resizes only the panes with a rect, and
  `release` already frees what a pane that is not drawn does not need.
- Assumed: that no other code reads `frame.rect` of a covered pane. The list of
  loops above comes from a search, and the review of the commit repeats it.

## Results

Measured 2026-12-27 on the release build, inbox ConPTY, at 125 %.

| Check | Result |
|---|---|
| Unit tests (`tabs.rs`) | **Pass**: the rect and the grids, a new area, the maximized pane closing. They run on the layout alone: a `Tab` needs a real PTY |
| Four panes, one maximized, restored | 11.0, 11.1 and 11.0 MB private (maximized +0.08 to +0.21 MB in four runs, against 0.2); every rect and grid as before |
| 3.5 s of output in a covered pane | 0 frames, 14 ticks |
| Per tab, per pane | 0.27 and 0.22 MB |
| Allocations | 0 per frame once settled, with output in the maximized and the covered pane |
| `screenshot --sample maximized` | the mark on both tabs, in both themes, at 125 % |
| Bundled ConPTY; 100 and 150 % | not run: left for the [gate](m08-gate.md) |
| By hand | **pending** |

- The review of `frame.rect` found one reader that was not in the list: a press
  looks for the search bar under it (`search_click`), which would have found a
  covered pane's.
- When a covered pane closes and leaves one, the tab stops being maximized: the
  mark would announce panes that no longer exist.
- **Ctrl+Shift+Z was the input editor's second key for redo.** The app's keys come
  first, so in the editor and the search bar redo is now only Ctrl+Y.
  `docs/config.md` and the changelog say so.
