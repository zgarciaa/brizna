# Phase 3, milestone 3 — Semantic prompts and cwd

[Phase 3](README.md) · Proposed

## Goal

OSC 133 (semantic prompts), OSC 7 and OSC 9;9 (working directory) in
`brizna-term`, with the marks stored on the lines and a `BlockList` built
from them. Done when: byte-level tests (per the `vt-sequence` skill) cover
every mark, the exit code, a block across the screen and the scrollback,
cold pages, reflow, eviction, ED 3 and RIS; `--scenario blocks` gives
< 64 B per block and its memory back after `clear`; idle and
`--scenario scrollback` unchanged.

## Design

Today `osc_dispatch` (`crates/term/src/term.rs`) handles OSC 0/2 only and
ignores the rest; its "Phase 3" comment goes.

- Sequences (FinalTerm / iTerm2 / VS Code semantics, xterm has none):
  - `OSC 133 ; A` prompt start, `; B` input start (end of the prompt),
    `; C` output start (command executed), `; D [; <exit>]` command
    finished. Extra `key=value` parameters (`aid=`, `k=`, `cl=`) are
    accepted and ignored. A missing exit code is "unknown", not 0.
  - `OSC 7 ; file://<host>/<path>`: percent-decoded; a host other than
    empty, `localhost` or this machine's name keeps the path as reported
    (WSL reports the distro's hostname with a POSIX path). The cwd is kept
    as a `String` with its kind (`Windows` / `Posix { host }`), capped at
    4 KiB.
  - `OSC 9 ; 9 ; "<path>"`: Windows Terminal's cwd sequence (what pwsh
    users already have in their prompt), same result as OSC 7.
- Marks live on the line where they happen, so they follow the line
  wherever it goes (screen, hot or cold scrollback, reflow):
  - On the screen: a `mark: u8` next to `wrapped` in `Row`
    (`crates/term/src/grid.rs`), with bits `PROMPT`, `INPUT`, `OUTPUT`,
    `END`, and the column where each mark happened kept in the `BlockList`
    entry (a prompt may start mid-row after output without a newline).
  - In the scrollback: in the segment header's spare bits (`Seg` in
    `crates/term/src/scrollback.rs` uses bits 0–47, 62 and 63; the marks
    take 48–51). Compression keeps the header, so cold pages carry them for
    free.
  - Only the first segment of a logical line carries marks; reflow
    (Phase 1, [milestone 5](../phase-1/m05-reflow.md)) moves logical lines,
    not rows, so a mark never lands on a continuation row.
- `BlockList` (`crates/term/src/blocks.rs`): a `VecDeque<Block>` in
  absolute line coordinates, like `Selection` (`top_line` counts the rows
  pushed into the scrollback):
  `Block { prompt: LinePos, input: LinePos, output: LinePos, end: LinePos,
  exit: Option<i32>, started: u32, duration_ms: u32 }`, where `LinePos` is
  an absolute line plus a column (`u64` + `u16`), 48 B in all; `started` is
  milliseconds since the `Term` was created, set from the reader thread's
  clock when C arrives.
  - A mark out of order is tolerated: A without D closes the previous
    block with an unknown exit; C without B takes B = C; D without C
    gives an empty output. Repeated A (a prompt redrawn by PSReadLine on
    resize) updates the open block instead of opening another.
  - Evicting lines drops the blocks whose `end` is above the oldest line;
    ED 3 and RIS clear the list; the alternate screen has no blocks (marks
    there are ignored).
  - Reflow renumbers lines. After a column change the list is rebuilt from
    the marks: the scrollback's `set_width` already walks every segment
    header to recount rows, so it reports the new first row of each marked
    line in the same pass (no cold page decoded). Row-only resizes keep the
    list as it is.
- Accessors, all cheap enough to call under the UI's short lock:
  `Term::blocks() -> &BlockList`, `Term::at_prompt() -> Option<PromptInfo>`
  (the open block's A and B positions while no C has arrived),
  `Term::cwd() -> Option<&Cwd>`, `Term::take_block_event()` for the UI's
  damage (a block opened, finished or dropped).
- Damage: a mark damages its row; a finished block damages its card's
  rows (milestone 5 draws them).
- Memory: 48 B per block, nothing per line (the mark bits were free); the
  `VecDeque` shrinks when it drops below a quarter of its capacity, like
  the style tables.

## Results

_Pending._
