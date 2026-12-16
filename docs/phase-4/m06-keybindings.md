# Phase 4, milestone 6 — Configurable keybindings

[Phase 4](README.md) · Done 2026-12-16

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

2026-12-16: debug and release builds of this milestone's branch, Intel
UHD (low-power adapter), Windows 11 build 26300, pwsh 7.6.11, inbox
ConPTY.

| Done when | Result |
|---|---|
| The keymap tests pass: parsing, an override, an unbind, labels read back | **Pass**: `cargo test -p brizna-app keymap` (12 tests in `keymap.rs`, and the palette's) and `brizna-config`'s `keys`: every action name and named key, `f1` … `f24`, malformed chords; an override, an unbind and an action with two chords; unknown names skipped with the rest kept; `labels_round_trip` on the defaults and on a user table using every kind of key; digits by physical key, letters by logical key; `DEFAULT_TOML`'s commented `[keys]`, uncommented, builds the default keymap |
| A rebind, an unbind and a hot reload work by hand | **Pass**: with `"ctrl+t" = "new_tab"`, `"ctrl+shift+w" = "none"` and `"alt+enter" = "split_right"` in `config.toml`, Ctrl+T opens a tab, Ctrl+Shift+W does nothing, Alt+Enter splits right; deleting the `none` line while brizna runs brings Ctrl+Shift+W back without a restart |
| The palette shows the effective keys | **Pass**: `palette::build` takes the labels from the `Keymap`; the `palette` screenshot sample is unchanged; a reload with a new `[keys]` redraws an open palette |
| The keymap of a user table < 4 KiB, built at load, never per frame | **Pass**: `keymap::tests::small`: the defaults, and a user table binding every action twice, stay under 4096 B of heap; `Keymap::new` runs at load and on a reload whose `[keys]` changed; a key press scans the `Vec` and allocates nothing |

`mem-bench` idle: **9.6 MB** private, first frame 129–133 ms (the first
run after the build, 2 s, waited on a cold pwsh: *shell spawned* 1993 ms);
`--scenario search`: the palette +0.00 MB open, every row within budget.
`cargo clippy --workspace --all-targets --all-features -- -D warnings`
clean.

### What changed in the design

- **The config reads, the app resolves.** `brizna-config` keeps `[keys]`
  as written (`Keys(Vec<KeyBinding>)`: chord, action, line), because the
  chords need winit's keys and the actions are the app's. `toml` sorts a
  table's keys, so the entries are read with `Spanned` keys and sorted
  back into file order; the span gives the line of each message. A value
  that is not a string is a config error like any other (the previous
  config stays); an unknown name is the app's message and is skipped.
- **Labels.** The user's entries go first, in file order, then the
  defaults they left; an action's label is its first chord. So
  `"ctrl+t" = "new_tab"` shows Ctrl+T in the palette while Ctrl+Shift+T
  still works. Modifiers read Ctrl, Alt, Shift in that order.
- **`plus` and `minus` ignore Shift** (`ctrl+shift+plus` is `ctrl+plus`):
  some layouts need Shift to type `+`, others do not; the numpad's match
  too. `control` is accepted for `ctrl`.
- **Copy and paste.** Both are now matched with the other actions,
  before the search bar and the editor, and go where the old keys went:
  the search bar (its query's selection, else the grid's; a paste is one
  line), the grid's selection (the newer one: a key in the editor clears
  it), the editor's selection, the editor or the shell for a paste. With
  nothing to copy, a copy chord without Shift is not taken and goes on,
  so Ctrl+C is ^C (in the editor it drops the line first, as before);
  one with Shift does nothing, as Ctrl+Shift+C did. Unbinding Ctrl+V
  sends ^V to the shell everywhere, the editor included. The palette's
  and the rename field's Ctrl+C / Ctrl+V stay fixed, like the editor
  keys.
- **The palette** closes on any chord of `palette`, and lists *Copy
  selection* and *Paste*. Its text reserve allows 24 bytes of keys per
  row (`Ctrl+Alt+Shift+Backspace`, the longest label; a test checks).
