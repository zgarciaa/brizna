# Phase 4, milestone 6 — Configurable keybindings

[Phase 4](README.md) · Proposed

## Goal

The app's keys come from the config: a `[keys]` table rebinds or unbinds
any action of the fixed table in `crates/app/src/keymap.rs`, which becomes
the default, and reloads with the rest of the config. Done when: the
keymap tests pass (parsing, an override, an unbind, labels read back); a
rebind, an unbind and a hot reload work by hand; the palette shows the
effective keys; the keymap of a user table stays < 4 KiB and building it
happens at load, never per frame.

## Design

- Config:

  ```toml
  [keys]
  "ctrl+shift+t" = "new_tab"
  "ctrl+t" = "new_tab"          # an action can have several chords
  "ctrl+shift+w" = "none"       # removes a default binding
  "alt+enter" = "split_right"
  ```

- Actions: every `keymap::Action` in snake_case (`new_tab`, `close_pane`,
  `next_tab`, `prev_tab`, `go_to_tab_1` … `go_to_tab_8`, `last_tab`,
  `split_right`, `split_down`, `focus_pane_left` / `right` / `up` /
  `down`, `new_window`, `prev_prompt`, `next_prompt`, `search`,
  `palette`), plus `copy` and `paste`: the clipboard keys move into the
  table so they can be rebound too. `none` removes a chord.
- Chords: `ctrl`, `shift`, `alt` in any order joined by `+`, then one key:
  a letter (matched on the logical key, so it follows the layout, as
  today), a digit (matched on the physical key, so Ctrl+1 works on AZERTY,
  as today), or a named key (`tab`, `enter`, `esc`, `space`, `backspace`,
  `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`,
  `insert`, `delete`, `f1` … `f24`, `plus`, `minus`). Case-insensitive.
- Resolution: the default table, then each user entry in file order
  overrides the chord it names. One chord, one action. `CancelDrag` (Esc
  while a tab is dragged) stays fixed: it is a mode, not a binding. So
  are the editor's keys (Enter, Shift+Enter, Up/Down, Right/End) and the
  Tab / Ctrl+R handover.
- A `Keymap` built when the config loads or reloads: a `Vec` of
  `(Chord, Action)` scanned linearly per key press (a few dozen entries),
  and the palette's label of each action (its first chord, formatted as
  `Ctrl+Shift+T`) as a `String` made there. `keymap::keys()` returns a
  `&str` borrowed from it instead of a `&'static str`, so drawing the
  palette still allocates nothing.
- Errors: an unknown action or key, or a malformed chord, is logged with
  its line and skipped; the rest of the table applies. A chord bound to
  something the shell needs (Ctrl+C, Ctrl+V without Shift) is the user's
  choice and not refused.
- AltGr: Ctrl+Alt+letter types characters on AltGr layouts (Spanish,
  German, Polish). The defaults keep Ctrl+Alt for the arrows only; a user
  who binds Ctrl+Alt+letter loses that character, which `docs/config.md`
  ([milestone 9](m09-release.md)) says next to the table.
- Tests (`keymap.rs`, `brizna-config`): parse every action name and named
  key; an override and an unbind on top of the defaults; an action with
  two chords; unknown names skipped with the rest kept; every label read
  back to its action through the lookup (`labels_round_trip`, extended
  to user tables); digits by physical key and letters by logical key.

## Results

_Pending._
