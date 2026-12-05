# Phase 3 — Blocks + input editor

Done 2026-12-05. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md).

Injected shell integration (pwsh, and bash/zsh in WSL) emitting OSC 133 and
OSC 7, a `BlockList` over the scrollback, block cards, an input editor
docked at the bottom of the pane, command history with inline suggestions,
syntax highlighting in the editor, scrollback search, a command palette,
and OSC 8 hyperlinks with URL detection. *Gate: idle still
< 35 MB with the integration and the editor dock; each finished block
< 64 B; search, palette and history return their memory when closed; 0
allocations per frame while typing, searching or with the palette open.*

## Scope

The editor is brizna's own: while the shell is at its prompt (between
OSC 133;B and C) keys go to a local buffer and Enter sends the whole line.
Tab and Ctrl+R hand the line to the shell's own editor (PSReadLine,
readline, zle) until the next prompt, so completion and the shell's
reverse search keep working. From the first keystroke the editor colors
the line as PSReadLine does and shows the newest matching history entry as
a ghost, so the line looks the same before and after a handover. Without
integration, on the alternate screen and while a command runs, keys go
straight to the shell as today.

No new dependency in the phase: the editor buffer is a `String` with a
grapheme-aware cursor (not `ropey`), search is literal (no `regex`), the
fuzzy scorer and the URL scanner are our own.

Out of scope (stay in later phases or out): own completions, coloring
unknown commands (only the shell knows which names exist), cmd.exe
integration (cmd has no "command started" hook), regex search, complex
shaping with `rustybuzz`, the RGBA color-emoji atlas, configurable
keybindings, tearing a tab off into a new window, WT OpenConsole and Tracy
(Phase 4).

## Milestones

Each milestone has its own file: its goal and *Done when*, its design and,
once done, its results.

| # | Milestone | Status |
|---|---|---|
| 1 | Phase 3 design (these documents) | Done 2026-11-25 |
| 2 | [Measurement first](m02-measurement.md) | Done 2026-11-25 |
| 3 | [Semantic prompts and cwd](m03-semantic-prompts.md) | Done 2026-11-25 |
| 4 | [Shell integration](m04-shell-integration.md) | Done 2026-11-30 |
| 5 | [Block cards](m05-block-cards.md) | Done 2026-11-30 |
| 6 | [Block navigation and actions](m06-block-actions.md) | Done 2026-11-30 |
| 7 | [Input editor](m07-input-editor.md) | Done 2026-11-30 |
| 8 | [Command history](m08-history.md) | Done 2026-12-01 |
| 9 | [Scrollback search](m09-search.md) | Done 2026-12-01 |
| 10 | [Command palette](m10-command-palette.md) | Done 2026-12-02 |
| 11 | [Hyperlinks](m11-hyperlinks.md) | Done 2026-12-03 |
| 12 | [Suggestions and highlighting](m12-suggestions.md) | Done 2026-12-03 |
| 13 | [Block padding](m13-block-padding.md) | Done 2026-12-04 |
| 14 | [Gate round](m14-gate.md) | Done 2026-12-05 |

Milestones 3 → 4 → 5/6 and 3 → 7 → 8 → 12 depend on each other; 9, 10
and 11 only need milestone 2 and can go in any order after it; 13 needs 5
and the bottom-anchored view (milestone 7, later changes).

## Keybindings

Added to the fixed table in `crates/app/src/keymap.rs` (configurable
later), checked before any key encoding. The Phase 1 and Phase 2 keys stay.
Editor keys only apply while the editor is active; elsewhere they go to the
shell as before.

