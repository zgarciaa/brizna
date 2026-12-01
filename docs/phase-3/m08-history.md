# Phase 3, milestone 8 — Command history

[Phase 3](README.md) · Done 2026-12-01

## Goal

History for the editor: commands submitted in any pane, persisted across
sessions, walked with Up / Down filtered by what is already typed. Done
when: the history tests pass; 10k entries load in < 20 ms and take < 1 MB;
nothing is read before the first Up; a second brizna process appending at
the same time loses no entry; idle unchanged.

## Design

Changed from the proposal while building it:

- **The rewrite locks the file.** A temporary file and a rename alone would
  lose an entry another process appended between the rewrite's read and
  its rename. The rewriting process opens the file without write sharing
  (`FILE_SHARE_READ | FILE_SHARE_DELETE`), reads it, writes the temporary
  file and renames it over the one it holds; an append that meets the
  sharing violation retries every millisecond for up to 200 ms. A rewrite
  that finds the file in use (an append in progress) is skipped until the
  next append.
- **When to rewrite:** after each append, from the file's length, and from
  the records counted at the last load plus this process's appends since
  (other processes' appends are not counted, so a file of many short
  entries is rewritten at the next load at the latest). The rewrite also
  drops duplicates, keeping each at its newest position.
- **Commands over 64 KiB are not recorded.** A pasted script is not a
  command to recall, and one near the 1 MiB cap would push every other
  entry out.
- **The walk:**
  - An entry equal to the typed text is skipped (showing it would change
    nothing); Down with no walk going does nothing.
  - The whole walk is one undo step (`Editor::recall`): each step amends
    the walk's recall, so Ctrl+Z after walking gives the typed text back;
    getting back to the typed text with Down leaves no step behind.
  - A walk ends when the editor's text changes (its `revision`). When the
    history changes under it (a command recorded in another pane, a
    reload) it keeps its prefix and the next Up starts from the newest.
  - The walk's logic is pure (`history::walk_step`, `walk_escape`), so the
    tests drive it with a real editor and a history file.
- **`BRIZNA_HISTORY`** overrides the path. `xtask` sets it inside the
  scenario's directory for every launch with its own `APPDATA`, so no
  benchmark or screenshot writes the user's history.
- **Measurement:** `bench:history [load]` reports whether it is loaded, its
  entries and heap bytes and the last load's time (`load` loads it as the
  first Up would); `cargo xtask mem-bench --scenario history` writes 10k
  entries and checks the done-when numbers with it.

As proposed:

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
  and loaded again on the next Up. It grows by an eighth at a time, not by
  doubling.
- Tests: escaping round trip; prefix walk with duplicates, past both ends,
  restoring the typed text; the cap; two writers appending to one file.

## Results

2026-12-01: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 %.

| Done when | Result |
|---|---|
| The history tests pass | **Pass** (8 in `history.rs`, 1 in `editor.rs`): escaping round trip (backslashes, line breaks, a literal `\n`, CJK and emoji; a hand-edited file with CRLF and an unknown escape); duplicates at their newest position on load and on submit; the prefix walk newest first, past both ends; the walk in an editor: Down with no walk, Up through duplicates, past the oldest, Down back to the typed text, Esc, one undo step, an edit starting a new walk with the new prefix, a command recorded meanwhile; the cap on load, on submit and in the file (rewritten at the cap plus a quarter, newest kept); blank, leading-space and over-64 KiB commands not recorded; nothing read before the first load, and read again after an unload; the walk as one undo step (`editor.rs`) |
| 10k entries load in < 20 ms | **Pass**: **1.9 ms** and 3.0 ms in two runs of `--scenario history` (10k entries, 0.37 MB of text, one in fifty multi-line) |
| … and take < 1 MB | **Pass**: **+0.46 MB** and +0.50 MB Private Bytes over idle; 0.42 MB of heap by its own accounting |
| Nothing is read before the first Up | **Pass**: `bench:history` at idle reports `loaded=0` (and unit test) |
| A second process appending at the same time loses no entry | **Pass** by unit test: two writers with their own handles append 600 entries each to one file while rewriting it past a cap of 200; no record is torn, and what each writer has left is a gapless run of its newest entries |
| Dropped when every window is minimized | **Pass**: `loaded=0` after the minimize |
| Idle unchanged | **Pass**: **9.3 MB** with pwsh (milestone 7: 9.5 MB) |

Other scenarios with this build, **Pass**: `tabs` 0.24 MB per tab, 0.21 MB
per pane, `pty-*` threads 2 / 18 / 2. First frame 118 ms at idle; the
scenarios with `bench-shell` take 143–193 ms, as `fallback` (unchanged by
this milestone) does on this machine today: the spread is in the GPU
device's creation (`renderer ready` 105–150 ms). `cargo test --workspace`
(328 tests, 3 live ones ignored) and `cargo clippy --workspace
--all-targets` clean.

Not checked by hand: Up / Down in a live pane (the walk runs through
`history::walk_step`, tested with a real editor; the key handling around
it is the milestone 7 path), and two real brizna processes submitting at
once (the unit test uses two handles in one process, which the file system
treats the same).
