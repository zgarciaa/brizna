# Phase 3, milestone 9 — Scrollback search

[Phase 3](README.md) · Done 2026-12-01

## Goal

Ctrl+Shift+F opens a search bar over the focused pane; it finds a literal
text in the screen and the whole scrollback, highlights every visible
match and scrolls to the current one. Done when: the search tests pass;
`--scenario search` finds every match of 100k lines in < 250 ms with no
frame over 16 ms, takes < 1 MB while open and gives it back on close;
0 allocations per frame while moving through matches in cold pages;
captures of the bar reviewed in both themes.

## Design

The scan, the matches and the moves live in `brizna-term`
(`term/search.rs`, the matcher in `search.rs`); the bar is
`crates/app/src/search.rs`.

Changed from the proposal while building it:

- **A match is `(line: u64, col: u16, rows: u16, end_col: u16)`**: its
  start and the column after its last cell on line `line + rows`, still
  16 bytes. A length in cells cannot be mapped to rows without the cells
  (a wide char that does not fit a row's end leaves a pad, and a line
  split across pages has a short row at the split).
- **Matches do not overlap**: after one, matching starts again after it,
  as `str::matches` (what `--scenario search` counts). The matcher is a
  streaming KMP over the folded chars, with the positions of the last
  `query.len()` chars in a ring, so a logical line of any length is never
  buffered.
- **Units.** The bottom-up scan goes in units of whole logical lines,
  each about one scrollback page (from the start of the logical line
  holding the page's first row), scanned forward; its matches go to the
  window in reverse. So a cold page's runs are walked once per unit, and
  a logical line is never cut. The screen's rows (with the scrollback line
  their top row continues) are the first unit. Scans that go down (new
  lines, a refill toward newer matches) look at the clock every 64
  logical lines; scans that go up, after every unit.
- **The count past the cap is exact.** Every match is counted; the
  window of at most 10 000 stored matches is the nearest to the current
  one. Moving past either end of the window refills it from the current
  match (a chunked scan older or newer from there; the move lands when
  the first match is found), and wrapping past the oldest or the newest
  match refills it from that end. So the bar shows `10 001 / 12 345`,
  never `10 000+`. An eviction that does not reach the stored matches but
  may have dropped older ones (the window does not reach the oldest
  match) counts the matches older than the window again.
- **Output after the scan.** Lines above the screen never change (absolute
  lines), so the matches keep their places as output scrolls. The lines
  from the start of the logical line holding the screen's top row down
  are *volatile*: when the primary screen changes (a counter in `Screen`,
  bumped with its damage marks) or scrolls, their matches are dropped, the
  lines that left the screen since are scanned as stable ones, and the
  screen is scanned again. That replaces "scanned when the search reaches
  the bottom again", which missed a match erased or rewritten on the
  screen.
- **Esc keeps the view where the search left it** (as Windows Terminal).
  The view parked in cold pages keeps the scrollback's decode cache, as
  scrolling there by hand does: that memory is the view's, not the
  search's, so `--scenario search` takes the view back to the bottom
  (`bench:scroll-end`) before its closed sample. Restoring the view on Esc
  was the other option; it would leave no key to stay on a found line.
- **Redraws while scanning** are throttled to one every 100 ms (plus the
  first match, a move, and the end): each present waits for the display,
  so a redraw per 2 ms chunk would make the scan about eight times
  slower. Between chunks the event loop polls without drawing.
- **Keys.** Ctrl+Shift+F on the alternate screen goes to the app, as the
  prompt jumps; with the bar open it selects the query. A one-line grid
  selection becomes the query when the bar opens. The bar takes every key
  that is not the app's own (Ctrl+C copies its selection or the grid's,
  never `^C`), except Shift+PageUp / PageDown, which still scroll. A paste
  is joined into one line. IME commits go into the query; the composition
  is not drawn in the bar yet.
- **The bar** is in UI text (monospaced advances), on `block_header` with
  a `divider` border; the count is in `block_meta`, `no results` in
  `error`; the `Aa` toggle, filled with the selection color while on, also
  flips with a click. The query scrolls to keep the caret in view.

As proposed:

- Bar: a rounded panel at the pane's top-right (`over` layer, 360 logical
  px wide or the pane's width), with the query (the editor's buffer type
  from [milestone 7](m07-input-editor.md), single line), `3 / 41` or
  `no results`, and an `Aa` toggle for case sensitivity (Alt+C too). Esc
  closes it; Enter / F3 next match (older), Shift+Enter / Shift+F3
  previous. Typing in the bar never reaches the shell.
- Matching: literal, case-insensitive by default. Folding is per char with
  `char::to_lowercase` taking its first char (simple folding, no new
  tables); the query is folded once. Matches run across soft wraps
  (logical lines) but not across hard newlines. Wide chars and clusters
  match as their text.
