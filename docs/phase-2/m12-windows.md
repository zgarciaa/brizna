# Phase 2, milestone 12 — Multiple windows

[Phase 2](README.md) · Proposed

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
the second window.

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
