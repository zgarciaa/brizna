# Phase 1, milestone 2 — Measurement first

[Phase 1](README.md) · Done 2026-11-18

## Goal

Measure first: `cargo xtask mem-bench --scenario scrollback` generates a
deterministic corpus (100k lines, 40–80 chars, some SGR, 120 cols), launches
brizna with `APPDATA` pointing at a temp dir whose `config.toml` sets
`scrollback.lines = 100000` and uses xtask itself as the shell
(`xtask emit-corpus`), and reports Private Bytes. A twin unit test in
`brizna-term` checks `heap_bytes()`. Record the `VecDeque` baseline.

## Results

Scrollback baseline (milestone 2, 2026-11-18) with the Phase 0 `VecDeque` of
trimmed rows, `cargo xtask mem-bench --scenario scrollback` (100k corpus
lines, 40–80 cols each, 132-col window):

| Metric | Result | Budget |
|---|---|---|
| Private Bytes added by the scrollback | **52.5 MB** | < 15 MB |
| `Term` heap accounting | 48.8 MB (511 B/line) | — |
| Private Bytes after `clear` (ED 2 + ED 3) | 3.3 MB above idle (not fully returned) | ~0 |
| Ingest through ConPTY | 1.4 s, no lines lost | — |
