# Phase 2, milestone 12 — Multiple windows

[Phase 2](README.md) · Done 2026-11-23

## Goal

Multiple windows: `WindowState`, Ctrl+Shift+N, font sets per scale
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
the second window. **Done 2026-11-23** (see *Results*; mixed DPI not
tried, one monitor).

## Design

Today `App` holds one `Running` (window, HWND, `Gpu`, surface,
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
  [*Scope*](README.md#scope)); remembering window positions.

## Results

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %. `--scenario windows` and the other scenarios use 1400×800
logical windows (1750×1000 physical); `window-check` uses 1000×600.

| Done when | Result |
|---|---|
| WARP test | **Pass** (`two_windows_draw_with_their_own_font_sets`): a 17 px and a 34 px set drawn alternately into two offscreen targets; the 34 px 'H' is at least 1.7× as tall, the second draw of each target is byte for byte its first, and both sets' glyphs are cached at once. Releasing the 34 px set removes its glyphs only; `trim` then gives their atlas space back and the 17 px target draws the same again |
| `atlas.rs` tests | **Pass** (`sets_have_their_own_entries`): the same char in two sets is two entries (ASCII, sprite and UI text); removing a set removes its entries only, and its slot starts empty. `text.rs` adds sharing by size, release by reference and a fifth size sharing the nearest set |
| `--scenario windows`, each window < 8 MB | **Pass**: +0.46 and +0.42 MB (0.44 MB per window; 0.37 and 0.40 in two earlier runs) |
| Within 1 MB of idle, `pty-*` back to 2 | **Pass**: 0.16 MB above idle after closing both (0.05 in the two earlier runs); `pty-*` 2 idle, 6 at the peak, 2 after closing |
| GPU memory per window | **18.4–18.5 MB** (recorded): the two 1750×1000 back buffers are 13.4 MB of it. Back to idle after closing (+0.1 MB), once the closed surface is flushed (below) |
| Minimizing one of two trims only its surface | **Pass**: `bench op=minimized window=2 gpu_trim=0`; the GPU memory drops by that window's 18.4 MB, Private Bytes by 0.1 MB |
| Restoring it draws within 50 ms | **Pass**: 1 ms, 0 frames while minimized (`window-check`: 6 and 7 ms) |
| 0 allocations per frame, two windows under output | **Pass** (below) |
| Mixed DPI | **Not tried**: one monitor here. The WARP test stands in (two sets at two sizes drawn alternately) |
| `--scenario tabs` unchanged | **Pass**: 0.24 MB per tab, 0.21 MB per pane, 0.2 MB above idle after closing, 0 frames in the hidden tab, threads 2 / 18 / 2 |
| `--scenario minimized` unchanged | **Pass**: 0.18 MB private and 19.6 MB of GPU memory freed when minimized, restore 2 ms, 0 frames while minimized and while cloaked |
| Window checklist on the second window | **Pass**: `cargo xtask window-check`, all 28 checks (below) |
| Idle | **9.2 MB** in three runs (unchanged), first frame 125, 129 and 126 ms |

First frames over 150 ms showed up only on the first launch after a
release build (257 ms in one `windows` run, 180 ms in one idle run); the
other runs were 125–145 ms.

`cargo xtask window-check` (new): the terminal starts with `bench-shell`,
and a real Ctrl+Shift+N in the first window opens the second at the
system's cascade position (32 px down and right). With the real mouse and
keyboard, on the second window: resizing from the left, right and bottom
edges, the top band and the four corners, 50 px each, moves exactly the
dragged edges; a drag of the bar moves the window by the drag; Win+Left
snaps it to the left half (the client area 1 px inside, the DWM border, as
in milestone 7), Win+Up maximizes it to the work area (client
(0, 0)–(1920, 1020): nothing spills past the monitor), Win+Down restores
its rect; a double click on the drag area maximizes and restores, as do
the maximize and restore buttons; hovering maximize for 2 s brings up Snap
Layouts (29,944 of the 30,400 screen px below the button change; the
flyout is a shell window that already exists, so a first version that
looked for a new window in `EnumWindows` found none); a right click on the
bar and Alt+Space open the system menu; `theme = 'light'` written to the
config turns both windows' bars `#e8eaee`; the minimize button trims only
its surface; Alt+F4, Ctrl+Shift+W on its only tab and the close button
each close that window alone (`bench op=window-close windows=1`, the HWND
gone, the process running; a new window is opened for each), and the first
window's close button then ends the process with exit code 0.
`chrome-check` (one window) still passes in both themes.

Allocations, with `--features alloc-count`: a pwsh script as the shell,
whose first instance asks for a second window (`bench:window-new`); then
both print 90-column lines as fast as they can (a 4 ms pause every 40
lines) for 20 s. Frames 1, 3 and 4 (the first window's startup), 6 and 8
(the second window's first frames) and 72 allocated; from there to frame
2310 (about 2,200 frames, both windows drawing) only the two frames that
took a `bench:stats` title did, 3 allocations each (the title's strings).

Implementation notes, beyond *Design*:

- `Renderer::font` takes a reference to a set and `release_font` gives it
  back, so windows at one scale share a set and it goes with the last of
  them. A DPI change takes the new set before giving back the old one
  (equal sizes are a no-op). A font change in the config gives back every
  window's set before taking any, so the sets in use never pass four.
  `Scene::font` carries the window's set into `render`.
- `GlyphCache` keys are `(ch, font, set)`; each set's ASCII table is
  allocated on its first glyph and dropped with the set. A removed set
  marks the cache `stale`, and `trim` resets a stale cache even at the
  initial atlas size (the texture stays).
- `Renderer::drop_surface` (new): the first `windows` run left the GPU
  memory 18.4 MB above idle after closing both windows, because the
  driver frees a swapchain only once the context flushes; it now unbinds,
  drops and flushes.
- Window events find their window by `WindowId`; `Chrome`, `StripLeft`
  and `Cloaked` carry the HWND as `WinKey` (an `HWND` is not `Send`).
- A window that closes (the button, Alt+F4, its last tab) is marked
  `closing`, ignores its events and goes at the next `about_to_wait`: the
  code that closed its last tab may still touch it. New windows open there
  too, since only it has the event loop; Ctrl+Shift+N and
  `bench:window-new` queue them.
- The key swallowed after a keymap match stays process-wide: Ctrl+Shift+N
  is released in the new window, which must not send it to its shell.
- Bench logs gained `window=<n>` (0 for the first, then in opening order)
  on `minimized` (with `gpu_trim=0|1`), `restored`, `occluded`, `visible`,
  `cloaked`, `uncloaked` and `focus`; `bench op=window-new window=
  windows= panes= ms= hwnd=`, `bench op=window-close window= windows=
  panes= ms=` (any close), `bench op=font window= set= cell= scale=`, and
  `windows=` on `stats`. `first_frame_ms` is the first window's only.
- Not exercised: a device loss (it now recreates every window's surface and
  font set) and a DPI change (one monitor). Left open as designed: tearing
  a tab off into a new window, remembering window positions.

## Later changes

2026-12-02: **windows open with the last closed window's size.** As a
window closes, its inner size when not maximized (logical px, followed on
every resize) and whether it was maximized go to
`%APPDATA%\brizna\window.toml`, a file brizna writes beside the config
(`brizna_config::WindowState`; the config watcher only reacts to
`config.toml`). New windows open with it, kept within the primary monitor
and above the minimum size, maximized after the title bar's subclass is
installed: maximizing at creation (`with_maximized`) left a restore size a
caption taller than the one saved. With no file, or one out of range or
not in the format, `[window]`'s size applies; deleting the file goes back
to it. `BRIZNA_BENCH` neither reads nor writes it, so the xtasks keep
their sizes. Checked live on a temporary `APPDATA`: resized to
1026×649, closed, reopened at 1026×649; closed maximized, reopened
maximized, restored to 1026×649.
