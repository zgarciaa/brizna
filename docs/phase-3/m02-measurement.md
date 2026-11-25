# Phase 3, milestone 2 — Measurement first

[Phase 3](README.md) · Proposed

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
- `bench-shell` gains commands:
  - `blocks <n> <lines>`: prints `n` blocks, each `OSC 133;A`, a short
    prompt, `OSC 133;B`, a fake command, `OSC 133;C`, `lines` lines of
    corpus and `OSC 133;D;<exit>` (every seventh exits 1), with an `OSC 7`
    every 100 blocks. It emits the marks itself, so it needs no injection
    and measures `brizna-term` alone.
  - `links <n>`: `n` lines of corpus, each wrapping one word in an
    `OSC 8 ;id=<k>;https://example.com/<k>` link (`k` cycles through 1000
    URIs, as real output repeats links).
- New ops:
  - `bench:search <text>`, `bench:search-next`, `bench:search-close`; the
    first acks with `matches=<n> ms=<t>` once the search ends, measured
    from the op to the last chunk (milestone 9).
  - `bench:palette <filter>` and `bench:palette-close` (milestone 10).
  - `bench:editor-type <text>` types into the focused pane's editor as if
    from the keyboard, `bench:editor-submit` presses Enter (milestone 7).
  - `bench:blocks` acks with `blocks=<n> bytes=<b>`: the `BlockList`'s
    length and heap bytes (milestone 3).
- `--scenario blocks`: idle; `blocks 10000 8` (80k lines, inside the
  scrollback cap so no block is evicted); a stable sample and `bench:blocks`;
  `clear`; a last sample. Per block = (after − idle − the same output
  without marks) / 10 000, the output-only cost taken from a `fill` of the
  same lines in the same run; < 64 B. After `clear` within 1 MB of idle.
- `--scenario search`: 100k lines of corpus (the `scrollback` scenario's
  output), a sample; `bench:search` for a word in ~1 % of the lines and for
  one that never appears (the worst case: every page scanned), a sample
  with each open; `bench:search-next` 50 times through cold pages;
  `bench:search-close`, a last sample. Passes with < 1 MB while open, back
  within 0.2 MB after closing, < 250 ms per search, and no frame of the
  search longer than 16 ms (`bench:stats` before and after).
- `--scenario links`: `links 100000`, the same samples as `scrollback`;
  < 15 MB over idle and memory back after `clear`.
- Until the features exist, the scenarios still print the output and take
  the samples; the ops nobody answers time out after 2 s and are reported
  as `skipped`, not as failures. That gives the baseline: the marks and the
  links cost nothing yet (they are parsed and ignored), so `blocks` and
  `links` measure plain output.
- Idle is also measured with `[shell] integration = true` once milestone 4
  lands (the pwsh scripts run inside pwsh, not in brizna; only the editor
  dock and the `BlockList` count).

## Results

_Pending._
