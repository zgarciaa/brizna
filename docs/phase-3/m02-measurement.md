# Phase 3, milestone 2 — Measurement first

[Phase 3](README.md) · Done 2026-11-25

## Goal

Measure first: `cargo xtask mem-bench --scenario blocks | search | links`
and the `bench:` ops the later milestones answer, with a baseline recorded
before any Phase 3 feature lands. Done when: the three scenarios run to the
end on today's build (the ops not answered yet are skipped and reported as
such), the baseline is in *Results*, and idle and the Phase 2 scenarios are
unchanged.

## Design

- Same mechanism as [Phase 2, milestone 2](../phase-2/m02-measurement.md):
  each scenario writes a `config.toml` under `target\mem-bench\<scenario>`
  (window 1400×800) whose shell is `xtask bench-shell <dir>`; the xtask
  drives it through `cmd.N` files and the app acks on stderr with
  `bench op=<op> …`. Everything below is ignored without `BRIZNA_BENCH`.
- Titles are `bench:<op>#<n>[ <args>]`: the app takes the op up to the
  first `#` or space, so ops with arguments (`search`, `palette`,
  `editor-type`) read them after the space.
- `bench-shell` gains commands:
  - `blocks <n> <lines> [plain]`: prints `n` blocks, each `OSC 133;A`, a
    short prompt, `OSC 133;B`, a fake command and its CRLF, `OSC 133;C`,
    `lines` lines of corpus and `OSC 133;D;<exit>` (every seventh exits 1),
    with an `OSC 7` before every 100th block. It emits the marks itself, so
    it needs no injection and measures `brizna-term` alone. `plain` prints
    the same text without any OSC (the output-only cost); both start the
    corpus from the same seed.
  - `links <n>`: `n` lines of corpus, each wrapping its first word of 3+
    letters in an `OSC 8 ;id=<k>;https://example.com/<k>` link (`k` cycles
    through 1000 URIs, as real output repeats links).
  - `lines <n>`: `n` lines of corpus from the `scrollback` scenario's seed;
    `clear`: clears the screen and the scrollback.
  - Each step is followed by a `bench:<name>#<n>` title and waits for its
    `bench title=` line, which carries the `Term`'s scrollback stats.
- New ops:
  - `bench:search <text>`, `bench:search-next`, `bench:search-close`; the
    first acks with `matches=<n> ms=<t>` once the search ends, measured
    from the op to the last chunk (milestone 9).
  - `bench:palette <filter>` and `bench:palette-close` (milestone 10).
  - `bench:editor-type <text>` types into the focused pane's editor as if
    from the keyboard, `bench:editor-submit` presses Enter (milestone 7).
  - `bench:blocks` acks with `blocks=<n> bytes=<b>`: the `BlockList`'s
    length and heap bytes (milestone 3).
  - `bench:stats` also reports `frame_max_us`, the longest frame since the
    previous `bench:stats`, from the start of the frame to just before the
    present (`Present(1)` waits for vsync, so a wall time including it
    would sit at ~16 ms whatever the frame did).
- `--scenario blocks` (scrollback 100k lines): idle; `blocks 10000 8 plain`,
  a stable sample; `clear`, a sample; `blocks 10000 8`, a stable sample and
  `bench:blocks`; `clear`; a last sample. Each block is a prompt line plus
  8 lines, 90k lines in all, inside the scrollback cap so no block is
  evicted (the two runs must report the same line count). Per block =
  (with marks − without marks) / 10 000, both taken at a full scrollback, so
  idle cancels out; < 64 B. Also reported by the `Term`'s own heap
  accounting. After `clear` within 1 MB of idle.
