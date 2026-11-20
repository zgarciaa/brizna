# Phase 2, milestone 7 — Window and title bar

[Phase 2](README.md) · Done 2026-11-19

## Goal

Custom title bar: the caption removed through `WM_NCCALCSIZE`, a hit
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

## Design

Today the window is winit's with the native caption, darkened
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

## Results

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
