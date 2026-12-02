# Phase 3, milestone 10 — Command palette

[Phase 3](README.md) · Done 2026-12-02

## Goal

Ctrl+Shift+P opens a palette with every action brizna has, filtered by a
fuzzy match as you type, each with its keys. Done when: the scorer tests
pass; every keymap `Action` and the palette-only commands below run from
it; it takes < 0.5 MB while open and gives it back on close; 0 allocations
per frame while filtering after the first; captures reviewed in both
themes at 100, 125 and 150 %.

## Design

The table, the scorer and the drawing are `crates/app/src/palette.rs`;
the keys each row shows are `keymap::keys`.

Changed from the proposal while building it:

- **The keys come from `keymap::keys(Action)`**, a label per action next
  to the key table. "From the keymap, so they never drift" holds through a
  test, not by construction: `labels_round_trip` reads every label back
  into a key press and checks that `keymap::action` gives that action.
- **Every keymap `Action` but two**: `CancelDrag` (Esc while a tab is
  dragged; no palette is open then) and the new `Palette` itself. The test
  walks `keymap::ALL`, a list beside the enum that an exhaustive match
  keeps complete. "Search the scrollback" is the `Search` action, not a
  palette-only command. 31 items.
- **Matches are `(u16 index, i16 score)`**: the length term can take a
  score below zero.
- **Scorer.** A DP over (query char, label char) on the stack (labels
  and queries up to 64 chars; a longer query matches nothing): each match
  16, a word start +12 (after a non-alphanumeric char, or a capital after
  a lowercase letter), the label's first char +16 more, right after the
  previous match +10, −1 per label char skipped between matches, then −1
  per label char. Word starts weigh more than runs, so "tab" scores
  "Toggle a bar" over "Go to tab 1" (acronyms work). The best alignment
  also gives the matched chars, drawn in `accent`. Sorted with
  `sort_unstable_by_key` on (score, index), which keeps the table's order
  on ties and does not allocate (the stable sort does past 20 items).
- **The selected row** is `tab_hover` with an accent stripe at its left:
  `tab_hover` alone is a 1.05–1.1 step from `tab_active`, invisible in
  both themes' captures.
- **The palette is modal**: it takes every key, releases included (the
  release of the key that closed it is swallowed, as keymap matches are),
  every click (a press outside closes it and goes nowhere else, its release
  neither), the wheel (it scrolls the list) and IME commits. Ctrl+Shift+P
  closes it again. PageUp / PageDown move a page; Up / Down wrap around.
- **Dimming**: with the palette open every pane gets one `pane_dim` (the
  unfocused panes of a split are not dimmed twice).
