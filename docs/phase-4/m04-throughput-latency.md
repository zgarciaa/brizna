# Phase 4, milestone 4 — Throughput and latency

[Phase 4](README.md) · Proposed

## Goal

The roadmap's [*Performance*](../ROADMAP.md#performance) targets that have
never been measured, measured and met: key-to-pixel ≤ 1 frame, a `cat` of
100 MB without freezing the UI, and vtebench in the range of the other
Windows terminals. Done when: `--scenario throughput` and
`--scenario latency` pass their budgets ([milestone 2](m02-measurement.md))
with the inbox ConPTY (and with the bundled one once
[milestone 5](m05-openconsole.md) has landed); vtebench is recorded next to
Windows Terminal and Alacritty and is not slower than Windows Terminal;
every fix has its before/after numbers in *Results*; the roadmap's
*Performance* section carries the measured values.

## Design

- Start from the baseline of milestone 2 and the Tracy build of
  [milestone 3](m03-profiling.md): record a flood and a typing run, and
  read where the time goes before changing anything.
- Places to look first, from how the pipeline works today
  ([roadmap, *Threads*](../ROADMAP.md#threads-one-process-for-all-windows-and-tabs)):
  - The reader holds the `FairMutex` while it parses a 64 KiB chunk; the UI
    waits for it to copy the damaged rows. If the frame's lock wait shows
    up during a flood, parse in smaller slices (release the lock every
    N bytes) rather than make the buffer smaller.
  - Damage during a flood is the whole screen every frame: the copy should
    be one pass over the visible rows, never over the scrollback.
  - Cold-page compression running on the reader thread while the
    scrollback is full: its cost per evicted page shows as a plot.
  - Latency: the editor's keystroke must reach a redraw request in the
    same event-loop turn; with frame latency 1
    ([Phase 1 gate](../phase-1/m11-gate.md)) the next present shows it.
    Anything that defers it to a later tick (a coalesced wakeup, a timer)
    is the bug.
- Each change is its own commit (`perf(term): …`, `perf(app): …`) with the
  scenario's numbers before and after, and passes the `mem-bench` scenarios
  it can touch (`scrollback`, `blocks`, `search`).
- No new thread, no bigger buffers: the RAM budget stays first.

## Results

_Pending._
