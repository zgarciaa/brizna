# Phase 3, milestone 12 — Suggestions and highlighting

[Phase 3](README.md) · Proposed 2026-12-03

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

_Pending._
