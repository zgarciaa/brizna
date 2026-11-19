# Phase 2 — Window, tabs and themes

Proposal, 2026-11-18. Scope, budget and the other phases are in the
[roadmap](ROADMAP.md).

Own dark theme (default) and a light one, custom title bar, tabs (drag to
reorder), splits, multiple windows, SDF primitives, procedural box drawing,
font fallback, scrollbar overlay, freeing hidden-tab and minimized
resources. *Gate: idle still < 35 MB with the title bar and tab bar; each
extra tab or pane < 3 MB; memory comes back when they close.*

## Design

Out of scope (stay in their phases): blocks, input editor, OSC 133/7,
command palette, scrollback search (Phase 3); complex shaping with
`rustybuzz`, the RGBA color-emoji atlas, configurable keybindings, tearing a
tab off into a new window.

The terminal font stays the embedded Hack; no font is added.

### Themes
- `brizna-theme` ships `DARK` (the default) and `LIGHT`, both designed for
  brizna: a near-neutral dark background with a soft foreground, the 16 ANSI
  colors tuned for contrast against it, and the selection as a translucent
  accent. The exact values are set in milestone 4 by reviewing screenshots
  of a fixed test script (below).
- New chrome tokens: `titlebar`, `tab_active`, `tab_hover`, `tab_text`,
  `tab_text_inactive`, `divider`, `button_hover`, `close_hover`, `scrollbar`,
  `pane_dim`. The text contrast boost moves from a renderer constant into
  `Theme` (dark text on a light background wants a different value).
- Unit tests check WCAG contrast ratios (relative luminance): foreground on
  background ≥ 7:1, ANSI 1–7 and 9–15 ≥ 4.5:1 on the background (black and
  bright black are exempt).
- Config `theme = "dark" | "light"`, hot-reloaded: the snapshot resolves
  colors per frame, so a change only needs `mark_all_dirty` and a chrome
  redraw. DECSCNM keeps inverting on top of either theme.
- The provisional theme constant and the comments that refer to it go away
  in milestone 4.

### Window and title bar
- The window keeps `WS_OVERLAPPEDWINDOW`, so native resize borders, Aero
  Snap, the DWM shadow and Windows 11 rounded corners keep working. winit's
  HWND is subclassed with `SetWindowSubclass` (`crates/app/src/chrome.rs`);
  the subclass runs before winit's window procedure.
- `WM_NCCALCSIZE` removes the caption and keeps the side and bottom frame.
  A maximized window extends past the monitor by the frame thickness, so its
  client area is inset by `GetSystemMetricsForDpi(SM_CXSIZEFRAME) +
  SM_CXPADDEDBORDER`.
- `WM_NCHITTEST`: a top resize band, `HTCAPTION` on the empty part of the
  bar (drag, double click to maximize, Alt+Space menu come with it),
  `HTMINBUTTON` / `HTMAXBUTTON` / `HTCLOSE` on the caption buttons
  (`HTMAXBUTTON` is what brings up Snap Layouts on Windows 11), `HTCLIENT` on
  tabs and the new-tab button.
- Hits on the caption buttons are non-client, so their hover and clicks
  arrive as `WM_NCMOUSEMOVE` / `WM_NCLBUTTONDOWN` / `WM_NCLBUTTONUP` /
  `WM_NCMOUSELEAVE`. The subclass handles them itself (DefWindowProc would
  paint the classic buttons over ours).
- Subclass and app share a `Rc<ChromeHit>` (rects in physical px in `Cell`s)
  through `dwRefData`; the app writes it after each layout, and a hover
  change sends `UserEvent::Chrome` for a redraw. Everything stays on the UI
  thread.
- DWM: `DWMWA_USE_IMMERSIVE_DARK_MODE` follows the theme,
  `DWMWA_BORDER_COLOR` takes the `divider` token (Windows 11, ignored on 10),
  and `DwmExtendFrameIntoClientArea` keeps the shadow on Windows 10.
- The caption buttons are drawn by the renderer with SDF segments
  (minimize, maximize / restore, close); close turns `close_hover` (red) on
  hover.
- New `windows` crate features, no new crates: `Win32_Graphics_Dwm`,
  `Win32_UI_Shell`, `Win32_UI_Controls`, `Win32_UI_HiDpi`,
  `Win32_Graphics_DirectWrite`.

### Renderer: scene, SDF and UI text
- The D3D11 backend splits in two so windows can share the expensive parts:
  `Gpu` (device, context, shaders, states, the glyph atlas, `GlyphCache`,
  `Text`), one per process, and `Surface` (swapchain, RTV, instance buffer
  and its `Vec`), one per window. Both stay behind the `Renderer` trait.
