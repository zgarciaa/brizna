# Phase 2, milestone 2 — Measurement first

[Phase 2](README.md) · Done 2026-11-18

## Goal

Measure first: `cargo xtask mem-bench --scenario tabs` opens 4 tabs and
4 panes and closes them, driven by `bench:tab-new`, `bench:split` and
`bench:close` titles from the scenario's shell (ignored without
`BRIZNA_BENCH`, like the existing `bench:` sync points);
`--scenario minimized` minimizes the window (EnumWindows + ShowWindow)
and samples. Record the minimized baseline.

## Design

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

## Results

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
