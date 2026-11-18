---
name: vt-sequence
description: Add or fix support for a VT/ANSI escape sequence (CSI, ESC, OSC, DEC private mode, SGR) in wispterm's `wisp-term` crate, with byte-level tests. Use when a program renders wrong in wisp, when asked to support a sequence, or when touching `crates/term/src/term.rs`.
---

# vt-sequence

## Where things live

- `crates/term/src/term.rs`: `impl vte::Perform for State`
  - `print` (text, wide chars, autowrap), `execute` (C0 controls)
  - `csi_dispatch`: match on `action`, with `intermediates` (`b"?"` = DEC
    private, `b" "`, `b">"`, `b"!"`), args through `arg(i, default)`
  - `set_private_mode` / `set_mode` for `CSI ? Pm h/l` and `CSI Pm h/l`
  - `sgr` + `ext_color` for `CSI ... m`
  - `esc_dispatch`, `osc_dispatch`
- `crates/term/src/grid.rs`: `Screen`, `Row`, `Scrollback`
- Replies to the host (DSR, DA, ...) go into `State::responses`; the app
  drains them with `Term::take_responses` and writes them to the PTY.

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
   - No allocations on hot paths (`print`, `execute`, `csi_dispatch`).
4. `cargo test -p wisp-term`.
5. If the sequence affects ConPTY interaction (input modes, DSR/DA, resize),
   also try it live: `cargo run`, then run a program that emits it (pwsh or
   WSL `printf '\e[...'`).
6. Commit as `feat(term): support <SEQ NAME> (<bytes>)` or
   `fix(term): <behavior>`.
