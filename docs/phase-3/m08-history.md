# Phase 3, milestone 8 — Command history

[Phase 3](README.md) · Proposed

## Goal

History for the editor: commands submitted in any pane, persisted across
sessions, walked with Up / Down filtered by what is already typed. Done
when: the history tests pass; 10k entries load in < 20 ms and take < 1 MB;
nothing is read before the first Up; a second brizna process appending at
the same time loses no entry; idle unchanged.

## Design

- File: `%LOCALAPPDATA%\brizna\history`, UTF-8, one entry per record. An
  entry is the command with `\n` escaped as `\\n` (and `\\` as `\\\\`),
  followed by `\n`. Capped at 10 000 entries or 1 MiB, whichever comes
  first.
- Loaded on the first Up in any pane of the process (not at startup): read
  once into one `String` holding all entries back to back plus a
  `Vec<u32>` of their end offsets; duplicates are kept only at their newest
  position. Shared by all windows and panes of the process.
- Submit appends the entry to memory and to the file (`FILE_APPEND_DATA`,
  one `WriteFile` per entry, so two processes appending interleave whole
  entries). Commands starting with a space are not recorded (as bash's
  `ignorespace`). When the file passes its cap by a quarter it is
  rewritten without the oldest entries (temporary file + rename).
- Up at the buffer's first line: the newest entry that starts with the
  text typed before the walk began (the prefix); Up again goes older,
  Down newer, and past the newest it gives the typed text back. Any edit
  ends the walk; Esc restores the typed text.
- Ctrl+R stays the shell's (handover, [milestone 7](m07-input-editor.md)):
  its reverse search runs over the shell's own history. The two histories
  are not merged in this phase.
- Memory: the entries' text plus 4 B each; 10k typical commands (~40 B)
  are ~0.45 MB. Kept while a window is visible (history is used again
  soon); dropped when every window is minimized, with the rest of the
  minimized path (Phase 2, [milestone 3](../phase-2/m03-minimized.md)),
  and loaded again on the next Up.
- Tests: escaping round trip; prefix walk with duplicates, past both ends,
  restoring the typed text; the cap; two writers appending to one file.

## Results

_Pending._
