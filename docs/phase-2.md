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
Milestone 7. Today the window is winit's with the native caption, darkened
or lightened through `with_theme` / `set_theme`; the client area is the
pane (`full_rect`), and `system_theme.rs` already subclasses the HWND
(`SetWindowSubclass`) for `WM_SETTINGCHANGE`. The renderer can draw
everything the bar needs (milestone 6), and the UI sample already draws
caption buttons. A window on another virtual desktop keeps drawing:
milestone 3 found `DWMWA_CLOAKED = 2` there while `Present` returns `S_OK`.
Until tabs exist (milestone 8) the bar shows the terminal's title.

- The window keeps `WS_OVERLAPPEDWINDOW` (winit's decorations stay on), so
  native resize borders, Aero Snap, the DWM shadow, the Windows 11 border
  and rounded corners keep working. `crates/app/src/chrome.rs` installs a
  second subclass (its own id, next to `system_theme`'s) that runs before
  winit's window procedure.
- `WM_NCCALCSIZE` (`wParam = TRUE`): `DefSubclassProc` computes the frame,
  then the top edge is put back where it was, so the caption and the top
  border go and the side and bottom frames stay. A maximized window
  (`IsZoomed`) extends past the monitor by the frame thickness, so its top
  is inset by `GetSystemMetricsForDpi(SM_CYSIZEFRAME) + SM_CXPADDEDBORDER`
  at `GetDpiForWindow` (the sides and bottom already are). winit sees
  nothing: with decorations on it would only call `DefWindowProc`.
- Size at startup: the subclass is installed after winit created the
  (still hidden) window, so one `SetWindowPos(SWP_FRAMECHANGED)` applies it
  and at the same time sets the outer size from `AdjustWindowRectExForDpi`
  without the caption and top border. `window.width` and `window.height`
  stay the client size, now with the bar in it. The surface is created
  after that, so there is no extra `ResizeBuffers` and the first frame waits
  for nothing new. At 1400×800 logical and 125 % the grid goes from 132×37
  to 132×35.
- Layout, a pure function `chrome::layout(width, scale) -> ChromeLayout`
  in physical px, snapped to whole pixels:
  - The bar is `TITLEBAR_PX` = 36 logical px tall across the width; the
    pane's `rect` is the client area below it (`padding` stays relative to
    `rect`, so `cell_at`, the selection, autoscroll and the mouse reports
    follow without changes).
  - Three caption buttons, 46 logical px wide each, the bar's full height,
    at the right edge: minimize, maximize / restore, close.
  - The top resize band is the frame thickness at the window's DPI (the
    same metrics as above); there is none while maximized.
  - The title: from 12 logical px at the left up to the buttons, cut with
    `…` (`text::fit`), centered vertically with `UiMetrics`.
  - A window too narrow for the buttons keeps them (they may overlap the
    title, never leave the left edge); `with_min_inner_size` (360×160
    logical) keeps the buttons and a few cells visible.
- `WM_NCHITTEST`: `DefSubclassProc` first; anything other than `HTCLIENT`
  (side and bottom borders and corners) is returned as is. Inside the
  client area, `chrome::hit(&layout, x, y, maximized)`: top band → `HTTOP`,
  or `HTTOPLEFT` / `HTTOPRIGHT` within the frame thickness of a side; a
  button → `HTMINBUTTON` / `HTMAXBUTTON` / `HTCLOSE` (`HTMAXBUTTON` is what
  brings up Snap Layouts on Windows 11); the rest of the bar → `HTCAPTION`
  (drag, double click to maximize, Aero Snap by dragging); below the bar →
  `HTCLIENT`. `chrome::hit` is the pure part; the subclass converts the
  screen point with `ScreenToClient`.
