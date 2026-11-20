# Phase 1, milestone 4 — Paged scrollback

[Phase 1](README.md) · Done 2026-11-18

## Goal

`PagePool` + paged scrollback of logical lines (hot only).

## Design

- `PagePool`: 64 KiB pages, recycled; keeps at most ~4 free pages and gives
  the rest back to the allocator. An explicit clear (ED 3, RIS, a cap of 0)
  frees the pool too, so all scrollback memory is returned.
- A page's cells grow from the front of its buffer and its segment headers
  (`start, len, rows, wide, wrapped`, one 8-byte word each) from the back, so
  an empty line costs 8 B. A *segment* is the content of one logical line:
  every cell of its soft-wrapped rows plus the last row trimmed, without the
  *pads* a wide char leaves in the last column when it wraps (a `SPACER`
  whose left neighbor is not `WIDE`).
- Stores **logical lines** (soft-wrapped rows joined), not physical rows. Rows
  are a greedy layout of each segment at the scrollback's width (a row takes
  `cols` cells, one less before a wide char that would be cut); each header
  caches its row count and the `wide` bit says whether the layout must scan
  or can divide. Laying out content written at `cols` gives the same rows.
- A line that continues past a full page moves to the next page whole if it
  is at most 1/4 page; only longer lines are split, and each segment is laid
  out on its own (a short row at the split after a resize).
- An empty last row of a wrapped line becomes a line of its own, so it does
  not vanish into the line it follows.

## Results

Paged scrollback, hot only (milestone 4, 2026-11-18), same scenario:

| Metric | Result | Budget |
|---|---|---|
| Private Bytes added by the scrollback | **51.0 MB** (−1.5 MB) | < 15 MB |
| `Term` heap accounting | 47.0 MB (493 B/line) | — |
| Private Bytes after `clear` | 3.2 MB above idle (2.1 MB at 5k lines) | ~0 |
| Ingest through ConPTY | 1.6 s, no lines lost | — |

The terminal's style/grapheme GC no longer scans the scrollback (pages own
their tables). The post-`clear` residue is roughly fixed and does not come
from pages (the pool keeps 256 KiB); to be found before the Phase 1 gate.
