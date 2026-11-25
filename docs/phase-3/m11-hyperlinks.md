# Phase 3, milestone 11 — Hyperlinks

[Phase 3](README.md) · Proposed

## Goal

OSC 8 hyperlinks stored in the cells, plus plain URLs found in the text;
both are underlined while Ctrl is held over them and open on Ctrl+click.
Done when: byte-level OSC 8 tests (per the `vt-sequence` skill) pass,
including links through reflow and cold pages; the URL scanner tests pass;
`--scenario links` stays < 15 MB for 100k lines and returns its memory
after `clear`; no allocation per frame while hovering links; idle
unchanged.

## Design

- `OSC 8 ; <params> ; <uri> ST` opens a link, `OSC 8 ; ; ST` closes it.
  The `id=` parameter is kept so two links with the same id and URI are one
  link across rows (hover underlines all of them). It is opaque: ConPTY
  rewrites it on the way (`id=7` arrives as `id=u-7%<number>`,
  [milestone 2](m02-measurement.md)). Other parameters are ignored. URIs are limited to 2 KiB, schemes to letters, digits, `+-.`.
- vte (without `std`) keeps OSC strings in a 1 KiB buffer and cuts longer
  ones silently. If real URIs need more (some `file://` links do), OSC 8 is
  taken out of the byte stream in front of the parser as OSC 52 is
  (`crates/term/src/osc52.rs`); otherwise a URI that reaches the cut is
  dropped, not stored cut. Decided with a measurement in this milestone.
- Storage: the `Cell` already has 16 bits of `link_id`
  (`crates/term/src/cell.rs`) and the cold-page runs already carry them
  (`crates/term/src/scrollback.rs`). Link ids are page-local like style ids
  (Phase 1, [milestone 3](../phase-1/m03-cells-styles-graphemes.md)): each
  page owns a deduplicated table of `(id param, uri)` with refcounts, the
  screen has its own, and a row moving into the scrollback reinterns its
  link ids in the page's table, as styles do. Id 0 is "no link". The
  compression keeps the table with the page.
- Implicit URLs: found only on the row under the pointer, only while Ctrl
  is held, by a scanner for `https://`, `http://` and `file://` followed by
  URL chars, trimmed of trailing `.,;:!?` and of an unbalanced `)` or `]`.
  Logical lines are scanned whole, so a URL wrapped across rows is one.
  Nothing is stored; the result lives until the pointer leaves the range.
  OSC 8 links win over implicit ones on the same cells.
- Hover with Ctrl: the link's cells (all of its rows, by id) get a single
  underline in `accent` drawn by the Phase 2 underline path
  ([milestone 5](../phase-2/m05-glyphs.md)), and the pointer becomes a
  hand. Without Ctrl nothing changes, so selection and mouse reporting
  behave as today. With mouse reporting on, Ctrl+click still opens the
  link (Ctrl+click is rarely bound by TUI apps; Shift keeps overriding
  reporting for selection).
- Ctrl+click opens the URI with `ShellExecuteW` (`open`) when its scheme
  is `http`, `https` or `file`; other schemes are ignored and logged. A
  `file://` URI with a host other than empty or `localhost` is opened only
  when the host is a `wsl.localhost` path.
- Memory: a link costs its URI once per page that holds it, plus 4 B of
  refcount; the scenario's 1000 URIs repeat, so 100k lines add a few
  hundred KB to the 9.4 MB of plain corpus.
- Tests: open / close / reopen; the id parameter joining rows; a link
  across a soft wrap, through a reflow narrower and wider, into the
  scrollback and through compression; refcounts back to 0 after eviction
  and `clear`; RIS closes an open link; the scanner on URLs in parentheses,
  quotes, Markdown, with ports, query strings and trailing punctuation.

## Results

_Pending._
