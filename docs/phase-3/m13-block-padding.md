# Phase 3, milestone 13 — Block padding

[Phase 3](README.md) · Proposed 2026-12-04

## Goal

Give every block card room above its header and below its last row, the
way Warp spaces its blocks, so the history reads as a stack of separate
entries rather than a wall of rows, with the live prompt in the dock as the
next one. Done when: `[blocks] padding` (rows above and below each card,
0 or 1) works on a bottom-anchored view and while scrolling through the
scrollback; `cargo xtask screenshot --sample blocks` shows the padded
cards in both themes at 100, 125 and 150 % (captures reviewed, and compared
side by side with `padding = 0`); prompt jumps (Ctrl+Shift+Up/Down) land
with the header's padding in view; the search, the selection and links
skip the padding rows; 0 allocations per frame with `alloc-count`
scrolling through 10k blocks of cold pages; `mem-bench` idle, `blocks` and
`scrollback` unchanged.

## Why

Cards today are packed: 2 px between two cards, nothing inside one, so
short commands blur together. A one-row margin above the dock was tried
on top of the bottom anchor ([milestone 7, later changes](m07-input-editor.md#later-changes))
and dropped: a single gap of a whole row, only there, read as a blank
line of output rather than as spacing, and the cards above stayed packed.
Spacing has to be the same between every two entries.

## Design (proposed)

- **Padding rows live in the view, not in the PTY.** The shell's grid is
  unchanged; the view puts `padding` blank rows before each card's first
  line and after its last, as the bottom anchor already puts blank rows
  above the screen. A row is still a whole cell row: about 26 px at
  125 %, close to Warp's spacing (some 30 px above a header, 28 below the
  output).
- **`ViewMap` becomes a table.** Today it is arithmetic over `(offset,
  shift, lift)`; with padding the rows between lines depend on where the
  blocks are. `Term` builds a per-frame table, one `Option<u64>` per view
  row (blank rows `None`), in `anchor_view` from the `BlockList` (only the
  blocks in view: a binary search, then O(rows)), into a `Vec` it keeps
  (no allocation per frame). `row`, `line`, `row_in`, `first` and `end`
  read the table; every consumer already goes through them (cursor,
  damage, selection, links, search hits, cards, the dock).
- **The scroll offset counts view rows.** `display_offset` stays in
  lines for the terminal's own logic; the view is placed from the line at
  its bottom walking up through lines and padding. `scroll_range` adds two
  padding rows per block (`BlockList::len()`), which the scrollbar
  already uses. `scroll_to_line` (prompt jumps, the search's match)
  places the card's top padding row at the view's top.
- **Cards cover their padding.** A card's rect reaches from its top
  padding row to its bottom one, so the header has room above and the
  output below, inside the card's background; the gap between cards stays
  2 px. The sticky header pins the header row itself, without padding.
- **Selection and links skip padding rows.** A point on a padding row
  maps to the edge of the line next to it (the end of the line above it,
  the start of the line below), as the blank rows of the bottom anchor do
  now.
- **Off where blocks are off:** the alternate screen, a reversed screen
  (no cards) and without the shell integration's marks.

Rejected: **padding in pixels** (rows of uneven height, each block edge
adding N px). It would allow half a row, but the renderer, every pixel →
row conversion (mouse, the IME caret, the scrollbar) and the count of rows
that fit in a pane would all change; whole rows reuse what the bottom
anchor built.

## Open questions

- Default: `padding = 1` (Warp's look, about half as many short commands
  on screen) or `0` (today's density)? Decide on the side-by-side
  captures.
- Padding above and below, or only above the header (half the cost in
  rows, the output then touches the next card's padding)?
- The dock: same padding above the live prompt as above a header, so the
  prompt reads as the next card?

## Results

_Pending._
