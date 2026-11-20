# Phase 1 — Own grid and VT

Done 2026-11-18. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md).

PagePool scrollback, page-owned styles, grapheme table, cold-page
compression, reflow, selection + clipboard (OSC 52 write-only), mouse,
win32-input-mode, config hot-reload. *Gate: reasonable vttest; 100k lines
< 15 MB.*

## Scope

Out of scope (stay in their phases): OSC 8/133/7, tabs/splits, complex
grapheme shaping with `rustybuzz`, font/emoji fallback, sampled theme.

## Milestones

Each milestone has its own file: its goal, its design and its results.

| # | Milestone | Status |
|---|---|---|
| 1 | Phase 1 design (these documents) | Done 2026-11-18 |
| 2 | [Measurement first](m02-measurement.md) | Done 2026-11-18 |
| 3 | [Cells, styles and graphemes](m03-cells-styles-graphemes.md) | Done 2026-11-18 |
| 4 | [Paged scrollback](m04-paged-scrollback.md) | Done 2026-11-18 |
| 5 | [Reflow](m05-reflow.md) | Done 2026-11-18 |
| 6 | [Cold-page compression](m06-cold-compression.md) | Done 2026-11-18 |
| 7 | [Selection and clipboard](m07-selection-clipboard.md) | Done 2026-11-18 |
| 8 | [Mouse reporting](m08-mouse.md) | Done 2026-11-18 |
| 9 | [win32-input-mode](m09-win32-input.md) | Done 2026-11-18 |
| 10 | [Config hot-reload](m10-config-reload.md) | Done 2026-11-18 |
| 11 | [vttest and gate round](m11-gate.md) | Done 2026-11-18 |

## Gate criteria

- `cargo xtask mem-bench`: idle still < 35 MB; `--scenario scrollback`
  < 15 MB, plus Private Bytes after `clear` to confirm memory comes back.
- vttest (through `wsl vttest` as the shell): "reasonable" means menus 1
  (cursor movement), 2 (screen features), 3 (charsets, partial), 6 (DA/DSR
  reports) and 8 (VT102 insert/delete) pass; known failures are documented
  (some come from ConPTY, not brizna).
- 0 allocations per frame in steady state, including scrolling through the
  cold part with a warm cache.

Results of the gate round: [milestone 11](m11-gate.md).
