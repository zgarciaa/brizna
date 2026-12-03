# Phase 3, milestone 12 — Suggestions and highlighting

[Phase 3](README.md) · Done 2026-12-03

## Goal

The editor ([milestone 7](m07-input-editor.md)) shows from the first
keystroke what the shell's own editor shows only after a handover: the
rest of the newest matching history entry as a ghost after the cursor,
accepted with Right, and the line colored by token kind. Today the dock
draws the typed text in plain `foreground`; Tab hands the line to
PSReadLine, which then colors it and shows its own prediction, so the line
changes look on Tab.

Done when: the `suggest.rs` and `highlight.rs` tests pass; a suggestion is
found in < 1 ms per keystroke over 10k entries, even with no match; typing
with a suggestion and highlighting shown allocates nothing per frame after
the first; the line keeps its colors across a Tab handover on pwsh with
PSReadLine's default colors; the new contrast tests pass in both themes;
`[editor] suggestions = false` and `highlight = false` give milestone 7's
dock; idle unchanged.

## Design

Changed from the proposal while building it:

- **Two light-theme colors are darker.** On the light theme's
  `block_header` (`#eceef2`), cyan `#11798a` was 4.38:1 and bright green
  `#23802a` 4.31:1. They are now `#0f7487` (4.67:1) and `#217a28`
  (4.66:1). Both only gain contrast on the light backgrounds, so terminal
  output stays as readable as before.
- **The lookup runs in the frame, before the terminal's lock**, when it
  finds a new editor revision or history generation. That happens once
  per edit, whatever made it (a key, a paste, an IME commit, a bench op).
  Accepting refreshes first, so a key pressed before the next frame still
  takes the current suggestion. A buffer that still has text when the
  window comes back from minimized loads the history again on that frame.
- **Shift+Right and Shift+End select** as before, and Ctrl+End still goes
  to the buffer's end: only Right, End and Ctrl+Right accept.
- **PSReadLine 2.4.5's defaults, checked:** `Get-PSReadLineOption` gives
  command `93`, parameter and operator `90`, string `36`, variable and
  keyword `92`, comment `32`, number `97`, type, member and default token
  `37`, inline prediction `97;2;3`: the table below as proposed.
- **`screenshot --sample editor`** types
  `Get-ChildItem -Filter "*.rs" | sls $日本`. Its history suggests
  ` -List | measure`, and holds an older entry that goes on with the
  letters the sample types after 20 s, so a suggestion keeps showing while
  `alloc-count` checks the frames. The sample's shell is not pwsh, so the
  line is one that colors the same in both dialects.

As proposed:

### Suggestions