- `--scenario search` (scrollback `--lines`, default 100k): `lines 100000`,
  a sample; `bench:stats`; `bench:search zqxjv` (never appears: the worst
  case, every page scanned) and `bench:search :59:` (a minute in the
  timestamps, in 0.79 % of the lines), a sample with each open;
  `bench:search-next` 50 times through cold pages; `bench:stats`;
  `bench:search-close`, a sample. Passes with < 1 MB while open, back
  within 0.2 MB after closing, < 250 ms per search, the match count the
  xtask computes from the same corpus (case-insensitive, without SGR), and
  no frame between the two `bench:stats` longer than 16 ms. Then the
  palette, since no other scenario measures its budget: `bench:palette
  tab`, a sample, `bench:palette-close`, a sample; < 0.5 MB open, back
  within 0.2 MB.
- `--scenario links`: `links 100000`, the same samples as `scrollback`;
  < 15 MB over idle and memory back after `clear`.
- Until the features exist, the scenarios still print the output and take
  the samples; the ops nobody answers time out after 2 s and are reported
  as `skipped`, not as failures (a `search` waits 10 s: a slow search must
  fail, not look skipped). That gives the baseline: the marks and the links
  cost nothing yet (they are parsed and ignored), so `blocks` and `links`
  measure plain output.
- Idle is also measured with `[shell] integration = true` once milestone 4
  lands (the pwsh scripts run inside pwsh, not in brizna; only the editor
  dock and the `BlockList` count).

## Results

Release build, Intel UHD (low-power adapter), 1400×800 logical window
(132×37 cells). No Phase 3 feature yet: every new op is skipped.

`cargo xtask mem-bench --scenario blocks`:

| Step | Private MB | Delta |
|---|---|---|
| Idle | 9.8 | |
| 10k blocks, no marks (89 966 lines) | 18.0 | +8.18 MB |
| Cleared | 10.4 | |
| 10k blocks with OSC 133 / OSC 7 | 18.0 | +8.19 MB |
| After clear | 10.4 | 0.5 MB above idle |

Per block **+0.8 B** private over the output alone, **+0.0 B** by `Term`
accounting (7.31 MB heap in both runs): the marks are parsed and dropped.
`bench:blocks` skipped. Ingest of the 90k marked lines: 1.2 s.

`cargo xtask mem-bench --scenario search`:

| Step | Private MB |
|---|---|
| Idle | 9.9 |
| 100k lines (99 966 in the scrollback, 8.47 MB `Term` heap) | 19.2 (+9.38) |
| After `search-close` | 19.1 |
| After `palette-close` | 19.1 |

The four search ops and the two palette ops skipped; the expected counts
are 0 for `zqxjv` and 790 matches in 790 lines for `:59:`. Longest frame
between the two `bench:stats`: 124 µs over 4 frames (the bench titles'
own).

`cargo xtask mem-bench --scenario links`: idle 9.8 MB, 100k lines with a
link each 19.3 MB (**+9.5 MB**, 88.9 B/line by `Term` accounting, the same
as plain output), 0.6 MB above idle after `clear`; ingest 2.4 s.

Idle and the Phase 2 scenarios with this build: idle 9.3 MB, first frame
109–150 ms; `scrollback` +9.4 MB, 0.6 MB left after `clear`; `tabs` 0.24 MB
per tab, 0.21 MB per pane, 0.2 MB left after closing, threads 2 / 18 / 2;
`windows` 0.36 MB per window, 0.01 MB left; `fallback` +0.45 MB on first
use; `minimized` 19.6 MB of GPU memory freed, restore 2 ms, 0 frames
minimized or cloaked. All pass, as at the
[Phase 2 gate](../phase-2/m14-gate.md). One `minimized` run of three
failed two checks (the window title still the shell's after the
`hidden#2` wait, and cloaked private 0.1 MB over visible); the next two
passed. Neither path changed in this milestone; if it shows again it
needs its own look.

ConPTY (Windows 11 inbox conhost) forwards OSC 133 and OSC 7 verbatim,
checked with a probe through `brizna-pty`. It forwards OSC 8 too, but
rewrites the `id` parameter: `id=7` arrives as `id=u-7%<number>`.
[Milestone 11](m11-hyperlinks.md) must treat the id as opaque and not rely
on the value the program sent.
