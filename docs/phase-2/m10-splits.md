# Phase 2, milestone 10 — Splits

[Phase 2](README.md) · Proposed

## Goal

Splits: `PaneTree` and its layout, split, close, directional focus,
click to focus, `pane_dim`, divider drag and cursor, per-pane input
routing, real panes behind `bench:split`. Done when: the `panes.rs` and
`keymap.rs` tests pass; `--scenario tabs` with real, drawn split panes:
each pane < 3 MB, within 1 MB of idle after closing, the `pty-*` threads
back to 2, the round of 5 `tab-next` (one tab holding 5 panes) within
0.2 MB; `cargo xtask chrome-check` passes in both themes with the split
state (the `divider` and `pane_dim` pixels, the resize cursors over both
dividers, a divider drag and a click to focus with the real mouse, each
acked) and its captures are reviewed in *Results*; 0 allocations per
frame with `alloc-count` with 3 tabs, 2 splits and output in every pane,
and in the frames of a divider drag that change no grid; idle Private
Bytes unchanged (9.2 MB); checklist: every key of the table for this
milestone (no key-up of a matched key reaches a shell in
win32-input-mode), a TUI (vim, htop through WSL) in a pane follows a
divider drag and a window resize, focus reports reach the right pane, the
wheel scrolls the pane under the pointer, a selection or reported drag
stays in the pane it started in, closing panes collapses the layout down
to the tab, a shell exiting in a split closes its pane only, the ✕ of a
split tab closes all its panes.

## Design

After milestones 8 and 9 a `Tab { panes, focus }` holds one pane.
`on_resize` gives every pane of every tab the same `pane_rect(size, bar)`
and grid size. `draw_frame` already snapshots every pane of the active
tab, with `focused` = the window's focus and the pane being the tab's
focus, and `render` draws them all, each clipped to its `rect`
(milestone 6); `Pane::release`, the background tick and
`mark_drawn_dirty` already walk every pane of a tab. Input goes through
`Running::pane()` (the focused pane), and `cell_at` uses its rect;
`Mouse::mode` caches the focused pane's mouse mode. `open_tab` copies the
focused pane's grid and rect; `close_pane` removes the whole tab, and
`close_tab(i)` closes the tab's focused pane. `bench:split` spawns a
headless session into `Running::extra`. The keymap takes no chord with
Alt.

- Tree (`crates/app/src/panes.rs`, pure, generic over the leaf id so the
  tests need no session):
  - `PaneTree<L>` is an arena: `Vec<Node<L>>` with a free list and a root,
    `Node = Leaf(L) | Split { dir: Dir, ratio: f32, a: NodeIdx, b: NodeIdx }`.
    `Dir::Right` puts `b` to the right of `a` (a vertical divider),
    `Dir::Down` below it. `ratio` is `a`'s share. There are no parent
    links: a walk from the root finds a node's parent (tens of nodes).
  - `Tab` gains `tree: PaneTree<PaneId>`, and reused `rects: Vec<(PaneId,
    Rect)>` and `dividers: Vec<Divider>`, laid out again only when the
    layout changes (a split, a close, a divider drag, a resize, a DPI,
    font or padding change), not per frame. `panes` keeps the `Pane`s in
    opening order; a pane's `frame.rect` is copied from `rects` by id.
- Layout: `panes::layout(&tree, area, metrics, &mut rects, &mut
  dividers)` in physical px, `area` the tab's rect below the bar,
  `metrics` the cell size, padding and `divider_px = round(scale).max(1)`:
  - A split takes `divider_px` out of its extent (`avail` is the rest) and
    gives `a` `2·pad + round((ratio · avail − 2·pad) / cell) · cell`, so a
    leaf on the `a` side has no unused px; `b` gets the rest. Every pane
    keeps the configured padding inside its rect, and the remainder (less
    than a cell) goes to the right or bottom padding of the panes on the
    `b` side.
  - Minimums: a leaf needs 10 columns and 3 rows (plus its padding); a
    `Right` split needs the sum of its sides' widths plus the divider and
    the larger of their heights, `Down` the converse, computed at each
    layout. `a`'s cell count is clamped so that both sides get their
    minimum. A window too small for both (it can shrink to `MIN_SIZE`,
    360×160 logical) gives `a` its minimum while it fits and `b` the rest,
    down to nothing; a pane smaller than a cell keeps a 1×1 grid, drawn
    clipped to its rect.
  - `Divider { rect, hit, node, dir, start, avail }`: `rect` is
    `divider_px` across and the split's whole length; `hit` is 6 logical
    px across, centered on it, within the split's rect; `start` and
    `avail` turn a pointer position into a ratio.
  - At 1400×800 logical and 125 % (132×35 cells of 13×26 px, padding
    15 px, 1 px dividers), splitting the new pane right, down, right, down
    gives 65 | 64 × 35, then 64 × 17 / 17, then 31 | 31 × 17, then
    31 × 8 / 8.
