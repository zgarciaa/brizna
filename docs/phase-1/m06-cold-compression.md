# Phase 1, milestone 6 — Cold-page compression

[Phase 1](README.md) · Done 2026-11-18

## Goal

Cold-page compression + decompression cache → **100k lines < 15 MB gate**.

## Design

Builds on the pages of [milestone 4](m04-paged-scrollback.md).

- **Hot:** the newest pages holding at least 2048 rows (`HOT_ROWS`) keep
  their cells as above.
- **Cold:** when a page is opened, the hot pages that left that window are
  compressed in place: the live segment headers (8 B each, unchanged), then
  per segment `(len, attr)` varint runs, plus the chars as UTF-8 (a space
  for empty cells). `attr` packs `wide | grapheme | style | link`; a wide
  char stands for its spacer, and a grapheme cell is a run of its own whose
  `len` counts its cluster's chars. The page keeps its style list and row
  counts, so rows are located, and recounted on a resize when no segment is
  wide, without decoding. A cell that would not decode back to itself (a
  lone spacer, say) keeps the page hot.
- Reads decode a whole cold page into a two-slot LRU cache of hot pages,
  reused across decodes (no allocations once warm). Evicting from the
  oldest cold page, or writing to one after the hot pages were popped,
  *thaws* it into a hot page; an oldest page whose rows all go is dropped
  without decoding. Compression runs on the PTY reader thread under the
  lock.
- Estimate for a 60 chars/line corpus: cold ~98k × ~70 B ≈ 7 MB + hot ~1 MB +
  overhead ≈ 8–9 MB, under the 15 MB budget. Measured: 8.5 MB (89 B/line).

## Results

Cold-page compression (milestone 6, 2026-11-18), same scenario:

| Metric | Result | Budget |
|---|---|---|
| Private Bytes added by the scrollback | **11.5 MB** (−39.5 MB) | < 15 MB — **PASS** |
| `Term` heap accounting | 8.47 MB (88.8 B/line) | — |
| Private Bytes after `clear` | 2.7 MB above idle | ~0 |
| Ingest through ConPTY | 1.7 s, 99 964 lines kept | — |
| Idle (1 window, pwsh) | 9.0 MB private | < 35 MB |

The ~3 MB between the heap accounting and Private Bytes is allocator
overhead for ~750 small per-page buffers. The post-`clear` residue is the
same fixed amount as before (still to be found before the Phase 1 gate).
First frame 167–197 ms, the same machine state as milestone 5.

The unit-level twin is `corpus::tests::scrollback_100k_lines_budget`; it
runs with `cargo test` (numbers with
`cargo test -p brizna-term --release budget -- --nocapture`). A randomized
test checks every row of a scrollback compressing all but its newest page
against one that never compresses, through pushes, evictions and 8
resizes; another counts allocations while scrolling through cold pages
(zero with a warm cache).