- **Source:** the history of [milestone 8](m08-history.md), the same
  entries Up walks. The suggestion is the newest entry that starts with the
  whole buffer and is longer than it (`Entries::older(text, len)`, the
  walk's match), case-sensitive like the walk. No new store, no ranking by
  cwd or frequency.
- **When:** only while the buffer is non-empty and on one line, the cursor
  at its end, with no selection, no IME composition and no history walk
  going. Anything else hides it.
- **Computed per edit, not per frame:** the pane keeps
  `(revision, generation, entry index)` and looks again only when the
  editor's `revision` or the history's `generation` changes. The frame
  reads the entry's tail straight from `Entries`: nothing is copied.
- **Loading:** the history now loads on the first char typed into an
  editor (it loaded on the first Up), still dropped when every window is
  minimized, and loaded again on the next keystroke. Idle reads nothing.
- **Drawn:** after the cursor, in `block_meta` (muted text that already
  passes 4.5:1 on `block_header`) and italic, as PSReadLine's
  `InlinePrediction` is. It never grows the dock: it is cut at the end of
  the caret's row. A multi-line entry shows up to its first line break,
  then `…`.
- **Accepting:**
  - Right or End at the end of the buffer: the whole entry (a multi-line
    one whole).
  - Ctrl+Right at the end: up to the end of the suggestion's next word
    (the editor's word chars, so a path is one word).
  - Each acceptance is one undo step (`Editor::insert`), and the
    suggestion is looked up again for the longer buffer.
  - Enter submits the typed text only, and Tab and Ctrl+R hand over the
    typed text only, as fish does: the shell then shows its own prediction.

### Highlighting

- **Syntactic, as PSReadLine's:** PSReadLine colors the first word of a
  command as a command without checking that it exists (the `wsl` that
  turns yellow on Tab is colored by its position). The dock does the same,
  so it needs no lookup and holds no memory.
- **A char-at-a-time classifier** (`crates/app/src/highlight.rs`, pure):
  `Lexer::new(dialect)`, then `next(char) -> Kind` for each char of the
  buffer, which `dock::lay_out` calls while it lays cells out. It keeps a
  few bytes of state (in a word, in a quote, at command position) and no
  buffer, so it allocates nothing and costs nothing measurable in the two
  layouts per frame.
- **Dialects:** `PowerShell` for panes whose shell is `ShellKind::
  PowerShell`, `Posix` for `Wsl` and the rest (bash and zsh, through the
  integration).
- **Kinds and colors:** the colors are PSReadLine 2's defaults, so the line
  does not change on handover. They are checked against
  `Get-PSReadLineOption` on the machine when building, and set from the
  theme's `ansi` palette, so they follow the theme:

  | Kind | What | Color |
  |---|---|---|
  | Command | the first word, and the first after `\|`, `;`, `&&`, `\|\|`, `&` (Posix), `(`, `{`, `$(`; in Posix after `NAME=value` prefixes | `ansi[11]` (bright yellow) |
  | Parameter | a word starting with `-` after the command | `ansi[8]` (bright black) |
  | Operator | `\|`, `;`, `&`, `&&`, `\|\|`, redirections (`>`, `>>`, `<`, `2>&1`) | `ansi[8]` |
  | String | `'...'`, `"..."` (Posix: also `$'...'`), to the end of the buffer if not closed | `ansi[6]` (cyan) |
  | Variable | `$name`, `${...}`, PowerShell `$env:NAME`, `$global:x` | `ansi[10]` (bright green) |
  | Keyword | a small fixed list at command position: PowerShell `if`, `elseif`, `else`, `foreach`, `for`, `while`, `do`, `switch`, `function`, `return`, `try`, `catch`, `finally`, `param`; Posix `if`, `then`, `elif`, `else`, `fi`, `for`, `while`, `until`, `do`, `done`, `case`, `esac`, `function`, `in` | `ansi[10]` |
  | Comment | `#` at the start of a word, to the end of the line | `ansi[2]` (green) |
  | Default | everything else (arguments, numbers, members, types) | `foreground` |

  PSReadLine draws numbers in bright white and types and members in white.
  Both are `foreground` here because white and bright white are unreadable
  on the light theme's `block_header`; on the dark theme they look the same.
- **Not a parser:** no nesting beyond one level of quotes and `$(`, no
  here-strings, no PowerShell type literals. An unclosed construct colors
  to the end of the buffer, as PSReadLine's does while typing.
- **Kept as is:** the prompt's cells keep their own colors, and the
  selection keeps blending over the token color. A user who changed
  PSReadLine's colors in their profile sees brizna's colors until the
  handover; `highlight = false` turns them off.

### Config, measurement, tests

- `[editor] suggestions = true` and `highlight = true`, both reloaded
  live, in `DEFAULT_TOML` with a comment each.
- `bench:history suggest <prefix>` reports the lookup's time over the
  loaded entries; `--scenario history` runs it with a matching prefix and
  with one that matches nothing, after its 10k entries.
- `alloc-count`: `screenshot --sample editor`'s shell types through
  `bench:editor-type` with suggestions and highlighting on, as milestone 7
  measured without them.
- `cargo xtask screenshot --sample editor` adds a highlighted pwsh line (a
  command, a parameter, a string, a variable, a pipe) with a suggestion
  after it, in both themes.
- Theme tests: the highlight colors (`ansi` 2, 6, 10, 11) and `block_meta`
  in italic at ≥ 4.5:1 on `block_header`, `ansi[8]` at ≥ 3:1 (the
  exception the terminal test already makes for it), in both themes.
- Tests:
  - `suggest.rs`: newest match first, duplicates, no suggestion for an
    exact match, an empty buffer, multiple lines, the cursor not at the
    end, a selection or a walk; looked up again only on a new revision or
    generation; a multi-line entry's first line; accepting whole and by
    word as one undo step each.
  - `highlight.rs`: each kind in each dialect; command position after each
    separator; quotes with separators inside; an unclosed quote; `#` inside
    a word (not a comment); `-` inside a word (not a parameter); the
    `wsl --shutdown` line of the issue.
  - `dock.rs`: the ghost cut at the row's end and never growing the dock;
    hidden with a selection and with IME pre-edit; token colors under the
    selection.

### Out of scope

- **Coloring unknown commands red** (as fish does). It needs to know
  whether a name exists, and only the shell knows: cmdlets, functions and
  aliases are not on the PATH, WSL's PATH is Linux's, and the shell cannot
  answer while it waits in ReadLine. A later milestone could have the
  integration send the names once per session; it needs its own memory
  budget.
- **brizna's own Tab completions** (options of each command, as Warp's
  specs do): Tab keeps handing the line to the shell.
- Telling entries apart by shell: the history is shared by every pane, so
  a command run in a WSL pane is suggested in a pwsh pane too.
- Merging with the shell's own history (Ctrl+R stays the shell's).