- Operations:
  - Split right (Ctrl+Shift+D) or down (Ctrl+Shift+E): the focused leaf
    becomes a `Split` with ratio 0.5 whose `b` is the new pane. The tree
    is laid out first, the new shell spawned on the UI thread at its grid
    size (as `open_tab` does), the panes whose grid changed resized, and
    the new pane takes the focus. A split that cannot give both sides
    their minimum is refused (logged, nothing changes); so is one whose
    spawn fails (the tree is put back).
  - Close (Ctrl+Shift+W, the shell exiting): the sibling subtree takes
    the parent's place and space, its panes are resized, and if the
    closed pane had the focus it goes to the sibling subtree's leaf whose
    rect is nearest the closed pane's center. Freed nodes are reused. The
    last pane closes the tab (milestone 8). A pane closing in a hidden
    tab collapses the same way; its frames stay released.
  - Focus by direction (Ctrl+Alt+arrows): among the panes beyond the
    focused one's edge in that direction that overlap it on the other
    axis, the nearest; ties go to the largest overlap, then to the top or
    left one. No pane in that direction: nothing happens.
  - A press in an unfocused pane focuses it, then is handled as usual
    (selection, mouse report, paste).
- Focus and dim:
  - Unfocused panes draw the hollow cursor (the snapshot's `focused`, as
    today) and get a `pane_dim` rect over their `rect` in `over`.
  - A pane focus change sends `CSI O` to the old pane and `CSI I` to the
    new one, each only if it turned focus reports on and the window is
    focused (`report_focus`); a window focus change still reports to the
    focused pane only. The tab's title follows its focused pane, so a
    focus change in the active tab calls `window.set_title`. With
    `BRIZNA_BENCH` it logs `bench op=pane-focus tab=<t> pane=<id>`.