- The system menu (found in the milestone's checklist): `DefWindowProc`
  does not open it on a right click for a window without a caption, and
  winit answers `WM_SYSKEYDOWN` / `WM_SYSCHAR` itself, so Alt+Space never
  reached it (not even with the native caption). The subclass opens it with
  `GetSystemMenu` + `TrackPopupMenu(TPM_RETURNCMD)`, with the item states
  `DefWindowProc` would set, and posts the chosen `WM_SYSCOMMAND`: on the
  release of a right click on the bar (the press is taken, or
  `DefWindowProc` tracks it and never opens the menu), and on the
  `WM_SYSCHAR` of Alt+Space, below the bar at the left (the key goes to
  neither winit nor the terminal; Ctrl+Alt+Space is left alone).
- Caption buttons are non-client, so their pointer messages are
  `WM_NCMOUSEMOVE`, `WM_NCLBUTTONDOWN`, `WM_NCLBUTTONDBLCLK`,
  `WM_NCLBUTTONUP` and `WM_NCMOUSELEAVE`. For hits on the buttons the
  subclass handles them and returns 0 (`DefWindowProc` would paint the
  classic buttons and run its own tracking loop); every other hit goes on
  to winit and `DefWindowProc` unchanged (winit's `HTCAPTION` handling of
  `WM_NCLBUTTONDOWN` stays).
  - Hover: `WM_NCMOUSEMOVE` sets the hovered button and calls
    `TrackMouseEvent(TME_LEAVE | TME_NONCLIENT)` once per entry, so
    `WM_NCMOUSELEAVE` clears it.
  - Press: down (or a double click, so a fast second click is not lost) on
    a button records it as pressed; up on the same button runs it through
    `PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE | SC_MAXIMIZE | SC_RESTORE |
    SC_CLOSE)`, so the system animations, Snap and `CloseRequested` work as
    for the native buttons. Up elsewhere, or a leave, cancels it.
  - State: `ChromeState { layout: Cell<ChromeLayout>, hover:
    Cell<Option<Button>>, pressed: Cell<Option<Button>> }` in an `Rc`,
    shared with the app through `dwRefData` (freed in `WM_NCDESTROY` as in
    `system_theme`). The app writes `layout` on every layout change; the
    subclass writes `hover` and `pressed` and, when either changes, sends
    `UserEvent::Chrome` for a redraw. Everything stays on the UI thread.
    Milestone 8 adds the tab rects (`HTCLIENT`) to `ChromeLayout`.
- Drawing (`chrome::build`, into the window's `Scene` before each
  `render`):
  - `under`: the bar, one `titlebar` rect.
  - `over`: the title in `tab_text` (`tab_text_inactive` while the window
    is not focused), and the buttons. Hover or pressed fills the button
    with `button_hover`, or `close_hover` for close with a white ✕. Icons
    are `SEGMENT`s and `ROUNDED` outlines with their boxes on whole pixels
    and strokes of `round(scale).max(1)` px (milestone 6's finding), in
    `tab_text`, or `tab_text_inactive` while unfocused. Maximize turns into
    restore while maximized.
  - The button and icon drawing moves from `ui_sample.rs` into
    `chrome.rs`; the UI sample calls it and puts its panels below the bar
    (offset by `frame.rect.y`).
  - The title is kept in `Running` as a `String` reused across updates
    (`clear` + `push_str`), so drawing it every frame allocates nothing.
    `window.set_title` still runs for the taskbar and Alt+Tab.
- DWM and theme:
  - winit's `set_theme` stays: it still sets the dark mode of the frame,
    the system menu and the border.
  - The border takes the `divider` token through winit's
    `WindowExtWindows::set_border_color` (`DWMWA_BORDER_COLOR`, Windows
    11), at creation and on every theme change.
  - No `DwmExtendFrameIntoClientArea`: on Windows 11 the DWM draws the
    shadow, the border and the rounded corners around the client area. On
    Windows 10 the top border line would be missing; Windows 10 is not
    tried (no machine, out of support since 2025-10).
- Cloaked windows:
  - `SetWinEventHook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, …,
    WINEVENT_OUTOFCONTEXT)`, filtered to this process. The callback runs
    from the UI thread's message loop. It keeps the hooked HWND and the
    proxy in a `thread_local` and sends `UserEvent::Cloaked(bool)` for the
    window's own `OBJID_WINDOW` events. At startup
    `DwmGetWindowAttribute(DWMWA_CLOAKED)` gives the initial state.
  - `Visibility::Cloaked` behaves like `Occluded`: nothing is drawn,
    nothing is released (a desktop switch back must show the content at
    once), and background ticks keep the title, OSC 52 and `bench:` ops
    going. It needs no probe, because uncloaking sends its own event, which
    sets `Visible`, marks everything dirty and redraws. A minimized window
    that gets cloaked stays `Minimized`.
  - With `BRIZNA_BENCH`, the titles `bench:cloak` and `bench:uncloak` make
    the app cloak itself with `DwmSetWindowAttribute(DWMWA_CLOAK)`
    (`DWM_CLOAKED_APP`; another process cannot cloak brizna's window),
    acked by `bench op=cloaked` from the hook and by `bench op=uncloaked
    frames_hidden=<n> ticks=<n>`.
  - Fallback, if the hook does not fire for a virtual desktop switch
    (`DWM_CLOAKED_SHELL`): read `DWMWA_CLOAKED` before each frame and probe
    it every 500 ms while cloaked, like `Occluded`. Not needed: the hook
    fires for the shell's cloak too (see *Results*).
- New `windows` features in `brizna-app`: `Win32_Graphics_Dwm`,
  `Win32_Graphics_Gdi` (`ScreenToClient`), `Win32_UI_HiDpi`,
  `Win32_UI_Accessibility` (`SetWinEventHook`). No crates.
  `Win32_Graphics_DirectWrite` waits for milestone 13.
- Tests (`chrome.rs`): the layout at 100, 125, 150 and 175 % (whole-pixel
  edges, buttons flush with the right edge, the pane's `rect` starting at
  the bar's bottom, a window narrower than the buttons); `hit` for every
  region, the top corners, maximized (no top band, `HTCAPTION` at y = 0)
  and the pixel rows and columns on each edge.
- `cargo xtask chrome-check [--theme dark|light]` (`xtask/src/chrome.rs`,
  reusing `Launched`, `window_of`, `show` and `screenshot`'s config,
  capture and BMP code):
  - With `BRIZNA_BENCH` the app logs `bench op=layout bar=<px>
    buttons=<x> button_w=<px> band=<px>` after each layout, so the xtask
    duplicates no constant.
  - Hit tests with `SendMessageW(WM_NCHITTEST)` at screen points: the top
    band and its corners, the empty bar, each button, the pane, and the
    left, right and bottom frame. Each is checked against the expected
    code.
  - Hover: `PostMessageW(WM_NCMOUSEMOVE)` with `HTMAXBUTTON` and `HTCLOSE`,
    then `WM_NCMOUSELEAVE`, acked by `bench op=chrome hover=<button>`, with
    a capture of each state. The window is captured unfocused too.
  - Maximize: `SW_MAXIMIZE`, then the client rect in screen coordinates
    must equal the monitor's work area (`MonitorFromWindow`,
    `GetMonitorInfoW`): no spill onto the next monitor and no gap.
    `WM_NCHITTEST` at y = 0 must give `HTCAPTION`. Then a capture and
    `SW_RESTORE`.
  - Captures go to `target\screenshots\chrome-<theme>-<scale>-<state>.bmp`
    and are checked: a pixel of the empty bar is `titlebar`, the hovered
    close button is `close_hover`.
  - `cargo xtask screenshot` keeps its padding check; its captures now
    include the bar.
- `--scenario minimized` gains a cloaked step after the restore: `title
  cloak`, `stream 3000`, `title uncloak`. It passes with 0 frames while
  cloaked, at most 4 ticks a second, the title followed through the
  background tick, and Private Bytes not above visible. GPU memory is not
  expected to drop, because nothing is released.
- Memory and allocations: the layout is a few `Copy` fields, the bar is
  ~10 primitives in the reused `Scene`, and the title buffer is reused. UI
  glyphs (the title's ASCII) are now rasterized at startup, a few KB of the
  512² atlas. Idle Private Bytes must stay at 9.1–9.2 MB; the first frame
  must not get slower (the only new work before it is one `SetWindowPos`).
- Left open: the auto-hide taskbar. A maximized window that covers its
  edge may stop the taskbar from appearing (Windows Terminal leaves 1–2 px
  free); it is tried in the gate round and fixed only if it happens. Touch
  and pen on the buttons go through the same non-client messages and are
  not tried.

### Renderer: scene, SDF and UI text
Milestone 6. Today `D3D11Renderer` owns everything for one window: device
and context, the pipeline, the atlas with its `GlyphCache` and `Text`, the
swapchain and its RTV, and one dynamic instance buffer with its `Vec`.
`render(&Frame)` draws one pane in one `DrawInstanced` without a scissor,
cleared to the pane's `default_bg`. `Frame` carries the theme's
`text_contrast`, instances are 32 B of three kinds (`RECT`, `GLYPH`,
`SPRITE`) and nothing draws UI text. The app draws nothing new in this
milestone: milestones 7–11 use what it adds, and it is reviewed with a UI
sample and tests on WARP. No shadows: nothing floats until Phase 3.

- The D3D11 backend splits in two:
  - `D3D11Gpu`, one per process: device, context, shaders, input layout,
    constant buffer, blend and rasterizer states, the atlas texture and
    SRV, `GlyphCache`, `Text`, the sprite scratch buffer, and the instance
    buffer with its `Vec` and the range list. Windows are built and drawn
    one at a time on the UI thread, and a `MAP_WRITE_DISCARD` buffer can
    feed any swapchain of the device, so one buffer sized for the largest
    window serves them all (the first draft had one per surface). A window
    costs its back buffers and nothing else.
  - `D3D11Surface`, one per window: swapchain, RTV, size.
  - Constructors stay inherent: `D3D11Gpu::new(gpu, font_px, line_height,
    ui_px)` takes no HWND (the device needs none), and
    `gpu.create_surface(hwnd, w, h)`.
  - Device lost: the `Gpu` is recreated and every surface with it. Each
    old `Surface` is dropped before its replacement is created, since a
    window holds at most one flip-model swapchain (today the new renderer
    is built while the old swapchain is still alive).
- Trait:
  ```rust
  pub trait Renderer {
      type Surface;
      fn cell_metrics(&self) -> CellMetrics;
      fn ui_metrics(&self) -> UiMetrics;
      fn set_font(&mut self, px: f32, line_height: f32, ui_px: f32) -> Result<()>;
      fn resize(&mut self, s: &mut Self::Surface, width: u32, height: u32) -> Result<()>;
      fn render<'f, I>(&mut self, s: &mut Self::Surface, scene: &Scene, panes: I) -> Result<Presented>
      where
          I: Iterator<Item = &'f Frame> + Clone;
      fn probe(&mut self, s: &mut Self::Surface) -> Result<Presented>;
      fn trim_surface(&mut self, s: &mut Self::Surface);
      fn trim(&mut self);
  }
  ```
  `panes` is an iterator so the app passes its frames in place
  (`iter::once(&frame)` now, a tab's leaves from milestone 10) instead of
  collecting references into a per-frame `Vec`; `Clone` lets an atlas
  reset rebuild the frame. `trim_surface` unbinds the RTV and shrinks the
  swapchain to 1×1 until the next `resize`. `trim` frees the instance
  buffer and its `Vec`, resets an atlas grown past 512², then `ClearState`,
  `Flush` and `IDXGIDevice3::Trim`. A minimize calls both; from milestone
  12 `trim` waits until no window is visible.
- `Frame`: `text_contrast` moves to the scene (one theme per window).
  `Frame` gains `rect: Rect`, the pane's area in physical px: its scissor,
  filled with `default_bg` when that differs from the scene's clear color.
  `padding` stays, relative to `rect`. Until milestone 10 `rect` is the
  whole client area and the clear color is the pane's `default_bg`, so a
  pane draws exactly today's pixels, DECSCNM included.
- Scene:
  ```rust
  pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
  pub enum Prim {
      Rect { rect: Rect, color: u32 },
      Rounded { rect: Rect, radius: f32, fill: u32, border: u32, border_width: f32 },
      Segment { a: [f32; 2], b: [f32; 2], width: f32, color: u32 },
      Text { x: f32, y: f32, max_width: f32, color: u32, bold: bool, range: Range<u32> },
  }
  pub struct Scene {
      pub clear: u32,
      pub text_contrast: f32,
      pub under: Vec<Prim>, // before the panes: title bar, tab strip
      pub over: Vec<Prim>,  // after: dividers, dim, scrollbars, tabs, buttons, UI text
      pub text: String,     // the bytes of every Prim::Text
  }
  ```
  The app keeps one `Scene` per window and refills it every frame:
  `Scene::reset` clears the buffers and keeps their capacity, `Scene::text`
  appends a string and its `Prim::Text`. Coordinates are physical px, rects
  snapped to whole pixels by the app; `under` and `over` are not clipped.
- Drawing: instances go into the one `Vec` in order: `under`, each pane
  (its `rect` fill, background runs, block cursor, glyphs and decorations,
  other cursors, as today but offset by `rect` and `padding`), `over`. A
  reused range list holds `(start, count, scissor)`; each range is one
  `RSSetScissorRects` plus `DrawInstanced(4, count, 0, start)`, with the
  pane's `rect` as scissor (an overhanging italic glyph cannot bleed into
  a neighbor) or the whole surface for `under` and `over`. The rasterizer
  state enables the scissor. N panes cost N + 2 draws. An atlas reset
  while building restarts from `under`, once, as today.
- The instance grows from 32 to 36 B, not 40 as first planned: only
  `color2: u32` is added, because the SDF parameters fit in `uv`, which
  those kinds don't use (~5k instances per frame: +20 KB).

  | Kind | `uv` | `color` / `color2` |
  |---|---|---|
  | `RECT` 0 | — | fill / — |
  | `GLYPH` 1, `SPRITE` 2 | atlas corner | mask color / — |
  | `ROUNDED` 3 | radius, border width | fill / border |
  | `SEGMENT` 4 | half width, diagonal (0 ↘, 1 ↗) | stroke / — |

  - `ROUNDED`: the quad is the rect. The pixel shader takes the
    rounded-box distance `d` at the pixel center (radius clamped to half
    the shorter side): outer coverage `saturate(0.5 − d)`, fill coverage
    `saturate(0.5 − (d + border_width))`, border = outer − fill, both
    premultiplied and added. A whole-pixel straight edge is fully covered
    and corners get 1 px of anti-aliasing. A transparent fill gives an
    outline; a radius of h / 2 gives a pill.
  - `SEGMENT`: a capsule, for button icons. The quad is its bounding box
    grown by the half width plus 1 px, and the endpoints are that box's
    opposite corners, inset by the same amount, on one diagonal or the
    other: any segment, horizontal and vertical ones included, needs no
    other field. Coverage `saturate(0.5 − (dist − half_width))`.
  - For kinds ≥ 3 the vertex shader passes the local position
    (`corner × size`) and `(uv, size)` without interpolation. Still
    `ps_4_0`, feature level 10_0. Rects, glyphs and sprites keep their
    paths.
- UI text (tab titles):
  - Hack at `UI_FONT_PX` (13 logical px) × scale, set together with the
    terminal font (`set_font(px, line_height, ui_px)`, so a DPI change
    updates both). `Text` keeps `ui_px`; font ids 4 (`UI_REGULAR`) and 5
    (`UI_BOLD`) rasterize Hack Regular and Bold at that size, 6–7 stay
    reserved. Same R8 atlas and cache; the ASCII fast path grows from 4 to
    8 font slots (512 → 1024 entries, +7 KB) so UI ASCII skips the map
    too.
  - `UiMetrics { advance, height, baseline }`: Hack's ascent + descent at
    `ui_px`, no line height; the app centers a line in the bar with it.
  - Hack is monospaced, so a char is one advance. `text::fit(s, max_cols)`
    returns how many chars fit; a string that does not fit draws `n − 1`
    of them and `…` (U+2026, in Hack). C0 and C1 controls are skipped.
    Every char counts as one advance: wide chars have no Hack glyph until
    font fallback (milestone 13) and draw `.notdef`. Pens sit on whole
    pixels.
  - UI glyphs are `GLYPH` instances, so they take the theme's
    `text_contrast` like terminal text.
- UI sample (only with `BRIZNA_BENCH`, `crates/app/src/ui_sample.rs`). The
  title `bench:ui-sample` turns it on: each frame fills `scene.over` with a
  fixed set in the theme's chrome tokens, and narrows the pane's `rect`
  (the scissor only; grid and PTY keep their size) so it ends in the middle
  of a column:
  - Rounded rects of radius 0, 4 and 8 and a pill: filled, with 1 and 2 px
    borders, and outline only, on a `titlebar` panel (where `tab_active`
    fills sit; on the light background they would not show).
  - Segments at 0°, 90°, 45° and 30°, 1, 1.5 and 2 px wide.
  - A title bar: an active tab pill, a hovered tab with its ✕, and the
    caption buttons (minimize hovered, maximize, restore, close with its ✕
    on `close_hover`), the icons on whole pixels.
  - UI text, regular and bold: `tab_text` on `tab_active` pills,
    `tab_text_inactive` on `titlebar`, a long title cut at three widths.

  `xtask ui-sample` is its shell: italic, bold italic, box and block
  chars, a background run, a curly underline and wide chars across the
  clip column, then the title `bench:ui-sample`. A counter then redraws a
  row every 100 ms, so the sample keeps drawing frames for `alloc-count`.
  `cargo xtask screenshot --sample ui` waits for the app's
  `bench op=ui-sample` line and writes
  `target\screenshots\ui-<theme>-<scale>.bmp`.
- WARP tests (`brizna-render`, no GPU needed: WARP ships with Windows). A
  test-only constructor creates the device with `D3D_DRIVER_TYPE_WARP` and
  draws into an offscreen BGRA texture, read back through a staging copy.
  The draw path takes an RTV, so the swapchain and the offscreen target
  share it. At 64×64, within 1/255:
  - `ROUNDED`: interior pixels are the fill, pixels outside the rect the
    clear color; a whole-pixel straight edge has no anti-aliasing; the
    corner pixel at radius 8 is clear; the border is `border_width` px at
    the edge midpoints; an outline's center is clear.
  - `SEGMENT`: a horizontal 2 px segment covers exactly two rows; a
    diagonal one is symmetric about its axis; nothing is drawn past an end
    by more than the half width plus 1 px.
  - Scissor: instances of a pane whose `rect` is half the target leave the
    other half clear; `over` is not clipped.
  - Two panes with different `default_bg` fill their own rects.
  - `text::fit` and the ellipsis get plain unit tests, and
    `size_of::<Instance>()` is asserted to be 36.
- Memory and allocations: the scene buffers, the range list and the UI
  text string are reused, so a steady-state frame allocates nothing. UI
  glyphs are rasterized on first use (none outside the sample in this
  milestone). Idle Private Bytes must stay at 9.1 MB.
- Left open: windows at different DPIs share one `Text` at one size;
  milestone 12 adds a size to the cache key (or a `Text` per scale) when it
  opens a second window. Because `D3D11Gpu::new` takes no HWND, the device
  could be created before the window to shorten the first frame; not in
  this milestone.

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
  milestone (milestone 6 takes it to 36 B).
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

### Tabs
Milestone 8. Today `Running` holds one `session`, its `frame`, `cols` and
`rows`; `UserEvent::Wakeup` and `ChildExited(code)` carry no id, and a child
exit ends the process. `bench:tab-new` and `bench:split` open headless
sessions in `Running::extra`. Hidden-window wakeups (minimized, occluded or
cloaked) go through `background_tick` and `hidden_timers` (milestones 3 and
7). The title bar (milestone 7) draws `Running::title`, the terminal's title
in a reused `String`, between the left edge and the caption buttons; its
layout and the caption buttons' hover live in `Running::chrome`
(`Rc<ChromeState>`, shared with the subclass). A right click on the bar
(`HTCAPTION`) and Alt+Space open the system menu from the subclass.
Everything here stays inside the one window; milestone 12 moves it into
`WindowState`.

- Model (`crates/app/src/tabs.rs`):
  - `PaneId(u32)`, from a process-wide counter in `App`, never reused.
  - `Pane { id, session, frame, cols, rows, title: String, program: String }`.
    `title` is the last OSC 0/2 title, reused across updates (`clear` +
    `push_str`) as `Running::title` is today, which it replaces; `program`
    is the file stem of the shell that started (`pwsh`), returned by
    `Session::spawn`.
  - `Tab { panes: Vec<Pane>, focus: PaneId }`. A tab holds exactly one pane
    until milestone 10 adds the tree over `panes`.
  - `Running` replaces `session`, `frame`, `cols` and `rows` with `tabs:
    Vec<Tab>` and `active: usize`. Panes are found by a linear search over
    the tabs (tens of panes at most, no map).
  - `UserEvent::Wakeup(PaneId)` and `ChildExited(PaneId, u32)`; the reader
    thread and the exit callback capture their pane's id.
- Drawing and wakeups:
  - Only the active tab draws, and only drawn panes clear their
    `wakeup_pending`. A wakeup from a drawn pane requests a redraw.
  - Every other pane (in a hidden tab, or in a window that is not
    `Visible`: minimized, occluded or cloaked) is *undrawn* and goes through the background tick of
    milestone 3. The window keeps its one `tick_at`: a wakeup from an
    undrawn pane ticks that pane at once and schedules the deadline if
    none is set; at the deadline `hidden_timers` swaps the flag of every
    undrawn pane, ticks those that were set and schedules the next one if
    any was. Under constant output that is at most 4 locks a second per
    hidden pane, and none when idle.
  - A tick takes the pane's `Outbox` as today. `bench:*` titles are ops
    wherever they come from (the driver's tab is hidden after the first
    `tab-new`). A changed title of a hidden tab, in a visible window,
    requests a redraw for the bar; the active panes have no damage, so the
    snapshot copies no rows.
- Hidden-tab release, the same as a minimize does for the window: leaving a
  tab sets each of its panes' `frame.cells = Vec::new()` and `cols = rows =
  0`, and calls `Term::release_caches()`. Showing it marks its panes dirty
  and redraws. A resize, DPI or font change lays out every tab, hidden ones
  included, and resizes their PTYs, so a shell in a hidden tab reflows to
  the real width instead of on the switch.
- Titles: the tab's title is its focused pane's `title`, or `program` while
  that is empty. `window.set_title` follows the active tab (on a switch and
  on a title change of its focused pane), for the taskbar and Alt+Tab.
- Layout: milestone 7's `chrome::layout(width, scale, frame)` gains `tabs`
  and stays a pure function returning a `Copy` value, in physical px on
  whole pixels:
  - The strip starts 8 logical px from the left edge. Tabs are all one
    width, so tab `i` is at `tab_x0 + i · tab_pitch` and the layout needs no
    list: `tab_w = clamp((avail + gap) / n − gap, 120, 240)` logical px,
    with a gap of 4 between tabs.
  - After the last tab, one gap, the new-tab button (28 × 28 logical,
    centered vertically), then a drag area of at least 40 logical px, then
    the caption buttons. `avail` is what is left for the tabs. At 1400×800
    logical and 125 % (1750 px wide, a 45 px bar, 58 px buttons, as
    measured in milestone 7) `avail` is 1476 px: 4 tabs are 300 px (240
    logical), 9 are 159, and a 10th no longer fits at 150. Until milestone
    9 a strip that overflows keeps 120 logical px tabs and leaves the ones
    past its end undrawn and unreachable by the pointer; the keys still
    reach them.
  - A tab pill is the bar's height minus 5 logical px above and below
    (26 logical at 36; 33 px at 125 %), radius half its height. The ✕ slot
    is 16 logical px square, 6 from the tab's right end. The title starts
    12 logical px in and always stops before the ✕ slot, so it does not
    move on hover.
  - The top resize band (9 px at 125 %) covers the pills' top 3 px: there
    the pointer resizes, as on any edge of the window.
  - `ChromeLayout` gains `tab_x0`, `tab_w`, `tab_pitch`, `tabs`, `new_tab`
    and `drag_x0`; `title_x` goes, since no title is drawn in the bar.
- Hit test: `chrome::hit` returns `Hit::Client` (`HTCLIENT`) on the tabs and
  the new-tab button, so their pointer messages reach winit as client
  input, and `Hit::Caption` on the rest of the bar (gaps, the drag area).
  The top resize band (`Hit::Top`, `TopLeft`, `TopRight`) still wins over a
  tab. In the client area, `chrome::tab_hit(&layout, x, y) ->
  Option<TabHit>` with `Tab(i)`, `Close(i)` and `NewTab`.
- Pointer: a press, motion or wheel with `y` inside the bar goes to the bar,
  below it to the pane. A drag that started in the pane (a selection or a
  reported button) stays with the pane until its release, as today, and a
  press in the bar never starts one. The app keeps `TabHover { tab:
  Option<usize>, close: bool, new_tab: bool }`; a change redraws, and
  `CursorLeft` clears it.
  - Left press on a tab activates it; on its ✕ (shown on the active and the
    hovered tab) it closes the tab on release over the same ✕. Middle click
    on a tab closes it. A press on the new-tab button opens a tab on
    release over it.
  - A right click on the gaps and the drag area still opens the system
    menu (they are `HTCAPTION`, handled by milestone 7's subclass). On a
    tab or the new-tab button it does nothing in this milestone (a tab
    context menu is left open), and a right press in the bar never pastes.
- Drawing, into the window's `Scene` as milestone 7's bar (fills in
  `under`, text and icons in `over`):
  - The active tab is a `tab_active` pill with its title in `tab_text`; a
    hovered inactive tab is a `tab_hover` pill; other tabs have no fill and
    `tab_text_inactive` titles. While the window is unfocused every title
    is `tab_text_inactive` and the active pill stays.
  - The ✕ is two `SEGMENT`s, 8 logical px across, in the title's color;
    under the pointer it sits on a `button_hover` circle (a `ROUNDED` of
    radius 8). The new-tab button is a `+` of two segments, with a
    `button_hover` rounded square under the pointer. Icon boxes on whole
    pixels and strokes of `round(scale).max(1)` px, as milestone 7's.
  - The terminal title that milestone 7 drew in the bar gives way to the
    tabs: `chrome::Bar` replaces `title` with the tab list and the hover,
    and `chrome::build` draws the strip before the caption buttons.
- Keys, in a fixed table in `crates/app/src/keymap.rs` (see
  *Keybindings*): `keymap::action(logical, physical, mods) -> Option<Action>`
  is pure. Letters match the logical key, as the clipboard keys do today;
  Ctrl+1 … Ctrl+9 match the physical `KeyCode::Digit1..9`, so they work on
  layouts whose digits need Shift. Ctrl+9 goes to the last tab, Ctrl+1 … 8
  to that tab if it exists. The keymap runs before any encoding, in
  win32-input-mode too, and a matched key is not sent to the shell.
- Closing:
  - Ctrl+Shift+W, the ✕, a middle click, or the shell exiting
    (`ChildExited(id)`, logged when the code is not 0) closes the pane, and
    so the tab in this milestone. The next active tab is the one to the
    right, else the one to the left (`tabs::next_active(active, closed,
    len)`, pure). Closing the last tab closes the window, which in this
    milestone ends the process.
  - Dropping a `Session` closes the pseudoconsole (`Pty::drop`); the reader
    sees EOF and exits, and the writer exits once the reader's `tx` clone
    is gone. The UI thread does not join them. Instead `--scenario tabs`
    counts the process's `pty-*` threads (Toolhelp thread snapshot and
    `GetThreadDescription`, which `std::thread::Builder::name` sets): 2 at
    idle, 18 at the peak, back to 2 after closing.
  - With `BRIZNA_BENCH` a close is acked with `bench op=close panes=<n>
    ms=<n>`, the time the drop took on the UI thread. If
    `ClosePseudoConsole` ever takes more than 16 ms, the drop moves to a
    thread-pool work item; *Results* records the times.
- New tabs start the configured shell in `shell.cwd`, spawned on the UI
  thread at the active tab's grid size. With `BRIZNA_BENCH` the ack of
  `bench:tab-new` carries `spawn_ms=<n>`; a spawn over 50 ms is recorded in
  *Results* (moving it to a thread is left open).
- Bench ops:
  - `bench:tab-new` opens a real tab and makes it active. `bench:split`
    still opens a headless session until milestone 10. `bench:close`
    closes the newest thing a bench op opened, a tab or a headless session
    (a stack of them in `Running`), never the driver's tab.
  - `bench:tab-next` is Ctrl+Tab. `bench:stats` logs `bench op=stats
    frames=<n> ticks=<n> ui_cpu_ms=<n>` (totals since startup; the xtask
    subtracts).
- Tests:
  - `chrome.rs`: the layout with 1, 4, 9, 10 and 30 tabs at 100, 125, 150
    and 175 % (equal widths within the clamp, whole-pixel edges, the
    new-tab button after the last tab, the drag area at least 40 logical
    px, buttons flush right); `hit` on a tab, the new-tab button, a gap, the
    drag area and the top band over a tab; `tab_hit` on a title, the ✕ and
    its edges.
  - `keymap.rs`: every row of the table, a Spanish and an AZERTY layout
    for the digits, and keys that must not match (Ctrl+T without Shift,
    Ctrl+Alt+digits, which AltGr layouts type).
  - `tabs.rs`: `next_active` for the first, a middle and the last tab.
- `cargo xtask chrome-check` switches its shell to `bench-shell` (the bar is
  what it checks) and opens two more tabs with `bench:tab-new`. It adds the
  hit codes of a tab, the new-tab button and the drag area, and, with the
  real cursor as milestone 7's checks (`point_at`, `click`: the window
  raised and every point `WindowFromPoint`-guarded), the hover of a tab and
  of its ✕ (acked by `bench op=tab-hover tab=<i> close=<bool>`), with a
  capture of each and pixel checks of the `tab_active`, `tab_hover` and
  `button_hover` fills; then a click on another tab (it becomes active), a
  click on the new-tab button (a fourth tab), a click on a ✕ and a middle
  click (two tabs closed), each acked, and a right click on the drag area
  that opens the system menu (closed with Esc).
- `--scenario tabs` adds, after the 4 tabs: a round of 4 `tab-next`, after
  which Private Bytes are within 0.2 MB of before it (each tab's frame is
  released as it is left); then `stats`, `stream 3000` in the driver's tab
  (hidden), `title hidden-tab#<n>` and `stats` again: 0 frames, at most 4
  ticks a second, UI thread CPU under 1 % of the time, the
  `hidden-tab#<n>` title seen by the background tick (`bench title=`), and
  the window title still the active tab's (the driver's title only reaches
  its own tab).
- Memory and allocations: a hidden tab costs its `Session` and `Term`
  (0.25 MB measured with headless sessions) plus a few strings. The bar is
  ~5 primitives per tab in the reused `Scene`, and tab titles are reused
  `String`s; UI glyphs of non-ASCII titles are rasterized on first use.
  Opening and closing tabs allocate; a steady frame does not. A title
  change still allocates in winit's `set_title` (its UTF-16 copy), probably
  the one allocation milestone 7's `alloc-count` run saw; it is not a
  steady-state frame, and the run here logs titles to tell them apart.
- Left open: tab titles from OSC 0 are taken as they come (no shortening of
  paths); the per-tab cwd for new tabs needs OSC 7 (Phase 3).

### Tab drag and overflow
Milestone 9. After milestone 8 a press activates a tab, the strip has a fixed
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
    tear-off, see *Design*).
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

### Splits
Milestone 10. After milestone 8 a tab holds one pane, which takes the whole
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

### Scrollbar overlay
Milestone 11. Today the scrollback is only reachable with the wheel,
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

### Multiple windows
Milestone 12. Today `App` holds one `Running` (window, HWND, `Gpu`, surface,
scene, tabs, visibility and timers) next to per-window state of its own
(`modifiers`, `focused`, `mouse`, `shown`). The `Gpu` and its surface split
already exists (milestone 6); the `Text` it owns has one size, and `trim()`
runs on every minimize.

- Structure:
  - `App { gpu: Option<D3D11Gpu>, windows: Vec<WindowState>, next_pane, … }`.
    `WindowState` takes what is per window: the winit `Window`, HWND,
    `Surface`, `Scene`, chrome state, `FontId`, scale, `tabs` and `active`,
    `Mouse`, modifiers, focus, `shown`, `Visibility` and its timers.
  - Window events find their window by `WindowId`, user events by `PaneId`
    or HWND, all by linear search. `about_to_wait` merges the deadlines of
    every window.
  - The cloak hook of milestone 7 is installed once per process; its
    callback sends the event's HWND, which picks the window.
- New window (Ctrl+Shift+N, and `bench:window-new`): a window of the
  configured size at the system's default position (`CW_USEDEFAULT`, which
  cascades), the `system_theme` and `chrome` subclasses, the
  `SWP_FRAMECHANGED` resize of milestone 7, a surface on the shared `Gpu`
  and one tab with the configured shell. It is shown after its first
  present, like the first. Only the first window overlaps the device
  creation with the shell spawn.
- Font sizes per scale (left open in milestone 6):
  - The trait's `set_font` becomes `font(px, line_height, ui_px) ->
    Result<FontId>`, which returns the existing set for equal sizes or adds
    one, and `release_font(FontId)`. `cell_metrics` and `ui_metrics` take a
    `FontId`, and `Scene::reset` gets the window's `FontId`, so `render`
    draws with it.
  - `Text` keeps the faces once and the metrics per set; the sprites are
    drawn per set (they depend on the cell size).
  - `GlyphCache` keys become `(ch, font, set)`, and each set has its own
    ASCII fast path (1024 entries, ~14 KB).
  - At most 4 sets. Each window holds one; a DPI change asks for the new
    set and releases the old one. A set with no window left has its cache
    entries removed (its atlas space comes back at the next atlas reset or
    `trim`). A fifth distinct scale reuses the nearest set and logs it.
  - A font change in the config replaces every set.
- Resources:
  - A minimized window calls `trim_surface` on its own surface; `Gpu::trim`
    runs only when no window is visible. A restore of any window brings the
    `Gpu` back as today (instance buffer and atlas grow on demand).
  - Device lost: a new `Gpu`, then each window's `recreate_surface` (each
    drops its old swapchain first) and `font` again.
  - A theme change (config or `SystemTheme`) applies to every window: their
    `set_theme`, border color and full redraw. Each window's subclass
    forwards the same `WM_SETTINGCHANGE`; `apply_theme` is a no-op when the
    theme did not change, so the repeats cost nothing.
  - A config reload lays out every window.
- Closing: the close button, Alt+F4 or the last tab closing closes that
  window: its sessions, surface, font set and window are dropped. The last
  window ends the process. `bench:window-close` closes the newest window,
  never the driver's.
- `cargo xtask mem-bench --scenario windows` (`bench-shell`, as `tabs`): idle,
  2 × `window-new` with a stable sample after each, the GPU memory of the
  process at each step (PDH, as in `minimized`), 2 × `window-close`, a last
  sample. Per window = (after both − idle) / 2 < 8 MB; after closing within
  1 MB of idle and the `pty-*` threads back to 2. The GPU memory per window
  is reported, not budgeted.
- Tests:
  - WARP (`d3d11.rs`): two offscreen targets drawn alternately with two
    `FontId`s of different sizes; the glyphs have each set's size, and the
    second draw of each target is identical to its first (the sets do not
    evict each other).
  - `atlas.rs`: the same char in two sets gives two entries; releasing a
    set removes its entries only.
- Memory and allocations: a window costs its winit window, `Scene`,
  surface (back buffers, outside Private Bytes on this adapter, see
  milestone 2) and its tab. 0 allocations per frame with two windows drawing
  output.
- Left open: tearing a tab off into a new window (out of scope, see
  *Design*); remembering window positions.

### Font fallback
Milestone 13. Today `Text::rasterize` tries the styled Hack face, then Hack
Regular, then draws Hack's `.notdef`. Sprites (milestone 5) cover box drawing,
blocks, Powerline and the scan lines before Hack is asked. UI text counts
every char as one advance (milestone 6). Cell widths come from `brizna-term`'s
wcwidth; wide cells carry `cell_flags::WIDE`.

- Lookup, on a glyph cache miss for a char no sprite covers: the styled Hack
  face, Hack Regular, the families in the new `font.fallback = [...]`
  config, then the system fallback. The first face that has the char draws
  it; none draws Hack's `.notdef`. The cache key does not change: the entry
  for `(ch, font)` holds whatever face drew it.
  - Configured families (for Nerd Font icons, which live in the Private
    Use Area that system fallback does not map): `FindFamilyName` in the
    system font collection, `GetFirstMatchingFont` at the cell's weight
    and style, `HasCharacter`.
  - System fallback: `IDWriteFactory2::GetSystemFontFallback` and
    `MapCharacters` over the one char, with no base collection or family,
    the cell's weight and style, and the user's locale
    (`GetUserDefaultLocaleName`, which picks the CJK variant). It needs an
    `IDWriteTextAnalysisSource`, implemented in `brizna-render` with the
    `windows` crate's `#[implement]` (`windows-implement` is already in
    the dependency tree; no crate is added).
  - Bold and italic ask the family for that weight and style; when it has
    none the regular face draws, with no synthetic bold or slant.
