# Phase 2, milestone 14 — Gate round

[Phase 2](README.md) · In progress

## Goal

Gate round: every item of [*Gate criteria*](README.md#gate-criteria),
each with its command (`mem-bench` idle, `tabs`, `windows`, `scrollback`,
`minimized` and `fallback`; `alloc-count` with 3 tabs, 2 splits, the
pointer on the strip and the scrollbar dragged through cold pages; a
hidden tab under output; `chrome-check` and `screenshot --sample
themes|glyphs|ui` at 100, 125 and 150 %, the scale changed by hand; the
window and rendering checklists). Results go to *Results*; the roadmap's
budget rows lose "proposed" and get the measured values, Phase 2 is marked
done in its [*Status*](../ROADMAP.md#status), and `CLAUDE.md` lists the new
xtask commands and scenarios.

## Results

First pass, 2026-11-23: release build, Intel UHD, Windows 11 (build
26300), one 1920×1080 monitor at 125 %. Still open: the captures at 100
and 150 %, the live DPI change and the first frame (below).

| Criterion | Result |
|---|---|
| `cargo test --workspace`, `cargo clippy --workspace --all-targets` | **Pass**: 237 tests, clippy clean |
| Idle < 35 MB | **Pass**: **9.3 MB** private (29.2 MB WS) in four runs |
| First frame < 150 ms | **Intermittent**: 119–159 ms over 25 launches, 6 of them above 150 (below) |
| `--scenario tabs` | **Pass**: **0.28 MB** per tab, **0.21 MB** per pane; 0.5 MB above idle after closing; a tab-next round 0.08 MB; `pty-*` threads 2 / 18 / 2 |
| 0 % idle CPU, hidden tab under output | **Pass** (`tabs`): 0 frames over 3.5 s, 14 background ticks, 0 ms of UI thread CPU |
| `--scenario windows` | **Pass**: **0.37 MB** per window (18.4 MB of GPU memory each, outside Private Bytes); 0.02 MB above idle and +0.0 MB of GPU memory after closing; the minimize frees 18.4 MB of GPU memory, restore 1 ms; `pty-*` threads 2 / 6 / 2 |
| `--scenario fallback` < 2 MB | **Pass**: **+0.46 MB**; DirectWrite set up on first use, in 1 ms |
| `--scenario scrollback` < 15 MB | **Pass**: **+9.4 MB** (88.8 B/line, 99 966 lines), 0.6 MB above idle after the clear |
| `--scenario minimized` | **Pass**: 0.19 MB private and 19.6 MB of GPU memory freed, restore 2 ms, 0 frames minimized or cloaked, < 1 % UI thread CPU |
| 0 allocations per frame | **Pass** (below) |
| `chrome-check` | **Pass** in 4 of 5 runs; one run missed the close button's hover ack (below) |
| Window checklist (`window-check`) | **Pass**: all 28 checks (resize from every edge and corner, bar drag, Win+Left/Up/Down, double click, maximize to the work area, Snap Layouts, system menu by right click and Alt+Space, theme on both windows, minimize, Alt+F4, Ctrl+Shift+W, close button). DPI change: **pending** |
| Rendering checklist at 125 % | **Pass**: `screenshot --sample themes`, `glyphs` (line height 1.2 and 1.5, and with `--fallback "JetBrainsMono Nerd Font Mono"`), `ui`, dark and light |
| Rendering checklist at 100 and 150 % | **Pending**: needs the scale changed by hand |
| vttest menu 3 | **Pass**, both themes (below) |

**First frame.** `renderer ready` (device, swapchain, shaders, atlas)
takes 95–126 ms and moves with the first frame; the rest of the startup
stays at ~30 ms. Device creation only starts once the window exists
(~16 ms in). Phase 2 has seen 159–266 ms (milestone 3) down to 125–145 ms
(milestone 12) on this machine, so the spread is the driver's. The
roadmap's candidate fix, creating the device on a thread from process
start, overlapped with the event loop and the window, would save about
those 16 ms. Not decided yet.

**chrome-check.** The failing run (dark theme) acked the maximize hover,
then got no `hover=close` ack and drew the button unhovered. The next four
runs passed. Most likely the Snap Layouts flyout, opened by the maximize
hover, still held the hover when the cursor moved on; not reproduced.

**Allocations**, with `--features alloc-count` (built into its own target
dir) and `BRIZNA_BENCH`: a pwsh shell opened 2 more tabs, went back to its
own, split it twice (3 panes), and printed 100k colored lines in its pane;
the other four shells printed a clock line every 200 ms. With the window
at the top-left corner, a script moved the real pointer across the strip
twice each way, dragged the thumb from the bottom to the top (offset 99 966,
the oldest line), to the bottom and to the top again (300 steps of 16 ms
each), sent 400 wheel notches down and 400 up in the oldest lines, then
rested the pointer on a tab for 3 s. Of 2 571 frames, these allocated:
startup and the first frames of each new tab and pane (1–31), the first
frames of the corpus (87, 88: 1 and 2), the two frames that took a `bench:`
title (311 and 2 571: 3 each, the title's strings), the first hover of
tab 1 (333: 1; the later sweeps did not allocate) and the first cold reads
(484, 485: 4 each, the scrollback's two decode slots, as in milestone 11).
Frames 486 to 2 570 did not allocate.

**vttest menu 3.** vttest 2.7 (20251205) in WSL as the shell (`cmd /c`
with the real `APPDATA`, then `wsl.exe -e env TERM=xterm-256color vttest`),
1100×700 logical. vttest shows its menu only after the first key; that is
why milestone 13 saw a blank screen. In both themes the character set
screen draws ♦, ▒, the control pictures (␉ ␌ ␍ ␊ ␤ ␋, scaled into their
cells), the scan lines ⎺ ⎻ ─ ⎼ ⎽ at five heights joining across cells,
the box pieces, ≤ ≥ π ≠ £ ·, in G0 and G1.
