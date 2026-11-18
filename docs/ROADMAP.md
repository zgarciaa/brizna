# brizna roadmap

A native Windows terminal written in Rust with Warp's look (dark "phenomenon"
theme, Hack font at 17 px, bar cursor, input editor at the bottom) and a hard
focus on **performance and low RAM**.

## RAM budget (a requirement, not a goal)

Measured as **Private Bytes** of the terminal process. `OpenConsole`/`conhost`
and each tab's shell are reported separately (every Windows terminal needs them).

| Scenario | Target | Reference |
|---|---|---|
| 1 window, 1 tab, idle | **< 35 MB** | Warp: hundreds of MB · Windows Terminal: ~60–90 MB |
| Each extra tab (empty scrollback) | **< 3 MB** | |
| 100k scrollback lines × 120 cols (typical text) | **< 15 MB** | `alacritty_terminal` would use ~290 MB (24 B/cell) |
| After closing tabs or `clear` | memory **is returned** | |

### Where the savings come from
1. **Own compact grid.** 8-byte cell packed in a `u64`: codepoint 21 bits +
   flags 3 bits + `style_id` 16 bits + `link_id` 16 bits. Styles are
   deduplicated in a refcounted per-page table; grapheme clusters live in a
   side table.
2. **Paged scrollback.** Fixed 64 KiB pages in a ring, recycled through a pool.
   Rows are stored without trailing empty cells.
3. **Compressed cold scrollback (Phase 1).** Pages older than ~2k lines become
   UTF-8 + style runs (~1–2 B/char), decompressed on demand.
