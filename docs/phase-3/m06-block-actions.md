# Phase 3, milestone 6 — Block navigation and actions

[Phase 3](README.md) · Proposed

## Goal

Move between prompts and act on a block: Ctrl+Shift+Up / Down scroll the
view to the previous / next prompt; a click on a card's header selects the
block's output, which copies with the existing keys. Done when: the jump
and selection tests pass; the jumps land on every block of `--scenario
blocks` through cold pages; a selected block copies its output with
`\r\n`; no allocation per frame while jumping.

## Design

- Ctrl+Shift+Up: the nearest prompt line above the view's top row (or
  above the selection's block, when a block is selected), scrolled so the
  prompt is the pane's top row; at the oldest block it stays. Ctrl+Shift+Down:
  the next one, until the view is at the bottom (offset 0). Both set the
  scrollbar's 1 s deadline (Phase 2, [milestone 11](../phase-2/m11-scrollbar.md)).
  Not on the alternate screen (the keys go to the app).
- A left click on a card's header (the prompt row or the sticky header)
  selects the block's output as a `Line` selection
  (`crates/term/src/term/selection.rs`) from the output line to the last
  output line; a block with no output selects its input line. The
  selection is drawn and copied by the Phase 1 code
  ([milestone 7](../phase-1/m07-selection-clipboard.md)): Ctrl+C and
  Ctrl+Shift+C copy it, typing clears it. A click elsewhere still starts a
  normal selection; with mouse reporting on, the header click goes to the
  app as any click does.
- The selected block's card draws its stripe in `accent` while the
  selection matches it exactly.
- Commands for the palette ([milestone 10](m10-command-palette.md)):
  "Copy last command" (the input line's text of the newest finished block)
  and "Copy last output", through the same copy path.
- Tests (`crates/app/src/blocks.rs`, against a `Term` fed with marks): the
  jump target from the top, middle and bottom of the history, with a
  prompt in the first and last row, past both ends; the selection range of
  a block with output, without output, and of a block whose first lines
  were evicted.

## Results

_Pending._
