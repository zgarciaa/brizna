# Phase 4, milestone 2 — Measurement first

[Phase 4](README.md) · Done 2026-12-15

## Goal

Measure first: `cargo xtask mem-bench --scenario throughput | latency |
emoji`, a `--conpty inbox|bundled` switch for every scenario, and a vtebench
round, with a baseline recorded before any Phase 4 feature lands (after the
[`windows` update](README.md#before-milestone-2-update-windows)). Done
when: the three scenarios run to the end on today's build (the ops and the
ConPTY not there yet are skipped and reported as such), the baseline is in
*Results*, idle and the Phase 3 scenarios are unchanged, and
`--scenario blocks` gives the same verdict in five runs in a row (below).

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
- **`--scenario blocks` is flaky and gets fixed here.** Its per-block
  check is the private delta of the marked run minus the plain run
  ([Phase 3, milestone 2](../phase-3/m02-measurement.md#design)), divided
  by 10 000 blocks: two ~18 MB samples, so 0.3 MB of heap noise between
  them is 30 B per block. On 2026-12-05, three runs on `main` (`1850132`)
  gave 87.7, 59.4 and 89.7 B against the < 64 B budget (two failures),
  and three with the `windows` 0.101 update gave 55.3, 59.4 and 87.7 B,
  while the `BlockList`'s own heap was 52.7 B in all six and the `Term`
  accounting +0.0 B; the Phase 3 gate's 35.2 B was a low draw. The marked
  run always comes second, after the plain run has grown the heap and
  `clear` has given most of it back, which may bias it. The fix:
  - The < 64 B budget is checked on the `BlockList`'s heap accounting
    (`bench:blocks`), which is exact and is what the budget is about.
  - The private delta is still measured, as a leak check: three rounds
    in one launch, the order of the plain and marked runs alternating
    between rounds, reported as their median and failing only above
    128 B per block (twice the budget), which no amount of heap noise
    seen so far reaches and a real per-block cost would.
  - The roadmap's budget row and the Phase 3 numbers stay as they are;
    *Results* records the five runs and the spread.

## Results

2026-12-15: release build of `46e518d` (`main` at `ee937fa` plus
[milestone 3](m03-profiling.md), whose release binary is the same),
Intel UHD (low-power adapter), Windows 11 build 26300, pwsh 7.6.11, the
benches' window 1400×800 logical, the inbox ConPTY. The machine was quiet
(CPU load 1–5 %, no game open); the scenarios ran once each, `blocks`
five times and idle three times. The code of this milestone landed on
2026-12-15 (`911d52b`, `8016cf4`, `ee937fa`); the measurements waited for
a quiet machine.

| Done when | Result |
|---|---|
| `throughput`, `latency` and `emoji` run to the end on today's build | **Pass**: all three ran to the end; `--conpty bundled` reported as skipped (no bundled ConPTY before [milestone 5](m05-openconsole.md)) |
| The baseline in *Results* | **Pass** (below) |
| Idle and the Phase 3 scenarios unchanged | **Pass**, but `search`'s *search closed* check, which fails as in milestone 3 (below) |
| `--scenario blocks` gives the same verdict five times in a row | **Pass**: five PASS. `bench:blocks` 527 184 B, **52.7 B** per block in all five; the leak check's medians 54.1, 51.2, 53.2, 54.1 and 52.0 B (budget 128 B), single rounds 48.7–79.9 B |

**Baseline**, next to the [Phase 3 gate](../phase-3/m14-gate.md#results):

| Scenario | Today | Phase 3 gate |
|---|---|---|
| Idle | **9.5 MB** private in three runs; first frame 112, 117, 123 ms | 9.3 MB; 122–150 ms |
| `scrollback` | +9.5 MB (89.1 B/line, 99 966 lines), 0.6 MB above idle after `clear` | +9.5 MB, 0.6 MB |
| `tabs` | 0.29 MB per tab, 0.21 MB per pane, 0.4 MB above idle after closing; `pty-*` threads 2 / 18 / 2 | 0.25 / 0.21 MB, 0.2 MB |
| `windows` | 0.36 MB per window (18.4 MB of GPU memory each), 0.02 MB above idle after closing; restore 1 ms | 0.40 MB, 0.18 MB |
| `minimized` | 19.5 MB of GPU memory freed, restore 4 ms, 0 frames minimized or cloaked, 0 ms of UI thread CPU | 19.5 MB, 3 ms |
| `fallback` | +0.49 MB, DirectWrite set up in 2 ms | +0.44 MB, 1 ms |
| `blocks` | 52.7 B per block by the `BlockList`; leak check median 51.2–54.1 B (above) | 52.7 B (and +35.2 B private) |
| `search` | `zqxjv` 0 matches in 53 ms, `:59:` 790 in 57 ms; open −0.16 and −0.14 MB; the longest frame 1153 µs; *search closed* **+0.29 MB (FAIL**, within 0.2 MB) | 69 / 67 ms; −0.22 MB |
| Command palette | +0.00 MB open and after closing | +0.00 MB |
| `links` | +10.9 MB (99.3 B/line), 0.7 MB above idle after `clear` | +10.7 MB, 0.8 MB |
| `history` | 10 000 entries in 2.6 ms, +0.48 MB; a suggestion in 195 µs with a match, 263 µs without | 3.4 ms, +0.43 MB; 201 / 194 µs |
| `throughput` | 100 MiB in 18.0 s, **5.5 MiB/s**; the longest frame 1182 µs over 1793 frames; 72 of 72 pings, p50 678 µs, slowest 13.4 ms; 0.4 MB above idle after `clear` | (new) |
| `latency`, the editor | 400 keys shown, p50 4.3 ms, p99 **7.8 ms**, max 8.0 ms; 0 presents in between | (new) |
| `latency`, pwsh's echo (editor off) | p50 13.8 ms, p99 21.3 ms, max 69.1 ms; 1 present in between | (new) |
| `emoji` | +0.29 MB drawn (as masks in the R8 atlas), +0.14 MB minimized; no color atlas | (new) |

The *search closed* check was +0.43 and +0.45 MB on `ee937fa` in
milestone 3, and is +0.29 MB here: steady within a build, and nothing
since then touches the search's memory. It is left to the gate round.

A first batch on the same day ran out of disk space halfway (the
volume filled up): its scenarios from `fallback` on failed or ran
on a full disk, and its idle runs gave first frames of 663–1326 ms. Those
runs were discarded and taken again once there was space; the table
holds the second batch.

**vtebench** (`alacritty/vtebench` at `ead8003`, built in WSL Ubuntu,
kernel 6.18.58, bash 5.3.9): `vtebench --silent -b benchmarks/<name>
--dat <file>`, one benchmark at a time, each cut after 90 s, from a
script run as each terminal's shell (`wsl.exe -d Ubuntu -- bash
run.sh`). Grid 132×35, the one brizna's 1400×800 logical window gives at
17 px, set by `--size` and `[window] dimensions` in the others; 100k lines
of scrollback in all three. brizna and Alacritty run on the inbox
ConPTY, Windows Terminal on the OpenConsole it ships. Median ms per
sample, lower is better:

| Benchmark | brizna (inbox conhost) | Windows Terminal 1.25.3131 |
|---|---|---|
| `cursor_motion` | 84 | 32 |
| `dense_cells` | 145 | 71 |
| `light_cells` | 16 | 16 |
| `medium_cells` | 173 | 32 |
| `scrolling` | 3515 (3 samples) | 255 |
| `scrolling_bottom_region` | 36 104 (1 sample, 74 s) | 386 |
| `scrolling_bottom_small_region` | cut at 90 s, no sample | 995 |
| `scrolling_fullscreen` | cut at 90 s, no sample | 19 |
| `scrolling_top_region` | cut at 90 s, no sample | 1119 |
| `scrolling_top_small_region` | cut at 90 s, no sample | 951 |
| `sync_medium_cells` | 282 | 41 |
| `unicode` | 110 | 19 |

brizna is slower everywhere but `light_cells` (bound by the frame), and
the time is conhost's: during `scrolling`, conhost used 5.1 s of CPU in
the first 10 s and brizna 0.4 s, and a first attempt at the whole suite
in one run left conhost at a full core for 26 minutes. Run alone,
`scrolling_top_region` gave 2.35 s per sample; in the suite it follows
benchmarks whose output conhost is still working through. **Alacritty
0.17.0** (portable, inbox ConPTY, Cascadia Mono at the same size) gave
131 ms on `cursor_motion` and then stalled on every other benchmark with
no process using CPU (vtebench, conhost and Alacritty all waiting), so
it has no numbers. Measuring brizna against Windows Terminal on equal
terms needs the bundled ConPTY of [milestone 5](m05-openconsole.md);
[milestone 4](m04-throughput-latency.md) records what brizna itself
takes apart from ConPTY.
