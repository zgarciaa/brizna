# Phase 2, milestone 10 — Splits

[Phase 2](README.md) · Done 2026-11-21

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
split tab closes all its panes. **Done 2026-11-21** (see
*Results*; htop is not installed in WSL, so vim was the TUI).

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

## Results

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %; 1400×800 logical windows (1750×1000 physical, 1750×955 px of
tab area, 132×35 cells of 13×26 px, padding 15 px, 1 px dividers).

| Done when | Result |
|---|---|
| `panes.rs` and `keymap.rs` tests | **Pass**: the 125 % sizes (65 \| 64 × 35 … 31 × 8 / 8, the first divider at x = 875); tiling and snapping at 100, 125 and 150 % in three window sizes with 1–5 panes; closes at every depth, node reuse, a split put back; nested minimums and clamps (10 \| 119, 119 \| 10); a window at `MIN_SIZE`; a dragged ratio kept across resizes; directional focus with both tie rules; hit zones (8 px at 125 %), the junction, `pane_at`; the new keys, and Ctrl+D, Ctrl+E, Ctrl+Alt+E (AltGr €) and other arrow chords not matching |
| `--scenario tabs` | **Pass**: 0.24 MB per tab, 0.21 MB per real split pane, 0.3 MB above idle after closing, the `tab-next` round (one tab with 5 panes) 0.08 MB, the hidden tab under output 0 frames, 14 ticks, 0 ms of UI thread CPU, `pty-*` threads 2 → 18 → 2; spawns 8–11 ms, closes 0 ms |
| `chrome-check` with the split state | **Pass** in both themes in one run: the `divider` color on both dividers, the dimmed block (`pane_dim` over `foreground`, `#8a8c92` dark, `#8e9094` light), `IDC_SIZEWE` and `IDC_SIZENS` over the hit zones and the arrow over a pane (`GetCursorInfo`), the drag 5 columns left (65 → 60, the right side 64 → 69) with the divider in `accent` mid-drag, the click that focuses the driver's pane (its block back to `foreground`) |
| Captures reviewed | Below |
| 0 allocations per frame | **Pass** (below) |
| Idle | **9.2 MB** in three runs, first frame 128–159 ms |
| Checklist | **Pass** (below) |

The other scenarios: `scrollback` +9.3 MB, 0.4 MB after `clear`;
`minimized` passes (0 frames minimized and cloaked, restore 2 ms).

Capture review (`target\screenshots\chrome-<theme>-125-split*.bmp`):

- `split`: the driver's pane left, two panes stacked on the right; 1 px
  dividers in `divider`; the unfocused panes' text and cursors dimmed,
  their cursors hollow; the focused pane's bar cursor solid. The tab's
  title is the focused pane's.
- `split-drag`: the divider 65 px left of where it was, in `accent`; the
  right panes wider.
- `split-focus`: the driver's pane undimmed with its block in
  `foreground`, the right panes dimmed; the tab's title is now the
  driver's.

Allocations, with `--features alloc-count`:

- 3 tabs, 2 splits in the active one, every pane's shell (pwsh) printing
  the time every 20 ms, two of them in hidden tabs: about 1,540
  consecutive frames with no allocation, three pane focus changes with
  Ctrl+Alt+arrows among them. The frames that allocated were each new
  tab's and each new pane's first few (glyphs, the frame, the shell's
  first titles).
- `chrome-check --verbose`: of the five frames of the divider drag that
  changed the grids, one allocated once (the right panes' frames growing
  past their capacity); maximizing and restoring the window brought the
  divider back to x = 810 (the dropped ratio).

Checklist:

- Keys, with the real keyboard and a shell that logs every console input
  record in each pane: Ctrl+Shift+D and E split, Ctrl+Alt+Left and Right
  move the focus (from the left pane to the right, the lower pane, which
  has the larger overlap), Ctrl+Shift+W closes only the focused pane and
  the focus goes to its sibling. No D, E, W or arrow record reached any
  shell, press or release; the modifiers' records did, as in milestone
  8. Ctrl+Alt+arrows reach brizna on this machine: **pass**.
- Every key of the table (milestones 8 and 10) in one run, each acked by
  its `bench op=` line, with the terminal checked to be the foreground
  window before each key: two Ctrl+Shift+T, Ctrl+Tab and Ctrl+Shift+Tab
  wrapping, Ctrl+1, Ctrl+9, Ctrl+2, Ctrl+8 with 3 tabs doing nothing;
  Ctrl+Shift+D and E; Ctrl+Alt+arrows in all four directions, and doing
  nothing at the tab's edges; Ctrl+Shift+W closing two split panes (the
  focus to the sibling each time), then a tab's last pane, then the last
  tab (exit code 0); Esc without a drag reaching the shell. Each pane's
  shell got exactly its plain key and no record of any keymap key:
  **pass**.
- Focus reports: each pane got `FOCUS` off and on as the focus moved by
  split, by key and by close, and its buffer size record on every
  split and close: **pass**. A new pane gets its first focus report only
  if its terminal has focus events on by then; ConPTY turns them on
  shortly after the start, so one of two new panes got none.
- The mouse, with vim (WSL, `mouse=a`, SGR reports) in every pane, each
  vim logging its size on every resize and every mouse report it got;
  before every input the terminal had to be the foreground window and
  the window under the point (a first scripted run without that guard
  was stopped: another window covered the terminal and took the input).
  htop is not installed in WSL, so vim is the TUI:
  - A split: vim A follows the shrink (65×35) and vim B starts at its
    pane's size (64×35): **pass**.
  - Three wheel notches over pane A, unfocused: 3 reports to vim A, none
    to vim B, no focus change: **pass**.
  - A reported drag from A into B: the press focuses A, and vim A gets
    the press, 12 drags and the release; vim B gets nothing: **pass**.
  - A Shift drag (local selection) from A into B, copied with
    Ctrl+Shift+C: only A's lines, the selection stopping at A's right
    edge: **pass**.
  - The divider dragged 10 columns left: the panes 55 and 74 columns, and
    both vims report those sizes: **pass**.
  - A smaller window: the panes 40×26 and 53×26, and both vims report
    those sizes: **pass**.
  - vim B quitting (its shell exits): only its pane closes, the focus goes
    to A and vim A takes the whole tab again (96×26): **pass**.
  - The ✕ of a tab split in two closes both its panes: **pass**. Then
    Ctrl+Shift+W on the last pane exits with code 0.

Implementation notes, beyond *Design*:

- `bench op=panes` also logs `cell=<w>x<h> pad=<px>`; drags and the
  cursor log `bench op=divider state=<press|release>` and `bench
  op=cursor icon=<css name>`; a pane close adds `pane=` to `bench
  op=close`.
- `chrome-check` waits for the cursor ack before a click in a pane, for
  the same race between `SetCursorPos` and `SendInput` as on the strip.
