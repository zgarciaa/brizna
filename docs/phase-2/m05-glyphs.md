# Phase 2, milestone 5 — Procedural glyphs and underline styles

[Phase 2](README.md) · Done 2026-11-19

## Goal

Procedural glyphs (box drawing, block elements, Powerline, scan
lines), curly, dotted and dashed underlines, SGR 58 color, `xtask
glyph-sample` and `screenshot --sample glyphs`. Done when: the sprite
and snapshot tests pass; the glyph sample's captures in both themes
at the current scale show no gaps or seams between box and block
cells at the default line height and at 1.5, Powerline segments meet
their backgrounds, the four underline styles are distinct and take
the SGR 58 color, and a before/after pair (Hack vs sprites) is
recorded in *Results*; vttest menu 3 shows the scan lines (♦ and the
control pictures wait for milestone 13); 0 allocations per frame with
`alloc-count` on the glyph sample; idle Private Bytes unchanged.
**Done 2026-11-19** (see *Results*; vttest itself was not re-run, the
same DEC special graphics bytes go through ConPTY in the glyph sample).

## Design

Today box drawing, block elements and Powerline come from
Hack's glyphs, which are drawn for its own ascent + descent (1.164 em):
with the default `line_height` of 1.2, and more so up to 2.5, vertical
lines and blocks stop short of the next row. The scan lines U+23BA–23BD
that DEC special graphics maps `o p r s` to (vttest menu 3) are missing
from Hack. Curly, dotted and dashed underlines are drawn as a single one
(`snapshot.rs` folds them into `UNDERLINE`), and SGR 58 is parsed into
`Style::underline_color` but never drawn: every decoration takes the
foreground. `brizna-term` needs no change.

