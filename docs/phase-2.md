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
Milestone 4. Today `brizna-theme` has one provisional constant,
`PHENOMENON`, with approximated values; the renderer holds the text
contrast boost as a constant (`TEXT_CONTRAST = 0.6` in `d3d11.rs`), and the
window asks winit for a dark native title bar.

- `brizna-theme` ships `pub const DARK` (the default) and `pub const LIGHT`,
  both designed for brizna. `PHENOMENON`, the `TEXT_CONTRAST` constant and
  every comment that refers to the provisional theme or to another
  terminal's settings go away (`d3d11.rs`, `crates/config`, and the
  provisional note in `CLAUDE.md`).
- `Theme` tokens:
  - Terminal: `background`, `foreground`, `cursor`, `cursor_text` (the
    glyph under a block cursor; today it is the background), `selection`
    (a translucent accent, blended with `over` as now) and `ansi[16]`.
    Indexes 16–255 stay the xterm palette in both themes.
  - Chrome: `accent`, `titlebar`, `tab_active`, `tab_hover`, `tab_text`,
    `tab_text_inactive`, `divider`, `button_hover`, `close_hover`,
    `scrollbar`, `pane_dim`. Nothing draws them until milestones 6–11, but
    they get values and contrast tests now, so both themes are designed as
    a whole.
  - `text_contrast: f32` (the shader's boost: dark text on a light
    background needs less thickening) and `dark: bool` (for winit and DWM).
  - `surface`, `border` and `error` are dropped: nothing uses them, and
    Phase 3 adds the block card tokens it needs.
