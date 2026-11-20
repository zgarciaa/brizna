# Phase 1, milestone 5 — Reflow

[Phase 1](README.md) · Done 2026-11-18

## Goal

Reflow on resize.

## Design

- **Scrollback:** `set_width` recounts every segment's rows; no cell is
  copied. Rows past the cap after narrowing are evicted.
- **Primary screen:** its logical lines are collected (pads dropped) and laid
  out again, together with the scrollback segment that its first row
  continues (popped back with ids reinterned in the terminal's tables, no GC
  meanwhile). The cursor becomes a (line, offset) pair and is placed again;
  right after a full row it becomes a pending wrap. Rows leave from the top
  only as needed to keep the cursor visible, the rest is cut at the bottom or
  padded; growing never pulls history back (ConPTY keeps its content at the
  top too). While the alt screen is active the primary follows its saved
  cursor.
- The alt screen is cut or padded, not rewrapped (like Alacritty / Windows
  Terminal).
- `display_offset` stays on the same scrollback row (an anchor on the cell
  that starts it, found again after the recount).
- Erasing the primary's first row from column 0, or inserting/deleting lines
  at the top, ends the newest scrollback line, so unrelated text never joins
  it.
- Checked live with pwsh: long output and a long PSReadLine input survive
  narrow/wide/narrow resizes with no double wrap (ConPTY's repaint agrees
  with the own reflow).

## Results

Reflow on resize (milestone 5, 2026-11-18): same scenario, **51.0 MB**
(493 B/line), 3.3 MB above idle after `clear`; the layout change costs no
memory. Idle: 9.0 MB private. A randomized test rewraps 80 lines with wide
chars through 8 resizes and checks every row against a fresh greedy layout.
First frame measured 200–250 ms on this run, but the milestone 4 build
measures the same today (D3D11 device ~200 ms), so it is the machine state,
not this change.