- `crates/render/src/sprite.rs` draws alpha masks on the CPU at the exact
  cell size, into a scratch `Vec<u8>` owned by the renderer (it grows to
  one cell on the first miss and is reused). `sprite::covers(ch)` is a
  range check. A covered char takes precedence over Hack's glyph and goes
  into the same R8 atlas through `glyph()`, under a reserved font slot
  `SPRITE` (8; Hack is 0–3, milestone 6's UI text 4–7). Bold and italic
  are ignored, so a sprite is never slanted and joins its neighbors in any
  style. `set_font` already clears the cache, so a DPI or font change
  redraws the sprites at the new cell size, and `trim()`'s atlas reset
  drops them like any glyph.
- A sprite's `GlyphEntry` places it like a glyph: `left = 0`, `top` =
  baseline minus its top row. A cell-sized sprite is one atlas entry of
  `w × h` (~11×20 px at 100 %). All of them (~175) fit in about 45 KB of
  the 512² atlas.
- Coverage:
  - Box drawing U+2500–257F. Each char comes from a `const` table of four
    arms (up, right, down, left), each `None | Light | Heavy | Double`,
    plus the special cases: dashes (U+2504–250B, 254C–254F), arcs
    (U+256D–2570) and diagonals (U+2571–2573).
  - Block elements U+2580–259F.
  - Powerline U+E0B0–E0B7: solid and thin triangles and half circles.
    The icons U+E0A0–E0A3 stay Hack's.
  - Scan lines U+23BA–23BD.
- Geometry, chosen so that cells join without seams at any size:
  - A light line is `underline_thickness` px thick and a heavy one twice
    that. A line of thickness `t` starts at `floor((w − t) / 2)` (or the
    same with `h`), so every cell puts it on the same pixels and light
    and heavy arms share a center within half a pixel.
  - A double line is two light lines with one light thickness between
    them. At a junction the inner lines stop at the crossing arm's inner
    line and the outer ones at its outer line.
  - Dashes split the gaps evenly, with half a gap at each edge, so a run
    of dashed cells keeps one rhythm.
  - Arcs have a radius of half the shorter side and meet the edge
    midpoints.
  - Axis-aligned parts are whole-pixel rects with no anti-aliasing.
    Arcs, diagonals, triangles and half circles get coverage from the
    distance to the edge (1 px of anti-aliasing, no supersampling).
  - Eighth blocks use `round(h · n / 8)` (or the same with `w`), so
    complementary blocks (▀ ▄, ▌ ▐) cover the cell exactly once.
    Quadrants split at `round(w / 2)` and `round(h / 2)`. Shades
    U+2591–2593 are a uniform alpha of 25, 50 and 75 %, not a dither.
  - Scan line `k` (1, 3, 7, 9, as in xterm's 9-scan-line cell) sits at
    `(h − t) · (k − 1) / 8` (integer division, like the centering above),
    so ─ falls on scan 5 and ⎺ / ⎽ touch the top and bottom edges.
- New instance kind `SPRITE` (2). The pixel shader reads the atlas as for
  `GLYPH` but skips the `text_contrast` boost, so the shades and the
  anti-aliased edges keep their exact coverage. A block cursor over a
  sprite recolors it like a glyph. The instance stays 32 B in this
  milestone (milestone 6 takes it to 36 B).
- Underline styles:
  - `cell_flags` gains `CURLY`, `DOTTED` and `DASHED` (bits 7–9).
    `FrameCell` gains `ul: u32`, the underline color, and grows from 16 to
    20 B (per cell of each drawn pane: +19.5 KB at 132×37).
  - The snapshot sets the flag for each style and resolves `ul`.
    `Color::Default` (SGR 59) gives the cell's final foreground, after
    SGR 7, DECSCNM and dim. An explicit SGR 58 color is resolved through
    the theme like `fg`; SGR 7 and DECSCNM do not swap it, and dim lowers
    its alpha as it does the text's. Strikethrough keeps the foreground.
  - Single and double underlines stay rects, now in `ul`. Curly, dotted
    and dashed are one-cell sprites keyed by pseudo-codepoints above
    Unicode (`0x11_0000 + style`, so they cannot collide with a char)
    under `SPRITE`, drawn at `underline_pos` in `ul`. A wide cell draws
    two of them.
    - Dotted: square `t × t` dots in `max(1, floor(w / 2t))` evenly
      spaced slots (rounding down keeps the gap across the join at least
      a dot wide).
    - Dashed: one centered dash of `round(w / 2)`.
    - Curly: one sine period per cell that starts and ends on its
      midline, with a peak-to-peak height of `max(3, 3t)`, stroked at `t`
      with distance-based coverage. It moves up if it would leave the
      cell.
  - Under a block cursor every decoration takes the cursor's text color,
    as today.
- Tests (`sprite.rs`, at cell sizes 8×16, 9×19, 10×20, 11×26, 13×31 and
  17×41, so odd and even widths and heights are covered):
  - For every pair of box chars whose arms meet, the touching edge columns
    or rows match pixel for pixel. Every arm reaches its edge with the
    thickness of its weight, and an edge without an arm is empty.
  - Shades average 25/50/75 % within 1/255. Complementary eighths and
    halves cover every pixel exactly once. The scan lines sit at their
    rows and ─ on scan 5. Powerline solids cover their full flat edge,
    so they meet a segment's background.
  - Dotted and dashed are periodic across a join. The curly line has
    ink in every column and no jump wider than its stroke, across the
    join included.
  - `snapshot.rs` gets a test through a `Term` fed the bytes for each SGR
    case: 4:3/4:4/4:5 set their flags, 58 with an indexed and an RGB
    color, 59, SGR 7 leaving an explicit color alone, dim.
- Review sample: `cargo xtask glyph-sample` prints a fixed screen:
  - The 128 box chars in a grid, each repeated three times so the joins
    show.
  - Tables drawn in light, heavy, double, mixed and rounded lines, and
    the dashes.
  - The block elements tiled, and the shades over a colored background.
  - A Powerline prompt with three colored segments.
  - `ESC ( 0` with `lqqk` / `x  x` / `mqqj` and `opqrs` (the scan lines).
  - Every underline style in the default color, an indexed color and an
    RGB one, also inverted, dimmed and under the cursor.

  `cargo xtask screenshot --sample glyphs` uses it instead of
  `theme-sample` and writes `target\screenshots\glyphs-<theme>-<scale>.bmp`.
  The theme captures keep their names. `--line-height <x>` sets
  `font.line_height` and adds `-lh<x>` to the names.
- Memory and allocations: the sprite tables are `const`. The scratch
  buffer holds one cell, and sprites are drawn only on a cache miss, so a
  steady-state frame allocates nothing. Idle Private Bytes must stay at
  9.1 MB (the larger `FrameCell` adds ~20 KB at 1400×800).

## Results

Release build, Intel UHD, 1400×800 logical at 125 % (1750×1000 physical,
13×26 px cells at the default line height, 13×32 at 1.5; 1 px light lines).

| Done when | Result |
|---|---|
| Sprite and snapshot tests pass | **Pass**: 11 tests in `sprite.rs` at six cell sizes (every arm of the 109 table-driven box chars against its edge, joins, dashes, shades, complementary blocks, quadrants, scan lines, Powerline, underline tiling), 2 in `snapshot.rs` |
| No gaps or seams at the default line height and at 1.5 | **Pass**, both themes (`cargo xtask screenshot --sample glyphs [--line-height 1.5]`) |
| Powerline segments meet their backgrounds | **Pass**: solid triangles and half circles cover their flat edge |
| Four underline styles distinct, in the SGR 58 color | **Pass**, with SGR 58 in its colon form (below) |
| Before/after pair recorded | Below |
| vttest menu 3 shows the scan lines | The same bytes (`ESC ( 0` then `o p q r s`) go through ConPTY in the glyph sample and draw ⎺ ⎻ ─ ⎼ ⎽; vttest itself was not re-run |
| 0 allocations per frame | **Pass** (below) |
| Idle Private Bytes unchanged | **9.1 MB** (was 9.1) |

Before and after (`--exe` with the build before this milestone, same
glyph sample, dark theme):

- Line height 1.5: with Hack's glyphs every vertical line, the tables'
  sides and stacked full blocks break between rows (about 7 px per row:
  the cell is 32 px, Hack draws them over 25), heavy and double tables do
  not meet their corners, and the shades are Hack's dither patterns. With the sprites the tables, stacked
  blocks and dashed boxes are continuous, double junctions close their
  inner and outer corners, and the shades are flat 25/50/75 % fills.
- At the default 1.2 (26 px cells) Hack leaves 1 px seams between rows,
  its corners and tees put their horizontal stroke a pixel off the ─ next
  to them, and its strokes have anti-aliased edges; the sprites are
  whole-pixel lines that line up.
- Hack has no glyph for the scan lines U+23BA–23BD nor the Powerline half
  circles U+E0B4–E0B7: tofu before, drawn now.
- Heavy lines are now twice the light thickness (2 px here), lighter than
  Hack's heavy strokes.
- Curly, dotted and dashed underlines were a single line in the
  foreground before; the snapshot now carries the style and the color.

SGR 58 through the inbox conhost: a probe through ConPTY showed that
conhost forwards `58:5:n` and `58:2::r:g:b` unchanged, drops
`58:2:r:g:b`, and splits `58;5;n` / `58;2;r;g;b` into separate SGRs
(`58;5;1` arrives as bold, underline and blink; `58;2;…` as dim). So an
underline color only reaches brizna in the colon form with the color
space slot; the samples use it (`theme-sample`'s red underline was bold
and blinking before). `brizna-term` parses every form, as the snapshot
tests feed it directly. This is conhost's behavior, not something brizna
can fix; the WT OpenConsole option in Phase 4 may change it.

Allocations, with `--features alloc-count` and a shell that redraws a
screen of every box char, Powerline glyph, scan line and underline style
(default, indexed, RGB, inverted) from the top-left corner every 100 ms
for 12 s: only frames 1, 4 and 5 allocated (startup and the first draw of
each sprite). A second run that also set a new title on every redraw drew
209 frames: the ~100 frames carrying a new title allocated 3 times each
(title handling with `BRIZNA_BENCH`, unrelated to this milestone), the
redraw frames none.

First frame 185–189 ms, over 150 ms at startup as before this milestone.