- **No allocations while filtering**: opening reserves the window's
  `Scene` for 12 rows of up to 8 label runs each, a few KB the scene keeps
  after closing (as it keeps any frame's peak). Without it a keystroke that
  split labels into more runs than before grew the scene once.
- **Theme for this run**: an override over `theme` until the config's
  theme changes (a saved theme wins); `system` follows the Windows app
  mode as the config's does.
- **Toggle the editor in this pane**: a per-pane flip of `[editor]
  enabled`, so it also turns the editor on in one pane when the config has
  it off.
- **Open the config file**: `brizna_config::create_default` writes
  `DEFAULT_TOML` (every key with its default, the optional ones commented;
  a test checks it parses to `Config::default()`) when the file is
  missing, never over an existing one. `ShellExecuteW` opens it; with no
  app for `.toml`, Notepad. The folder opens in Explorer.

As proposed:

- Overlay centered horizontally in the window, 20 % from the top, 560
  logical px wide (or the window's width minus 32): a query field (the
  editor's buffer type, single line, drawn by the search bar's
  `query_line`, now shared) over a list of up to 12 rows (fewer in a short
  window); the rest scroll, with a thumb. Rounded rects and UI text in
  `over`, a shadow-free panel in `tab_active` with a `divider` border; the
  panes under it dimmed with `pane_dim`.
- Items: a static table of `(label, action)`; the palette-only commands are
  theme dark / light / system (the config is not written), toggle the
  editor in this pane, copy last command, copy last output, open the config
  file, open the config folder.
- Keys: Up / Down (and Ctrl+P / Ctrl+N) move, Enter runs the item and
  closes, Esc closes, a click on a row runs it, a click outside closes. One
  palette per window.
- Memory: the state (the query, the folded query, the matches reserved for
  the whole table) is created on open and dropped on close.
- `bench:palette <filter>` (acked with `matches=<n> heap=<b>`) and
  `bench:palette-close`; `--scenario search` now types the filter a char
  at a time (`t`, `ta`, `tab`). `cargo xtask screenshot --sample palette`
  for the captures.

## Results

2026-12-02: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 % (132×37 cells).

| Done when | Result |
|---|---|
| The scorer tests pass | **Pass** (8 in `palette.rs`, 1 in `keymap.rs`, 1 in `brizna-config`, 1 in `brizna-theme`): prefix over word start over scattered; consecutive over apart; case-insensitive; shorter labels on ties; no match (out of order, longer than the label, past 64 chars); the matched chars of the best alignment; the table's order for an empty query and on ties; moves (wrap, pages); the list scrolling with the selection, clicks on rows, a short window; no frame growing the scene after the reserve across a typed query |
| Every keymap `Action` and the palette-only commands run from it | **Pass** by test: `every_keymap_action_is_in_the_table` walks `keymap::ALL` (all but `CancelDrag` and `Palette`, see above) and each palette-only command once; `labels_round_trip` checks every row's keys. Each runs through `key_action` (the same path as its keys) or the code its `bench:` op drives (`copy-last-*`); not run by hand, see below |
| < 0.5 MB while open, given back on close | **Pass**: `--scenario search`, `palette "tab"` open **+0.00 MB** (+0.01 MB at most over five runs), closed **+0.00 MB** from before it opened, in every run. The ack's heap: the 31-entry match list (124 B) and the query |
| 0 allocations per frame while filtering after the first | **Pass**: the scenario on an `alloc-count` build: the frames that drew `t`, `ta` and `tab` (the first one included) allocated nothing; only the frames that took each `bench:` title allocated (3 or 4, the bench's own sync as in milestone 9). Before the scene reserve the frame that drew `ta` allocated once |
| Captures reviewed in both themes at 100, 125 and 150 % | **Partly**: `cargo xtask screenshot --sample palette` at **125 %** (the monitor's scale) in dark, light and dark after a minimized switch, filtered by "pane" (word-start and scattered matches in `accent`, keys at the right, the selected row), and once with an empty query (the scroll thumb, the placeholder). The selected row got its stripe after this review. 100 and 150 % need the display scale changed; not captured |

Other scenarios with this build, **Pass**: idle **9.5 MB**, first frame
119–122 ms over three runs (one run right after a release build: 336 ms,
with the renderer ready at 262 ms, the GPU device spread noted in
milestone 8); `scrollback` +9.7 MB; `blocks` +54.1 B per block (52.7 B by
`bench:blocks`), the prompt jumps unchanged; `tabs` 0.24 MB per tab,
0.21 MB per pane, `pty-*` threads 2 / 18 / 2. The scenarios' first frames
took 122–211 ms (the same spread). `cargo clippy --workspace
--all-targets` clean; `cargo test --workspace` clean but for the
intermittent history test below.

Found while measuring, not caused by this milestone:

- `--scenario search`'s **search closed** check failed in three of six
  runs (+0.44 to +0.49 MB, slack 0.2 MB). The build of the previous commit
  (milestone 9) fails it as well, in two of four runs (+0.29, +0.43 MB):
  the size of the cold pages' decode cache, which `bench:scroll-end`
  should leave behind. It needs its own look.
- `history::tests::two_writers_append_to_one_file` failed in two of about
  eight full `cargo test` runs (a writer's newest entry missing after a
  concurrent rewrite) and passes alone; milestone 8's code, untouched
  here. It needs its own look too.

Not checked by hand: typing and clicking in the palette of a live window
(the keys go through `palette_key` to the editor's and the palette's
tested methods; the bench ops drive the same `refilter` and frames),
running each item from it, the IME into the query, and "Open the config
file" / "folder" (it would create and open the real `%APPDATA%` config).
