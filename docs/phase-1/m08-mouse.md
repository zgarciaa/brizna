# Phase 1, milestone 8 — Mouse reporting

[Phase 1](README.md) · Done 2026-11-18

## Goal

Mouse reporting.

## Design

- Modes 1000/1002/1003, X10 and SGR (1006) encodings, wheel as buttons 64/65
  while a mouse mode is on; Shift forces local selection. Without a mouse
  mode, the wheel keeps scrolling the scrollback (alternate scroll on the alt
  screen).
- `brizna-term` only tracks the modes (`Modes::mouse`, `sgr_mouse`); setting
  one tracking mode replaces the other, resetting any of them turns
  reporting off (xterm). The encoder lives in `brizna-app` (`mouse.rs`).
- Buttons: left 0, middle 1, right 2, motion +32 (3 + 32 with no button),
  Shift 4 / Alt 8 / Ctrl 16. X10 releases are button 3; SGR keeps the button
  and ends with `m`. 1000 reports presses and releases, 1002 adds motion
  while a reported button is held, 1003 all motion; motion is reported once
  per cell. A drag reports the lowest held button (xterm).
- A press goes to the application unless Shift is held; its drags and
  release follow it there whatever the modifiers are by then, and it clears
  a local selection. Right click pastes and middle click does nothing only
  when no mouse mode is on (or with Shift). Positions are view cells,
  clamped to the grid while a drag leaves the window.
- Wheel: one report per notch (Windows Terminal, Alacritty); scroll is
  accumulated in lines so touchpad fractions add up (3 lines per notch
  locally). Shift + wheel scrolls locally.
- X10 sends a coordinate as one byte, `33 + n`; from n = 95 on that byte is
  ≥ 0x80 and would not survive ConPTY's UTF-8 input decoding, so such events
  are dropped (Windows Terminal does the same). 1005 (UTF-8) and 1015
  (urxvt) are not supported; programs use SGR.
- ConPTY passes `CSI ? 1000/1002/1003/1006 h` through to the terminal and
  the reports back to WSL programs unchanged (checked with a probe on the
  `brizna-pty` crate).

## Results

Mouse reporting (milestone 8, 2026-11-18): idle 9.1 MB private (28.5 MB
WS); `--scenario scrollback` +11.5 MB over idle (88.8 B/line, 99 964 lines),
2.8 MB above idle after `clear`: unchanged. First frame 153 ms on the idle
run and 130 ms on the scrollback run (machine state, as in milestones 5–7).
Checked live against the debug build with a WSL shell that sets the modes
and logs the bytes it reads (mouse window messages posted to the window,
Shift through `keybd_event`): with 1002 + 1006 a press, a drag across cells,
the release, wheel up/down, right and middle clicks arrive as
`CSI < b ; x ; y M/m` with the expected cells, and Shift + drag stays a local
selection; 1000 alone gives X10 bytes (`CSI M SP $ $`, release `#`); 1003
reports motion with no button as 35 once per cell, nothing while Shift is
held, and Shift + wheel scrolls locally.
