# Phase 3, milestone 3 — Semantic prompts and cwd

[Phase 3](README.md) · Done 2026-11-25

## Goal

OSC 133 (semantic prompts), OSC 7 and OSC 9;9 (working directory) in
`brizna-term`, with a `BlockList` built from the marks. Done when:
byte-level tests (per the `vt-sequence` skill) cover every mark, the exit
code, a block across the screen and the scrollback, cold pages, reflow,
eviction, ED 3 and RIS; `--scenario blocks` gives < 64 B per block and its
memory back after `clear`; idle and `--scenario scrollback` unchanged.

## Design

Changed from the proposal while building it:

- **No mark bits on the lines.** The proposal stored the marks in `Row`
  and in spare bits of the scrollback's segment headers and rebuilt the
  list from them after a reflow. But the bits carry neither the exit code,
  the timing nor the column, so the entries have to be renumbered anyway,
  and a prompt redrawn on another row would leave a stray bit behind. The
  blocks keep absolute positions instead, and a resize follows them the way
  it already follows the cursor (below). Nothing is stored per line.
- **Growth by an eighth.** A doubling `VecDeque` holds 10k blocks of 48 B in
  room for 16 384: 786 KB, 78.6 B per block, over the budget.
- **The cwd is capped at 1 KiB, not 4 KiB:** that is `vte`'s OSC buffer.

### Sequences (`term/prompts.rs`, `term/cwd.rs`)

FinalTerm / iTerm2 / VS Code semantics (xterm has none):

- `OSC 133 ; A` prompt start, `; B` input start, `; C` output start
  (command executed), `; D [; <exit>]` command finished. Extra `key=value`
  parameters (`aid=`, `k=`, `cl=`) are ignored, and so are other kinds
  (`P`, `L`, `E`). The exit code is the first parameter after `D` that is a
  number; a missing one is unknown, not 0, and values past `i32` (an
  NTSTATUS such as `3221225477`) wrap into it.
- A mark is taken at the cursor, `top_line + row` and the column, plus one
  with a wrap pending (so it can be `cols`). Marks on the alternate screen
  are ignored. A mark damages its row; `D` also the prompt's (the card
  header in milestone 5).
- `started` and `duration_ms` come from an `Instant` taken when the `Term`
  is created, read on the reader thread when `C` and `D` arrive.
- `OSC 7 ; file://<host>/<path>`: percent-decoded (a `%` without two hex
  digits stays, invalid UTF-8 becomes U+FFFD). A host that is this machine
  (empty, `localhost` or `COMPUTERNAME`) with a path starting with a drive
  (`/C:` or `/C:/…`) gives a Windows path, `C:\…`, with no host. Anything
  else keeps the path as reported, as POSIX with its host: WSL reports the
  distro's hostname, by default the Windows one, with a POSIX path, so the
  drive letter decides, not the host.
