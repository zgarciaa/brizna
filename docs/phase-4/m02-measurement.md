# Phase 4, milestone 2 — Measurement first

[Phase 4](README.md) · Proposed

## Goal

Measure first: `cargo xtask mem-bench --scenario throughput | latency |
emoji`, a `--conpty inbox|bundled` switch for every scenario, and a vtebench
round, with a baseline recorded before any Phase 4 feature lands (after the
[`windows` update](README.md#before-milestone-2-update-windows)). Done
when: the three scenarios run to the end on today's build (the ops and the
ConPTY not there yet are skipped and reported as such), the baseline is in
*Results*, and idle and the Phase 3 scenarios are unchanged.

## Design

- Same mechanism as [Phase 3, milestone 2](../phase-3/m02-measurement.md):
  each scenario writes a `config.toml` under `target\mem-bench\<scenario>`
  whose shell is `xtask bench-shell <dir>`, drives it through `cmd.N`
  files, and the app acks on stderr with `bench op=<op> …`. Everything
  below is ignored without `BRIZNA_BENCH`.
- `bench-shell` gains:
  - `flood <mb>`: writes `mb` MB of corpus (the `scrollback` scenario's
    seed, with its SGR runs) to stdout as fast as the pipe takes it, in
    64 KiB writes, then a `bench:flood-done#<n>` title. Reports its own
    wall time.
  - `emoji <n>`: `n` lines mixing default-emoji-presentation chars
    (😀 🚀 ✅), text symbols followed by U+FE0F (❤️ ⚠️), and the same symbols
    without it, so both presentations show.
- New ops:
  - `bench:ping` acks from the next frame with `ms=<t>`, the time from the
    title being read to that frame's present: how long the UI takes to
    answer while the PTY reader is busy.
  - `bench:key <char>` types one char into the focused pane's editor, as
    `bench:editor-type` does, and acks with `us=<t>` once the frame that
    shows it has been presented, measured from the key event; also the
    number of presents in between (0 means the next frame).
  - `bench:atlas` acks with the size in bytes of every glyph atlas (R8 and,
    from [milestone 7](m07-color-emoji.md), RGBA).
- `--scenario throughput` (scrollback 100k lines): idle; `bench:stats`;
  `flood 100` with a `bench:ping` every 250 ms while it runs; `bench:stats`
  again (its `frame_max_us` covers the flood); a sample; `clear`; a sample.
  Reports MB/s from the first byte to `flood-done`, the longest frame, the
  slowest ping, private bytes at the end and after `clear`. Passes with no
  frame > 50 ms, every ping answered within one frame (≤ 17 ms at 60 Hz)
  and memory back within 1 MB of idle.
- `--scenario latency`: the editor active at a pwsh prompt, 200
  `bench:key` 50 ms apart (then Backspace, so the line never wraps); p50,
  p99 and max in µs and in presents. Passes with p99 ≤ 1 frame. A second
  run with `[editor] enabled = false` measures the shell's own echo through
  ConPTY, reported without a budget (most of it is conhost and pwsh).
- `--scenario emoji`: idle, `bench:atlas`; `emoji 200`, a sample,
  `bench:atlas`; minimize every window, a sample, `bench:atlas`; restore.
  Passes with < 2 MB over idle after the first emoji, nothing extra at
  idle, the RGBA atlas freed when minimized. Before milestone 7 it measures
  the emoji drawn as masks in the R8 atlas.
- `--conpty inbox|bundled` (default `inbox`) writes `[shell] conpty` into
  the scenario's config. Until [milestone 5](m05-openconsole.md) `bundled`
  is reported as skipped. Each sample also reports the conhost or
  OpenConsole child's private bytes separately, as today.
- vtebench (`alacritty/vtebench`, built in WSL) by hand: the default
  benchmarks in brizna (release), Windows Terminal and Alacritty on this
  machine, each at 1400×800 logical with a 100k-line scrollback and the
  same font size. The commands and versions go to *Results*.
- As in Phase 3, ops nobody answers time out after 2 s and are reported as
  `skipped`, not as failures.

## Results

_Pending._