## Budget

- Suggestions: the history of milestone 8 (10k entries < 1 MB), now loaded
  at the first keystroke instead of the first Up, freed the same way. Per
  pane, 24 B for the cached lookup.
- Highlighting: no memory.
- Idle unchanged: nothing loads before a keystroke.

## Results

2026-12-03: release build, Intel UHD (low-power adapter), 125 %.

| Done when | Result |
|---|---|
| The `suggest.rs` and `highlight.rs` tests pass | **Pass**. `highlight.rs` (7): commands by position, after each separator, in parentheses and braces, not after a redirection (`2>&1`); parameters, negative numbers, numbers and paths where a command goes; strings with separators inside, a quote mid-word, a quote where a command goes, unclosed; backtick and backslash escapes; variables (`$HOME/x`, `${a b}`, inside double quotes, `$?`, `$1`, `$env:PATH`, `@args`, `$x = cmd`, `NAME=v cmd`); keywords per dialect and only where a command goes; comments, `#` inside a word, a comment ending with its line; the issue's `wsl --shutdown`. `suggest.rs` (6): newest match, duplicates, exact and no match, case; only at the end of one line, with no selection, composition or walk; looked up again only on a new revision or generation, after an unload; accepting whole and by word as one undo step each; a multi-line entry; `next_word`. `dock.rs` adds 1: token colors, the ghost cut at the row's end without growing the dock, the ellipsis, colors under the selection, a full row |
| A suggestion in < 1 ms per keystroke over 10k entries, even with no match | **Pass**: `--scenario history`, **47 µs** with a match 8000 entries down, **290 µs** with none |
| Typing with a suggestion and highlighting allocates nothing per frame after the first | **Pass**: `alloc-count` build, `screenshot --sample editor`'s shell typing a char every 100 ms with a suggestion showing: 100 keystrokes. Each took 4 allocations in the frame that handled its `bench:` title (the bench's own sync, as in [milestone 7](m07-input-editor.md#results)) and 0 in the frames that redrew the dock. Exceptions: the first keystroke's frame (45, the history loaded; 27 with both features off); one allocation in the frame that first drew the suggestion; and one where the buffer's `String` passed 64 bytes, which a run with both features off also shows |
| The line keeps its colors across a Tab handover on pwsh | **Pass** by construction: each kind takes the palette index of PSReadLine 2.4.5's default for it, and the theme maps that index in both cases. Not looked at live |
| The new contrast tests pass in both themes | **Pass** after darkening the light theme's cyan and bright green (above) |
| `suggestions = false` and `highlight = false` give milestone 7's dock | **Pass**: no lookup (the history is not loaded by typing), and `Kind::Default` is the foreground (`dock.rs` test); both keys parse on their own (`brizna-config` test) |
| Idle unchanged | **Pass**: **9.5 MB** with pwsh (milestone 8: 9.3 MB), first frame 134 ms |

Rendering: `cargo xtask screenshot --sample editor`, dark and light at
125 %, shows the command in bright yellow, `-Filter` and the pipe in
bright black, the string in cyan, `$日本` in bright green and
` -List | measure` in italic `block_meta` after the caret.

Other scenarios with this build, **Pass**: `history` loads in 2.2 ms with
+0.45 MB, nothing is read before the first keystroke and the history is
dropped when minimized; `tabs` costs 0.26 MB per tab and 0.21 MB per pane,
with `pty-*` threads at 2 / 18 / 2. `history` printed a first frame of
163 ms with `bench-shell`, as milestone 8 recorded: `renderer ready` was
already 130 ms in. `cargo test --workspace` (388 tests, 3 live ones
ignored), `cargo clippy --workspace --all-targets -- -D warnings` and
`cargo fmt --all --check` are clean.

Not checked by hand: Right, End and Ctrl+Right in a live pane (the accept
path is `suggest::accept`, tested with a real editor and history; the key
wiring around it is milestone 7's), and the colors after a live Tab
handover.