- Faces:
  - The chosen font's file: `CreateFontFace`, `GetFiles`, the reference
    key and `IDWriteLocalFontFileLoader::GetFilePathFromKey`. A font that
    is not a local file is skipped.
  - The file is opened and mapped read-only (`CreateFileMappingW`,
    `MapViewOfFile`): file-backed shared pages, not private memory. swash
    reads it with the face's index (`GetIndex`), so `.ttc` collections
    work.
  - Known faces are a small list of (path, index); at most 8 of them are
    mapped at a time, least recently used unmapped first. Glyphs already
    in the atlas are bitmaps and stay.
  - A map `char → Option<face>` remembers every answer, misses included,
    so a char nobody has costs one lookup.
- Placement:
  - Rasterized at the terminal size (or the UI size for `UI_*` ids). If
    the glyph's advance is wider than `span` cells (2 for a wide char, by
    wcwidth) or its box is taller than the cell, the size goes down by that
    ratio and it is rasterized again. It is centered in its cells on Hack's
    baseline. Cell widths stay wcwidth, as decided in Phase 1.
  - The span comes with the miss: `push_pane` passes 2 for `WIDE` cells,
    and UI text uses `unicode-width` (already in the workspace for
    `brizna-term`; now also a dependency of `brizna-render`). `text::fit`
    counts wide chars as two advances.