- Running it: on the UI thread, in chunks. Each tick takes the `Term` lock,
  scans for at most 2 ms, records its position and releases the lock, so
  the PTY reader is never held for more than a chunk; the next chunk runs
  on the next `about_to_wait` (`ControlFlow::Poll` only while a search is
  running). The scan goes from the bottom up, so the nearest matches show
  first; the newest becomes the current one. A new query restarts it.
- Cold pages are searched in their compressed form: the scan walks their
  UTF-8 text, the `(len, attr)` runs and the segment headers, and never
  decodes a page into cells or touches the two decode slots
  (`Scrollback::stream`). Hot pages and the screen are scanned cell by
  cell through `Tables`.
- Eviction drops the matches above the oldest line; a resize (rows laid
  out again), ED 3 and RIS restart the search.
- Drawing: the matches in the view (binary search on the window, copied
  under the snapshot's lock into a reused `Vec` of per-row hits) are
  blended over their cells' background on the CPU, before the selection,
  with `search_match`; the current one with `search_current`. Both are new
  theme tokens checked in the WCAG tests against the text over them.
- Moving to a match scrolls the view to put it in the middle third, unless
  it is there already, with the scrollbar deadline.
- Close: the search's state (the matches, the query, the scratch) and the
  bar are freed, not just cleared.
- `bench:search <text>` (acked with `matches=<n> ms=<t>` when the scan
  ends), `bench:search-next`, `bench:search-close`
  ([milestone 2](m02-measurement.md)); `cargo xtask screenshot --sample
  search` for the captures.

## Results

2026-12-01: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 % (132×37 cells).

| Done when | Result |
|---|---|
| The search tests pass | **Pass** (15 in `brizna-term`, 4 in the app's `search.rs`, 1 in `brizna-theme`): matches in the screen, hot and cold scrollback, checked against a naive search over the logical lines rebuilt row by row; a 30k-char line split across pages; across a soft wrap and not across a newline, also once in the scrollback; case folding with `İ`, `ß`/`ẞ`, `Σ`/`σ`/`ς`, and case-sensitive; wide chars (with a pad), clusters and a lone combining mark, hot and cold; chunk resumes (zero-length chunks) giving the same matches as one pass; a cap of 4 with 10 matches: the count past it, every move older and newer through refills and both wraps; eviction during a scan and past a full window (recounted); output after the scan, and a match erased on the screen; a resize and ED 3 restarting it; the hits in the view and the scroll to the current match; the scan leaving the scrollback's heap (the decode cache) untouched; the matcher (non-overlapping, KMP fallback) and the layout of wide chars |
| `--scenario search`: every match of 100k lines in < 250 ms | **Pass**: `zqxjv` (no match, every page scanned) **52 ms**, `:59:` **790 matches** (790 expected) in 53 ms; 46–64 ms over six runs |
| … with no frame over 16 ms | **Pass**: longest frame 462 µs over 107 frames (464–570 µs in the other runs), both searches and 50 `search-next` included |
| … takes < 1 MB while open | **Pass**: +0.00 MB (`zqxjv`) and **+0.02 MB** (`:59:`) Private Bytes over the full scrollback (up to +0.03 MB over three runs) |
| … and gives it back on close | **Pass**: **−0.07 MB**, +0.02 MB and −0.08 MB from before it opened in three runs, with the view back at the bottom (see *Esc keeps the view*). With the view left in cold pages it was +0.45 MB, all of it the decode cache: a build that scrolled back to the bottom on close measured −0.21 MB. The `alloc-count` build (another allocator wrapper) left +0.44 MB after `scroll-end`; the memory checks use the plain build |
| 0 allocations per frame while moving through matches in cold pages | **Pass**: the scenario with an `alloc-count` build: 50 `search-next` through cold pages, each drawn; every frame that drew a move allocated nothing. The frames that took each `bench:` title allocate 3 or 4 (the title, the log line), the bench's own sync as in milestone 7; the first frames into cold pages allocate the decode cache, as in milestone 5 |
| Captures of the bar reviewed in both themes | **Pass**: `cargo xtask screenshot --sample search` (dark, light, dark after a minimized switch): matches in colored text, on a red background cell, in `ERROR` and `Error`, next to CJK and across a soft wrap (the current one); `1 / 7`. The dark `search_match` was dimmed (alpha 0x48 to 0x38) after the review so the current match stands out |

Other scenarios with this build, **Pass**: idle **9.4 MB**, first frame
95–131 ms; `scrollback` +9.1 MB; `blocks` +41.4 B per block, the prompt
jumps unchanged; `tabs` 0.25 MB per tab, 0.20 MB per pane, `pty-*`
threads 2 / 18 / 2. The first frame of the scenarios that run
`bench-shell` took 113–202 ms (over 150 ms in `scrollback` and `blocks`):
the spread in the GPU device's creation noted in milestone 8, on paths
this milestone does not touch. `cargo test --workspace` and `cargo clippy
--workspace --all-targets` clean.

Not checked by hand: typing in the bar of a live pane (the keys go through
`search_key` to the editor's tested methods; the bench ops drive the same
`refresh_search` and `search_move`), the `Aa` click, and IME commits into
the query.
