# Phase 2, milestone 10 — Splits

[Phase 2](README.md) · Proposed

## Goal

Splits: `PaneTree` and its layout, split, close, directional focus,
click to focus, `pane_dim`, divider drag and cursor, per-pane input
routing, real panes behind `bench:split`. Done when: the `panes.rs`
tests pass; `--scenario tabs`: each pane < 3 MB and the memory returned
after closing; `cargo xtask chrome-check` passes with the split state
(`divider` and `pane_dim` pixels), captures reviewed; 0 allocations per
frame with 3 tabs, 2 splits and output in every pane; checklist: a TUI
(vim, htop through WSL) in a pane follows a divider drag and a window
resize, focus events reach the right pane, the wheel scrolls the pane
under the pointer, closing panes collapses the layout down to the tab.

## Design

After milestone 8 a tab holds one pane, which takes the whole
area below the bar; `Frame::rect` is that area and the renderer already draws
any number of panes, each clipped to its `rect` (milestone 6).
`bench:split` still opens a headless session.

- Tree (`crates/app/src/panes.rs`, pure, generic over the leaf id so the
  tests need no session):
  - `PaneTree` is an arena: `Vec<Node>` with a free list and a root, `Node
    = Leaf(PaneId) | Split { dir: Dir, ratio: f32, a: NodeIdx, b: NodeIdx }`.
    `Dir::Right` puts `b` to the right of `a` (a vertical divider),
    `Dir::Down` below it. `ratio` is `a`'s share.
  - `Tab` gains `tree`, and reused `rects: Vec<(PaneId, Rect)>` and
    `dividers: Vec<Divider { rect, hit, node, dir }>`, laid out again only
    when the layout changes (a split, a close, a divider drag, a resize, a
    DPI or font change), not per frame.
- Layout: `panes::layout(&tree, rect, cell, pad, divider_px, &mut rects,
  &mut dividers)` in physical px:
  - A split takes `divider_px = round(scale).max(1)` out of its extent and
    gives `a` `2·pad + round((ratio · avail − 2·pad) / cell) · cell`, so `a`
    holds whole cells; `b` gets the rest. Every pane keeps the configured
    padding inside its rect, and the remainder of the last pane in each
    direction goes to its right or bottom padding.
  - Each side keeps at least 10 columns and 3 rows: `a` is clamped, and a
    window too small for both gives the leftover to `b`.
  - A divider's hit zone is 6 logical px across, centered on it.
  - At 1400×800 logical and 125 % (132×35 cells of 13×26 px, padding 15 px,
    1 px dividers), splitting the new pane right, down, right, down gives
    65 | 64 × 35, then 64 × 17 / 17, then 31 | 31 × 17, then 31 × 8 / 8.
- Operations:
  - Split right (Ctrl+Shift+D) or down (Ctrl+Shift+E): the focused leaf
    becomes a `Split` with ratio 0.5 whose `b` is the new pane. The new
    pane is laid out first, its shell spawned at that grid size, and it
    takes the focus. A split that cannot give both sides 10×3 is refused
    (logged, nothing changes).
  - Close (Ctrl+Shift+W, the shell exiting): the sibling subtree takes the
    parent's place and space, and the focus goes to the sibling subtree's
    leaf whose rect is nearest the closed pane's center. The last pane
    closes the tab (milestone 8).
  - Focus by direction (Ctrl+Alt+arrows): among the panes beyond the
    focused one's edge in that direction that overlap it on the other
    axis, the nearest; ties go to the largest overlap, then to the top or
    left one. No pane in that direction: nothing happens.
  - A press in an unfocused pane focuses it, then is handled as usual
    (selection, mouse report, paste).
- Focus and dim:
  - The snapshot's `focused` is the window's focus and the pane being the
    tab's focus, so unfocused panes draw the hollow cursor.
  - Unfocused panes get a `pane_dim` rect over their `rect` in `over`.
  - A pane focus change sends `\x1b[O` to the old pane and `\x1b[I` to the
    new one, each only if its terminal has focus events on; a window focus
    change sends them to the focused pane only.
- Dividers:
  - `divider` rects in `over`. Over a hit zone the cursor becomes
    `CursorIcon::ColResize` or `RowResize` (`window.set_cursor`), back to the
    default when it leaves.
  - A left press in a hit zone drags that split: the pointer sets `ratio`,
    clamped by the 10×3 minimum, and the tab is laid out again; the
    dragged divider is drawn in `accent`. A pane's PTY and `Term` are
    resized only when its columns or rows change.
  - Dividers take the press before the panes do.
- Input routing:
  - Keys go to the focused pane. Copy and paste act on it too.
  - The wheel goes to the pane under the pointer, focused or not.
  - A press goes to the pane under the pointer, which captures the pointer
    until the release: `Mouse` gains `pane: Option<PaneId>`, and
    `cell_at`, the selection, the autoscroll and the mouse reports use that
    pane's `rect` and grid.
- Rendering: `render(&mut surface, &scene, tab.panes.iter().map(|p|
  &p.frame))`, a `Clone` iterator over the active tab. N panes cost N + 2
  draws (plus milestone 9's clip).
- Hidden-tab release and the background tick cover every pane of a tab.
- `bench:split` splits the focused pane of the active tab for real,
  alternating right and down (the sizes above), and the headless
  `Running::extra` sessions go away.
- Tests (`panes.rs`, at 100, 125 and 150 % and several window sizes):
  - Snapping: every pane's grid area is whole cells, the rects and
    dividers tile the tab's rect exactly, nothing overlaps.
  - Splitting and closing: closing `a` or `b` at any depth collapses the
    tree, the sibling takes the parent's rect, and freed nodes are reused.
  - Directional focus in a 2×2 grid, an L shape and three side by side,
    with the tie rules.
  - Ratio clamps at the 10×3 minimum on both sides; a refused split.
  - Divider hit zones, and that a zone wins over the panes' cells.
- `cargo xtask chrome-check` adds a state with two splits (right, then
  down): pixel checks of a `divider` column and of the `pane_dim` overlay
  on an unfocused pane, and captures in both themes.
- Memory and allocations: a pane costs its `Session`, `Term` and `Frame`
  (20 B per cell of its own grid: the panes of a tab together hold at most
  the window's cells). The layout buffers are reused. 0 allocations per
  frame with 3 tabs, 2 splits and output in every pane.