- Dividers:
  - `divider` rects in `over`; the dragged one in `accent`.
  - Over a hit zone the cursor is `CursorIcon::ColResize` (a `Right`
    split's divider) or `RowResize`, elsewhere the default. The app keeps
    the icon it set last and calls `window.set_cursor` only on a change,
    from `CursorMoved`; it stays while a divider is dragged.
  - A left press in a hit zone drags that split: the pointer sets the
    ratio, the tab is laid out again (the clamps apply), and `ratio` is
    stored as the snapped `a` extent over `avail`, so a later resize keeps
    the divider where it was dropped. A pane's PTY and `Term` are resized
    only when its columns or rows change. Dividers take the press before
    the panes do; at a junction the outer split's zone wins. Esc, a right
    press or a focus loss do not cancel it (the ratio is already applied).
- Input routing:
  - Keys go to the focused pane, and so do copy, paste and the scrollback
    keys (`run.pane()`, as today).
  - `panes::pane_at(&rects, x, y)` is the pane under the pointer (its
    padding included; none over a divider gap).
  - A press goes to the pane under the pointer, which keeps the pointer
    until the release: `Mouse` gains `pane: Option<PaneId>`, and
    `cell_at`, the selection, the autoscroll and the mouse reports take
    that pane's `rect` and grid. A tab switch, a focus loss or closing
    that pane ends the drag as a tab switch does today.
  - Motion with no button held (mode 1003) is reported to the pane under
    the pointer. `Mouse::mode` becomes `Pane::mouse_mode`, refreshed for
    every drawn pane in the frame's snapshot, so motion still skips the
    lock when nothing reports it; `report_cell` resets when the pane under
    the pointer changes. `last_cell` (double and triple clicks) gains the
    pane.
  - The wheel goes to the pane under the pointer, focused or not (local
    scroll, alternate scroll, reports), and changes no focus.
- Tabs and the rest of the app:
  - `open_tab` sizes the new tab from the tab area (`pane_rect` and
    `grid_size`), not from the focused pane.
  - `close_tab(i)` (the ✕, a middle click) drops the whole tab, every
    pane, acked `bench op=close panes=<n> ms=<n> tab=<t>` as today.
  - `on_resize` (and so a DPI, font or padding change) lays out every
    tab's tree, hidden ones included, and resizes the PTYs whose grid
    changed.
  - The tab drag's `order=` keeps logging each tab's focused pane id.
- Keys (see [*Keybindings*](README.md#keybindings)): `keymap::Action`
  gains `SplitRight`, `SplitDown` and `FocusPane(Toward)` (`Left`,
  `Right`, `Up`, `Down`). Ctrl+Shift+D and E match the logical letter;
  Ctrl+Alt+arrows match the named arrow keys and are the only Ctrl+Alt
  chords the keymap takes (AltGr chords type characters; arrows type
  none). The release of a matched key is swallowed as in milestone 8.
- Rendering: `render(&mut surface, &scene, tab.panes.iter().map(|p|
  &p.frame))` as today. Dividers and dims go into `over` after
  `chrome::build` (they do not overlap the bar). N panes cost N + 2 draws
  plus milestone 9's clips.
- Bench ops:
  - `bench:split` splits the active tab's focused pane, right when the tab
    has an odd number of panes, else down (the sizes above), acked `bench
    op=split panes=<n> spawn_ms=<n> dir=<right|down>` (`refused` or
    `failed` when it does not happen). `Opened::Pane(id)` replaces
    `Headless`, so `bench:close` closes that pane; `Running::extra` and
    its count in `pane_count` go.
  - Whenever a tab's layout changes, `bench op=panes tab=<t> focus=<id>
    panes=<id>:<x>,<y>,<w>,<h>,<cols>x<rows>;… dividers=<x>,<y>,<w>,<h>,
    <r|d>;…`, so `chrome-check` reads the geometry and duplicates no
    constant.
  - bench-shell gains `block`: one row of reverse-video spaces (cells
    filled with `foreground`), for the dim check.
- Tests (`panes.rs`, at 100, 125 and 150 % and several window sizes):
  - Snapping: a leaf on the `a` side has no unused px, every other pane
    less than a cell; the rects and dividers tile the tab's rect exactly,
    nothing overlaps; the 125 % sizes above.
  - Splitting and closing: closing `a` or `b` at any depth collapses the
    tree, the sibling takes the parent's rect, the focus goes to the
    nearest leaf, and freed nodes are reused.
  - Minimums of nested subtrees; the ratio clamps on both sides; a refused
    split; a window below the minimum (no overlap, nothing negative).
  - A drag's ratio kept across a resize.
  - Directional focus in a 2×2 grid, an L shape and three side by side,
    with the tie rules.
  - Divider hit zones, a junction, `pane_at`, and that a zone wins over
    the panes' cells.
  - `keymap.rs`: the new rows, Ctrl+Alt+arrows matching while Ctrl+Alt+
    digits and Ctrl+Alt+letters still do not, Ctrl+D (EOF) not matching.
- `cargo xtask chrome-check` adds a split state on the driver's tab
  (active): `bench:split` twice (right, then down), then `block` in the
  driver's pane, now unfocused. It checks the `divider` color on the
  vertical divider, the `block` cells in the driver's pane as the blend of
  `pane_dim` over `foreground`, and with `GetCursorInfo` the `IDC_SIZEWE`
  cursor over the vertical divider's hit zone, `IDC_SIZENS` over the
  horizontal one and the arrow over a pane. Then, with the real mouse, a
  drag of the vertical divider 5 columns left (`bench op=panes`: the left
  pane 5 columns narrower, the right ones wider; a capture mid-drag with
  the divider in `accent`), and a click in the driver's pane (`bench
  op=pane-focus`; its `block` cells back to `foreground`). Captures
  `split` and `split-drag` in both themes.
- `--scenario tabs` keeps its steps; its 4 `split`s are now real panes in
  the newest tab (65 | 64, 64 × 17 / 17, …), drawn, so the per-pane cost
  includes their frames; `spawn_ms` is read from the `split` acks too,
  and `bench:close` closes the 4 panes before the 4 tabs.
- Memory and allocations: a pane costs its `Session`, `Term` and `Frame`
  (20 B per cell of its grid). A frame keeps the capacity of the largest
  grid it had (`Frame::resize` keeps it), at most the window's cells
  (92 KB at 132×35); hidden tabs release theirs. The tree and the layout
  buffers are reused. Splitting, closing and a drag frame that changes a
  grid allocate (spawn, `Term` reflow, `Frame::resize`); a steady frame
  and a drag frame that changes no grid do not. The `alloc-count` run
  uses pwsh in each pane printing in a loop, driven by a script.
- Checklist additions: Ctrl+Alt+arrows reach brizna on this machine
  (graphics drivers' rotation hotkeys can take them).
- Left open: resizing panes with keys, zooming a pane, swapping or moving
  panes, a double click on a divider to even it out, a split starting in
  the focused pane's cwd (OSC 7, Phase 3), asking before closing a tab
  with several panes.
