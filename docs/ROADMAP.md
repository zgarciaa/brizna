# brizna roadmap

A native Windows terminal written in Rust with its own look (dark theme by
default, Hack font at 17 px, bar cursor, input editor at the bottom) and a
hard focus on **performance and low RAM**.

## RAM budget (a requirement, not a goal)

Measured as **Private Bytes** of the terminal process. `OpenConsole`/`conhost`
and each tab's shell are reported separately (every Windows terminal needs them).

| Scenario | Target | Reference |
|---|---|---|
| 1 window, 1 tab, idle | **< 35 MB** | measured 9.6 MB, with the bundled ConPTY and installed too (Phase 5); Windows Terminal: ~60–90 MB |
| Each extra tab (empty scrollback) | **< 3 MB** | measured 0.25–0.28 MB (Phase 2) |
| Each extra split pane | **< 3 MB** | measured 0.20–0.21 MB (Phase 2) |
| Each extra window | **< 8 MB** | measured 0.35–0.37 MB private (+18.4 MB of GPU memory, outside Private Bytes) |
| First use of the font fallback | **< 2 MB** | measured 0.46 MB |
| Each finished OSC 133 block | **< 64 B**, freed with its lines | measured 52.7 B (`BlockList` heap; +35.2 B private) |
| Command history loaded (10k entries) | **< 1 MB**, dropped when every window is minimized | measured 0.43 MB |
| Scrollback search open on 100k lines | **< 1 MB**, returned on close | measured −0.14 MB |
| Command palette open | **< 0.5 MB**, returned on close | measured 0.00 MB |
| 100k scrollback lines with an OSC 8 link each | **< 15 MB** | measured 10.7 MB |
| First color emoji | **< 2 MB**, none at idle, freed when every window is minimized | measured 0.55–0.77 MB |
| After a 100 MB flood and `clear` | within **1 MB** of idle | measured 0.4 MB |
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
| Input editor | own `String` buffer with a grapheme-aware cursor (no `ropey`); literal search, own fuzzy scorer (no `regex`) |
| Profiling | `tracy-client` (optional `profile` feature, compiled out of release builds); the `alloc-count` feature for allocations per frame |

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
  *Gate: reasonable vttest; 100k lines < 15 MB.* Design and results:
  [phase-1/](phase-1/README.md).
- **Phase 2 — Window, tabs and themes:** own dark (default) and light
  themes, custom title bar, tabs with drag-reorder, splits, multiple windows,
  SDF primitives, procedural box drawing, font fallback, scrollbar overlay,
  freeing hidden-tab and minimized resources. *Gate: idle still < 35 MB
  with the title bar and tab bar; each extra tab or pane < 3 MB; memory
  comes back when they close.* Design and results:
  [phase-2/](phase-2/README.md).
- **Phase 3 — Blocks + input editor:** injected shell integration (pwsh and
  bash/zsh for WSL) emitting OSC 133/OSC 7, `BlockList`, block cards, input
  editor (own buffer, no `ropey`) with history, inline suggestions and
  syntax highlighting, command palette, scrollback search, OSC 8
  hyperlinks. *Gate: idle still < 35 MB with the integration
  and the editor dock; each finished block < 64 B; search, palette and
  history return their memory when closed.* Design and results:
  [phase-3/](phase-3/README.md).
- **Phase 4 — Polish and a first release:** Windows Terminal's ConPTY
  (`conpty.dll` + `OpenConsole.exe`) as an option, a Tracy profiling
  build, throughput and latency measured and met, configurable
  keybindings, color emoji, a portable zip (`cargo xtask dist`) and a
  release workflow, the docs of a first release. *Gate: idle still
  < 35 MB with the bundled ConPTY; the first color emoji < 2 MB and none
  at idle; key-to-pixel ≤ 1 frame; a `cat` of 100 MB never freezes the
  UI; no profiling code in the release binary.* Design and results:
  [phase-4/](phase-4/README.md).
- **Phase 5 — Installing on Windows** (for 0.2.0): a
  per-user installer that needs no administrator (Inno Setup), next to the
  zip, which stays as the portable version; the same file tested in CI and
  published; an optional *Open brizna here* in Explorer; a winget package
  after the release; code signing if SignPath accepts it. *Gate: an update
  keeps the settings, the history and the folder; an open brizna is never
  closed without its user; uninstalling keeps the data unless told
  otherwise; idle still < 35 MB and first frame < 150 ms.* Design and results:
  [phase-5/](phase-5/README.md).
- **Phase 6 — Everyday use** (proposed 2026-12-27, for 0.3.0): a pane that
  fills its tab for a while, the text size with Ctrl and the wheel, the
  machine's shells in the palette, a mark on the tab when a long command
  finishes out of sight, copying links, paths and hashes from the keyboard, and
  a configurable font family. *Gate: each of the six works from the keyboard or
  with one line of config; none costs memory at idle or while it is closed; a
  configured font < 2 MB; idle still < 35 MB and first frame < 150 ms, also
  with it.* Design: [phase-6/](phase-6/README.md).