- A frame is a scene built into reused buffers (no allocations): one
  instance range per pane, drawn with that pane's `RSSetScissorRects` so an
  overhanging italic glyph cannot bleed into a neighbor, then one UI range
  without scissor. Order: chrome background → panes → dividers, dim
  overlays, scrollbars → UI text.
- The instance grows from 32 to 40 B (`color2`, the border color). New
  kinds: `ROUNDED` (rounded rect from an SDF, 1 px anti-aliasing, optional
  border) and `SEGMENT` (capsule, for button icons). With ~5k instances per
  frame the extra 8 B cost ~40 KB. No shadows: nothing floats until Phase 3.
- UI text (tab titles) uses Hack at a UI size (about 13 logical px) in the
  same R8 atlas: the cache key gains a size slot (font ids 4–7). Hack is
  monospaced, so layout is a multiply; titles are cut with an ellipsis on the
  CPU.

### Procedural glyphs
- `crates/render/src/sprite.rs` draws alpha masks on the CPU at the exact
  cell size and caches them in the atlas like glyphs: box drawing
  U+2500–257F (light, heavy, double, dashes, anti-aliased arcs, diagonals),
  block elements U+2580–259F, Powerline U+E0B0–E0B7 and the scan lines
  U+23BA–23BD (missing from Hack, one of the vttest menu 3 failures). They
  take precedence over Hack's own glyphs. Light lines are
  `underline_thickness` thick, heavy ones twice that, centered on the pixel
  grid so neighbors join without seams at any size.
- Underline styles: curly, dotted and dashed are sprites one cell wide, and
  SGR 58 colors them. `FrameCell` gains `ul: u32` (16 → 20 B, active pane
  only) and the flags `CURLY`, `DOTTED`, `DASHED`; the snapshot resolves
  `underline_color` (default: the foreground).
- Tests: every line sprite's edge pixels match its neighbors' at the joins,
  shades cover 25/50/75 %, at several cell sizes.

### Font fallback
- When no Hack face has a codepoint and no sprite covers it, the families in
  the new `font.fallback = [...]` config are tried first (a Nerd Font for
  prompt icons: they live in the Private Use Area, which system fallback
  does not map), then `IDWriteFontFallback::MapCharacters` from the system.
- The chosen face's file comes from `IDWriteLocalFontFileLoader` and is
  memory-mapped read-only (`MapViewOfFile`: shared pages, not private),
  then rasterized with swash and scaled down to fit its cells. Cell widths
  stay wcwidth, as decided in Phase 1.
- The DirectWrite factory is created on the first miss, so idle does not
  change. At most 8 fonts stay mapped (LRU); misses are cached too, so a
  glyph nobody has costs one lookup.
- Monochrome only: color fonts draw as masks in the foreground color.

### Windows, tabs and panes
- `App` holds `Vec<WindowState>`: the winit `Window`, HWND, `Surface`,
  chrome state, scale, the per-window mouse, modifier and focus state, and
  `tabs` with the active index. `Tab { title, tree: PaneTree, focused }`;
  `Pane { id, session, frame: Option<Frame>, rect, cols, rows }`.
- `PaneId(u32)` is process-wide: `UserEvent::Wakeup(PaneId)` and
  `ChildExited(PaneId, code)`. A wakeup from a pane that is not on screen
  does not redraw; its damage waits in `Term` and the pane is marked dirty
  when shown.
- Closing cascades: a shell exits → its pane closes; the last pane closes
  the tab, the last tab the window, the last window the process.
- Ctrl+Shift+N opens a window in the same process, sharing `Gpu`. New tabs,
  panes and windows start the configured shell in `shell.cwd` (following the
  current directory needs OSC 7, Phase 3).

### Tab bar
- Lives in the title bar row: tabs from the left, 120–240 logical px wide
  and shrinking as they multiply, the new-tab button, a drag area, the
  caption buttons.
- The active tab is a `tab_active` pill (SDF); the × shows on hover and on
  the active tab; middle click closes. The title is the focused pane's
  OSC 0/2 title, or the shell program's name.
- Drag to reorder: a press plus more than 4 px of horizontal motion starts
  a drag; the tab follows the pointer within the bar and the others move one
  slot at a time; release commits. No tear-off.
- Overflow: at minimum width the strip scrolls with the wheel and keeps the
  active tab visible.

### Splits
- `PaneTree` is an arena of `Leaf(PaneId) | Split { dir, ratio, a, b }`.
  Layout is a pure function of the tab rect and the cell metrics: pane rects
  snap to whole cells (the remainder goes to padding), dividers are 1
  logical px with a 6 px hit zone.