| Action | Keys | Milestone |
|---|---|---|
| Previous / next prompt | Ctrl+Shift+Up / Ctrl+Shift+Down | 6 |
| Select a block's output | click on its card header | 6 |
| New line in the editor | Shift+Enter | 7 |
| Hand the line to the shell | Tab, Ctrl+R | 7 |
| History back / forward (by prefix) | Up / Down in the editor | 8 |
| Accept the suggestion / its next word | Right or End / Ctrl+Right at the end of the buffer | 12 |
| Search the scrollback | Ctrl+Shift+F | 9 |
| Next / previous match | Enter or F3 / Shift+Enter or Shift+F3 | 9 |
| Close the search or the palette | Esc | 9, 10 |
| Command palette | Ctrl+Shift+P | 10 |
| Open a link | Ctrl+click | 11 |
| New line in a CLI agent (`CSI 13;2u` with the kitty keyboard protocol, else Alt+Enter) | Shift+Enter | [7, later](m07-input-editor.md#later-changes) |
| Rename a tab (Enter keeps, Esc drops, empty restores its title) | double click on it, or the palette's "Rename tab" | after 10 |
| Paste a file's path | drop the file on the window | [7, later](m07-input-editor.md#later-changes) |
| Paste a screenshot into a CLI agent (sent as Alt+V) | Ctrl+V with an image on the clipboard | [7, later](m07-input-editor.md#later-changes) |

## Budget

The roadmap budget stays. Additions (now in the roadmap, measured at the gate):

| Scenario | Target |
|---|---|
| Idle with the integration and the editor dock | < 35 MB (Phase 2: 9.3 MB; measured 9.3 MB) |
| Each finished block | < 64 B (10k blocks < 1 MB), freed with its lines (measured 52.7 B) |
| History loaded (10k entries) | < 1 MB (loaded at the first keystroke in an editor, [milestone 12](m12-suggestions.md); measured 0.43 MB) |
| Suggestion lookup (10k entries) | < 1 ms per keystroke, even with no match (measured 201 µs) |
| Scrollback search open on 100k lines | < 1 MB while open, returned on close (measured −0.14 MB) |
| Scrollback search speed | every match of 100k lines in < 250 ms, never more than one frame of UI work per tick (measured 69 ms) |
| Command palette open | < 0.5 MB, returned on close (measured 0.00 MB) |
| 100k-line scrollback with an OSC 8 link on every line | still < 15 MB (measured 10.7 MB) |

## Gate criteria

- `cargo xtask mem-bench`: idle < 35 MB with the integration and the
  editor dock, first frame < 150 ms; `--scenario tabs`, `windows`,
  `minimized`, `fallback` and `scrollback` unchanged within their budgets;
  `--scenario blocks`: < 64 B per block, memory back after `clear`;
  `--scenario search`: < 1 MB while open, returned on close, all matches
  in < 250 ms; `--scenario links`: 100k lines < 15 MB.
- 0 allocations per frame (`alloc-count`) while typing in the editor (with
  a suggestion and highlighting shown), with search matches shown and scrolled through cold pages, and with the
  palette open and filtered (after the first frame of each).
- 0 % idle CPU at a prompt with the editor active (no caret animation
  loop).
- Shell integration checklist on pwsh 7, Windows PowerShell 5.1, bash and
  zsh in WSL: blocks with exit codes and durations, the cwd followed by new
  tabs and splits, editor submit, multi-line submit, Tab and Ctrl+R
  handover (on pwsh the line keeps its colors), accepting a suggestion, a
  TUI app on the alternate screen (vim, htop) with the editor
  out of the way, a prompt that already emits OSC 133 (oh-my-posh or
  starship) without injection.
- vttest menus 1, 2, 3, 6 and 8 still pass.
- Rendering checklist: `cargo xtask screenshot` of block cards (success,
  failure, sticky header), the editor dock (single and multi-line, a
  selection, IME pre-edit, a highlighted line with a suggestion), the
  search bar with matches, the palette and a hovered link, in both themes
  at 100, 125 and 150 %. The new theme tokens, and the highlight colors on
  `block_header`, pass the WCAG tests in `crates/theme`.
- `cargo test --workspace` and `cargo clippy --workspace --all-targets`
  clean.

Results of the gate round: [milestone 14](m14-gate.md).