4. **Direct D3D11 renderer** (like Windows Terminal's AtlasEngine) instead of
   wgpu/DX12: smaller driver footprint, HLSL precompiled with `fxc`, no naga.
   Behind a `Renderer` trait.
5. **2-buffer flip-model swapchain.** On minimize, free resources and call
   `IDXGIDevice3::Trim()`.
6. **On-demand glyph atlas:** starts as R8 512×512 and grows (LRU later). The
   RGBA emoji atlas is only created when an emoji shows up.
7. **Fonts:** Hack embedded in the binary (shared image pages, not private).
   System fallback fonts are memory-mapped, never copied into a `Vec`.
8. **Windows Segment Heap** via the manifest; no mimalloc. Zero allocations
   per frame in steady state.
9. **No async runtime:** plain threads (2 per tab, 256 KiB stack reserve). No
   webview, JS, telemetry or accounts.
10. **Hidden tabs** drop their GPU buffers; only the grid stays.

## Technical decisions

| Area | Choice |
|---|---|
| Window / events | `winit` 0.30 (custom title bar via `windows` crate in Phase 2) |
| GPU | Direct D3D11, DXGI flip model, 2 buffers, vsync, precompiled HLSL |
| Text | Embedded Hack + `swash` rasterizer + own atlas (`etagere`); ASCII fast path; `rustybuzz` only for complex runs |
| Fallback | DirectWrite `IDWriteFontFallback` to pick fonts (emoji/CJK), rasterized with swash |
| VT parser | `vte` (parser only) |
| Grid / state | own (`brizna-term`); Alacritty and Ghostty as behavior references |
| PTY | own ConPTY wrapper; optional WT `conpty.dll` + `OpenConsole.exe` |
| Config | TOML at `%APPDATA%\brizna\config.toml`, `serde`, hot-reload with `ReadDirectoryChangesW` (no `notify`) |
| Clipboard | Win32 clipboard API via the `windows` crate |
| Graphemes | own clustering on top of `unicode-width` (no `unicode-segmentation`) |
| Profiling | `tracing` + `tracing-tracy` (optional feature), `dhat` (optional feature) |

## Threads (one process for all windows and tabs)

```
 UI/render thread (main)
   input -> keymap -> input editor | channel -> PTY writer
   RedrawRequested -> short lock -> copy damaged rows only -> D3D11 draw -> present
        ^ coalesced wakeup (at most 1 per frame)
 PTY reader (1 per tab): ReadFile (reused 64 KiB buffer) -> vte -> Grid (FairMutex) -> dirty
 PTY writer (1 per tab): channel -> WriteFile
```

## Phases

- **Phase 0 — Skeleton + measurement:** winit window + D3D11, Hack from the
  atlas, ConPTY with `pwsh`, `cargo xtask mem-bench` from day one.
  *Gate: idle < 35 MB.*
- **Phase 1 — Own grid and VT:** PagePool scrollback, page-owned styles,
  grapheme table, cold-page compression, reflow, selection + clipboard
  (OSC 52 write-only), mouse, win32-input-mode, config hot-reload.
  *Gate: reasonable vttest; 100k lines < 15 MB.* Design below.
- **Phase 2 — Warp look:** custom title bar and tabs, sampled phenomenon theme,
  SDF primitives, Warp metrics/padding, splits, freeing hidden-tab and
  minimized resources, procedural box drawing.
- **Phase 3 — Blocks + input editor:** injected shell integration (pwsh and
  bash/zsh for WSL) emitting OSC 133/OSC 7, `BlockList`, block cards, input
  editor (`ropey`), command palette, scrollback search.
- **Phase 4 — Polish:** WT OpenConsole, Tracy, portable build, open-source
  prep (MIT/Apache-2.0).

## Phase 1 design

Out of scope (stay in their phases): OSC 8/133/7, tabs/splits, complex
grapheme shaping with `rustybuzz`, font/emoji fallback, sampled theme.

### Cells, styles and graphemes
- `Cell` (u64) is unchanged. With the `GRAPHEME` flag, `codepoint` indexes a
  cluster table.
- **Screens** (primary + alt) share the terminal's `StyleTable` and
  `GraphemeTable`, collected by **mark-and-sweep** when a table passes a
  threshold or fills up. The sweep only scans the two screens
  (~2 × lines × cols cells), so `print` never touches refcounts.
- **Scrollback pages** are immutable once written: each page owns a
  deduplicated style and grapheme list, and ids are remapped when a row is
  copied in. Recycling the page frees them all at once, so no refcounts.
- `Term::for_each_dirty_row` hands out `(row, &[Cell], &[Style], &Graphemes)`
  so the snapshot resolves colors without knowing where a row came from. It
  takes `&mut self` (for the decompression cache; the UI already holds the lock).
- Clustering in `print`: zero-width codepoints (combining marks, ZWJ,
  VS15/VS16) join the previous cell, so a cluster is exactly as wide as its
  base char. Widening clusters (VS16, flags, skin tones) was dropped: ConPTY
  lays text out per codepoint (wcwidth style), and diverging from it makes
  the cursor drift. Alacritty does the same. Phase 1 renders the base
  codepoint; the full cluster is kept for copy.

### Paged scrollback
- `PagePool`: 64 KiB pages, recycled; keeps at most ~4 free pages and gives
  the rest back to the allocator. An explicit clear (ED 3, RIS, a cap of 0)
  frees the pool too, so all scrollback memory is returned.
- A page's cells grow from the front of its buffer and its segment headers
  (`start, len, rows, wide, wrapped`, one 8-byte word each) from the back, so
  an empty line costs 8 B. A *segment* is the content of one logical line:
  every cell of its soft-wrapped rows plus the last row trimmed, without the
  *pads* a wide char leaves in the last column when it wraps (a `SPACER`
  whose left neighbor is not `WIDE`).
- Stores **logical lines** (soft-wrapped rows joined), not physical rows. Rows
  are a greedy layout of each segment at the scrollback's width (a row takes
  `cols` cells, one less before a wide char that would be cut); each header
  caches its row count and the `wide` bit says whether the layout must scan
  or can divide. Laying out content written at `cols` gives the same rows.
- A line that continues past a full page moves to the next page whole if it
  is at most 1/4 page; only longer lines are split, and each segment is laid
  out on its own (a short row at the split after a resize).
- An empty last row of a wrapped line becomes a line of its own, so it does
  not vanish into the line it follows.
- **Hot:** the newest pages holding at least 2048 rows (`HOT_ROWS`) keep
  their cells as above.
- **Cold:** when a page is opened, the hot pages that left that window are
  compressed in place: the live segment headers (8 B each, unchanged), then
  per segment `(len, attr)` varint runs, plus the chars as UTF-8 (a space
  for empty cells). `attr` packs `wide | grapheme | style | link`; a wide
  char stands for its spacer, and a grapheme cell is a run of its own whose
  `len` counts its cluster's chars. The page keeps its style list and row
  counts, so rows are located, and recounted on a resize when no segment is
  wide, without decoding. A cell that would not decode back to itself (a
  lone spacer, say) keeps the page hot.