- Split right or down (the new pane takes half and starts the shell), close
  (the sibling takes the space), focus by direction (the nearest pane that
  overlaps on the other axis), resize by dragging a divider (each side keeps
  at least 10 columns and 3 rows).
- Unfocused panes get a `pane_dim` overlay and a hollow cursor. A pane's PTY
  is resized only when its columns or rows change.
- Unit tests: snapping, closing collapses the tree, directional focus,
  ratio clamps.

### Scrollbar overlay
- A rounded thumb 6 logical px wide at the pane's right edge, inside the
  padding. Shown while `display_offset > 0` and for ~1 s after a scroll,
  hidden with `ControlFlow::WaitUntil` (no animation loop). Height is
  proportional to the view over the whole history, at least 24 px. Dragging
  it scrolls; hidden on the alt screen.

### Freeing resources
- Hidden tabs drop their panes' `Frame` and the scrollback decode cache
  (`Term::release_caches()`: two hot-page slots of 64 KiB); the grid stays.
  Showing a tab reallocates and marks everything dirty.
- Minimized: nothing is drawn while minimized. Today a wakeup after `trim()`
  draws again and recreates the instance buffer; the window now consumes no
  frames until restored. When no window is visible the atlas goes back to
  512² (glyphs come back on demand) and `IDXGIDevice3::Trim` runs.
  `WindowEvent::Occluded` and `DXGI_STATUS_OCCLUDED` skip presenting.
- Closing a pane, tab or window returns all of it: threads joined, the
  pseudoconsole closed, `Term` and its page pool dropped.

### Measurement
- `cargo xtask mem-bench --scenario tabs | minimized`. Both write a
  `config.toml` under `target\mem-bench\<scenario>` (window 1400×800) whose
  shell is `xtask bench-shell <dir>`, like the scrollback scenario.
- Every new tab and pane runs that same shell, so the first instance to
  create `<dir>/driver` is the driver and the others print one line and
  stay idle. The driver warms the renderer (one screen of corpus, then
  erased, shared with `emit-corpus`) and runs `<dir>/cmd.0`, `cmd.1`, … in
  order: `title <name>` sets the title `bench:<name>`, `fill` prints one
  screen of corpus. The xtask writes each command under a temporary name and
  renames it, so the driver never reads half a file.
- ConPTY only forwards a title that changed, so repeated operations carry a
  suffix: `bench:tab-new#3`. The app ignores the suffix and acks on stderr
  with `bench op=<op> panes=<n>`. Without `BRIZNA_BENCH` the titles are just
  titles.
- Until tabs and splits exist (milestones 8 and 10), `bench:tab-new` and
  `bench:split` open a headless `Session` at the window's grid size (ConPTY,
  its two threads and a `Term`, never drawn) and `bench:close` drops the
  newest one. Those milestones point the same titles at real tabs and panes;
  the xtask side does not change. Milestone 8 must then read `bench:*`
  titles, like tab titles, on a wakeup from a hidden pane, not only when
  drawing: the driver's tab is hidden after the first `tab-new`.
- `tabs`: idle, then 4 × `tab-new` and 4 × `split` with a stable sample
  after each, the children at the peak, 8 × `close`, a last sample. Per tab
  = (after the tabs − idle) / 4, per pane = (after the splits − after the
  tabs) / 4, both < 3 MB; after closing within 1 MB of idle.
- `minimized`: visible, then `ShowWindow(SW_MINIMIZE)` (the window found
  with `EnumWindows` by process id, `IsIconic` checked, the app acks
  `bench op=minimized` from its zero-size `Resized`), `fill` while
  minimized, `SW_RESTORE`; a stable sample at each step. No title sync point
  after the minimize: from milestone 3 a minimized window draws nothing.
  No budget yet; it reports the drop against visible.
- A scenario that fails midway still kills the terminal and its children.

### Keybindings
Fixed table in `crates/app/src/keymap.rs` (configurable later). The
clipboard and scrollback keys from Phase 1 stay.

| Action | Keys |
|---|---|
| New tab | Ctrl+Shift+T |
| Close pane (tab when it is the last) | Ctrl+Shift+W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Go to tab n | Ctrl+1 … Ctrl+9 |
| Split right / down | Ctrl+Shift+D / Ctrl+Shift+E |
| Focus pane | Ctrl+Alt+arrows |
| New window | Ctrl+Shift+N |

### Budget
The roadmap budget stays. Proposed additions:

| Scenario | Target |
|---|---|
| Each extra split pane | < 3 MB (as a tab) |
| Each extra window | < 8 MB (swapchain and surface; confirmed when measured) |
| First use of font fallback | < 2 MB private |