## Performance

- Startup to first frame **< 150 ms**; key-to-pixel latency **≤ 1 frame**
  (measured with the editor: p99 8–13 ms from the key to the present that
  shows it, always the next one); ~0% CPU when idle, at a prompt with the
  input editor too.
- Scrollback search: every match of 100k lines in **< 250 ms** (measured
  69 ms), never more than one frame of UI work per tick.
- Suggestion lookup over 10k history entries: **< 1 ms** per keystroke
  (measured ~200 µs), even with no match.
- `vtebench` in the Alacritty/WezTerm range; `cat` of 100 MB without freezing
  the UI (measured: no frame over 3 ms, every ping answered within a
  frame). With the inbox ConPTY a flood runs at ~7 MiB/s, conhost's pace;
  with Windows Terminal's OpenConsole bundled, at ~19 MiB/s, and vtebench
  is faster than Windows Terminal in 11 of 12 benchmarks
  ([Phase 4, milestone 10](phase-4/m10-gate.md#vtebench));
  brizna itself parses ~56 MiB/s into a full 100k-line scrollback and
  ~91 MiB/s without one ([Phase 4, milestone 4](phase-4/m04-throughput-latency.md#results)).

## Verification

- `cargo xtask mem-bench`: launches the terminal, reads Private Bytes and
  Working Set (`GetProcessMemoryInfo`), fails above budget.
- `cargo test`: cell packing, style dedup, VT behavior, reflow, OSC 133 → blocks.
- `vttest` via WSL, `vtebench`, `alloc-count` (0 allocations per frame in steady state).
- Screenshot review of a fixed test script in each theme and scale.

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

Design, per-milestone measurements, the vttest round and the post-`clear`
residue analysis: [phase-1/](phase-1/README.md).

| Criterion | Result |
|---|---|
| vttest menus 1, 2, 3, 6, 8 | **Pass**, known failures documented |
| Idle (1 window, pwsh) | **9.1 MB** private, first frame 137 ms — < 35 MB **PASS** |
| 100k-line scrollback | **+9.3–9.5 MB** over a warm idle (88.8 B/line) — < 15 MB **PASS** |
| Memory after `clear` | **0.4–0.6 MB** above idle — **PASS** |
| 0 allocations per frame | **PASS** with the `alloc-count` feature |

### Phase 2 — done (2026-11-23)

Design, per-milestone measurements and the gate round:
[phase-2/](phase-2/README.md) ([milestone 14](phase-2/m14-gate.md)).

| Criterion | Result |
|---|---|
| Idle with the title bar and tab bar | **9.3 MB** private — < 35 MB **PASS** |
| First frame | **101–141 ms** in 20 launches at 125 % — < 150 ms **PASS** |
| Each extra tab / pane | **0.25–0.28 / 0.20–0.21 MB**, 0.3–0.5 MB above idle after closing, `pty-*` threads back to 2 — < 3 MB **PASS** |
| Each extra window | **0.35–0.37 MB** private (+18.4 MB of GPU memory), returned on close — < 8 MB **PASS** |
| First use of the font fallback | **+0.46 MB** — < 2 MB **PASS** |
| 100k-line scrollback | **+9.4 MB**, 0.6 MB above idle after `clear` — < 15 MB **PASS** |
| Minimized | 19.6 MB of GPU memory freed, 0 frames while minimized or cloaked — **PASS** |
| 0 allocations per frame | 3 tabs, 2 splits, hover, thumb drag through cold pages — **PASS** |
| Hidden tab under output | 0 frames, 0 % UI thread CPU — **PASS** |
| Window and rendering checklists | **PASS** at 100, 125 and 150 %, both themes, vttest menu 3 |

### Phase 3 — done (2026-12-05)

Design, per-milestone measurements and the gate round:
[phase-3/](phase-3/README.md) ([milestone 14](phase-3/m14-gate.md)).

| Criterion | Result |
|---|---|
| Idle with the shell integration and the editor dock | **9.3 MB** private — < 35 MB **PASS** |
| First frame | **122–150 ms** in 20 launches at 125 %, the same as the Phase 2 binary alternated with it — < 150 ms **PASS** |
| Each finished block | **52.7 B** (`BlockList` heap), +35.2 B private, returned on `clear`; prompt jumps land on every prompt — < 64 B **PASS** |
| Scrollback search on 100k lines | every match in **67–69 ms**, −0.14 MB open, returned on close — < 250 ms, < 1 MB **PASS** |
| Command palette | **+0.00 MB** open, returned on close — < 0.5 MB **PASS** |
| Command history (10k entries) | lazy, **+0.43 MB** loaded in 3.4 ms, a suggestion in ~200 µs, dropped when minimized — < 1 MB, < 1 ms **PASS** |
| 100k lines with an OSC 8 link each | **+10.7 MB** — < 15 MB **PASS** |
| Tabs, panes, windows, minimized, fallback, scrollback | within their budgets, as in Phase 2 — **PASS** |
| 0 allocations per frame | typing with a suggestion and highlighting, search matches through cold pages, the palette filtering — **PASS** |
| Idle CPU at a prompt with the editor | 0–31 ms over 30 s — **PASS** |
| Shell integration checklist | pwsh 7, PowerShell 5.1, bash and zsh in WSL, oh-my-posh with its own marks — **PASS** after two fixes |
| vttest menus 1, 2, 3, 6, 8 and rendering checklists | **PASS**, known failures as in Phase 1; every sample at 100, 125 and 150 %, both themes |

### Phase 4 — done (2026-12-21)

Design, per-milestone measurements and the gate round:
[phase-4/](phase-4/README.md) ([milestone 10](phase-4/m10-gate.md)).

| Criterion | Result |
|---|---|
| Idle, inbox and bundled ConPTY, native and `dist` binary | **9.3–9.5 MB** private — < 35 MB **PASS** |
| First frame | **102–110 ms** in ten launches, native and `dist`; one of 26 scenario launches at 167 ms — < 150 ms **PASS** |
| First color emoji | **+0.55–0.77 MB**, none at idle, freed when minimized — < 2 MB **PASS** |
| 100 MB flood | the longest frame **0.9–3.0 ms**, every ping within a frame, 0.4 MB above idle after `clear`; 7.2 MiB/s (inbox), 18.6 MiB/s (bundled) — **PASS** |
| Key to pixel with the editor | p99 **8.1–13.3 ms**, always the next present — **PASS** |
| vtebench against Windows Terminal, bundled ConPTY | faster in **11 of 12**; `scrolling_fullscreen` 22 against 18 ms, the cost of the compressed scrollback; Alacritty stalled |
| Every earlier scenario, both ConPTYs | within their budgets — **PASS** |
| 0 allocations per frame | color emoji on screen, the 100 MB flood — **PASS** |
| Tracy | frames and spans in the `profile` build, nothing in the release binary — **PASS** |
| Live shells, vttest, keybindings, rendering at 100, 125 and 150 % | **PASS**, known failures as before |
| The zip, portable | writes nothing outside its folder — **PASS**; on a standard account too ([Phase 5](phase-5/m06-gate.md#results)) |

### Phase 5 — the gate round done (2026-12-25), 0.2.1 published (2026-12-27)

Design, per-milestone measurements and the gate round:
[phase-5/](phase-5/README.md) ([milestone 6](phase-5/m06-gate.md)).

| Criterion | Result |
|---|---|
| Install, update, uninstall and install again, with the wizard | the settings, the history and the folder stay — **PASS** without elevation on the owner's account; on a standard account in CI, silent, **PASS** |
| An open brizna | never closed, and what runs in it goes on; silent, the installer and the uninstaller stop — **PASS** |
| Someone who does not use a terminal | installed it on their own PC — **PASS**; updating and uninstalling not reported |
| The file to be published, installed, updated and uninstalled in CI | **PASS**, in a dry run and on the draft's own file |
| The winget manifest: install, list, upgrade with brizna open and closed, uninstall | **PASS** on a hosted runner; not sent yet ([milestone 7](phase-5/m07-winget.md)) |
| *Open brizna here*, with real clicks | a folder, its background, a drive's root — **PASS** |
| Idle, the installed copy | **9.6 MB** private — < 35 MB **PASS** |
| First frame, the installed copy | **108 ms** (median), 114 ms at most in 20 launches; 0.1.0 alternated with it, 106 ms — < 150 ms **PASS** |
| Every earlier scenario, both ConPTYs | within their budgets — **PASS** |

### Known risks

- **100k-line scrollback budget (< 15 MB).** That is ~150 B per line, i.e.
  ~18 cells of 8 B. Real output averages 40–80 non-blank chars per line
  (320–640 B), so the uncompressed paged grid alone would land at 30–60 MB.
  *Resolved (2026-11-18):* cold-page compression moves from Phase 4 into
  Phase 1 (see [milestone 6](phase-1/m06-cold-compression.md)); measured 11.5 MB
  in milestone 6.
- First-frame time sits at the budget edge; candidates: create the device
  before the window (adapter + device don't need an HWND), defer atlas
  creation until the first glyph. *Mitigated (2026-11-23):* the device is
  created on a thread from process start (Phase 2,
  [milestone 14](phase-2/m14-gate.md)), ~12 ms off the mean; 101–141 ms
  since. Device creation is still most of the startup and moves with the
  driver's state: 122–150 ms at the Phase 3 gate on a quiet machine, the
  same as the Phase 2 binary that day, and 164–196 ms with a game sharing
  the integrated GPU ([milestone 14](phase-3/m14-gate.md#results)).
  *Measured (2026-12-22):* 0.1.0 opens in 108 ms (median), 128 ms at most in 20
  launches on a quiet machine; a busy machine and the first run of new files
  make it slower
  ([Phase 5, milestone 2](phase-5/m02-startup.md#results)). Launches 30 s apart
  do not: 98 ms (median), 106 ms at most ([milestone 6](phase-5/m06-gate.md#startup)).
