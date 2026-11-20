# Phase 1, milestone 7 — Selection and clipboard

[Phase 1](README.md) · Done 2026-11-18

## Goal

Selection, selection rendering, copy/paste, OSC 52.

## Design

- `Selection { anchor, head, kind: Simple | Word | Line | Block }` in
  `brizna-term` (`term/selection.rs`), in absolute line coordinates so it
  survives scrolling: `top_line` counts the rows pushed into the
  scrollback, scrollback row `i` is line `top_line - len + i` and screen
  row `r` is `top_line + r`. Dropped when its first line is evicted, when
  the active screen changes, on resize (rows are laid out again), on
  ED 2/3 and on RIS.
- Endpoints carry the cell half under the pointer (`Side`): a simple
  selection takes a cell once the pointer crosses its middle, so a click
  without a drag selects nothing. Wide chars are never cut. The selected
  cells are resolved once per change (word/line bounds need the cells);
  drawing only maps the range to the view (`SelectionView`).
- Word chars: everything but blanks and ``,;│`|"'()[]{}<>`` (`:`, `\`,
  `/`, `.`, `-` are word chars so Windows paths and URLs select whole); a
  separator selects only itself. Words and lines follow soft wraps (and the
  pad of a wrapped wide char).
- Click + drag, double click (word), triple click (line), Alt + drag (block),
  Shift + click extends; auto-scroll when dragging outside the window (one
  step every 40 ms, up to 8 lines by distance, via `ControlFlow::WaitUntil`).
- Drawing: any selection change damages the whole view, and so does a push
  into the scrollback while a selection exists, so only redrawn rows can
  change highlight. The selection color is blended over each cell's
  background on the CPU (`Rgba::over`), no extra GPU pass.
- Copied text joins soft-wrapped lines, trims trailing blanks, expands
  graphemes and uses `\r\n` between lines.
- Keys (Windows Terminal style): Ctrl+Shift+C / Ctrl+Shift+V always; Ctrl+C
  copies when there is a selection (otherwise sends `^C`); Ctrl+V pastes;
  right click pastes. Copying clears the selection, so does typing; a bare
  modifier no longer scrolls the view to the bottom.
- Paste: bracketed paste when enabled (embedded `ESC[201~` filtered out on
  the output, so a marker split around another one is caught too),
  `\r\n` and `\n` → `\r`.
- Win32 clipboard (`CF_UNICODETEXT`) in `brizna-app`, retrying
  `OpenClipboard` briefly when another process holds it.
- OSC 52: `vte` without `std` keeps OSC strings in a fixed 1 KiB buffer and
  cuts longer ones silently (with `std` the buffer grows without bound and
  keeps its capacity), so `ESC ] 52 ;` is taken out of the byte stream in
  front of the parser (`osc52.rs`). The payload is base64-decoded as it
  streams (own decoder, 1 MiB cap) and the buffer is handed out or freed
  when the sequence ends; a CAN sent to `vte` replaces the swallowed ESC so
  it leaves any string it was in. `Term::take_clipboard_write()` gives the
  newest write; the UI applies it while drawing. Reads (`?`), invalid
  base64 and empty payloads are ignored; `Pc` is ignored (one clipboard).

## Results

Selection, copy/paste and OSC 52 (milestone 7, 2026-11-18): idle
9.1 MB private (28.5 MB WS); `--scenario scrollback` +11.4 MB over idle
(88.8 B/line, 99 964 lines), 2.8 MB above idle after `clear`: unchanged,
the selection costs nothing while unused. First frame 157–158 ms, the same
machine state as milestones 5–6. Checked live (window messages posted to
the release build, keys through `keybd_event`): double click + Ctrl+C
copies a word, triple click + Ctrl+Shift+C a line, a drag across rows
copies with `\r\n`, right click pastes into the shell; a 6 KB OSC 52
(UTF-8, 4403 chars) from pwsh reaches the Windows clipboard whole through
ConPTY.
