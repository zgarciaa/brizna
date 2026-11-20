# Phase 1, milestone 11 — vttest and gate round

[Phase 1](README.md) · Done 2026-11-18

## Goal

vttest round and results in *Results*.

## Results

### vttest round

vttest round (milestone 11, 2026-11-18), vttest 2.7 (20251205) from
Ubuntu 26.04 in WSL at 80×24, driven two ways: in the release build
(screenshots with `PrintWindow`), and headless through ConPTY +
`brizna-term` with the raw ConPTY output logged, to tell brizna's bugs from
ConPTY's. Keys went to vttest through a pty relay in WSL, except for the
LNM test, which used real key presses into the window.

| Menu | Result |
|---|---|
| 1 Cursor movements | **Pass** at 80 columns: border, autowrap with control chars, controls inside ESC sequences, leading zeros. The 132-column screens come out garbled (no DECCOLM, below). |
| 2 Screen features | **Pass** at 80 columns: wraparound, tab set/reset, DECSCNM light/dark, soft and jump scroll in regions and full screen, origin mode, SGR (bold, underline, negative), save/restore cursor with attributes. Blink is not drawn. ♦ shows as tofu (not in Hack). |
| 3 Character sets | **Pass** (partial as planned): US ASCII, British, DEC special graphics and the alternate ROM sets select correctly with SI/SO; box drawing renders. ♦, ␉␌␍␊␤␋ and the scan-line chars ⎺⎻⎼⎽ are missing from Hack (no font fallback in Phase 1). |
| 6 Terminal reports | **Pass**: DSR 5/6, DA1, DA2, DA3, DECREQTPARM 0/1, LNM set/reset with the real Enter key. ENQ answerback is empty. |
| 8 VT102 insert/delete | **Pass** at 80 columns: accordion (IL/DL), insert mode, DCH, ICH, staggered right column. Its second pass uses double-width lines, drawn at single width. |

Found and fixed: DECSCNM (`CSI ? 5 h`) was ignored, so the light-background
screens stayed dark. It now inverts every cell (XOR with SGR 7, like xterm
and Windows Terminal); the padding and cursor follow.

Known failures and why:
- **132 columns (DECCOLM).** conhost ignores `CSI ? 3 h/l` without mode 40
  (as xterm does by default) and does not clear or home either, so every
  132-column screen in menus 1, 2 and 8 is garbled. Alacritty has no
  DECCOLM either.
- **Double-size lines (DECDWL/DECDHL, `ESC # 3..6`).** ConPTY passes them
  through; brizna ignores them, so the text is right but single width
  (menu 4, and the second pass of menu 8).
- **Blink (SGR 5).** Stored, not drawn: blinking needs timed redraws while
  idle. Alacritty does not draw it either.
- **Missing glyphs.** ♦ and the control pictures/scan lines of DEC special
  graphics are not in Hack; font fallback comes later (see
  [Technical decisions](../ROADMAP.md#technical-decisions)).
- **Reports are conhost's.** ConPTY answers DA, DSR and DECREQTPARM itself
  and consumes LNM, so menu 6 measures conhost: brizna sent no reply during
  the whole run.

### Gate (2026-11-18)

| Criterion | Result |
|---|---|
| vttest menus 1, 2, 3, 6, 8 | **Pass**, known failures above |
| Idle (1 window, pwsh) | **9.1 MB** private (28.5 MB WS), first frame 137 ms — < 35 MB **PASS** |
| 100k-line scrollback | **+9.3–9.5 MB** over a warm idle (88.8 B/line, 99 964 lines) — < 15 MB **PASS** |
| Memory after `clear` | **0.4–0.6 MB** above idle over three runs — **PASS** (< 1 MB slack) |
| 0 allocations per frame | **PASS** with the `alloc-count` feature (below) |

**Post-`clear` residue.** It used to be 2.8 MB, and it was not the
scrollback heap. `HeapSummary` showed the process heap only 0.7 MB above
idle after ED 3, and `VirtualQuery` placed the rest in two driver regions:
a 1 MB write-combined block (the GPU memory behind the renamed copies of
the dynamic instance buffer) and the driver's command memory, which grew
with the frames in flight during the 1.5 s ingest (`IDXGIDevice3::Trim`
gave back almost nothing). Three changes:
- `SetMaximumFrameLatency(1)`: fewer frames in flight, so the driver keeps
  ~0.5 MB less. It also cuts input latency, and the ingest drops from
  1.5 s to 1.3 s.
- The scenario's idle sample was a blank screen that had never uploaded an
  instance, so the renderer's steady state (the write-combined block, the
  instance `Vec`) showed up as residue. The corpus shell now draws and
  erases one screen of text before the idle sample. The scrollback delta
  therefore reads ~2 MB lower than milestones 2–10, which included that
  warm-up.
- An explicit clear frees the page pool too (256 KiB).

What is left (~0.5 MB) is heap slack plus the driver's command memory.

Startup and idle CPU stay the same with frame latency 1. The first frame
took 119–137 ms across the runs, and a live check (typing, two resizes)
used 0 ms of CPU over 5 s idle.

Allocations per frame: `cargo build --release --features alloc-count` logs
every frame that allocates on the UI thread. With pwsh printing 15 000
lines and then one line every 200 ms (20k-line cap), and about 15 000 wheel
notches up and down that reached line ~3000 (deep in the cold pages) while
output kept arriving: only startup (frames 1, 3, 4: first glyphs), one new
glyph (frame 244) and two frames on the first entry into the cold pages
(3 and 2 allocations, matching the two decode cache slots warming up)
allocated. None of the thousands of later frames did.
