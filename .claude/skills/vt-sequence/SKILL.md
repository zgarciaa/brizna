---
name: vt-sequence
description: Add or fix support for a VT/ANSI escape sequence (CSI, ESC, OSC, DEC private mode, SGR) in the `brizna-term` crate, with byte-level tests. Use when a program renders wrong in brizna, when asked to support a sequence, or when touching `crates/term/src/term.rs`.
---

# vt-sequence

## Where things live

- `crates/term/src/term.rs`: `impl vte::Perform for State`
  - `print` (text, wide chars, autowrap), `execute` (C0 controls)
  - `csi_dispatch`: match on `action`, with `intermediates` (`b"?"` = DEC
    private, `b" "`, `b">"`, `b"!"`), args through `arg(i, default)`
  - `set_private_mode` / `set_mode` for `CSI ? Pm h/l` and `CSI Pm h/l`
  - `sgr` + `ext_color` for `CSI ... m`
  - `esc_dispatch`, `osc_dispatch` (OSC 0/2 title, 7, 9;9, 133)
- `crates/term/src/grid.rs`: `Screen`, `Row`, damage (`mark`, `mark_range`)
- `crates/term/src/scrollback.rs`: paged scrollback of logical lines (hot
  and compressed cold pages, `end_line`)
- `crates/term/src/reflow.rs`: row layout and rewrap on resize; `Spot`
  follows positions (block marks) through a relayout
- `crates/term/src/blocks.rs`: `BlockList` of OSC 133 command blocks in
  absolute lines; `crates/term/src/term/prompts.rs`: OSC 133 into it, and
  the block remap on resize; `crates/term/src/term/cwd.rs`: OSC 7 and
  OSC 9;9 working directory. Anything that moves rows (eviction, clears,
  resize) must keep the blocks in step: see
  `docs/phase-3/m03-semantic-prompts.md`
- `crates/term/src/grapheme.rs`, `style.rs`, `tables.rs`: grapheme clusters,
  styles and the screens' tables (mark-and-sweep GC)
- `crates/term/src/osc52.rs`: OSC 52 is cut out of the byte stream before
  `vte` (its OSC buffer is 1 KiB); `osc_dispatch` never sees it
- `crates/term/src/term/selection.rs`: selection in absolute line coordinates
- Replies to the host (DSR, DA, ...) go into `State::responses`; the app
  drains them with `Term::take_responses` and writes them to the PTY.
- Mouse and input modes are only tracked here (`Modes`); their encoders live
  in `brizna-app` (`mouse.rs`, `win32key.rs`, `input.rs`).
- Design notes for all of this: `docs/phase-1/` (one file per milestone).

## Steps

1. Look the sequence up in xterm's ctlseqs
   (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html). For ambiguous
   edge cases check Alacritty (`alacritty_terminal/src/term/mod.rs`) or
   Ghostty, and note in a comment which behavior was followed.
2. Write the test first in the `tests` module of `term.rs`: feed raw bytes
   with `t.advance(b"...")` and assert on `row_text`, `t.cursor()`, styles or
   `take_responses`. Cover the default-parameter case (`0` == default).
3. Implement it. Rules:
   - Mark damage for every row you change (`scr.mark(row)` / `mark_range`).
   - Clamp to the grid; never index past `cols`/`lines`.
   - Use `fix_wide_edges` before overwriting cells, so wide chars are never
     left half-written.
   - Erases fill with `self.blank()` (BCE: keeps the current background).
   - If it erases the primary screen's first row from column 0, or moves
     lines at the top, call `break_scrollback_link()` so later output does
     not join the newest scrollback line.
   - If it replaces screen content wholesale (like ED 2/3, RIS or a screen
     switch), call `drop_selection()`.
   - No allocations on hot paths (`print`, `execute`, `csi_dispatch`).
4. `cargo test -p brizna-term`.
5. If the sequence affects ConPTY interaction (input modes, DSR/DA, resize),
   also try it live: `cargo run`, then run a program that emits it (pwsh or
   WSL `printf '\e[...'`).
6. Commit as `feat(term): support <SEQ NAME> (<bytes>)` or
   `fix(term): <behavior>`.
