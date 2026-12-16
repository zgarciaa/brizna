# Phase 4, milestone 7 — Color emoji

[Phase 4](README.md) · Done 2026-12-16 (100 and 150 % by hand)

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

2026-12-16: debug and release builds of this milestone's branch, Intel
UHD (low-power adapter), Windows 11 build 26300 at 125 %, inbox ConPTY,
Segoe UI Emoji as shipped with that build.

| Done when | Result |
|---|---|
| `--scenario emoji` < 2 MB over idle after the first emoji | **Pass**: +0.57 MB in both runs (200 lines; R8 atlas 256 KiB, RGBA atlas 256 KiB) |
| Nothing changes at idle | **Pass**: idle **9.5 MB** private (9.6 MB in [milestone 6](m06-keybindings.md#results)); `bench:atlas` at idle: RGBA 0 KiB. A WARP test draws ASCII and checks that no RGBA atlas exists |
| The atlas is freed when every window is minimized | **Pass**: `bench:atlas` minimized: RGBA 0 KiB, R8 back to 256 KiB; private +0.41 MB over idle. The WARP test `emoji_are_drawn_in_color_from_their_own_atlas` checks `trim` drops the atlas and its entries, and that the next frame is the same as the first |
| 0 allocations per frame with emoji on screen after their first draw | **Pass**: `alloc-count` release build on the emoji sample for 45 s: after the first frame (959, the startup) only the frames that took a bench title allocated (7, 4 and 5 for the search, the selection and their first glyphs; 3, 1 and 1 as the tab title's emoji were drawn the first time); none of the frames of the 25 s that followed, a row redrawn every 100 ms with every emoji on screen, allocated |
| `screenshot --sample emoji` reviewed in both themes at 100, 125 and 150 % | **Pass at 125 %**, dark and light (and dark after a switch while minimized): default emoji in color in their two cells, U+FE0F symbols in color in one, U+FE0E and the text row as masks, ZWJ sequences as their parts, a search match and a selection showing in the background with the emoji's colors kept, dim fading them, the tab title's 🚀 ✅ in color. **100 and 150 % are left for a check by hand**: this machine's display is at 125 % |
| Text symbols still draw as monochrome masks | **Pass**: ❤ ⚠ ☀ ✔ ✳ alone come from Segoe UI Symbol as masks in the text color (`fallback::tests`, the WARP test's ❤ column has no hue, the sample's *text* row); with U+FE0E a default emoji is a mask too |

`cargo test --workspace`, `cargo clippy --workspace --all-targets
--all-features -- -D warnings` and `cargo fmt --all --check` clean.
First frame: over the 150 ms target on both this branch and its base
(`f875aaf`), alternated at idle: base 241, 236, 211 ms, branch 212, 178,
171 ms; *renderer ready* alone took 136–191 ms on both, as in
[milestone 5](m05-openconsole.md#results). Nothing this milestone adds
runs before the first frame. The gate measures it again.

### What changed in the design

- **Which chars.** `emoji::wants_color`: `Emoji_Presentation` (80 merged
  ranges from Unicode 18.0.0's `emoji-data.txt`, the version
  `unicode-width` 0.2.3 follows; a range check skips everything below
  U+231A) unless U+FE0E follows, or any char past ASCII followed by
  U+FE0F. ASCII stays text even with U+FE0F: the keycap bases (`#`, `*`,
  digits) are Hack's, and a keycap needs shaping. The selector counts only
  right after the base char (UTS #51): `vs_flags` reads it from the
  cluster, and the snapshot and the editor dock pass it to the renderer as
  two new cell flags, `EMOJI_VS` and `TEXT_VS`. The regional indicators
  are `Emoji_Presentation` but one cell wide in `unicode-width`; their
  glyph is fitted into the one cell, like a symbol with U+FE0F.
- **Which font.** A color lookup is its own fallback question (style bit
  `COLOR`): Segoe UI Emoji first, then `font.fallback`, then the system
  fallback, never swapped for Segoe UI Symbol. Segoe UI Emoji goes before
  the configured families because a family listed for its icons (a Nerd
  Font, or Segoe UI Symbol itself) would otherwise draw ❤️ as a mask.
- **Cache slots.** Emoji in cells are cached under a font id of their own
  (`text::EMOJI`, 9), the same in every style; emoji in UI text under
  `UI_EMOJI` (6, one of the reserved UI ids). So ❤ and ❤️ are two entries,
  and `GlyphEntry::color` says which atlas holds one: a char Segoe UI
  Emoji draws without color layers is still a mask, tinted as text.
- **Rendering.** COLR layers are rendered unhinted (hinting moves each
  layer on its own) and come out of swash premultiplied; an embedded color
  bitmap comes straight and is premultiplied on upload. Fitting reuses the
  fallback's `fit_scale` and `place`.
- **When the atlas goes.** `trim` (no window visible) and `set_color_emoji
  (false)` drop it; so does `release_font` when a set goes (a scale
  change), which drops every set's color glyphs: the live ones draw theirs
  again on the next frame. An RGBA atlas at 1024×1024 that is full clears
  both atlases, as a full R8 atlas does.
- **UI text** draws `Emoji_Presentation` chars in color too: a tab title
  with 🚀 shows it in color at the UI size (the sample's tab). A U+FE0F in
  UI text is not read; it is one advance of nothing, as before.
- **The sample** needed a selection: `bench:select <row> <first col> <last
  col>` selects view cells as a drag would. The sample sets
  `bench:search 🦀`, then `bench:select`, then `bench:sample 🚀 ✅` (the tab
  title), each 0.7 s after the one before, since ConPTY forwards only the
  latest title. After 20 s it redraws a row every 100 ms for
  `alloc-count`.
- **`--scenario emoji`** now also requires an RGBA atlas once the emoji
  are drawn.
