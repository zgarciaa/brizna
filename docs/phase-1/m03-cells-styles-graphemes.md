# Phase 1, milestone 3 — Cells, styles and graphemes

[Phase 1](README.md) · Done 2026-11-18

## Goal

Screen style GC, `GraphemeTable` and clustering in `print`.

## Design

- `Cell` (u64) is unchanged. With the `GRAPHEME` flag, `codepoint` indexes a
  cluster table.
- **Screens** (primary + alt) share the terminal's `StyleTable` and
  `GraphemeTable`, collected by **mark-and-sweep** when a table passes a
  threshold or fills up. The sweep only scans the two screens
  (~2 × lines × cols cells), so `print` never touches refcounts.
- **Scrollback pages** are immutable once written: each page owns a
  deduplicated style and grapheme list, and ids are remapped when a row is
  copied in. Recycling the page frees them all at once, so no refcounts.
- `Term::for_each_dirty_row` hands out `(row, &[Cell], &[Style], &Graphemes)`
  so the snapshot resolves colors without knowing where a row came from. It
  takes `&mut self` (for the decompression cache; the UI already holds the lock).
- Clustering in `print`: zero-width codepoints (combining marks, ZWJ,
  VS15/VS16) join the previous cell, so a cluster is exactly as wide as its
  base char. Widening clusters (VS16, flags, skin tones) was dropped: ConPTY
  lays text out per codepoint (wcwidth style), and diverging from it makes
  the cursor drift. Alacritty does the same. Phase 1 renders the base
  codepoint; the full cluster is kept for copy.

## Results

Measured together with milestone 4 (see its [results](m04-paged-scrollback.md#results)).