- Reads decode a whole cold page into a two-slot LRU cache of hot pages,
  reused across decodes (no allocations once warm). Evicting from the
  oldest cold page, or writing to one after the hot pages were popped,
  *thaws* it into a hot page; an oldest page whose rows all go is dropped
  without decoding. Compression runs on the PTY reader thread under the
  lock.
- Estimate for a 60 chars/line corpus: cold ~98k × ~70 B ≈ 7 MB + hot ~1 MB +
  overhead ≈ 8–9 MB, under the 15 MB budget. Measured: 8.5 MB (89 B/line).

### Reflow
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

### Selection and clipboard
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

### Mouse reporting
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

### win32-input-mode
- Track `CSI ? 9001 h/l`. While on, encode key press **and** release as
  `CSI Vk;Sc;Uc;Kd;Cs;Rc _`: scancode from winit's `PhysicalKeyExtScancode`,
  VK from `MapVirtualKeyW(MAPVK_VSC_TO_VK_EX)`, `Cs` from modifiers and lock
  keys. IME commits are sent as plain text. Otherwise the xterm encoder is used.
- ConPTY sends `CSI ? 9001 h` at startup, so with pwsh (and WSL, through
  conhost) every key takes this path; conhost turns the records back into
  VT for VT-input clients.
- VK: the scan code cannot tell a numpad digit under NumLock from Home and
  similar keys, so winit's message hook (`with_msg_hook`) keeps the last
  `WM_(SYS)KEY{DOWN,UP}` and its VK is used when its scan code matches the
  event (`win32key.rs`); `MapVirtualKeyW` (left/right folded) is the
  fallback. Modifiers alone are sent too (VK_SHIFT/CONTROL/MENU).
- `Uc` is winit's `text_with_all_modifiers` on presses (Ctrl+C → 3,
  Ctrl+Backspace → 0x7F, AltGr+Q → `@`, a dead key → 0, then the composed
  char on the next key) and 0 on releases. `Cs` comes from `GetKeyState`,
  which matches the message being dispatched, plus `ENHANCED_KEY` for 0xE0
  scan codes. AltGr gives `LEFT_CTRL | RIGHT_ALT` (winit drops the fake
  LCtrl press itself). `Rc` is 1 (autorepeat arrives as separate events).
- Sent as plain text instead: keys without a scan code (`VK_PACKET`, emoji
  panel) and presses producing more than one UTF-16 unit (a dead key plus a
  key it does not combine with). Paste, mouse and focus reports stay plain
  VT; conhost accepts both mixed.
- Clipboard and scrollback keys are still handled locally on press (their
  releases are sent, which is harmless). Synthetic key events (keys held
  while focus changes) are ignored, and only presses of non-modifier keys
  scroll to the prompt and clear the selection, so Shift + click still
  extends it.

### Config hot-reload
- A `config-watch` thread (256 KiB stack, one per process) runs
  `ReadDirectoryChangesW` on `%APPDATA%\brizna`, debounces ~100 ms, reparses
  and sends `UserEvent::ConfigChanged`.
- Applied live: font size, line height, padding, cursor shape, scrollback
  lines. Restart required (logged): `gpu`, `shell`, window size. A parse error
  keeps the previous config and reports it.
- The directory is created at startup if missing, so a config written later
  is picked up. Only records naming `config.toml` (case-insensitive) count;
  an editor's temp file + rename arrives as a rename to it. A buffer
  overflow (no records) reloads anyway. The thread blocks in a synchronous
  `ReadDirectoryChangesW` for the life of the process.
- One save brings several notifications, hence several reloads: a reload
  equal to the running config does nothing, and the same error or restart
  notice is logged once. Restart-only fields keep their running values in
  the app's config, so a later DEVICE_LOST recreates the device as before.
- Font or padding changes go through the same path as a DPI change
  (`set_font`, padding, grid fit, PTY resize); a new scrollback cap evicts
  the oldest rows at once (`Term::set_scrollback_lines`, 0 drops them all),
  keeps the view on its row when it survives and drops a selection that
  reached evicted rows.

