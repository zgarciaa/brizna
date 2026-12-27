# Phase 6, milestone 7 — Font family

[Phase 6](README.md) · Proposed 2026-12-27 · For 0.3.0, if it is ready

## Goal

`[font] family = "Cascadia Code"`. Done when: Cascadia Code (variable), Consolas
and a Nerd Font pass the `glyphs` sample at 100, 125 and 150 % in both themes; a
live change refits every pane; it costs < 2 MB private; and the first frame stays
< 150 ms with a family set. If it would delay the gate, 0.3.0 ships without it and
nothing else changes.

## Design

### The key

The name of an installed family, as Windows shows it. Unset, it is Hack, and
DirectWrite is still not touched until a character needs it. Live, like the rest
of `[font]`.

A family that is not installed, or not monospaced, leaves Hack, with a line on
standard error. Monospaced is measured: `i`, `M` and `0` advance the same. The flag
of the font is not asked, since patched fonts often have it wrong.

### Which face draws

For each character: the family in the cell's style, the family's regular face,
Hack in that style, Hack regular, then `font.fallback` and the system's fallback
as today.

- A style the family lacks is drawn with its regular face. No false bold or slant,
  as in the fallback.
- Box drawing, blocks and Powerline symbols stay brizna's own (`sprite.rs`).
- A glyph wider than its cells, such as the icons of a Nerd Font that is not
  *Mono*, is fitted as the fallback's are.
- The interface's text (tabs, palette, the search bar) stays in Hack
  ([decision 6](README.md#decisions)).

### Loading it

`fallback.rs` already finds a family, gets the file and index of a face and maps
the file read-only, so that it is not private memory. That part is shared.

- `Text` has four `FontRef<'static>` over the embedded files. They become faces
  that own their mapping, or point to the embedded bytes. The family's stay mapped
  and do not count in the 8 of the fallback.
- A `FontRef` gets a new cache key each time it is made from bytes, and swash's
  scaler cache goes by that key. Each face keeps its offset and key, so a glyph does
  not start that cache over.

### Variable fonts

Windows 11's Cascadia Code is one file with a weight axis. Regular and bold are the
same file and index, and what `font_file` returns cannot tell them apart: bold
would be drawn as regular.

Each face also keeps its axis values, from `IDWriteFontFace5::GetFontAxisValues`,
and gives them to swash's `variations`. A static font has none. The metrics of the
cell use them too.

The fallback has the same flaw today with a variable family in `font.fallback`.
Sharing the code corrects it.

### Startup

The grid is sized from Hack before the GPU exists, so that the shell starts in
parallel. With a family set, that point has to wait for DirectWrite. The lookup
starts with the process, on a thread that ends with it, as the D3D11 device does.
Its cost is measured before anything else is built on it.

A change of family goes the way a change of `font.fallback` does: every glyph is
dropped, and every grid is fitted again.

### Out

Ligatures (`font.family` draws one character at a time, as now), a family for each
style, weights other than regular and bold, and font files that are not installed.
A font installed while brizna runs is seen on the next start, as in
[Phase 2](../phase-2/m13-font-fallback.md).

## Tests

- Unit (`brizna-render`): the bold of Cascadia Code has more ink than its regular
  and the same advance, skipped where it is not installed; a family that does not
  exist, a proportional one, one without italics; the order of the faces; Hack's
  glyphs byte for byte as before with nothing set.
- Config: the key parses and defaults to unset; its row in `docs/config.md`, which
  today says that the font cannot be changed.
- `mem-bench --scenario font`, new: idle with Cascadia Code against Hack, a screen
  in four styles, a live change and back.
- `mem-bench --scenario startup`, 20 launches with a family, alternated with Hack.
- `cargo xtask screenshot --family <name>`: `glyphs`, `themes` and `editor` with the
  three fonts. With Hack, every sample is as before.
- `alloc-count`: 0 allocations per frame.
- By hand: a font for the user only, a Nerd Font with and without *Mono*, a wrong
  name saved while brizna runs, vttest menu 3.

## Checked and assumed

- Checked 2026-12-27: `CascadiaCode.ttf` and `CascadiaMono.ttf` have an `fvar`
  table, `consola.ttf` does not. swash 0.2.10 draws Cascadia Code's `m` at 21 px
  with 72 units of ink at weight 400 and 87 at 700, hinted or not, with the same
  advance (12.3 px).
- Assumed: that DirectWrite gives a usable weight for the bold of a variable
  family. If not, 400 and 700 are asked for by hand, within the axis.
- Assumed: < 2 MB. The nearest measurement is the first use of the fallback, which
  took 0.46 MB in Phase 2 and 0.70–0.83 MB at the last gate.
