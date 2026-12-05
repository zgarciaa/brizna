# Phase 4, milestone 7 — Color emoji

[Phase 4](README.md) · Proposed

## Goal

Emoji in color, from Segoe UI Emoji, in an RGBA atlas created only when
the first color glyph shows up, the "RGBA emoji atlas" the roadmap planned
(see [*Where the savings come from*](../ROADMAP.md#where-the-savings-come-from),
item 6) and Phases 2 and 3 left out. Done when: `--scenario emoji`
([milestone 2](m02-measurement.md)) stays < 2 MB over idle after the first
emoji, nothing changes at idle, and the atlas is freed when every window is
minimized; 0 allocations per frame with emoji on screen after their first
draw; `screenshot --sample emoji` is reviewed in both themes at 100, 125
and 150 %; text symbols still draw as monochrome masks.

## Design

- Which font: today `fallback.rs` swaps Segoe UI Emoji for Segoe UI Symbol
  whenever the system fallback picks it, so every emoji is drawn as a
  monochrome mask. That swap stays for text presentation (✳, ❤, ⚠ alone)
  and goes for emoji presentation: a char with the Unicode
  `Emoji_Presentation` property (😀, 🚀, ✅), or any emoji followed by
  U+FE0F in its grapheme cluster. `Emoji_Presentation` is a small table of
  ranges in `brizna-render`, generated from `emoji-data.txt` with its
  Unicode version noted (no dependency).
- Rendering: for those, swash's `Render` is given
  `[Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit),
  Source::Outline]`, so it draws Segoe UI Emoji's COLR layers with its
  first palette and falls back to a mask if a glyph has no color form. The
  result is premultiplied RGBA.
- The RGBA atlas: a second texture (`DXGI_FORMAT_R8G8B8A8_UNORM`, its own
  `etagere` allocator) owned by the shared `Gpu` next to the R8 one,
  created at the first color glyph at 256×256 (256 KiB) and grown by
  doubling like the R8 atlas, up to 1024×1024 (4 MiB, reached only with
  hundreds of distinct emoji at a large scale). Dropped, with its cache
  entries, where the R8 atlas is reset: when every window is minimized
  ([Phase 2, milestone 3](../phase-2/m03-minimized.md)) and on a scale
  change; the next color glyph creates it again.
- Shader: a new `KIND` for color glyphs samples the RGBA atlas and outputs
  its color with the cell's opacity, not tinted by the foreground. A
  selected or search-highlighted emoji keeps its colors; the cell's
  background shows the state.
- Width: unchanged. Emoji-presentation chars are already wide (East Asian
  Width W); a text-default symbol followed by U+FE0F keeps the width
  brizna gives it today, which has to match what conhost and the shell
  count, and its glyph is scaled to fit. Changing that is a `brizna-term`
  decision with its own byte-level tests, not part of this milestone.
- Out of scope (they need shaping, `rustybuzz`): ZWJ sequences (👩‍💻 shows
  as 👩 and 💻), skin-tone modifiers drawn joined (shown after the base),
  regional-indicator flags (Segoe UI Emoji has none anyway).
- Config: `[font] color_emoji = true`; `false` keeps today's monochrome
  drawing and never creates the atlas.
- `cargo xtask screenshot --sample emoji`: a line of each kind (default
  emoji, text symbols with and without U+FE0F, a ZWJ sequence, emoji in a
  selection and in a search match, next to Hack and CJK).

## Results

_Pending._