- `OSC 9 ; 9 ; "<path>"`: a Windows path, quotes optional. Other OSC 9
  commands (ConEmu's progress) are ignored.
- A `;` inside a path splits it into parameters; they are joined back.
  `vte` keeps an OSC in a 1 KiB buffer and cuts it silently: parameters
  that fill it are taken as cut and the sequence is ignored, so the cwd is
  never a truncated path.
- `Cwd { path, host, kind: Windows | Posix }` reuses its strings: shells
  report the directory at every prompt, and only a change is an event. RIS
  keeps it (the shell is still in that directory).

### `BlockList` (`blocks.rs`)

- `Block`, 48 B (asserted at compile time): the prompt's absolute line
  (`u64`), the lines from it to `B`, `C` and `D` (`u32`, `MAX` until they
  arrive), the four columns (`u16`), the exit code, `started` and
  `duration_ms` (ms, `u32`), and flags (exit known, timed). Accessors give
  `LinePos { line: u64, col: u16 }` and `Option`s.
- A `VecDeque<Block>`, oldest first, in absolute lines as in `Selection`.
  Marks out of order are tolerated: `A` while a command runs closes it with
  an unknown exit; `A` before `C` (a prompt redrawn by PSReadLine) replaces
  the open block; `B` or `C` without an open block opens one at the same
  position; `C` without `B` takes `B = C`; `D` without `C` gives an empty
  output; `D` with nothing open is ignored.
- The positions stay sorted, which the resize needs: a block's marks never
  go back (one before the previous mark is moved up to it), and a prompt
  that starts above existing blocks (the screen cleared and the cursor
  home, as bash's Ctrl+L does without ED 3) drops the blocks at or below it
  and cuts the one it lands in.
- Rows evicted from the scrollback (output or a lower cap) drop the
  finished blocks that ended above the first line; a running block stays
  wherever it started. ED 3 and RIS clear the list and free it; ED 2 does
  not.
- Grows by `max(capacity / 8, 16)` instead of doubling, shrinks to twice
  its length below a quarter of its capacity.
- `Term::blocks`, `Term::at_prompt` (the open block before `C`, `None` on
  the alternate screen), `Term::cwd` and `Term::take_block_event`
  (`BlockEvents`: opened, finished, dropped, cwd changed).

### Resize: following the marks

A resize lays the rows out again, so absolute lines no longer hold. Every
mark is listed as a `Spot` (`reflow.rs`) and followed through the relayout:

1. `Scrollback::set_width_following` maps the scrollback spots in the pass
   that recounts the rows, from the old segment headers: row and column to
   a content offset at the old width, back to row and column at the new one.
   A cold page without wide chars is mapped from its headers alone; pages
   with wide chars were decoded for the recount already. Rows the narrowing
   evicts make their spots `Gone`.
2. `pop_wrapped_tail` turns the spots in the line going back to the screen
   into offsets of it.
3. `rewrap` follows the screen spots like the cursor: to a logical line and
   an offset, then to a row of the new layout, the overflow included.
4. Once the overflow is pushed, the spots become absolute lines again
   (`BlockList::remap`); an evicted mark moves to the block's first live
   one, and a block with none left is dropped.

Row-only resizes go the same way: popping a wrapped tail renumbers rows
even at the same width. A mark past the content of its row (`B` after the
prompt's trailing space, which is not stored) is clamped like the cursor,
so it stays with the cursor rather than at its old column.

Accepted limitation, as for the selection: `CSI L`, `CSI M` and scroll
regions that do not start at row 0 move text without moving the absolute
lines.

## Results

Release build, Intel UHD (low-power adapter), 1400×800 logical window
(132×37 cells). Commits `c779246`, `0ecb505`, `0bc628a`, `6e70215`,
`8a07dfc`.

| Done when | Result |
|---|---|
| Byte-level tests: every mark, exit code | **Pass**: `term/prompts.rs` (13): the four marks and their positions and text, ST terminators and `key=value` parameters, eight exit-code forms (`D;0`, `D;1`, `D;-1`, `D`, `D;`, `D;x`, `D;aid=7;2`, `D;3221225477`), other kinds ignored, a mark at a pending wrap, damage, duration, events |
| A block across the screen and the scrollback, cold pages | **Pass**: a block from the scrollback onto a 3-row screen; 300 blocks read back from cold pages |
| Reflow | **Pass** (6): narrowing to 3 columns and back (every mark on its text, then the same columns and gaps), 300 blocks in cold pages at 5 and 40 columns, a wide char moving the input to the next row, a line popped back onto the screen, row-only resizes, blocks evicted by narrowing. With the remap disabled 5 of the 6 fail (row-only resizes passed before it too) |
| Eviction, ED 3, RIS | **Pass**: evicted blocks dropped and a running one kept, a lower cap, ED 3 and RIS clearing (heap back to 0), ED 2 not; marks on the alternate screen ignored |
| `BlockList` | **Pass**, `blocks.rs` (15): 48 B, marks out of order, positions sorted, a prompt above blocks cutting them, eviction, growth ≤ 1.13 × 48 B and shrinking, `remap` |
| cwd | **Pass**, `term/cwd.rs` (7): local drives to Windows paths, WSL and remote hosts as reported, percent-decoding, invalid URIs, a URI cut at 1 KiB ignored (1023 bytes accepted), OSC 9;9 with and without quotes, events only on a change. `reflow.rs` (2): offset and position mapping, `rewrap` with spots |
| `--scenario blocks` < 64 B per block, memory back after `clear` | **Pass**: **+39.7 to +56.5 B** per block over the output alone in four runs (+0.8 B before this milestone); `bench:blocks` **10000 blocks, 527 184 B (52.7 B per block)**; 0.2–0.3 MB above idle after `clear`; 89 966 lines in both runs, ingest 1.1 s (1.2 s before) |
| Idle unchanged | **Pass**: **9.3 MB** in every run (9.3 at milestone 2) |
| `--scenario scrollback` unchanged | **Pass**: **+9.4 MB**, 88.8 B/line, 0.5–0.6 MB above idle after `clear` (+9.4 MB at milestone 2) |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets` | **Pass**, 161 tests in `brizna-term` (43 new), clippy clean |

The private delta per block moves between runs because it is a whole
process minus another sample; `bench:blocks`, the list's own capacity, is
the stable number. 10 983 slots for 10 000 blocks is the growth by an
eighth working.

The first frame was over 150 ms on the first run after each release build
(157, 187, 178 ms) and in one `blocks` run (153 ms), and 113–140 ms in
every repeat right after (nine runs). Nothing on the startup path changed
beyond an empty `BlockList` and reading `COMPUTERNAME`; the pattern points
at the cold start of a freshly linked exe, not looked into further.

Not run here: a live session with a real shell. The marks come from
`bench-shell` and the byte-level tests; [milestone 4](m04-shell-integration.md)
injects the integration into pwsh, bash and zsh, and its checklist covers
them live.
