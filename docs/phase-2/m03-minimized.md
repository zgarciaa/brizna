# Phase 2, milestone 3 — Minimized and occluded windows

[Phase 2](README.md) · Done 2026-11-18

## Goal

Minimized and occluded windows: no drawing, background tick for
titles, frame and decode cache released, swapchain shrunk, atlas reset,
GPU memory in `--scenario minimized`. Done when: 0 frames and 0 % CPU
while minimized under constant output, the taskbar title follows the
shell while minimized, GPU memory drops by at least the back buffers,
restore to first frame < 50 ms, Private Bytes not above the baseline.
Checklist: the taskbar thumbnail and Alt+Tab preview of a minimized
window still show its content, and restoring shows no flash or wrong
size (if the 1×1 swapchain breaks either, it is dropped and the rest
stays). **Done 2026-11-18** (see *Results*).

## Design

Today a minimized window calls `trim()` and then draws again on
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

## Results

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
