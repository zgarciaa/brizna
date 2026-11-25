# Phase 3, milestone 5 — Block cards

[Phase 3](README.md) · Proposed

## Goal

Draw each finished block as a card: a background behind its rows, a stripe
by exit status, the duration and exit code in its header, and a sticky
header while the block's prompt is scrolled out above the pane. Done when:
`cargo xtask screenshot --sample blocks` shows the cards in both themes at
100, 125 and 150 % (captures reviewed); the new tokens pass the WCAG tests;
0 allocations per frame with `alloc-count` scrolling through 10k blocks of
cold pages; idle unchanged.

## Design

- Theme tokens (`crates/theme`, both themes): `block` (the card's
  background, a step from `background`), `block_header` (the prompt row),
  `success` and `error` (the stripe and the exit code), `block_meta` (the
  duration text). The WCAG tests gain `foreground` over `block` and
  `block_header`, and `block_meta` over `block_header`; ANSI colors over
  `block` are checked like they are over `background`.
- Geometry (`crates/app/src/blocks.rs`, pure, physical px): a card spans
  the rows from its prompt line to the row before the next block's prompt
  (or its `end` line), clipped to the pane. It is drawn as a `ROUNDED`
  rect (radius 6 logical px) in the pane's padding area, so the text grid
  does not move: cards touch the padding edges horizontally and leave
  2 logical px between each other vertically, taken from the gap above the
  prompt row's glyphs.
  - A stripe 3 logical px wide at the card's left edge, inside the
    padding: `success` for exit 0, `error` otherwise, `block_meta` for an
    unknown exit.
  - The header is the prompt row (A to B), with `block_header` behind it;
    at its right edge, in UI text (the Phase 2 [renderer](../phase-2/m06-renderer.md)'s
    `Scene::text`), the duration (`820 ms`, `12.4 s`, `3 m 05 s`) and,
    when it is not 0, the exit code.
  - The open block (at the prompt or running) has no card: the live prompt
    and running output look as they do today.
- Sticky header: when a card's prompt row is above the view and the card
  still covers the top row, its header is drawn pinned at the top of the
  pane over the grid (`over` layer, `block_header` background, the command
  text from the input line's cells, one row tall), with its duration.
- Cards are drawn into the scene before the grid's text, after the
  backgrounds; cell backgrounds equal to the theme's background are left
  transparent over a card (the default background is the card's), any
  other cell background is drawn as today.
- Never on the alternate screen; a pane without blocks draws nothing new.
- Per frame: the visible cards are found by binary search in the
  `BlockList` on the view's first and last absolute lines and copied under
  the snapshot's lock into a reused per-pane `Vec` (at most rows + 1
  entries). Their primitives go into the existing instance buffer; nothing
  is allocated after the first frame at a given size.
- `cargo xtask screenshot --sample blocks`: a fixed script of blocks (a
  success, a failure with exit 2, a long one scrolled so its header is
  sticky, one with colored output and background cells), captured in both
  themes.

## Results

_Pending._
