# Phase 3, milestone 10 — Command palette

[Phase 3](README.md) · Proposed

## Goal

Ctrl+Shift+P opens a palette with every action brizna has, filtered by a
fuzzy match as you type, each with its keys. Done when: the scorer tests
pass; every keymap `Action` and the palette-only commands below run from
it; it takes < 0.5 MB while open and gives it back on close; 0 allocations
per frame while filtering after the first; captures reviewed in both
themes at 100, 125 and 150 %.

## Design

- Overlay centered horizontally in the window, 20 % from the top, 560
  logical px wide (or the window's width minus 32): a query field (the
  editor's buffer type, single line) over a list of up to 12 rows; the
  rest scroll. Drawn with the Phase 2 renderer's rounded rects and UI text
  in `over`, a shadow-free panel in `tab_active` with a `divider` border;
  the selected row in `tab_hover`. The panes under it are dimmed with
  `pane_dim`.
- Items: a static table (`crates/app/src/palette.rs`) of
  `(label: &'static str, action: PaletteAction)`; the keys shown at each
  row's right come from the keymap, so they never drift. It contains every
  keymap `Action` (new tab, close pane, split right/down, new window, next
  / previous tab, focus pane …), and the palette-only commands: theme dark
  / light / system (for this run; the config is not written), toggle the
  editor in this pane, search the scrollback, copy last command, copy last
  output, open the config file (`ShellExecuteW` on `config.toml`, created
  with the defaults when missing), open the config folder.
- Scorer: own subsequence match (every query char in order, folded as the
  search folds), scored by consecutive runs, matches at word starts and at
  the label's start, and shorter labels; ties keep the table's order. The
  table has ~40 items, so a full rescore per keystroke is microseconds.
- Keys: Up / Down (and Ctrl+P / Ctrl+N) move, Enter runs the item and
  closes, Esc closes, a click on a row runs it, a click outside closes.
  One palette per window; opening it in another window closes none.
- Memory: the overlay's state (the query, a `Vec<(u16 index, u16 score)>`
  of matches reserved for the whole table) is created on open and dropped
  on close.
- `bench:palette <filter>` and `bench:palette-close`
  ([milestone 2](m02-measurement.md)).
- Tests (`palette.rs`): scores and order for prefix, word-start and
  scattered matches; no match; every `Action` of the keymap present in the
  table (a test walks the `Action` enum).

## Results

_Pending._
