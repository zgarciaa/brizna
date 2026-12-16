# Phase 4, milestone 4 — Throughput and latency

[Phase 4](README.md) · Done 2026-12-15, but vtebench against Windows
Terminal, which waits for [milestone 5](m05-openconsole.md)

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

2026-12-15, on the machine and build of [milestone 2](m02-measurement.md#results)
(its baseline is the *before* of every number here), release builds, the
inbox ConPTY. Commits `afb32be`, `dcae652`, `1e16046`, `5926cf5`,
`d8da63d`.

| Done when | Result |
|---|---|
| `--scenario throughput` within its budget (inbox ConPTY) | **Pass**: the longest frame 0.8–1.4 ms (budget 50 ms), every ping answered within a frame (slowest 7.6–13.7 ms, budget 17 ms), 0.4 MB above idle after `clear` (budget 1 MB), in eight runs |
| `--scenario latency` within its budget | **Pass**: the editor's key-to-present p99 **8.2 ms**, max 14.8 ms, always the next present (0 in between) |
| The same with the bundled ConPTY | Waits for [milestone 5](m05-openconsole.md) |
| vtebench recorded next to Windows Terminal and Alacritty | **Done** in [milestone 2](m02-measurement.md#results): Windows Terminal on its own OpenConsole; Alacritty 0.17.0 stalled after its first benchmark on the inbox ConPTY |
| vtebench not slower than Windows Terminal | **Fail** with the inbox ConPTY: slower in 11 of 12 benchmarks, the time spent in conhost (below). To be taken again with the bundled ConPTY, the same one Windows Terminal runs on |
| Every fix with its before/after numbers | **Pass** (below) |
| The roadmap's *Performance* section carries the measured values | **Pass** |

**Where the time goes.** A Tracy capture of `--scenario throughput` on
the `profiling` build ([milestone 3](m03-profiling.md)), 100 MiB in
20.8 s: `pty-reader` spent 3.6 s in `parse` (0.66 s of it in
`scrollback compress`) and the rest waiting in `ReadFile`, 32 KiB per
read on average. brizna is busy about 17 % of a flood: the pace is
conhost's, which rewrites the stream before brizna reads it. The UI
waited at most 1.4 ms for the `Term` lock (8 µs on average) and copied
the damaged rows in 92 µs on average (0.48 ms at most), one pass over the
visible rows. The roadmap's suspects were not the problem: no lock wait
worth slicing the parse for, no copy over the scrollback, and the
editor's keystroke already reaches the next present (0 presents in
between, so no wakeup or timer defers it).

So the flood's MB/s cannot move with the inbox ConPTY, and the work went
to what brizna itself takes, which is the ceiling once a faster ConPTY
lands. `tests/parse_speed.rs` measures it without a PTY: 16 MiB of the
corpus through `Term::advance` in 64 KiB chunks, best of five passes. vte
alone (a `Perform` that does nothing) parses the corpus at 419 MiB/s;
brizna's `Term` at 85.6 MiB/s with no scrollback and **43.4 MiB/s** into
a full 100k-line scrollback. Timers around the scrollback's push (not
committed) split the gap: of 1.59 s for 64 MiB, the push took 0.84 s:
0.28 s compressing pages, 0.25 s evicting (0.18 s of it decoding the
oldest page back to evict its rows one by one) and 0.31 s copying rows
in and remapping their styles.

| Commit | Change | `parse_speed` no scrollback | full 100k scrollback |
|---|---|---|---|
| — | before (three runs) | 85.6 MiB/s | 43.4 MiB/s |
| `dcae652` | a fast hasher (`hash.rs`, FxHash-like, no new dependency) and a `Hash` for `Style` that packs it into two words, for the `StyleTable` and the scrollback's dedup maps, in place of SipHash a field at a time | 91.5 | 45.6 |
| `1e16046` | evicting a one-row segment from a cold page moves the page's `first` past it, without decoding the page (a cold page remembers its `first` at compression); a row of a longer line still thaws it | 91.5 | 52.7 |
| `5926cf5` | compressing a page takes runs of plain cells sharing a style and a link in one pass; the encoding is the same byte for byte | 91 | **56.5** (median of six) |

+30 % into a full scrollback, +6 % without one. Two more were tried and
dropped: caching the whole attribute word in the copy into the page
(within the noise), and the SGR path, where each sequence costs about
96 ns (497 000 in 16 MiB of corpus, 27 % of `Term`'s time) but spread
over vte's escape states, the parameter walk and the style lookup, with
no single hot spot worth a change without a sampling profiler.

The flood itself, alternating the build before these commits and after
them three times each (`--scenario throughput`): **6.8 MiB/s** before
and **6.9 MiB/s** after, every run within its budget. The 5.5 MiB/s of
milestone 2's baseline and the 7.0–7.1 MiB/s of a later run were the
machine's state, not the build. The scrollback, `blocks`, `search` and
`links` scenarios pass on the new build: `scrollback` +9.0 MB (+9.5 MB in
milestone 2) and 0.2 MB above idle after
`clear`; `blocks` 52.7 B per block, leak check median 52.0 B; `search`
48 and 42 ms, the longest frame 606 µs, *search closed* −0.03 MB (PASS
this time); `links` +10.6 MB. Idle 9.3 MB, first frames 97–114 ms.

**A bench fix.** One run of the new build lost a ping (56 of 57): the
last ping went out in the flood's last chunk, right before the
`flood-done` title, and both were parsed before the next frame, so the
done title took the terminal's one title slot first. `d8da63d` keeps
pings out of the last 256 KiB; the six alternating runs after it
answered every ping.

**The glyph misses of milestone 3.** Its capture showed glyph misses of
24–44 ms (11 and 9 ms in this milestone's capture, at the flood's start),
each right after a font fallback lookup for the corpus's CJK words. They
do not happen in release builds: the longest frame of every release run
above is under 1.5 ms, and rasterizing those glyphs in a release test
took 0.2–0.4 ms each (3.8 ms for the first, which creates DirectWrite's
factory). They belong to the profiling build, whose Tracy client makes
idle 159 MB heavier; not looked into further.

**Latency.** The editor's key reaches the next present: p50 4.3–4.5 ms,
p99 7.8–8.2 ms from the key event to the present, which waits for the
vblank, so the number depends on where in the frame the key lands. The
shell's own echo with the editor off comes one frame later through
conhost and pwsh (p99 20.8–21.3 ms), with no budget.

**vtebench.** With the inbox ConPTY brizna is slower than Windows
Terminal in 11 of 12 benchmarks, and five of the scrolling ones do not
finish a sample in 90 s ([milestone 2](m02-measurement.md#results)).
During `scrolling` conhost used 5.1 s of CPU in 10 s and brizna 0.4 s;
Windows Terminal runs on its own, newer OpenConsole. The criterion is
taken again once [milestone 5](m05-openconsole.md) bundles that
ConPTY, and the [gate round](m10-gate.md) checks it.
