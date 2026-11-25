# Phase 3, milestone 7 — Input editor

[Phase 3](README.md) · Proposed

## Goal

brizna's own line editor, docked at the bottom of the pane while the shell
is at its prompt: the prompt and the typed text are drawn there, edited
locally, and sent to the shell as a whole line on Enter. Done when: the
`editor.rs` tests pass; the shell checklist of [milestone 4](m04-shell-integration.md)
passes with the editor (submit, multi-line, Tab and Ctrl+R handover, a TUI
app, Ctrl+C); typing allocates nothing per frame after the first and draws
within one frame; 0 % idle CPU at the prompt; `[editor] enabled = false`
gives today's behavior; idle < 35 MB.

## Design

- Buffer (`crates/app/src/editor.rs`, pure, no Win32): a `String`, the
  cursor and the selection anchor as byte offsets always on grapheme
  boundaries (the clustering of `brizna-term`, so a cursor never splits a
  cluster), and an undo stack of edits (inserted / removed text and the
  cursor) bounded to 100 steps or 64 KiB, oldest dropped first. Consecutive
  typed chars merge into one step. Word boundaries use the selection's word
  chars (Phase 1, [milestone 7](../phase-1/m07-selection-clipboard.md)).
  No `ropey`: commands are short, and a 1 MB paste edits in well under a
  frame as a `String`.
- Keys while active: chars and IME commits insert; Left/Right,
  Ctrl+Left/Right (words), Home/End (line), Ctrl+Home/End (buffer), Up/Down
  between lines of a multi-line buffer (history at the first or last line,
  [milestone 8](m08-history.md)); Backspace, Delete, Ctrl+Backspace,
  Ctrl+Delete; Shift with any move selects, Ctrl+A selects all; Ctrl+Z /
  Ctrl+Y (and Ctrl+Shift+Z); Ctrl+C copies a selection, otherwise clears
  the buffer and sends `^C` (so the shell draws a new prompt); Ctrl+V and
  right click paste (`\r\n` → `\n`, kept multi-line); Shift+Enter inserts
  a newline; Esc clears the selection, then the buffer.
- When it is active, per pane: `[editor] enabled` (default true),
  `Term::at_prompt()` reports an open prompt with no C yet, not the
  alternate screen, no mouse reporting mode, and not handed over (below).
  Otherwise keys go through `input.rs` and `win32key.rs` as today.
- Submit (Enter): the buffer goes to the PTY writer as one write, followed
  by `\r`. A multi-line buffer is wrapped in bracketed paste when the shell
  enabled it (PSReadLine and bash/zsh do), so it lands as one command; a
  shell without bracketed paste gets the lines joined by `\r`. The editor
  then goes inactive until the shell's next prompt; the shell echoes the
  command into the grid, so the block's input line is the shell's own.
- Handover (Tab, Ctrl+R): the buffer is written to the shell without `\r`
  (bracketed paste when enabled, so special keys inside are not
  interpreted) followed by the key itself; from then until the next
  `OSC 133;A` keys go straight to the shell, which completes or searches
  in its own line. The dock shows a one-line "shell editing" state; the
  grid draws the live prompt as usual.
- Dock: the bottom of the pane, one row tall plus the buffer's extra lines
  (up to 6, scrolling inside past that), in `block_header` (the token of
  [milestone 5](m05-block-cards.md), added here if that milestone has not
  landed yet) with the pane's padding. It shows the live prompt's cells (A to B, copied under
  the snapshot's lock, colors kept) followed by the buffer, drawn as grid
  cells in the terminal font, with the bar cursor and the selection in
  `selection`. While the editor is active the grid does not draw its rows
  from the live prompt's A line down to the cursor's row, so the prompt
  appears once.
  - The dock's rows are taken from the grid: a pane with integration has
    `rows − 1` grid rows (the PTY size), the extra lines of a multi-line
    buffer overlay the grid above the dock instead of resizing it. On the
    alternate screen the dock hides and the pane resizes to its full
    height; that is a rows-only resize, so no column reflow (Phase 1,
    [milestone 5](../phase-1/m05-reflow.md)) happens.
- IME: winit `Ime::Preedit` is drawn underlined at the cursor in the dock
  (and `set_ime_cursor_area` follows the cursor); `Ime::Commit` inserts.
  Without the editor, IME keeps today's path.
- Caret: steady, not blinking (no timer, so no wakeups at an idle prompt).
- Frames: an edit damages only the dock; the dock's cells live in a
  reused per-pane `Vec` sized at the pane's width × the dock's lines; the
  buffer's `String` grows only when its capacity is exceeded.
- `bench:editor-type <text>` and `bench:editor-submit` drive it in the
  `mem-bench` scenarios ([milestone 2](m02-measurement.md)).
- Tests (`editor.rs`): cursor moves over ASCII, wide chars, emoji ZWJ
  sequences and combining marks; word moves on paths and URLs; selection
  with every move; undo merging and its bounds; multi-line up/down keeping
  the column; paste normalization; the submit bytes with and without
  bracketed paste; the handover bytes.

## Results

_Pending._