### Milestones
1. Phase 2 design (this document).
2. Measure first: `cargo xtask mem-bench --scenario tabs` opens 4 tabs and
   4 panes and closes them, driven by `bench:tab-new`, `bench:split` and
   `bench:close` titles from the scenario's shell (ignored without
   `BRIZNA_BENCH`, like the existing `bench:` sync points);
   `--scenario minimized` minimizes the window (EnumWindows + ShowWindow)
   and samples. Record the minimized baseline.
3. Minimized and occluded windows: no drawing, trim, atlas reset.
4. Dark and light themes, chrome tokens, contrast tests, `theme` config
   with hot-reload; the provisional theme removed.
5. Procedural glyphs, underline styles and underline color.
6. Renderer split into `Gpu` / `Surface`, scene with per-pane ranges, SDF
   kinds, UI text.
7. Custom title bar, caption buttons, DWM attributes.
8. Tabs: model, tab bar, keys, hidden-tab release → per-tab budget.
9. Tab drag-reorder and overflow.
10. Splits → per-pane budget.
11. Scrollbar overlay.
12. Multiple windows → per-window budget.
13. Font fallback.
14. Gate round and results in *Results*.

### Gate criteria
- `cargo xtask mem-bench`: idle < 35 MB with the title bar and tab bar,
  first frame < 150 ms; `--scenario tabs`: each extra tab and each extra
  pane < 3 MB, within 1 MB of idle after closing them; an extra window
  < 8 MB and returned when it closes; `--scenario scrollback` still
  < 15 MB; `--scenario minimized` shows the drop.
- 0 allocations per frame (`alloc-count`) with 3 tabs, 2 splits, the
  pointer hovering the tab bar, the scrollbar visible and scrolling through
  cold pages.
- 0 % idle CPU while a hidden tab receives output.
- Window checklist: resize from every edge and corner, Aero Snap (edges and
  Win+arrows), Snap Layouts on the maximize button, double click maximizes
  and restores, a maximized window does not spill onto the next monitor,
  DPI change, Alt+Space, Alt+F4.
- Rendering checklist: `PrintWindow` screenshots of a fixed test script in
  both themes at 100, 125 and 150 %: box drawing joins, underline styles and
  colors, fallback (♦, CJK, ✓, a configured Nerd Font icon), the vttest
  menu 3 scan lines.
- `cargo test --workspace` and `cargo clippy --workspace --all-targets`
  clean.

## Results

### Milestone 2 — baseline (2026-11-18)

Release build, Intel UHD (low-power adapter), 1400×800 logical window
(132×37 cells), two runs of each scenario.

`cargo xtask mem-bench --scenario tabs` with headless sessions:

| Metric | Result | Budget |
|---|---|---|
| Idle | 9.4–9.5 MB private | < 35 MB |
| Each extra tab (headless session) | **+0.25 MB** (0.21–0.28 per step) | < 3 MB |
| Each extra pane (headless session) | **+0.25 MB** (0.25–0.26 per step) | < 3 MB |
| After closing all 8 | **0.0 MB** above idle | within 1 MB |
| Children at the peak | 18 processes (9 conhost + 9 shells), 21.8–21.9 MB | not budgeted |

The non-UI part of a tab (two threads, the pseudoconsole pipes, a 132×37
`Term`) costs a quarter of a megabyte and closing returns it, with the
threads still detached rather than joined. Nearly all of the 3 MB per tab
is left for what milestones 6–8 add: the per-pane `Frame` (16 B × cells),
instance ranges and the chrome.

`cargo xtask mem-bench --scenario minimized`:

| Step | Private MB | WS MB |
|---|---|---|
| Visible | 9.3–9.5 | 28.9–29.0 |
| Minimized (`trim()`) | 9.3–9.4 | 29.0 |
| Output while minimized | 9.4 | 29.0 |
| Restored | 9.4–9.5 | 29.1 |

Minimizing gives back at most 0.1 MB of Private Bytes or Working Set
today: `trim()` frees the instance buffer (~150 KB at this size) and the
driver's transient state, while the swapchain and the atlas are not in the
process's Private Bytes on this adapter. The output while minimized
redraws and recreates the instance buffer, but at this size it does not
show. Milestone 3's gain is therefore mostly no frames (CPU and GPU time)
plus the atlas reset after a session with many glyphs; it is to be measured
against this table, not a large drop.

Idle (9.1 MB) and `--scenario scrollback` (+9.5 MB, 88.8 B/line, 0.4 MB
above idle after `clear`) are unchanged by the shared warm-up. First frame
136–239 ms across the runs, the machine state already seen in Phase 1.