### Milestones
1. Phase 1 design (this section).
2. Measure first: `cargo xtask mem-bench --scenario scrollback` generates a
   deterministic corpus (100k lines, 40–80 chars, some SGR, 120 cols), launches
   brizna with `APPDATA` pointing at a temp dir whose `config.toml` sets
   `scrollback.lines = 100000` and uses xtask itself as the shell
   (`xtask emit-corpus`), and reports Private Bytes. A twin unit test in
   `brizna-term` checks `heap_bytes()`. Record the `VecDeque` baseline.
3. Screen style GC, `GraphemeTable` and clustering in `print`.
4. `PagePool` + paged scrollback of logical lines (hot only).
5. Reflow on resize.
6. Cold-page compression + decompression cache → **100k lines < 15 MB gate**.
7. Selection, selection rendering, copy/paste, OSC 52.
8. Mouse reporting.
9. win32-input-mode.
10. Config hot-reload.
11. vttest round and results in *Status*.

### Phase 1 gate
- `cargo xtask mem-bench`: idle still < 35 MB; `--scenario scrollback`
  < 15 MB, plus Private Bytes after `clear` to confirm memory comes back.
- vttest (through `wsl vttest` as the shell): "reasonable" means menus 1
  (cursor movement), 2 (screen features), 3 (charsets, partial), 6 (DA/DSR
  reports) and 8 (VT102 insert/delete) pass; known failures are documented
  (some come from ConPTY, not brizna).
- 0 allocations per frame in steady state, including scrolling through the
  cold part with a warm cache.

## Performance

- Startup to first frame **< 150 ms**; key-to-pixel latency **≤ 1 frame**;
  ~0% CPU when idle.
- `vtebench` in the Alacritty/WezTerm range; `cat` of 100 MB without freezing
  the UI.

## Verification

- `cargo xtask mem-bench`: launches the terminal, reads Private Bytes and
  Working Set (`GetProcessMemoryInfo`), fails above budget.
- `cargo test`: cell packing, style dedup, VT behavior, reflow, OSC 133 → blocks.
- `vttest` via WSL, `vtebench`, `dhat` (0 allocations per frame in steady state).
- Side-by-side visual comparison with Warp.

## Status

### Phase 0 — done (2026-11-18)

Measured with `cargo xtask mem-bench` (release, Intel UHD via the low-power
adapter, 1000×640 logical window at 17 px Hack, pwsh 7 idle):

| Metric | Result | Budget |
|---|---|---|
| brizna.exe Private Bytes | **9.0–9.2 MB** | < 35 MB |
| brizna.exe Working Set | 28.4 MB (mostly shared system/driver pages) | — |
| First frame | 126–151 ms | < 150 ms (borderline) |
| Children (conhost + pwsh) | ~41 MB private | not budgeted |
| Release exe size | 2.8 MB (fonts embedded) | — |

Startup breakdown: window 16 ms, D3D11 device ~90 ms (overlapped with the
ConPTY + pwsh spawn), first present ~30 ms.

### Phase 1 — done (2026-11-18)

Scrollback baseline (milestone 2, 2026-11-18) with the Phase 0 `VecDeque` of
trimmed rows, `cargo xtask mem-bench --scenario scrollback` (100k corpus
lines, 40–80 cols each, 132-col window):

| Metric | Result | Budget |
|---|---|---|
| Private Bytes added by the scrollback | **52.5 MB** | < 15 MB |
| `Term` heap accounting | 48.8 MB (511 B/line) | — |
| Private Bytes after `clear` (ED 2 + ED 3) | 3.3 MB above idle (not fully returned) | ~0 |
| Ingest through ConPTY | 1.4 s, no lines lost | — |

Paged scrollback, hot only (milestone 4, 2026-11-18), same scenario:

| Metric | Result | Budget |
|---|---|---|
| Private Bytes added by the scrollback | **51.0 MB** (−1.5 MB) | < 15 MB |
| `Term` heap accounting | 47.0 MB (493 B/line) | — |
| Private Bytes after `clear` | 3.2 MB above idle (2.1 MB at 5k lines) | ~0 |
| Ingest through ConPTY | 1.6 s, no lines lost | — |

The terminal's style/grapheme GC no longer scans the scrollback (pages own
their tables). The post-`clear` residue is roughly fixed and does not come
from pages (the pool keeps 256 KiB); to be found before the Phase 1 gate.

