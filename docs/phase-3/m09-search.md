# Phase 3, milestone 9 — Scrollback search

[Phase 3](README.md) · Proposed

## Goal

Ctrl+Shift+F opens a search bar over the focused pane; it finds a literal
text in the screen and the whole scrollback, highlights every visible
match and scrolls to the current one. Done when: the search tests pass;
`--scenario search` finds every match of 100k lines in < 250 ms with no
frame over 16 ms, takes < 1 MB while open and gives it back on close;
0 allocations per frame while moving through matches in cold pages;
captures of the bar reviewed in both themes.

## Design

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
  scans lines for at most 2 ms (checked every 64 lines), records its
  position and releases the lock, so the PTY reader is never held for
  more than a chunk; the next chunk runs on the next `about_to_wait`
  (`ControlFlow::Poll` only while a search is running). The scan goes from
  the bottom up, so the nearest matches show first. A new query restarts
  it; output arriving meanwhile is scanned when the search reaches the
  bottom again (the new lines are below the first position scanned).
- Cold pages are searched in their compressed form: their text is already
  UTF-8 (Phase 1, [milestone 6](../phase-1/m06-cold-compression.md)), so
  the scan walks the text and the segment headers for line boundaries and
  never decodes the page into cells or touches the two decode slots. Hot
  pages and the screen are scanned cell by cell through `Tables`.
- Matches: `(line: u64, col: u16, len: u16)` in absolute line coordinates
  in a `Vec` capped at 10 000; past the cap the count keeps going
  (`10 000+`) and the positions of later matches are found again when the
  current match moves past the stored ones. Eviction drops matches above
  the oldest line; a reflow restarts the search.
- Drawing: the matches visible in the view (binary search on the view's
  lines, copied under the snapshot's lock into a reused `Vec`) are blended
  over their cells' background on the CPU, like the selection, with
  `search_match`; the current one with `search_current`. Both are new
  theme tokens checked in the WCAG tests against the text over them.
- Moving to a match scrolls the view to put it in the middle third (as the
  prompt jumps of [milestone 6](m06-block-actions.md)), with the scrollbar
  deadline.
- Close: the matches' `Vec` and the query's buffer are freed (not just
  cleared), so the memory comes back.
- `bench:search`, `bench:search-next`, `bench:search-close`
  ([milestone 2](m02-measurement.md)).
- Tests (`crates/term`, the scan; `crates/app`, the bar): matches in the
  screen, hot and cold scrollback and across a page boundary; across a
  soft wrap and not across a newline; case folding with `İ`, `ß`, `Σ`;
  wide chars and clusters; chunk resumes giving the same matches as one
  pass; the cap and the count past it; eviction during a search.

## Results

_Pending._
