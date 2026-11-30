# Phase 3, milestone 6 — Block navigation and actions

[Phase 3](README.md) · Done 2026-11-30

## Goal

Move between prompts and act on a block: Ctrl+Shift+Up / Down scroll the
view to the previous / next prompt; a click on a card's header selects the
block's output, which copies with the existing keys. Done when: the jump
and selection tests pass; the jumps land on every block of `--scenario
blocks` through cold pages; a selected block copies its output with
`\r\n`; no allocation per frame while jumping.

## Design

Changed from the proposal while building it:

- **The selection follows a jump.** With a block selected, a jump starts
  from that block and selects the block it lands on (its output, as a
  header click would); a jump to the open prompt drops the selection.
  Otherwise the second press would start from the same selected block and
  land on the same prompt again.
- **A jump lands on the card's first row**, the prompt's line or, for a
  prompt that moved itself to a new line after output
  ([milestone 5](m05-block-cards.md)), the line after it.
- **Only a plain click selects a block.** Shift+click still extends the
  selection and Alt+click still starts a block selection on a header row;
  a plain click selects the block whatever the click count.
- **The palette commands are in place for [milestone 10](m10-command-palette.md):**
  `App::copy_last` copies "last command" or "last output" through the
  clipboard path a selection takes; until the palette lands they run from
  the `bench:copy-last-command` and `bench:copy-last-output` ops.
- **`brizna-term` gained what the UI needed** (`term/selection.rs`):
  `view_top_line`, `first_line`, `scroll_to_line` (as far as the
  scrollback goes), `line_cells` (a screen or scrollback line, decoding a
  cold page), `select_lines` (a `Line` selection of absolute lines, clamped
  to the lines held), `selected_lines` and `text_between` (two marks'
  text, as a selection copies it).

As proposed:

- Ctrl+Shift+Up: the nearest prompt above the view's top row, scrolled to
  the top row; at the oldest it stays. Ctrl+Shift+Down: the next one, the
  bottom past the last (prompts on the screen's last page leave the view at
  the bottom). The scrollbar shows for its second whenever the view moved.
  On the alternate screen the keys go to the app. In `keymap.rs`, checked
  before the editor and any key encoding.
- A left click on a card's header (its prompt rows, or the pinned header at
  row 0) selects the block's output as a `Line` selection, from the first
  output line to the last; a block with no output selects its input line.
  Ctrl+C and Ctrl+Shift+C copy it with `\r\n` between lines (the Phase 1
  copy path), and typing clears it. With mouse reporting on the click goes
  to the app; a click under the editor dock never reaches a header.
- The selected block's stripe takes the `accent` while the grid's
  selection is still exactly the lines the click selected (kept per pane
  as a `BlockSel`).
- `bench:prompt-prev <n>` and `bench:prompt-next <n>` jump up to `n` times
  and ack the jumps that moved the view and those that left a block's first
  row at the top (or the view at the bottom); `--scenario blocks` walks the
  10k blocks in steps of 450 (a frame each), then all the way up and down.

## Results

2026-11-30: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 %. Commits `e868383`, `8331475`, `56bc927`.

| Done when | Result |
|---|---|
| The jump and selection tests pass | **Pass**: `blocks.rs` (5): the jumps (from the bottom up, prompt by prompt, each at the top row; past the oldest; down from the middle; a prompt at the top row passed over; down to the bottom; a prompt in the last row; the alternate screen), the jumps from a selected block (the selection following up and down, another selection ending it), header clicks and selection ranges (header rows, output rows, the open prompt, the output's text with `\r\n`, the input line without output, the pinned header), a block whose first lines were evicted (the selection clamped to the first line held, its header pinned), and "Copy last command" / "Copy last output". `term/selection.rs` (4): `scroll_to_line`, `line_cells` on cold rows, `select_lines` (reversed, clamped, a soft-wrapped line), `text_between` |
| The jumps land on every block of `--scenario blocks` through cold pages | **Pass** in eight runs: **9 997 jumps up and 9 997 down**, every one with a block's first row at the top (Down's last one at the bottom), ending at the oldest block and at offset 0. The other 3 of the 10 000 blocks have their prompt on the last page, which Up starts from |
| A selected block copies its output with `\r\n` | **Pass** by unit test (the selection a header click makes, through `selection_text`); not copied to the clipboard live |
| No allocation per frame while jumping | **Pass**: the `alloc-count` run of [milestone 5](m05-block-cards.md), 48 jumps each drawn |

`cargo test --workspace` (319 tests, 3 live ones ignored) and
`cargo clippy --workspace --all-targets` clean.

Not checked by hand: the keys and a header click with the mouse in a live
session with a real shell, and the copy ops against the clipboard (the
`bench:` ops run them; the scenario does not, to leave the clipboard
alone).
