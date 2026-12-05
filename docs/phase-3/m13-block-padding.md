# Phase 3, milestone 13 — Block padding

[Phase 3](README.md) · Done 2026-12-04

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

## Design

- **Padding rows live in the view, not in the PTY.** The shell's grid is
  unchanged; the view puts `padding` blank rows before each finished
  card's first line and after its last, as the bottom anchor puts blank
  rows above the screen. A row is still a whole cell row: about 26 px at
  125 %, close to Warp's spacing (some 30 px above a header, 28 below the
  output).
- **`ViewMap` became a table.** Its arithmetic over `(offset, shift,
  lift)` is gone. `Term::anchor_view(ViewLayout { bottom, reserve,
  padding })` lays out a *sequence* of rows from the bottom up: the
  reserve's blank rows, the screen's lines from its last used one up with
  their padding, the gap that fills a short view, then the scrollback's
  lines with theirs. The view is `lines` rows of it from `display_offset`
  up, kept per frame as one `Option<u64>` per row (blank rows `None`),
  plus a margin of `padding + 1` rows past each edge so a card just out
  of view still has exact rows. The `Vec`s are swapped and reused (no
  allocation per frame). `view_line`, `view_row`, `view_row_of`,
  `view_lines` and `cursor` read the table; damage, selection, links,
  search hits, prompt jumps and the cards go through them. The plain view
  (anchored at the top with `padding = 0`, the alternate screen) keeps
  the old arithmetic.
- **Only the view's rows are visited.** The screen's lines are walked
  (at most a screen of them). A scrollback line's row is counted
  instead: the head, the lines between it and the screen, and their
  padding rows, which `BlockList::pad_sides` counts from the two blocks
  around the range (every card between them has both rows) and a list of
  the blocks without padding, normally empty, worked out again only when
  the blocks change. The line at a given row is found by a binary search
  over that count, and the walk that fills the table starts there. A
  layout takes 2 µs at the bottom and 6 µs 60k lines back, in 90k lines
  with 10k blocks (release); a first version that walked the whole
  sequence took 0.84 ms, and 0.85 ms 60k lines back.
- **The scroll offset counts view rows.** `display_offset` is a row of
  the sequence while laid out; `scroll_range` is the sequence's length
  less the view's, which the scrollbar uses. `scroll_to_line` (prompt
  jumps, the selection, the search's match) puts the card's top padding
  row at the view's top. A scroll lays the view out again at once, so
  what reads it next (a second prompt jump before any frame) sees the new
  rows. While scrolled back, a layout keeps the first line in view on its
  row, unless the user scrolled since the last one.
- **Cards cover their padding.** A card's rect reaches from its top
  padding row to its bottom one, so the header has room above and the
  output below, inside the card's background; the gap between cards stays
  2 px. `collect` records each card's rows in the view (`Rows`), counted
  on past its edges; the sticky header pins the header row itself,
  without padding.
- **Selection and links skip padding rows.** A point on a blank row maps
  to the start of the line below it, else the end of the line above, as
  the bottom anchor's blank rows do.
- **Off where blocks are off:** the alternate screen, without the shell
  integration's marks, and with mouse reporting (its reports carry screen
  rows): the dock lays the plain view out then.

Rejected: **padding in pixels** (rows of uneven height, each block edge
adding N px). It would allow half a row, but the renderer, every pixel →
row conversion (mouse, the IME caret, the scrollbar) and the count of rows
that fit in a pane would all change; whole rows reuse what the bottom
anchor built.

## Decisions

- **Default `padding = 1`**, from the side-by-side captures: with `0` the
  history is a wall of rows again; `1` shows about half as many short
  commands, the cost of Warp's look. `0` stays one line in the config.
- **Above and below.** Only above would leave the output touching the
  next card's padding: uneven spacing again.
- **The dock gets no padding of its own:** the last card's bottom padding
  row already sets the live prompt apart, as the next entry.

## Results

2026-12-04: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 %.

| Done when | Result |
|---|---|
| `[blocks] padding` works on a bottom-anchored view and while scrolling through the scrollback | **Pass**: the view tests (below); the scrollbar's range and every scroll count the padding rows. Anchored at the top the padding works too, the room left going below the lines |
| `screenshot --sample blocks` shows the padded cards in both themes at 100, 125 and 150 %, compared with `padding = 0` | **Pass**: dark, light and dark after a switch while minimized at 125 %, with `--padding 0` and the default 1, reviewed: a blank row inside each card above its header and below its last row, 2 px between cards, the last card's bottom padding above the dock, the pinned header at the top. `--sample editor`: the card's bottom padding above the live prompt. At 100 and 150 % in the gate round ([milestone 14](m14-gate.md#results)): the same, both paddings, both themes |
| Prompt jumps land with the header's padding in view | **Pass**: `the_scroll_counts_padding_rows`; `--scenario blocks`: 9997 jumps up and 9997 down, all on a prompt. Before a scroll laid the view out at once, the bench's jumps (several before a frame) stopped after one |
| The search, the selection and links skip the padding rows | **Pass**: `selection_search_and_links_use_the_laid_out_rows`, `the_scroll_counts_padding_rows` (a drag from a padding row selects from the next line) |
| 0 allocations per frame with `alloc-count` scrolling through 10k blocks of cold pages | **Pass**: `--scenario blocks` on an `alloc-count` build: the frames that drew each step of 450 prompts allocated nothing but the first into cold pages (8, the decode cache, as in [milestone 5](m05-block-cards.md#results)); the frames that took each `bench:` title allocated 4 (the bench's own sync). During the marked ingest, 98 frames allocated 1: a new OSC 7 cwd every 100 blocks (milestone 4) |
| `mem-bench` idle, `blocks` and `scrollback` unchanged | **Pass**: idle **9.3 MB** (milestone 12: 9.5 MB); `blocks` **+59.8 B** per block (55.3–55.7 B in earlier runs of this branch; the private delta moves ±10 B), `bench:blocks` 52.7 B as before, memory returned; `scrollback` **+9.5 MB** for 100k lines (89.1 B/line), returned. `search` and `history` pass too, the longest frame while searching 359–745 µs. First frame 142–239 ms across runs: it is drawn before any prompt, in the plain view, which this change leaves alone; the slow runs came right after a build |

Unit tests: `view.rs` (11): lines stacked above the bottom, pushed up by a
new one and still once the screen is full, a cleared screen at the
bottom; text below the cursor and the reserve; a full screen lifted over
the reserve, the offset kept on its lines while scrolled back, back to
the plain view; a selection dragged into the rows below; a cleared
screen's blank rows with the scrollback beyond; the alternate screen
never laid out; a resize waiting for the next layout; selection, search
hits and links on the laid-out rows; padding rows around every card (at
the bottom, without padding, at the top); the scroll counting padding
rows, a line just out of view keeping its exact row, a jump seen before
the next layout, a block finishing below while scrolled back; and the
counted length, every line's row and every row's line against a full
walk, with the oldest block cut by the eviction and two blocks on one row
(checked to fail when the blocks without padding are not counted).
`blocks.rs` in the app adds 1: a card's rect over its padding rows, 2 px
between two cards, a padding row that is no header. `brizna-config`: the
default 1, `0`, a negative value refused.
