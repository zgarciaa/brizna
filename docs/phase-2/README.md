# Phase 2 — Window, tabs and themes

Done 2026-11-23. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md).

Own dark theme (default) and a light one, custom title bar, tabs (drag to
reorder), splits, multiple windows, SDF primitives, procedural box drawing,
font fallback, scrollbar overlay, freeing hidden-tab and minimized
resources. *Gate: idle still < 35 MB with the title bar and tab bar; each
extra tab or pane < 3 MB; memory comes back when they close.*

## Scope

Out of scope (stay in their phases): blocks, input editor, OSC 133/7,
command palette, scrollback search (Phase 3); complex shaping with
`rustybuzz`, the RGBA color-emoji atlas, configurable keybindings, tearing a
tab off into a new window.

The terminal font stays the embedded Hack; no font is added.

## Milestones

Each milestone has its own file: its goal and *Done when*, its design and,
once done, its results.

| # | Milestone | Status |
|---|---|---|
| 1 | Phase 2 design (these documents) | Done 2026-11-18 |
| 2 | [Measurement first](m02-measurement.md) | Done 2026-11-18 |
| 3 | [Minimized and occluded windows](m03-minimized.md) | Done 2026-11-18 |
| 4 | [Themes](m04-themes.md) | Done 2026-11-19 |
| 5 | [Procedural glyphs and underline styles](m05-glyphs.md) | Done 2026-11-19 |
| 6 | [Renderer: scene, SDF and UI text](m06-renderer.md) | Done 2026-11-19 |
| 7 | [Window and title bar](m07-title-bar.md) | Done 2026-11-19 |
| 8 | [Tabs](m08-tabs.md) | Done 2026-11-19 |
| 9 | [Tab drag and overflow](m09-tab-drag.md) | Done 2026-11-20 |
| 10 | [Splits](m10-splits.md) | Done 2026-11-21 |
| 11 | [Scrollbar overlay](m11-scrollbar.md) | Done 2026-11-23 |
| 12 | [Multiple windows](m12-windows.md) | Done 2026-11-23 |
| 13 | [Font fallback](m13-font-fallback.md) | Done 2026-11-23 |
| 14 | [Gate round](m14-gate.md) | Done 2026-11-23 |

## Keybindings

Fixed table in `crates/app/src/keymap.rs` (configurable later), checked
before any key encoding. The clipboard and scrollback keys from Phase 1 stay.
Letters match the logical key; digits match the physical key.

| Action | Keys | Milestone |
|---|---|---|
| New tab | Ctrl+Shift+T | 8 |
| Close pane (tab when it is the last) | Ctrl+Shift+W | 8 (pane from 10) |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab | 8 |
| Go to tab n (Ctrl+9: the last) | Ctrl+1 … Ctrl+9 | 8 |
| Cancel a tab drag | Esc (only while dragging) | 9 |
| Split right / down | Ctrl+Shift+D / Ctrl+Shift+E | 10 |
| Focus pane | Ctrl+Alt+arrows | 10 |
| New window | Ctrl+Shift+N | 12 |

## Budget

The roadmap budget stays. Additions (now in the roadmap):

| Scenario | Target |
|---|---|
| Each extra split pane | < 3 MB (as a tab; measured 0.20–0.21 MB) |
| Each extra window | < 8 MB (measured 0.35–0.37 MB private; its surface, ~18 MB of GPU memory, is outside Private Bytes) |
| First use of font fallback | < 2 MB private (measured 0.46 MB) |

## Gate criteria

- `cargo xtask mem-bench`: idle < 35 MB with the title bar and tab bar,
  first frame < 150 ms; `--scenario tabs`: each extra tab and each extra
  pane < 3 MB, within 1 MB of idle after closing them, the `pty-*` threads
  back to 2; `--scenario windows`: an extra window < 8 MB and returned when
  it closes; `--scenario fallback`: < 2 MB on first use;
  `--scenario scrollback` still < 15 MB; `--scenario minimized` shows the
  drop.
- 0 allocations per frame (`alloc-count`) with 3 tabs, 2 splits, the
  pointer hovering the tab bar, the scrollbar visible and scrolling through
  cold pages.
- 0 % idle CPU while a hidden tab receives output.
- Window checklist: resize from every edge and corner, Aero Snap (edges and
  Win+arrows), Snap Layouts on the maximize button, double click maximizes
  and restores, a maximized window does not spill onto the next monitor,
  DPI change, Alt+Space, Alt+F4.
- Rendering checklist: `PrintWindow` screenshots of a fixed test script in
  both themes at 100, 125 and 150 %: box drawing joins, underline styles and
  colors, fallback (♦, CJK, ✓, a configured Nerd Font icon), the vttest
  menu 3 scan lines.
- `cargo test --workspace` and `cargo clippy --workspace --all-targets`
  clean.

Results of the gate round: [milestone 14](m14-gate.md).
