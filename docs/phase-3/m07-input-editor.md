# Phase 3, milestone 7 — Input editor

[Phase 3](README.md) · Done 2026-11-30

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

Changed from the proposal while building it:

- **The dock overlays the grid; the PTY keeps every row.** At a prompt the
  rows below the shell's cursor are empty and the live prompt's own rows
  are hidden, so the dock covers nothing; a multi-line buffer overlays the
  grid above it, as proposed. Taking a row from the PTY would leave a
  blank row under every running command and resize the PTY on every
  switch to and from the alternate screen. With the overlay nothing ever
  resizes, and shells that emit OSC 133 without the injection (cmd with
  oh-my-posh, nu) get the editor too. The pane's padding around the dock
  takes `block_header` (a `Scene` rect under the pane), with a `divider`
  line on top.
- **The live prompt's rows** hidden are from its `A` line (the next one
  when `A` came after output with nothing of the prompt on its row, as
  zsh's PROMPT_SP does) down to the cursor's, and the dock shows the prompt
  from `A` to `B` across those lines, a multi-line prompt whole.
- **PSReadLine has no bracketed paste.** A multi-line buffer goes to pwsh
  and Windows PowerShell as its lines with Shift+Enter between them, as
  win32-input-mode records (PSReadLine's `AddLine`); bash and zsh get one
  bracketed paste; other shells the lines joined by `\r`.
- **Stepping aside** (submit, handover) records `Term::prompt_count` at that
  prompt; the editor is active again at any other count (a new `A`). It
  needs milestone 4's `A` printed once per prompt, not on redraws.
- **Keys the editor does not use** reach the shell only while the buffer is
  empty (Ctrl+D, Alt+., F-keys act on the shell's own, empty line); Ctrl+L
  always does. Releases and bare modifiers go nowhere while it is active.
- **The cursor never splits a cluster of the grid's clustering**, which
  lays an emoji ZWJ sequence out per wide codepoint (as ConPTY does): Right
  stops at each emoji of the sequence, its ZWJ with the one before.
  `brizna_term::grapheme::{next_cluster, prev_cluster, char_width}` and
  `WORD_SEPARATORS` are public for it.
- **`[editor] enabled` reloads live.**
- `block_header` is added here (milestone 5 has not landed): dark
  `#1d1f24`, light `#eceef2`; the WCAG tests check the foreground (≥ 7:1),
  the selection (≥ 4.5:1) and the cursor (≥ 3:1) on it.

As proposed:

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

2026-11-30: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 %.

| Done when | Result |
|---|---|
| `editor.rs` tests pass | **Pass** (8): cursor moves over ASCII, wide chars, combining marks and an emoji ZWJ sequence (forward and back, Backspace and Delete taking whole clusters); word moves on a Windows path and a URL, Ctrl+Backspace and Ctrl+Delete; selection with every move, collapse without Shift, typing over it, Esc twice; undo merging typed runs and its bounds (100 steps, 64 KiB, a step past it not kept), redo dropped by a new edit; Up/Down keeping the column across wide chars; paste normalization; the submit bytes (single line, bracketed with an end marker inside, Shift+Enter records, joined) and the handover bytes |
| `dock.rs` | **Pass** (5): the prompt moved to the bottom with its colors and the live row hidden, a multi-line buffer growing the dock, stepping aside giving the grid back and the next prompt bringing it back; wrapping, a wide char moved to the next row, scrolling to the caret past `MAX_LINES`; a two-line prompt after output without a line break; selection and IME pre-edit; inactive with no marks, before `B`, with mouse reporting, on the alternate screen, while a command runs and when disabled |
| Milestone 4's checklist with the editor: submit, multi-line, Tab handover, Ctrl+C | **Pass** on pwsh 7, PowerShell 5.1 and bash with the bytes `editor.rs` writes (milestone 4's live tests): one block for a multi-line buffer in each, Tab completing in the shell's line and the command running |
| A TUI app | **Pass** by unit test (the dock goes on the alternate screen and with mouse reporting); not run live |
| Typing allocates nothing per frame after the first | **Pass**: `alloc-count` build with `screenshot --sample editor`'s shell typing a char every 100 ms through `bench:editor-type`: 118 keystrokes, 0 allocations in every frame that redrew the dock. The frames that took each `bench:` title allocate 4 times (the title, the op's arguments, the log line): the bench's own sync, not the editor |
| Draws within one frame | **Pass**: each keystroke's frame follows the op in the same event loop turn |
| 0 % idle CPU at the prompt | **Pass** by construction: no timer, steady caret |
| `[editor] enabled = false` gives today's behavior | **Pass**: `dock::active_prompt` is `None`, keys take the old path (unit test) |
| Idle < 35 MB | **Pass**: **9.5 MB** with pwsh, the integration and the dock |
| Rendering | `cargo xtask screenshot --sample editor`, dark and light at 125 %: the prompt and buffer (with a CJK word) in the dock, the band to the pane's edges |