- Starting values, which the contrast tests and the screenshot review
  adjust. Both themes share a near-neutral, slightly cool gray and a blue
  accent.

  | Token | Dark | Light |
  |---|---|---|
  | `background` | `#141518` | `#f7f8fa` |
  | `foreground` | `#d8dce4` | `#24272e` |
  | `accent` | `#6e9cf7` | `#2f63c8` |
  | `cursor` | `#8fb0f7` | `#2f63c8` |
  | `selection` | accent, alpha `0x50` | accent, alpha `0x50` |
  | ANSI 0–7 | `#1e2026 #ef6b73 #8ccf7e #e5c76b #6e9cf7 #c792ea #67cbe7 #b9bec9` | `#24272e #c4313b #2b7a2f #8a6200 #2f63c8 #8e44ad #11798a #d3d6dc` |
  | ANSI 8–15 | `#636a78 #ff8a92 #a6e394 #f2d88a #93b6fa #dab0f5 #8adcf0 #eef0f4` | `#5f6672 #b8303a #23802a #7d5c00 #2a5bd8 #9a3cc0 #0b7d8f #eceef2` |
  | `text_contrast` | 0.6 (today's value) | 0.2 |

  In the light theme the bright colors are more saturated rather than
  lighter, so they stay readable as text; white and bright white are light
  grays, used as backgrounds.
- Unit tests in `brizna-theme` check WCAG contrast ratios (relative
  luminance, `fn contrast(a, b)`) for both themes:
  - `foreground` on `background` ≥ 7:1.
  - ANSI ≥ 4.5:1 on `background`, except the pair on the background's side:
    0 and 8 in the dark theme, 7 and 15 in the light one. Bright black in
    the dark theme still needs ≥ 3:1, since pwsh draws comments and
    parameters with it; in the light theme it is ordinary text (≥ 4.5:1).
  - `foreground` on `selection.over(background)` ≥ 4.5:1.
  - `cursor` on `background` ≥ 3:1 (a non-text element), `cursor_text` on
    `cursor` ≥ 4.5:1.
  - `tab_text` on `tab_active` and on `titlebar` ≥ 4.5:1,
    `tab_text_inactive` on `titlebar` ≥ 3:1, `divider` on `background`
    ≥ 1.5:1 (visible without weight).

  The starting values above pass all of these (dark: foreground 13.3:1,
  ANSI 6.1–16:1, bright black 3.4:1; light: foreground 14.1:1, ANSI
  4.6–14:1).
- Config `theme = "dark" | "light" | "system"` at the top level
  (`ThemeChoice`, kebab-case, default `dark`), with parse tests and an
  unknown value as an error.
- The app keeps the resolved `&'static Theme`. The window is always built
  with a forced theme (`with_theme(Some(..))`), which makes winit darken or
  lighten the native title bar until milestone 7 draws our own. `system`
  does not go through winit: in winit 0.30.13 `ThemeChanged` only reaches a
  window built with `with_theme(None)`, `set_theme` does not change that
  later, and such a window gets its frame reset to the system theme on
  every `WM_SETTINGCHANGE`, even while brizna forces one. Instead
  `crates/app/src/system_theme.rs` reads `AppsUseLightTheme` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`
  (`RegGetValueW`; a missing value means light) and installs a window
  subclass (`SetWindowSubclass`) that sends `UserEvent::SystemTheme` on
  `WM_SETTINGCHANGE` with `"ImmersiveColorSet"`. That adds the `windows`
  features `Win32_System_Registry` and `Win32_UI_Shell` (the latter was
  planned for milestone 7); no crates.
- A theme change, from a reload or `SystemTheme`: `set_theme` on the
  window, `mark_all_dirty`, one redraw. The snapshot already resolves the
  colors and `default_bg` for every dirty row, so nothing else is needed.
  While minimized only the theme is stored; the restore marks everything
  dirty anyway. DECSCNM keeps inverting on top of either theme.
- `text_contrast` reaches the renderer as a field of `Frame`, set by the
  snapshot (one `f32` copy, no allocation) and written into `Globals` in
  `render` as the constant is today.
- Screenshots for the review:
  - `cargo xtask theme-sample` prints a fixed screen: the 16 ANSI colors
    as text and as backgrounds, normal, bold, dim, italic, underlined and
    struck text, the 256-color cube and grays, a truecolor gradient, a
    sample diff and directory listing, a PSReadLine prediction
    (`\x1b[97;2;3m`) and a prompt with the cursor; then it sets the title
    `bench:sample`.
  - `cargo xtask screenshot [--theme dark|light]` launches the release
    build with a `config.toml` under `target\screenshots` whose shell is
    `xtask theme-sample`, waits for the title's ack, captures the window
    with `PrintWindow(PW_RENDERFULLCONTENT)` (a GDI screen capture is not
    valid for flip-model windows, see milestone 3) and writes
    `target\screenshots\<theme>-<scale>.bmp` (BMP needs no dependency). It
    uses the current monitor's scale; 100, 125 and 150 % are covered in the
    gate round.
  - Known: PSReadLine's default prediction color is dim bright white,
    unreadable on a light background in any light theme. *Results* records
    the `Set-PSReadLineOption -Colors` line for the profile; the theme does
    not compensate for it.
- Memory: themes are `const` data (no heap), and `Frame` grows by 4 B, not
  per cell. Idle Private Bytes must not move (9.1 MB).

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
- DWM: `DWMWA_USE_IMMERSIVE_DARK_MODE` follows the theme (before milestone
  7, winit sets it through `set_theme`; see *Themes*),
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

### Procedural glyphs and underline styles
Milestone 5. Today box drawing, block elements and Powerline come from
Hack's glyphs, which are drawn for its own ascent + descent (1.164 em):
with the default `line_height` of 1.2, and more so up to 2.5, vertical
lines and blocks stop short of the next row. The scan lines U+23BA–23BD
that DEC special graphics maps `o p r s` to (vttest menu 3) are missing
from Hack. Curly, dotted and dashed underlines are drawn as a single one
(`snapshot.rs` folds them into `UNDERLINE`), and SGR 58 is parsed into
`Style::underline_color` but never drawn: every decoration takes the
foreground. `brizna-term` needs no change.

- `crates/render/src/sprite.rs` draws alpha masks on the CPU at the exact
  cell size, into a scratch `Vec<u8>` owned by the renderer (it grows to
  one cell on the first miss and is reused). `sprite::covers(ch)` is a
  range check. A covered char takes precedence over Hack's glyph and goes
  into the same R8 atlas through `glyph()`, under a reserved font slot
  `SPRITE` (8; Hack is 0–3, milestone 6's UI text 4–7). Bold and italic
  are ignored, so a sprite is never slanted and joins its neighbors in any
  style. `set_font` already clears the cache, so a DPI or font change
  redraws the sprites at the new cell size, and `trim()`'s atlas reset
  drops them like any glyph.
- A sprite's `GlyphEntry` places it like a glyph: `left = 0`, `top` =
  baseline minus its top row. A cell-sized sprite is one atlas entry of
  `w × h` (~11×20 px at 100 %). All of them (~175) fit in about 45 KB of
  the 512² atlas.
- Coverage:
  - Box drawing U+2500–257F. Each char comes from a `const` table of four
    arms (up, right, down, left), each `None | Light | Heavy | Double`,
    plus the special cases: dashes (U+2504–250B, 254C–254F), arcs
    (U+256D–2570) and diagonals (U+2571–2573).
  - Block elements U+2580–259F.
  - Powerline U+E0B0–E0B7: solid and thin triangles and half circles.
    The icons U+E0A0–E0A3 stay Hack's.
  - Scan lines U+23BA–23BD.
- Geometry, chosen so that cells join without seams at any size:
  - A light line is `underline_thickness` px thick and a heavy one twice
    that. A line of thickness `t` starts at `floor((w − t) / 2)` (or the
    same with `h`), so every cell puts it on the same pixels and light
    and heavy arms share a center within half a pixel.
  - A double line is two light lines with one light thickness between
    them. At a junction the inner lines stop at the crossing arm's inner
    line and the outer ones at its outer line.
  - Dashes split the gaps evenly, with half a gap at each edge, so a run
    of dashed cells keeps one rhythm.
  - Arcs have a radius of half the shorter side and meet the edge
    midpoints.
  - Axis-aligned parts are whole-pixel rects with no anti-aliasing.
    Arcs, diagonals, triangles and half circles get coverage from the
    distance to the edge (1 px of anti-aliasing, no supersampling).
  - Eighth blocks use `round(h · n / 8)` (or the same with `w`), so
    complementary blocks (▀ ▄, ▌ ▐) cover the cell exactly once.
    Quadrants split at `round(w / 2)` and `round(h / 2)`. Shades
    U+2591–2593 are a uniform alpha of 25, 50 and 75 %, not a dither.
  - Scan line `k` (1, 3, 7, 9, as in xterm's 9-scan-line cell) sits at
    `(h − t) · (k − 1) / 8` (integer division, like the centering above),
    so ─ falls on scan 5 and ⎺ / ⎽ touch the top and bottom edges.
- New instance kind `SPRITE` (2). The pixel shader reads the atlas as for
  `GLYPH` but skips the `text_contrast` boost, so the shades and the
  anti-aliased edges keep their exact coverage. A block cursor over a
  sprite recolors it like a glyph. The instance stays 32 B in this
  milestone (milestone 6 takes it to 40 B).
- Underline styles:
  - `cell_flags` gains `CURLY`, `DOTTED` and `DASHED` (bits 7–9).
    `FrameCell` gains `ul: u32`, the underline color, and grows from 16 to
    20 B (per cell of each drawn pane: +19.5 KB at 132×37).
  - The snapshot sets the flag for each style and resolves `ul`.
    `Color::Default` (SGR 59) gives the cell's final foreground, after
    SGR 7, DECSCNM and dim. An explicit SGR 58 color is resolved through
    the theme like `fg`; SGR 7 and DECSCNM do not swap it, and dim lowers
    its alpha as it does the text's. Strikethrough keeps the foreground.
  - Single and double underlines stay rects, now in `ul`. Curly, dotted
    and dashed are one-cell sprites keyed by pseudo-codepoints above
    Unicode (`0x11_0000 + style`, so they cannot collide with a char)
    under `SPRITE`, drawn at `underline_pos` in `ul`. A wide cell draws
    two of them.
    - Dotted: square `t × t` dots in `max(1, floor(w / 2t))` evenly
      spaced slots (rounding down keeps the gap across the join at least
      a dot wide).
    - Dashed: one centered dash of `round(w / 2)`.
    - Curly: one sine period per cell that starts and ends on its
      midline, with a peak-to-peak height of `max(3, 3t)`, stroked at `t`
      with distance-based coverage. It moves up if it would leave the
      cell.
  - Under a block cursor every decoration takes the cursor's text color,
    as today.
- Tests (`sprite.rs`, at cell sizes 8×16, 9×19, 10×20, 11×26, 13×31 and
  17×41, so odd and even widths and heights are covered):
  - For every pair of box chars whose arms meet, the touching edge columns
    or rows match pixel for pixel. Every arm reaches its edge with the
    thickness of its weight, and an edge without an arm is empty.
  - Shades average 25/50/75 % within 1/255. Complementary eighths and
    halves cover every pixel exactly once. The scan lines sit at their
    rows and ─ on scan 5. Powerline solids cover their full flat edge,
    so they meet a segment's background.
  - Dotted and dashed are periodic across a join. The curly line has
    ink in every column and no jump wider than its stroke, across the
    join included.
  - `snapshot.rs` gets a test through a `Term` fed the bytes for each SGR
    case: 4:3/4:4/4:5 set their flags, 58 with an indexed and an RGB
    color, 59, SGR 7 leaving an explicit color alone, dim.
- Review sample: `cargo xtask glyph-sample` prints a fixed screen:
  - The 128 box chars in a grid, each repeated three times so the joins
    show.
  - Tables drawn in light, heavy, double, mixed and rounded lines, and
    the dashes.
  - The block elements tiled, and the shades over a colored background.
  - A Powerline prompt with three colored segments.
  - `ESC ( 0` with `lqqk` / `x  x` / `mqqj` and `opqrs` (the scan lines).
  - Every underline style in the default color, an indexed color and an
    RGB one, also inverted, dimmed and under the cursor.

  `cargo xtask screenshot --sample glyphs` uses it instead of
  `theme-sample` and writes `target\screenshots\glyphs-<theme>-<scale>.bmp`.
  The theme captures keep their names. `--line-height <x>` sets
  `font.line_height` and adds `-lh<x>` to the names.
- Memory and allocations: the sprite tables are `const`. The scratch
  buffer holds one cell, and sprites are drawn only on a cache miss, so a
  steady-state frame allocates nothing. Idle Private Bytes must stay at
  9.1 MB (the larger `FrameCell` adds ~20 KB at 1400×800).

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
- Minimized and occluded windows draw nothing until they are visible again;
  see the next section.
- Closing a pane, tab or window returns all of it: threads joined, the
  pseudoconsole closed, `Term` and its page pool dropped.

### Minimized and occluded windows
Milestone 3. Today a minimized window calls `trim()` and then draws again on
the next wakeup, which recreates the instance buffer and presents to a
swapchain nobody sees (see the milestone 2 baseline).

- A window is `Visible`, `Minimized` or `Occluded` (`Visibility` on
  `Running`, on `WindowState` from milestone 12). Only `Visible` draws:
  `RedrawRequested` in the other two states draws nothing, whatever asked
  for it (a focus change, a config reload, the OS's `WM_PAINT`).
- Minimizing arrives as `Resized(0×0)` (`WM_SIZE` with `SIZE_MINIMIZED`).
  On entering `Minimized`:
  - The pane's `Frame` cells are freed: `cells = Vec::new()` and
    `cols = rows = 0` (`Frame::resize(0, 0)` would keep the capacity), so
    the next snapshot refills every row. `Term::release_caches()` drops the
    scrollback decode cache (`CACHE_PAGES` hot copies of 64 KiB). This is
    the hidden-tab release of milestone 8, landing here first.
  - `Renderer::trim()` keeps what it does today (the instance buffer and its
    `Vec`, `ClearState`, `Flush`, `IDXGIDevice3::Trim`) and adds two steps.
    The swapchain shrinks to 1×1 with `ResizeBuffers`: two 1400×800 BGRA
    back buffers are ~9 MB of GPU memory at 100 %, ~20 MB at 150 %. An atlas
    larger than 512² goes back to 512²: a new texture and SRV from
    `create_atlas(&device, INITIAL_SIZE)` and an empty cache
    (`GlyphCache::reset`, which also drops the map's capacity). A 512² atlas
    keeps its glyphs, since freeing it gains nothing and restoring would
    re-rasterize the screen.
  - `bench op=minimized` is acked after all of this.
- Restoring: the first non-zero `Resized` sets `Visible`, resizes the
  swapchain back (the stored size is now 1×1, so the same-size check does
  not skip it), marks everything dirty and requests one redraw. With
  `BRIZNA_BENCH` the app logs `bench op=restored frame_ms=<n> hidden_ms=<n>
  frames_hidden=<n> ticks=<n> ui_cpu_ms=<n>`: the time from that `Resized`
  to the end of the first `Present` (the cost of the cold atlas and the
  reallocations), how long the window was minimized, the frames drawn and
  background ticks run meanwhile, and the UI thread's CPU time over it
  (`GetThreadTimes`).
- Layout changes while minimized (DPI, or font and padding from a config
  reload) only store the new values; `relayout` runs on restore. Before
  milestone 3 a reload while minimized called `on_resize` with the 0×0 size
  and trimmed again. An occluded window keeps its real size and lays out as
  usual.
- Wakeups while hidden: the UI clears `wakeup_pending` only when it draws,
  so a window that draws nothing would also miss titles (the taskbar button
  and Alt+Tab show them), OSC 52 writes and `bench:` ops. A hidden wakeup
  runs a *background tick* instead: a short lock to take the title, the
  clipboard write and the bench stats, with no snapshot. The flag stays set
  after a tick, so the reader sends nothing more. 250 ms later
  (`ControlFlow::WaitUntil`, the earliest of this, the probe and the
  autoscroll deadline) the UI swaps the flag to clear. If it was set, output
  was parsed since, maybe after the tick: it ticks again and schedules the
  next deadline. If not, it stops, and the next output sends a new wakeup.
  Under constant output that is at most 4 locks per second, and none when
  idle. Entering a hidden state schedules a deadline at once, because a
  wakeup whose redraw never happens leaves the flag set. Milestone 8 runs
  the same tick for hidden tabs.
- Occluded: winit 0.30 does not emit `WindowEvent::Occluded` on Windows (its
  docs list Windows as unsupported), so the only signal is `Present`
  returning `DXGI_STATUS_OCCLUDED`. That is a success code, which the
  current `.ok()?` ignores. Microsoft documents that flip-model swapchains
  do not get it, so this state may never be entered. The milestone still
  handles the code because it is cheap: `Renderer::render` returns
  `Presented::{Shown, Occluded}`. `Occluded` stops drawing but releases
  nothing, because the window can come back at any moment. Every 500 ms
  `Renderer::probe()` calls `Present(0, DXGI_PRESENT_TEST)`, which draws
  nothing. `S_OK`, `Focused(true)`, a non-zero `Resized` or any input sets
  `Visible`, marks everything dirty and redraws. *Results* records which
  cases report occlusion on this machine (minimized, another virtual
  desktop, a locked session, the display off). If none does, nothing is
  gained. A window on another virtual desktop would then need
  `DWMWA_CLOAKED` (milestone 7 adds `Win32_Graphics_Dwm`); that is left
  open.

### Measurement
- `cargo xtask mem-bench --scenario tabs | minimized`. Both write a
  `config.toml` under `target\mem-bench\<scenario>` (window 1400×800) whose
  shell is `xtask bench-shell <dir>`, like the scrollback scenario.
- Every new tab and pane runs that same shell, so the first instance to
  create `<dir>/driver` is the driver and the others print one line and
  stay idle. The driver warms the renderer (one screen of corpus, then
  erased, shared with `emit-corpus`) and runs `<dir>/cmd.0`, `cmd.1`, … in
  order: `title <name>` sets the title `bench:<name>`, `fill` prints one
  screen of corpus, `stream <ms>` keeps printing screens of it from the
  top-left corner for that long. The xtask writes each command under a
  temporary name and renames it, so the driver never reads half a file.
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
  `bench op=minimized` from its zero-size `Resized`); `stream 3000` while
  minimized (screens of corpus from the top-left corner for 3 s: constant
  output without growing the scrollback), then `title hidden#<n>`, acked by
  the background tick's `bench title=` line and checked against
  `GetWindowTextW`; `IsIconic` again (a window restored by something else
  fails the run); `SW_RESTORE` and its `bench op=restored` line. A stable
  sample at each step.
- `minimized` also reports the GPU memory of the process: the milestone 2
  baseline shows that the swapchain and the atlas are not part of its
  Private Bytes. The xtask reads the PDH counters
  `\GPU Process Memory(*)\Dedicated Usage` and `Shared Usage` and sums the
  instances named `pid_<pid>_luid_…_phys_<n>` (one per adapter;
  `Win32_System_Performance`, xtask only). It passes when nothing is drawn
  while minimized, the UI thread's CPU time is under 1 % of the minimized
  time, the window title follows the shell, the GPU memory drops by at
  least two BGRA back buffers at the client size (physical px: the xtask
  reads it in a per-monitor DPI context), Private Bytes do not rise above
  visible, and the restore draws within 50 ms.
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
3. Minimized and occluded windows: no drawing, background tick for
   titles, frame and decode cache released, swapchain shrunk, atlas reset,
   GPU memory in `--scenario minimized`. Done when: 0 frames and 0 % CPU
   while minimized under constant output, the taskbar title follows the
   shell while minimized, GPU memory drops by at least the back buffers,
   restore to first frame < 50 ms, Private Bytes not above the baseline.
   Checklist: the taskbar thumbnail and Alt+Tab preview of a minimized
   window still show its content, and restoring shows no flash or wrong
   size (if the 1×1 swapchain breaks either, it is dropped and the rest
   stays). **Done 2026-11-18** (see *Results*).
4. Dark and light themes, chrome tokens, contrast tests,
   `theme = "dark" | "light" | "system"` with hot-reload, `xtask
   screenshot`; the provisional theme removed. Done when: the contrast
   tests pass for both themes, changing `theme` in `config.toml` recolors
   the window without a restart (also while minimized, seen on restore),
   `system` follows the Windows app mode live, screenshots of both themes
   are reviewed and recorded in *Results*, idle Private Bytes unchanged.
   **Done 2026-11-19** (see *Results*; a real change of the Windows app
   mode is still to be tried by hand).
5. Procedural glyphs (box drawing, block elements, Powerline, scan
   lines), curly, dotted and dashed underlines, SGR 58 color, `xtask
   glyph-sample` and `screenshot --sample glyphs`. Done when: the sprite
   and snapshot tests pass; the glyph sample's captures in both themes
   at the current scale show no gaps or seams between box and block
   cells at the default line height and at 1.5, Powerline segments meet
   their backgrounds, the four underline styles are distinct and take
   the SGR 58 color, and a before/after pair (Hack vs sprites) is
   recorded in *Results*; vttest menu 3 shows the scan lines (♦ and the
   control pictures wait for milestone 13); 0 allocations per frame with
   `alloc-count` on the glyph sample; idle Private Bytes unchanged.
   **Done 2026-11-19** (see *Results*; vttest itself was not re-run, the
   same DEC special graphics bytes go through ConPTY in the glyph sample).
6. Renderer split into `Gpu` / `Surface`, scene with per-pane ranges, SDF
   kinds, UI text.
7. Custom title bar, caption buttons, DWM attributes. With
   `Win32_Graphics_Dwm` in, a cloaked window (`DWMWA_CLOAKED`, e.g. on
   another virtual desktop) stops drawing like an occluded one: milestone 3
   found that `Present` never reports occlusion there.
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

### Milestone 3 — minimized and occluded windows (done 2026-11-18)

Same machine and window as the baseline: Intel UHD, 1400×800 logical at
125 % (1750×1000 physical, 13.4 MB of back buffers). Release build.

`cargo xtask mem-bench --scenario minimized`, five passing runs (Private
Bytes and Working Set from three of them, GPU memory and checks from all
five):

| Step | Private MB | WS MB | GPU MB (shared; dedicated 0) |
|---|---|---|---|
| Visible | 9.2–9.4 | 28.8–29.0 | 21.3–21.5 |
| Minimized | 9.1–9.4 | 28.7–29.0 | **1.8–2.0** |
| 3 s of output while minimized | 9.1–9.4 | 28.7–29.0 | 1.8–2.0 |
| Restored | 9.4–9.6 | 29.0–29.2 | 12.2–12.4 |

| Done when | Result |
|---|---|
| 0 frames while minimized under constant output | **0 frames**, 13 background ticks over ~6 s |
| 0 % CPU while minimized | UI thread 0–15 ms over ~6 s (one scheduler tick at most) |
| The title follows the shell while minimized | `bench:hidden#2` reached the window title in every run |
| GPU memory drops by at least the back buffers | **−19.4 to −19.5 MB** against 13.4 MB of back buffers |
| Restore to first frame < 50 ms | **2–6 ms** |
| Private Bytes not above the baseline | 9.1–9.4 MB minimized (baseline 9.3–9.4) |

Minimizing now gives back ~90 % of the process's GPU memory: the back
buffers, the instance buffer, the grown atlas and what the driver held. The
Private Bytes barely move, as the baseline predicted: the frame (16 B ×
132×37 cells, ~78 KB) and the decode cache (empty unless the view was
scrolled into cold pages) are small at this size. After the restore the
GPU memory is 9 MB below the visible sample: the startup state the trim
dropped (a 512² atlas instead of a grown one, the driver's buffers from the
startup resizes) is not rebuilt. The cause of the rest is not traced yet.

One run out of ten failed: during the output while minimized the GPU
memory came back to 21.5 MB, Private Bytes rose by 0.3 MB and the
`bench op=restored` line was not seen after `SW_RESTORE`. Everything points
to the window being restored from outside the scenario before that. It
did not happen again in the eight runs after it, six of them logging every
`Resized` (only the minimize and the scenario's restore arrived). The
scenario now checks `IsIconic` before restoring and fails with that reason.

The other scenarios are unchanged: idle 9.1 MB, `tabs` 0.24 MB per tab,
0.25 MB per pane, 0.0 MB left after closing, `scrollback` +9.3 MB (88.8
B/line), 0.4 MB above idle after `clear`. First frame 159–266 ms, still over
150 ms at startup as in Phase 1 (`renderer ready` alone takes 148–185 ms).

Checklist, with `cargo run` (debug build) and a shell that prints a line
every 200 ms, driven from a script:

- Taskbar thumbnail and Alt+Tab preview: both use DWM thumbnails, so a
  `DwmRegisterThumbnail` of the minimized window, shown in a window of our
  own and captured from the screen, stands in for them. It shows the last
  frame before the minimize, with the 1×1 swapchain behind it, and stays
  frozen until the restore (nothing is drawn meanwhile). **Passes**; the
  1×1 swapchain stays.
- Restore: `PrintWindow(PW_RENDERFULLCONTENT)` every ~30 ms from 12 ms
  after `SW_RESTORE`. The first capture already shows the current content
  (tick 46, minimized at tick 20 five seconds earlier) at the right size,
  and later captures follow the shell. A screen capture of the restore
  animation shows DWM scaling up the last image; there is no blank frame.
  **Passes.** A GDI screen capture (`CopyFromScreen`) is not a valid check
  here: it kept showing stale content after the restore even with the
  swapchain shrink disabled, while the log showed a frame presented every
  200 ms. Checklists of flip-model windows use `PrintWindow` or DWM
  thumbnails.
- Occlusion: none of 1145 presents returned `DXGI_STATUS_OCCLUDED`. On
  another virtual desktop (Win+Ctrl+D) the window reports
  `DWMWA_CLOAKED = 2` (`DWM_CLOAKED_SHELL`), `Present` returns `S_OK` and
  brizna keeps drawing every 200 ms. Behind another window: also `S_OK`.
  So, as Microsoft documents for flip-model swapchains, the `Occluded`
  state is not entered on this machine; it stays because it costs nothing.
  A window on another desktop keeps drawing until it checks
  `DWMWA_CLOAKED`, which milestone 7 can add with `Win32_Graphics_Dwm`.
  A locked session and the display off were not tried: both need the
  user at the machine.
- In the debug build the restore logged 0 frames, 304 background ticks
  over 76 s (4 a second) and 140 ms of UI thread CPU (0.18 %).

Verdict: every *done when* criterion and both checklist items pass, so the
milestone is closed with the 1×1 swapchain kept. Left open, none of them
blocking: drawing while cloaked on another virtual desktop (moved to
milestone 7), the locked session and the display off (not tried), and the
cause of the GPU memory that does not come back after the restore (9 MB
less than visible, so not a cost).

### Milestone 4 — themes (done 2026-11-19)

Release build, Intel UHD, 1400×800 logical at 125 % (1750×1000 physical).

| Done when | Result |
|---|---|
| Contrast tests pass for both themes | **Pass** (`terminal_contrast`, `chrome_contrast`) |
| Changing `theme` recolors without a restart | **Pass**: `cargo xtask screenshot` switches dark → light through `config.toml`; the capture's padding is `#f7f8fa` |
| Also while minimized, seen on restore | **Pass**: light → dark while minimized, the first capture after `SW_RESTORE` is `#141518` |
| `system` follows the Windows app mode | Partly checked: with `AppsUseLightTheme = 0` the window starts dark, and a broadcast `WM_SETTINGCHANGE` "ImmersiveColorSet" reaches the subclass (`bench op=system-theme light=false`). Flipping the real setting was not tried, because it changes the whole desktop |
| Screenshots reviewed | Dark and light at 125 % (below) |
| Idle Private Bytes unchanged | **9.1 MB** (was 9.1) |

Contrast of the shipped values: dark foreground 13.3:1, ANSI 6.1–16:1
(bright black 3.4:1); light foreground 14.1:1, ANSI 4.6–14:1; the
foreground on the selection 7.7:1 (dark) and 9.0:1 (light).

Screenshot review (`cargo xtask screenshot`, `target\screenshots`):

- Both themes read well: the 16 colors are distinct as text and as
  backgrounds, dim and italic stay legible, the diff, the directory listing
  and PSReadLine's token colors look as intended. Light text at
  `text_contrast` 0.2 has the same apparent weight as dark text at 0.6.
- The native title bar follows a live switch (a full-window
  `PrintWindow` after the reload shows it light).
- Light theme: bright white text, and so PSReadLine's default inline
  prediction (`\x1b[97;2;3m`), is unreadable, as expected for the exempt
  pair. With the light theme, set a darker prediction in the profile:
  ``Set-PSReadLineOption -Colors @{ InlinePrediction = "`e[90;3m" }``.
- Curly, dotted and dashed underlines and the SGR 58 color still draw as a
  plain underline in the foreground color (milestone 5).

The other scenarios are unchanged: `minimized` passes every check (GPU
21.5 → 1.9 MB, 0 frames, restore 2 ms), Private Bytes 9.3–9.6 MB. First
frame 183–301 ms, over 150 ms at startup as before this milestone.

### Milestone 5 — procedural glyphs and underline styles (done 2026-11-19)

Release build, Intel UHD, 1400×800 logical at 125 % (1750×1000 physical,
13×26 px cells at the default line height, 13×32 at 1.5; 1 px light lines).

| Done when | Result |
|---|---|
| Sprite and snapshot tests pass | **Pass**: 11 tests in `sprite.rs` at six cell sizes (every arm of the 109 table-driven box chars against its edge, joins, dashes, shades, complementary blocks, quadrants, scan lines, Powerline, underline tiling), 2 in `snapshot.rs` |
| No gaps or seams at the default line height and at 1.5 | **Pass**, both themes (`cargo xtask screenshot --sample glyphs [--line-height 1.5]`) |
| Powerline segments meet their backgrounds | **Pass**: solid triangles and half circles cover their flat edge |
| Four underline styles distinct, in the SGR 58 color | **Pass**, with SGR 58 in its colon form (below) |
| Before/after pair recorded | Below |
| vttest menu 3 shows the scan lines | The same bytes (`ESC ( 0` then `o p q r s`) go through ConPTY in the glyph sample and draw ⎺ ⎻ ─ ⎼ ⎽; vttest itself was not re-run |
| 0 allocations per frame | **Pass** (below) |
| Idle Private Bytes unchanged | **9.1 MB** (was 9.1) |

Before and after (`--exe` with the build before this milestone, same
glyph sample, dark theme):

- Line height 1.5: with Hack's glyphs every vertical line, the tables'
  sides and stacked full blocks break between rows (about 7 px per row:
  the cell is 32 px, Hack draws them over 25), heavy and double tables do
  not meet their corners, and the shades are Hack's dither patterns. With the sprites the tables, stacked
  blocks and dashed boxes are continuous, double junctions close their
  inner and outer corners, and the shades are flat 25/50/75 % fills.
- At the default 1.2 (26 px cells) Hack leaves 1 px seams between rows,
  its corners and tees put their horizontal stroke a pixel off the ─ next
  to them, and its strokes have anti-aliased edges; the sprites are
  whole-pixel lines that line up.
- Hack has no glyph for the scan lines U+23BA–23BD nor the Powerline half
  circles U+E0B4–E0B7: tofu before, drawn now.
- Heavy lines are now twice the light thickness (2 px here), lighter than
  Hack's heavy strokes.
- Curly, dotted and dashed underlines were a single line in the
  foreground before; the snapshot now carries the style and the color.

SGR 58 through the inbox conhost: a probe through ConPTY showed that
conhost forwards `58:5:n` and `58:2::r:g:b` unchanged, drops
`58:2:r:g:b`, and splits `58;5;n` / `58;2;r;g;b` into separate SGRs
(`58;5;1` arrives as bold, underline and blink; `58;2;…` as dim). So an
underline color only reaches brizna in the colon form with the color
space slot; the samples use it (`theme-sample`'s red underline was bold
and blinking before). `brizna-term` parses every form, as the snapshot
tests feed it directly. This is conhost's behavior, not something brizna
can fix; the WT OpenConsole option in Phase 4 may change it.

Allocations, with `--features alloc-count` and a shell that redraws a
screen of every box char, Powerline glyph, scan line and underline style
(default, indexed, RGB, inverted) from the top-left corner every 100 ms
for 12 s: only frames 1, 4 and 5 allocated (startup and the first draw of
each sprite). A second run that also set a new title on every redraw drew
209 frames: the ~100 frames carrying a new title allocated 3 times each
(title handling with `BRIZNA_BENCH`, unrelated to this milestone), the
redraw frames none.

First frame 185–189 ms, over 150 ms at startup as before this milestone.
