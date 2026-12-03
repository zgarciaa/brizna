# Phase 3, milestone 5 — Block cards

[Phase 3](README.md) · Done 2026-11-30

## Goal

Draw each finished block as a card: a background behind its rows, a stripe
by exit status, the duration and exit code in its header, and a sticky
header while the block's prompt is scrolled out above the pane. Done when:
`cargo xtask screenshot --sample blocks` shows the cards in both themes at
100, 125 and 150 % (captures reviewed); the new tokens pass the WCAG tests;
0 allocations per frame with `alloc-count` scrolling through 10k blocks of
cold pages; idle unchanged.

## Design

Changed from the proposal while building it:

- **The sticky header is the frame's row 0, not an `over` layer.** The
  input line's cells (`B`'s line, prompt and command, colors kept) replace
  the top row of the pane's frame under the lock, in the terminal font, as
  the editor dock does with its rows; the card's header grows down to cover
  that row in the `under` layer, so the stripe and the card's edges carry
  on behind it. A header that comes, goes or changes block marks the view
  dirty so the terminal refills row 0. The proposal's `over` rect would
  have needed the command as UI text.
- **The stripe follows the corners.** The whole card is drawn in the
  stripe's color, then the card again inset by the stripe's width on the
  left (both `ROUNDED`, same radius), so the stripe is a crescent that
  thins out into the corners instead of a bar poking out of them. The
  header is a third rounded rect, with a strip squaring its bottom corners
  where the body continues.
- **Where a card starts and ends.** `D` at the start of a line (shells
  print it before the next prompt, after the output's last line break)
  belongs to that next line, so the card ends on the line before it, and
  never past the row before the next card. A prompt that started after
  output on the same line and moved itself to a new line (zsh's
  PROMPT_SP: `A` at a column past 0 with `B` on a later line) starts its
  card on the next line, so the output's last line stays with its own
  block.
- **The exit code reads `exit 2`**, in `error`, after the duration. A UI
  text backing rect in `block_header` sits under both, so a command long
  enough to reach the right edge goes under them rather than through them.
- **No cards on a reversed screen** (DECSCNM): the pane fills its own
  background there, over the `under` layer.
- **Light bright cyan is `#0a7787`** (was `#0b7d8f`): over the light card
  it gave 4.36:1, under the 4.5:1 the ANSI colors need. Every other ANSI
  color passes over `block` as it is.

As proposed:

- Theme tokens (`crates/theme`): `block` (dark `#18191d`, light
  `#f2f3f6`), `block_header` (from [milestone 7](m07-input-editor.md)),
  `success` and `error` (the ANSI green and red of each theme), and
  `block_meta` (dark `#8a909c`, light `#60666f`). The WCAG tests check
  every ANSI color over `block` as over `background`, the foreground over
  `block` (7:1) and the selection over it (4.5:1), `block_meta` and `error`
  over `block_header` (4.5:1, text), the four stripe colors (`success`,
  `error`, `block_meta`, `accent`) over `block` and `block_header` (3:1),
  and the card a visible step from the background and from its header.
- Geometry (`crates/app/src/blocks.rs`, physical px): a card spans the
  pane's width (its padding included, so the grid never moves), 6 logical
  px corners, a 3 logical px stripe, and 2 logical px between cards taken
  from the top of each prompt row. The header is the prompt (`A` to `B`'s
  line) on `block_header`, the rest on `block`. Durations read `820 ms`,
  `12.4 s`, `3 m 05 s`, `2 h 07 m`, formatted into a stack buffer.
- The open block (at the prompt or running) has no card.
- Cards go into the scene's `under` layer between a `Prim::Clip` of the
  pane and one back to the surface, before the dock bands; the pane draws
  over them, and its cells on the theme's background draw no background,
  so the card shows through while any other background (SGR, inverse, the
  selection) is drawn as before.
- Per frame: `blocks::collect` finds the visible cards by binary search in
  the `BlockList` (from the view's top line) and copies them into a reused
  per-pane `Vec`; the scene's buffers keep their capacity. Nothing on the
  alternate screen.
- `cargo xtask screenshot --sample blocks`: a long build (its prompt above
  the top row, so its header is pinned), a success, a failure with exit 2,
  output with colors and background cells, then a prompt (the editor dock).
  The sample's shell pauses between `C` and `D`, so the cards show real
  durations.

## Results

2026-11-30: release build, Intel UHD (low-power adapter), 1400×800
logical window at 125 %. Commits `e868383`, `fa424eb`, `2d3d526`,
`b1ea8fa`.

| Done when | Result |
|---|---|
| `screenshot --sample blocks` in both themes at 100, 125 and 150 % | **Pass**: dark, light and dark after a switch while minimized at each scale (the display's scale changed between runs), reviewed: the build's header pinned at the top with its duration, the stripes in `success` and `error`, `exit 2`, SGR and inverse backgrounds drawn over the card, the gap between cards, the dock band below. At 150 % the 1400×800 logical window (2100×1200 px) is larger than the 1920×1080 display; `PrintWindow` captures it whole |
| The new tokens pass the WCAG tests | **Pass**: `block_card_contrast`, and every ANSI color over `block` in `terminal_contrast` (after light bright cyan's change) |
| 0 allocations per frame with `alloc-count` scrolling through 10k blocks of cold pages | **Pass**: `--scenario blocks` with an `alloc-count` build, 48 jumps of 450 prompts, each drawn: every frame after a jump allocated nothing but the first (8: the decode cache's first pages). The frames that took each `bench:` title allocate 4, the bench's own sync as in milestone 7; during the marked ingest a frame that takes a new OSC 7 cwd allocates its name (milestone 4) |
| Idle unchanged | **Pass**: **9.5 MB** with pwsh in both runs (9.5 MB at milestone 7), first frame 101–106 ms |

Unit tests (`blocks.rs`, 4): a card's extent (`D` at a line's start,
output without a final line break, a prompt that moves itself to a new
line and one that shares the output's line, a two-line prompt); the
visible cards and the pinned header (at the bottom, in the middle of the
history, the row's cells with the background left transparent, a prompt
at the top row not pinned, from the top through cold pages, none on the
alternate screen); the geometry at 125 % (positions, the gap, a pinned
header, the primitives and their colors, the duration and exit code, none
under the dock); twelve durations.

Other scenarios with this build: `tabs` 0.24 MB per tab, 0.21 MB per pane,
memory back on close; `scrollback` +9.3 MB.

`--scenario blocks` gives **52.7 B per block** in `bench:blocks` (the
list's capacity, unchanged), but its whole-process delta moved between
**+53.7 and +90 B** over eight runs with the cards: four under the 64 B
budget (+53.7, +55.7, +56.5, +58.2) and four over it (+68, +70, +87,
+90), against +54.1 B for a build of `b815cc8` the same day and +53 /
+54 B for two runs that skipped the duration text. The sample with the marks is 18.4–18.5 MB with the cards
and 18.2 MB without them; the sample without marks moves between 17.7 and
18.0 MB, which is most of the spread. So drawing the cards costs a fixed
0.1–0.3 MB once (no atlas growth, no instance buffer growth: both were
logged), not a cost per block. Left for the gate round
([milestone 12](m12-gate.md)): the cards could join the pane's own draw
range instead of a clipped range of the `under` layer, or the scenario
could judge the budget by `bench:blocks`.

Not run here: a live session with a real shell (the cards were checked
with the sample and the byte-level tests).