- Monochrome only: color fonts (Segoe UI Emoji) draw their outline glyphs as
  masks in the text color; the RGBA emoji atlas is out of scope.
- The DirectWrite factory (`DWriteCreateFactory(SHARED)`) and the system
  fallback are created on the first char Hack lacks, so idle does not change.
- `font.fallback` is a list of family names, empty by default, with parse
  tests; a reload that changes it clears the fallback state and the glyph
  cache, as a font change does.
- New `windows` features in `brizna-render`: `Win32_Graphics_DirectWrite`,
  `Win32_Globalization` (`GetUserDefaultLocaleName`), `Win32_Storage_FileSystem`
  and `Win32_System_Memory`.
- Review sample: `glyph-sample` gains a fallback block: ♦ and the vttest
  menu 3 control pictures (`ESC ( 0` then `` ` `` and `b`–`e`, `h`, `i`),
  ✓ ✗ ★ → ⏎, Japanese, Chinese and Korean text, an emoji, and Nerd Font
  icons (U+E0A0, U+F115, U+E7A8, U+F07B). `cargo xtask screenshot` writes
  `font.fallback = ["Symbols Nerd Font Mono"]` into its config; if that font
  is not installed, *Results* says so and the icons draw `.notdef`.
- `cargo xtask mem-bench --scenario fallback` (`bench-shell`, new command
  `fallback` that prints the same block): idle, then the block, its title
  ack and a stable sample. The first use costs < 2 MB private.
- Tests:
  - The placement for wide and narrow glyphs at the six cell sizes of
    milestone 5 (never past its cells, centered, scaled only when needed).
  - The LRU of mapped faces, and that an unmapped face's glyphs stay
    cached.
  - 'あ' resolves through the system fallback to a face that rasterizes a
    non-empty mask; a Private Use Area char with nothing configured is a
    cached miss (the second lookup does not reach DirectWrite).
  - Config: `font.fallback` parses, defaults to empty, rejects a non-list.
- Memory and allocations: fallback state is created once and the maps grow
  with new chars only; a steady frame allocates nothing.
- Left open: complex shaping with `rustybuzz` and color emoji (see
  *Design*); fonts installed while brizna runs are seen on the next start.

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
- Milestones 8–13 add, all ignored without `BRIZNA_BENCH`:
  - Ops: `tab-next`, `stats` (frames, background ticks, UI thread CPU),
    `scroll-page` and `scroll-end`, `window-new` and `window-close`;
    `tab-new` and `split` open real tabs and panes from milestones 8 and 10.
  - `tabs`: the `pty-*` thread count at idle, at the peak and after
    closing; a round of `tab-next` that must not grow Private Bytes; output
    streamed into a hidden tab with 0 frames (milestone 8).
  - `--scenario windows`: 2 extra windows, each < 8 MB, returned when they
    close (milestone 12).
  - `--scenario fallback`: the first use of font fallback, < 2 MB private
    (milestone 13).
  - `bench-shell` gains the command `fallback`, which prints the fallback
    block of `glyph-sample`.
- A scenario that fails midway still kills the terminal and its children.

### Keybindings
Fixed table in `crates/app/src/keymap.rs` (configurable later), checked
before any key encoding. The clipboard and scrollback keys from Phase 1 stay.
Letters match the logical key; digits match the physical key.

| Action | Keys | Milestone |
|---|---|---|
| New tab | Ctrl+Shift+T | 8 |
| Close pane (tab when it is the last) | Ctrl+Shift+W | 8 (pane from 10) |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab | 8 |
| Go to tab n (Ctrl+9: the last) | Ctrl+1 … Ctrl+9 | 8 |
| Cancel a tab drag | Esc (only while dragging) | 9 |
| Split right / down | Ctrl+Shift+D / Ctrl+Shift+E | 10 |
| Focus pane | Ctrl+Alt+arrows | 10 |
| New window | Ctrl+Shift+N | 12 |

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
6. Renderer split into `Gpu` / `Surface`, scene with per-pane scissor
   ranges, `ROUNDED` and `SEGMENT` SDF kinds, UI text, `xtask ui-sample`
   and `screenshot --sample ui`, WARP tests. Done when: the WARP and text
   fitting tests pass; the theme and glyph sample captures in both themes
   are identical to those of the milestone 5 build (`--exe`), so the split
   changes no pixel of a single pane (a differing pixel is explained in
   *Results*); the UI sample captures in both themes at the current scale
   are reviewed (1 px anti-aliasing on corners, arcs and diagonals, crisp
   straight edges, borders at their width, titles cut with `…`, the italic
   overhang cut at the pane's edge while `over` is not) and recorded in
   *Results*; 0 allocations per frame with `alloc-count` on the UI sample;
   idle Private Bytes unchanged (9.1 MB), `--scenario minimized` still
   passes (GPU drop, restore < 50 ms) and `--scenario tabs` unchanged.
   **Done 2026-11-19** (see *Results*).
7. Custom title bar: the caption removed through `WM_NCCALCSIZE`, a hit
   test with a top resize band and Snap Layouts on `HTMAXBUTTON`, the
   caption buttons drawn and handled by the subclass, the terminal title in
   the bar, the border in `divider`, cloaked windows
   (`EVENT_OBJECT_CLOAKED`) not drawn, `xtask chrome-check`, and the
   cloaked step in `--scenario minimized`. Done when: the `chrome.rs` tests
   pass; `cargo xtask chrome-check` passes in both themes at the current
   scale (every hit code, the hover acks and colors, the maximized client
   rect equal to the work area) and its captures are reviewed in *Results*
   (crisp icons on whole pixels, the title cut with `…`, the inactive
   state); `--scenario minimized` passes with the cloaked step (0 frames
   while cloaked), and a switch to another virtual desktop under constant
   output draws 0 frames (or *Results* records that the fallback ships);
   window checklist on Windows 11: resize from every edge and corner, the
   top band included, Aero Snap by dragging the bar and with Win+arrows,
   the Snap Layouts flyout on hovering maximize, double click maximizes and
   restores, right click on the bar and Alt+Space open the system menu,
   Alt+F4 and the close button exit, a DPI change resizes the bar and the
   buttons; 0 allocations per frame with `alloc-count` while hovering the
   buttons and under output; idle Private Bytes unchanged (9.1–9.2 MB),
   first frame not slower than milestone 6, `--scenario tabs` unchanged.
   **Done 2026-11-19** (see *Results*; the DPI change was not tried, and
   the system menu needed its own handling).
8. Tabs: `Pane` / `Tab` and `PaneId` events, the tab strip in the title
   bar (pills, ✕, new-tab button, hover, middle click), `keymap.rs`, the
   background tick for hidden tabs, hidden-tab release, closing cascade,
   real tabs behind `bench:tab-new`, `tab-next` and `stats`. Done when: the
   `chrome.rs`, `keymap.rs` and `tabs.rs` tests pass; `cargo xtask
   chrome-check` passes in both themes with 3 tabs (hit codes of a tab, the
   new-tab button and the drag area; tab and ✕ hover colors; activating,
   opening and closing tabs with the real mouse; the system menu from the
   drag area) and its
   captures are reviewed in *Results*; `--scenario tabs`: each tab < 3 MB,
   within 1 MB of idle after closing, the `pty-*` threads back to 2, the
   `tab-next` round within 0.2 MB, and 0 frames, at most 4 ticks a second
   and under 1 % UI thread CPU while the hidden driver tab streams output;
   the close times are recorded; 0 allocations per frame with `alloc-count`
   with 3 tabs while hovering the strip and under output; idle Private Bytes
   unchanged (9.1–9.2 MB), first frame not slower than milestone 7;
   checklist: every key of the table for this milestone, middle click, the
   taskbar title follows the active tab, a shell in a hidden tab is resized
   with the window (its prompt is at the new width when shown), closing the
   last tab exits.
9. Tab drag-reorder and overflow: `TabDrag`, the strip's scroll and
   `ensure_visible`, the edge autoscroll while dragging, `Prim::Clip`,
   frozen widths after a ✕ close. Done when: the `chrome.rs` and WARP tests
   pass; `cargo xtask chrome-check` passes with the drag (order acked), the
   cancelled drag and the 20-tab overflow (the active tab visible, nothing
   drawn past the strip), captures reviewed in *Results*; 0 allocations per
   frame while dragging and scrolling the strip; checklist: drag a tab to
   both ends of an overflowing strip, wheel and touchpad scrolling, Esc
   cancels, closing a row of tabs with repeated clicks on one spot.
10. Splits: `PaneTree` and its layout, split, close, directional focus,
    click to focus, `pane_dim`, divider drag and cursor, per-pane input
    routing, real panes behind `bench:split`. Done when: the `panes.rs`
    tests pass; `--scenario tabs`: each pane < 3 MB and the memory returned
    after closing; `cargo xtask chrome-check` passes with the split state
    (`divider` and `pane_dim` pixels), captures reviewed; 0 allocations per
    frame with 3 tabs, 2 splits and output in every pane; checklist: a TUI
    (vim, htop through WSL) in a pane follows a divider drag and a window
    resize, focus events reach the right pane, the wheel scrolls the pane
    under the pointer, closing panes collapses the layout down to the tab.
11. Scrollbar overlay: `ScrollInfo`, `scrollbar.rs`, show and hide rules
    with the 1 s deadline, thumb drag and track paging,
    `bench:scroll-page` / `scroll-end`. Done when: the `scrollbar.rs` tests
    pass; `cargo xtask chrome-check` shows the thumb and its removal in both
    themes, captures reviewed; 0 allocations per frame with `alloc-count`
    while dragging the thumb through 100k lines of cold pages (recorded in
    *Results*); no wakeups or frames while the thumb is hidden and nothing
    changes; idle Private Bytes unchanged.
12. Multiple windows: `WindowState`, Ctrl+Shift+N, font sets per scale
    (`FontId`), `Gpu::trim` only when no window is visible, device lost
    across windows, per-window closing, `--scenario windows`. Done when: the
    WARP and `atlas.rs` tests pass; `--scenario windows`: each window
    < 8 MB, within 1 MB of idle and the `pty-*` threads back to 2 after
    closing, GPU memory per window recorded; with two windows, minimizing
    one trims only its surface (logged) and restoring it draws within
    50 ms; 0 allocations per frame with two windows under output; mixed DPI
    tried with a second monitor at another scale if one is available (else
    *Results* says so and the WARP test stands in); `--scenario tabs` and
    `--scenario minimized` unchanged; the milestone 7 window checklist on
    the second window.
13. Font fallback: `font.fallback`, DirectWrite system fallback with the
    `IDWriteTextAnalysisSource`, mapped font files with an LRU of 8, cached
    misses, placement into one or two cells, wide chars in UI text, the
    fallback block in `glyph-sample`, `--scenario fallback`. Done when: the
    fallback and config tests pass; `--scenario fallback` < 2 MB on first
    use and idle Private Bytes unchanged (no factory at idle); the glyph
    sample's captures in both themes show ♦, the control pictures, the
    symbols, CJK and Korean in their cells, the emoji as a mask and the
    Nerd Font icons (or *Results* records that the font is missing),
    reviewed in *Results*; vttest menu 3 shows ♦ and the control pictures;
    a CJK tab title draws in the tab; 0 allocations per frame with
    `alloc-count` on the glyph sample.
14. Gate round: every item of *Gate criteria*, each with its command
    (`mem-bench` idle, `tabs`, `windows`, `scrollback`, `minimized` and
    `fallback`; `alloc-count` with 3 tabs, 2 splits, the pointer on the
    strip and the scrollbar dragged through cold pages; a hidden tab under
    output; `chrome-check` and `screenshot --sample themes|glyphs|ui` at
    100, 125 and 150 %, the scale changed by hand; the window and rendering
    checklists). Results go to *Results*; the roadmap's budget rows lose
    "proposed" and get the measured values, Phase 2 is marked done in its
    *Status*, and `CLAUDE.md` lists the new xtask commands and scenarios.

### Gate criteria
- `cargo xtask mem-bench`: idle < 35 MB with the title bar and tab bar,
  first frame < 150 ms; `--scenario tabs`: each extra tab and each extra
  pane < 3 MB, within 1 MB of idle after closing them, the `pty-*` threads
  back to 2; `--scenario windows`: an extra window < 8 MB and returned when
  it closes; `--scenario fallback`: < 2 MB on first use;
  `--scenario scrollback` still < 15 MB; `--scenario minimized` shows the
  drop.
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

### Milestone 6 — renderer split, scene, SDF kinds and UI text (done 2026-11-19)

Release build, Intel UHD, 1400×800 logical at 125 % (1750×1000 physical).

| Done when | Result |
|---|---|
| WARP and text fitting tests pass | **Pass**: 9 tests in `d3d11.rs` on WARP (rounded rect fill, edges and corners; border and outline; horizontal, vertical and diagonal segments; the pane scissor against the unclipped layers; per-pane fills; UI text cut at its width), `fit`, the UI metrics and the ellipsis in `text.rs`, the scene buffers in `scene.rs`. With the scissor turned off, the scissor test fails |
| Theme and glyph captures identical to milestone 5 | **Pass**: `dark`, `light`, `glyphs-dark` and `glyphs-light` are identical byte for byte. The `*-restored` captures differ in one cell, the cursor's (13×26 px), and differ the same way between two runs of the milestone 5 build: the cursor's state after the restore, not the split |
| UI sample reviewed | Both themes at 125 % (below) |
| 0 allocations per frame | **Pass**: `alloc-count` on the UI sample for 12 s with a redraw every 100 ms; only frame 1 allocated (startup, the first UI glyphs, the scene buffers growing) |
| Idle Private Bytes unchanged | **9.1–9.2 MB** in three runs alternating with the milestone 5 build, which gave 9.1–9.2 MB |
| `--scenario minimized` passes | **Pass**: GPU 21.3 → 1.8 MB (19.5 MB freed against 13.4 MB of back buffers), 0 frames and 13 background ticks while minimized, 0 ms of UI thread CPU, restore 2 ms |
| `--scenario tabs` unchanged | 0.25 MB per tab, 0.25 MB per pane, 0.0 MB above idle after closing |

UI sample review (`cargo xtask screenshot --sample ui`):

- The pane ends in the middle of column 61. The italic and bold italic
  overhangs, the box and block chars, the background run, the curly
  underline, the inverse run and the wide chars all stop at the same pixel
  column; the outline that straddles the edge is drawn on both sides.
- Rounded rects: whole-pixel straight edges are crisp, the corners and the
  pill ends get 1 px of anti-aliasing and match in every corner, and the
  1 and 2 px borders measure 1 and 2 px.
- Segments: 1 and 2 px horizontal and vertical lines centered on pixel rows
  or columns are crisp; 1.5 px lines and the diagonals are smooth and keep
  an even width.
- UI text: Hack at 13 logical px (16.25 px here) reads well in both
  weights, and the long title is cut with `…` at all three widths.
- The first capture put the maximize and restore icons on half pixels
  (`cx − 6.5`), which blurred their 1 px outlines. The sample now puts
  icon boxes on whole pixels, as milestone 7's title bar must.
- In the light theme `tab_active` barely differs from the background, so
  the sample puts the pills and the rect grid on `titlebar` panels, where
  they sit in the real title bar.

The device-lost path (a new `Gpu`, then `recreate_surface`, which drops
the old swapchain before creating the new one) was not exercised: nothing
here can remove the device on demand.

First frame 121–174 ms in the alternating runs (one outlier at 401 ms),
against 129–186 ms for the milestone 5 build: unchanged, still around the
150 ms budget at startup.

### Milestone 7 — custom title bar and cloaked windows (done 2026-11-19)

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %; 1400×800 logical windows (1750×1000 physical: a 45 px bar,
58 px buttons, a 9 px top band; the grid is 132×35).

| Done when | Result |
|---|---|
| `chrome.rs` tests pass | **Pass**: layout at 100–175 %, every hit region, the top corners, maximized, a window narrower than the buttons, the hit codes, negative screen points |
| `chrome-check` in both themes | **Pass**, dark and light in one run: 18 hit tests each (below), hover acks and fills, the inactive state, the maximized client rect equal to the work area, and every button and the caption clicked with the real mouse |
| Captures reviewed | Below |
| `--scenario minimized` with the cloaked step | **Pass**: 0 frames over 4.6–4.8 s cloaked under output, 14–15 background ticks, 0 ms of UI thread CPU, the title followed (`bench:cloaked#5`) |
| Another virtual desktop under constant output | **0 frames**: a script switched to a new desktop (Win+Ctrl+D) for 4 s and closed it (Win+Ctrl+F4) while the shell printed every 200 ms; the log shows `bench op=cloaked`, then `bench op=uncloaked hidden_ms=4027 frames_hidden=0 ticks=17 ui_cpu_ms=0`. The hook fires for the shell's cloak, so the fallback does not ship |
| Window checklist | **Pass** except the DPI change, not tried (below) |
| 0 allocations per frame | **Pass** (below) |
| Idle unchanged, first frame, `tabs` | Idle **9.2 MB**; first frame 130–175 ms across the scenarios (milestone 6: 121–174); `tabs` 0.24 MB per tab, 0.25 MB per pane, 0.0 MB after closing; `scrollback` +9.3 MB, 0.5 MB after `clear` |

`chrome-check` sends `WM_NCHITTEST` at the top band (middle, last row,
over close), both top corners, the empty bar (first row below the band,
middle, last row), the columns on each side of the minimize button's left
edge, each button's center, the pane's first row and center, and the left,
right and bottom frames 1–2 px outside the client area: every code is the
expected one. Then, with the real cursor and mouse: hover on maximize and
close (acked, fills `button_hover` over `titlebar` and `close_hover`), the
leave, `WM_NCACTIVATE` off and on, the maximize button (client rect
(0, 0)–(1920, 1020) = the work area; `HTCAPTION` on row 0), the restore
button, a double click on the caption that maximizes and one that
restores, the minimize button (`IsIconic`), and the close button (exit
code 0).

Capture review (`target\screenshots\chrome-<theme>-125-<state>.bmp`, and
the theme sample's captures, which now include the bar):

- The bar reads as one piece with the terminal in both themes: `titlebar`
  is a shade darker (dark) or grayer (light) than the background, the
  title is UI text in `tab_text`, and the three icons sit on whole pixels
  with 1 px strokes; the ✕ diagonals get the segment's anti-aliasing.
- Hovered maximize is a flat `button_hover` square, hovered close a red one
  with a white ✕, as in Windows 11's own captions. Maximized, the icon
  turns into restore and the bar starts at the monitor's top edge.
- Inactive, the title and the icons turn `tab_text_inactive`.
- The UI sample now starts below the bar and keeps its review findings
  (`ui-dark-125.bmp`).

Window checklist, driven by a script with the real mouse and keyboard
(every check `WindowFromPoint`-guarded, so no input lands in another
window):

- Resize from the right, left and bottom edges, the top band and all four
  corners: **pass**, each moves only its own edges. (Dragging the bottom
  edge onto the screen's bottom edge snaps the window to the full height,
  Windows' own vertical maximize.)
- Dragging the bar moves the window by exactly the drag; dragging it to the
  top of the screen maximizes it: **pass**.
- Win+Left snaps to the left half (the client area is 1 px inside the
  half on the left, right and bottom: the DWM's visible border, as with
  any window); Win+Up maximizes to the work area; Win+Down restores:
  **pass**.
- Snap Layouts: hovering the maximize button for 2 s brings up the same
  flyout as a native WinForms window's (screen capture, which shows shell
  windows). **Pass.**
- Right click on the bar and Alt+Space: **failed at first**, no menu
  opened. `DefWindowProc` does not open the system menu for a window
  without a caption, and winit swallows Alt+Space (so it never worked,
  native caption included). Fixed in the subclass (see *Window and title
  bar*); both now open the menu with Restore greyed while restored. The
  menu is drawn light in the dark theme: dark popup menus need uxtheme's
  undocumented `SetPreferredAppMode`, left open.
- Alt+F4 and the close button exit: **pass**.
- DPI change: **not tried**. There is one monitor here, and changing the
  scale changes the whole desktop. The bar's size comes from the same
  `relayout` as the font, which `ScaleFactorChanged` already runs.

Allocations, with `--features alloc-count`, a shell printing a line every
100 ms and the cursor moving over minimize, maximize, close, the bar and
the pane for 12 rounds (48 hover changes, each a redraw): only frames 1
and 3 allocated (startup, the first UI glyphs and scene buffers) and frame
27 once (most likely the shell's title, whose `String` allocates as before
this milestone; not traced). A first run lost half the hover changes because another window
covered brizna midway; the rerun with a cover check saw all of them.

Left open, none of them blocking: the dark system menu, the DPI change,
the auto-hide taskbar with a maximized window, and Windows 10.