Other scenarios with this build, all **Pass**: `blocks` +56.9 B per block
(`bench:blocks` 52.7 B), 0.2 MB above idle after `clear`; `tabs` 0.28 MB
per tab, 0.21 MB per pane, `pty-*` threads 2 / 18 / 2; `scrollback`
+9.5 MB; `minimized` 19.6 MB of GPU memory freed, restore 3 ms, 0 frames
minimized or cloaked; `windows` 0.36 MB per window; `fallback` +0.41 MB.
`cargo test --workspace` (305 tests, 3 live ones ignored) and
`cargo clippy --workspace --all-targets` clean.

Not checked by hand: IME composition with a real IME (the pre-edit is
drawn, `set_ime_allowed` follows the focused pane's editor and the IME
window follows the caret, but no IME was driven), the right-click paste
into the editor, the multi-line dock and a selection in a capture (the
sample types one line), 100 and 150 %.

## Later changes

2026-12-02, from use with pwsh and Claude Code:

- **Tab no longer moves the line to the top.** After a handover the dock
  stays and mirrors the shell's own line: the screen rows from the live
  prompt's first row down to the cursor's, or to the last row written
  below it (a completion list, PSReadLine's search line), drawn at the
  bottom on `block_header` with the grid's cursor moved along; the rows
  they came from are blank. Only after a handover (`Dock::handover`), not
  a submit, and only while the view is at the bottom; the next prompt or
  the command's `C` gives the grid back. Test:
  `a_handover_keeps_the_shell_line_at_the_bottom`.
- **Shift+Enter in a running command** goes as Alt+Enter (`ESC CR`):
  the key record's Shift is lost on ConPTY's way to an app's VT input, so
  CLI agents (Claude Code) saw a plain Enter; they read Alt+Enter as a new
  line. Only while a command runs (`C` without `D`) on the primary
  screen; at the prompt PSReadLine keeps its `AddLine`, and full-screen
  apps get the key as is.
  That stays the fallback for apps without the kitty keyboard protocol
  (next item); for one with it, Shift+Enter is `CSI 13;2u`.
- **Kitty keyboard protocol** (https://sw.kovidgoyal.net/kitty/keyboard-protocol/).
  `brizna-term` keeps the flags an app sets (`CSI > n u` push, `CSI < n u`
  pop, `CSI = n ; m u` set), one stack per screen as Ghostty does (a ring
  of 8; a fresh alternate screen starts with none; RIS clears both), and
  answers the query `CSI ? u` with them. A command's `D` mark drops the
  primary screen's flags, so an app that dies without popping them does
  not leave the shell's keys encoded (Ctrl+C would no longer be ^C).
  `kitty.rs` encodes keys for them, all five enhancements: disambiguate
  (Esc, Ctrl/Alt+key, modified Enter/Tab/Backspace as `CSI u`; the
  keypad's non-typing keys by their own numbers), event types (repeat
  `:2`, release `:3`), alternate keys (the shifted key with Shift held,
  the US key at the same place when it differs), all keys as escape
  codes (typing keys and modifiers too) and associated text. ConPTY
  passes the bytes untouched to an app reading VT input, mixed with
  win32-input-mode records (checked with node in raw mode); the keys an
  app leaves legacy (typing, plain Enter, releases it did not ask for)
  still go as records. Two choices where the spec leaves room: lock bits
  (CapsLock, NumLock) only under "all keys", since below it NumLock, on
  by default on Windows, would make every plain arrow `CSI 1;129A`; and
  the keypad's Enter keeps its legacy byte when plain, like Enter. Claude
  Code sets 5 (disambiguate, alternate keys): checked live on 2.1 in a
  ConPTY, fed by the encoder, Shift+Enter adds a line, Ctrl+C clears the
  input, Ctrl+A / Ctrl+E / Alt+B move as in readline, Esc twice clears.
- **Paste with an image on the clipboard** (a screenshot: Print Screen,
  Win+Shift+S) sends Alt+V (`ESC v`) to a running or full-screen app:
  Claude Code's image paste key on Windows (Ctrl+V only in WSL), after
  which it reads the clipboard itself. Text on the clipboard still wins;
  at the prompt an image pastes nothing.
- **A dropped file pastes its path** into the focused pane (the editor
  while it is active): quoted when it has a space or a char a shell takes,
  followed by a space; in wsl as `/mnt/<drive>/…` (a
  `\\wsl.localhost\<distro>\` path as the distro's own).

2026-12-04, from use with pwsh:

- **The shell's lines stack up from the dock** (`[editor] anchor =
  "bottom"`, the default; `"top"` as before). At Enter the line used to
  jump from the dock to the shell's cursor row near the top of an empty
  pane. A bottom-anchored view (`Term::anchor_view`, `term/view.rs`) now
  draws the primary screen's empty bottom rows above its first row, so the
  last line sits on the dock and new ones push the blocks up, as a chat
  stacks messages; the shell's echo shows where the dock was. The view
  reads `[scrollback][blank rows][screen]`, as long as before, and a
  cleared screen stays blank above the prompt. The rows a multi-line
  buffer adds to the dock are kept free, so it pushes the lines up instead
  of covering them; once the screen is full they lift it (`[scrollback]
  [screen][blank rows]`, its first rows reached by scrolling back,
  `Term::scroll_range`). Every row ↔ line conversion goes through
  `ViewMap`. Off with mouse reporting (reports carry screen rows), before
  the first prompt and on the alternate screen. A one-row margin above
  the dock was tried and dropped: one gap of a whole row, only there, read
  as a blank line of output; spacing inside every card is
  [milestone 13](m13-block-padding.md). Tests: `term::view::tests`,
  `an_anchored_view_stacks_the_output_on_the_dock`,
  `cards_follow_a_bottom_anchored_view`.

2026-12-26, from use with pwsh:

- **Keys typed before the prompt.** Until `B` arrives keys go to the shell
  (a profile or a running program may read them), so a key typed while the
  shell starts landed in its own line and the rest in the editor. The dock
  hid the first, Backspace could not reach it and a submit ran both:
  `claudep` typed again after erasing it ran as `cclaudep`. Now, once keys
  went to the shell (`Dock::ahead`) and its line has text at the editor's
  prompt (`Term::shell_line_has_text`, between `B` and the cursor), the
  editor hands its buffer over as Tab does: it goes after that text, in the
  order typed, and the dock mirrors the shell's line until the next prompt.
  Holding the keys back for the editor instead would hang a profile that
  asks for something. Tests: `text_in_the_shell_line`,
  `keys_typed_before_the_prompt_take_the_line_to_the_shell`,
  `live_pwsh_typed_ahead`, `live_windows_powershell_typed_ahead`.