Reflow on resize (milestone 5, 2026-11-18): same scenario, **51.0 MB**
(493 B/line), 3.3 MB above idle after `clear`; the layout change costs no
memory. Idle: 9.0 MB private. A randomized test rewraps 80 lines with wide
chars through 8 resizes and checks every row against a fresh greedy layout.
First frame measured 200–250 ms on this run, but the milestone 4 build
measures the same today (D3D11 device ~200 ms), so it is the machine state,
not this change.

Cold-page compression (milestone 6, 2026-11-18), same scenario:

| Metric | Result | Budget |
|---|---|---|
| Private Bytes added by the scrollback | **11.5 MB** (−39.5 MB) | < 15 MB — **PASS** |
| `Term` heap accounting | 8.47 MB (88.8 B/line) | — |
| Private Bytes after `clear` | 2.7 MB above idle | ~0 |
| Ingest through ConPTY | 1.7 s, 99 964 lines kept | — |
| Idle (1 window, pwsh) | 9.0 MB private | < 35 MB |

The ~3 MB between the heap accounting and Private Bytes is allocator
overhead for ~750 small per-page buffers. The post-`clear` residue is the
same fixed amount as before (still to be found before the Phase 1 gate).
First frame 167–197 ms, the same machine state as milestone 5.

The unit-level twin is `corpus::tests::scrollback_100k_lines_budget`; it
runs with `cargo test` (numbers with
`cargo test -p brizna-term --release budget -- --nocapture`). A randomized
test checks every row of a scrollback compressing all but its newest page
against one that never compresses, through pushes, evictions and 8
resizes; another counts allocations while scrolling through cold pages
(zero with a warm cache).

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

win32-input-mode (milestone 9, 2026-11-18): idle 9.1 MB private (28.5 MB
WS), first frame 149 ms; `--scenario scrollback` +11.4 MB over idle
(88.8 B/line), 2.8 MB above idle after `clear`: unchanged. Checked live with
real keystrokes (`keybd_event`, Latin American layout) into the debug build:
`[Console]::ReadKey` in pwsh sees `a`, Shift+A, Ctrl+Backspace (char 127,
Control), NumPad7 under NumLock, Ctrl+C (char 3), AltGr+Q (`@`, Alt+Control),
the dead acute (Oem1, char 0) then `á` on A, Escape, F5, Ctrl+Shift+Left and
Enter. PSReadLine `ReadLine` returns `uno tres` for `uno dos`, Ctrl+Backspace,
`tres`; `aXb` for `ab`, Left, `X`; `@á`; and Ctrl+Left moves by words. A WSL
program in raw mode reads `a ESC[A ^C ESC b á ESC[1;5D ESC[15~ \r DEL \b`
(the last one Ctrl+Backspace), and Ctrl+V pastes UTF-8 text into PSReadLine.

Config hot-reload (milestone 10, 2026-11-18): idle 9.1 MB private (28.5 MB
WS) with the extra `config-watch` thread, first frame 133 ms;
`--scenario scrollback` +11.6 MB over idle (88.8 B/line), 3.0 MB above idle
after `clear` (the known residue). Checked live against the debug build,
rewriting `config.toml` while pwsh logs its console size: `scrollback.lines`
1000 → 50 cuts 272 rows to 50 at once; `font.size` 24 refits 93×29 to 67×21
and `window.padding` 40 to 63×19; an invalid value keeps the size and logs
one parse error; changing `gpu` and `window.width` logs one restart notice;
a temp file renamed over `config.toml` (defaults) brings 93×29 back. The
cursor shape change was not checked visually.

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
  graphics are not in Hack; font fallback comes later (see *Technical
  decisions*).
- **Reports are conhost's.** ConPTY answers DA, DSR and DECREQTPARM itself
  and consumes LNM, so menu 6 measures conhost: brizna sent no reply during
  the whole run.

### Phase 1 gate (2026-11-18)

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

### Known risks

- **100k-line scrollback budget (< 15 MB).** That is ~150 B per line, i.e.
  ~18 cells of 8 B. Real output averages 40–80 non-blank chars per line
  (320–640 B), so the uncompressed paged grid alone would land at 30–60 MB.
  *Resolved (2026-11-18):* cold-page compression moves from Phase 4 into
  Phase 1 (see *Phase 1 design*); measured 11.5 MB in milestone 6.
- First-frame time sits at the budget edge; candidates: create the device
  before the window (adapter + device don't need an HWND), defer atlas
  creation until the first glyph.
