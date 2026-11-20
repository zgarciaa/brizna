# Phase 2, milestone 13 — Font fallback

[Phase 2](README.md) · Proposed

## Goal

Font fallback: `font.fallback`, DirectWrite system fallback with the
`IDWriteTextAnalysisSource`, mapped font files with an LRU of 8, cached
misses, placement into one or two cells, wide chars in UI text, the
fallback block in `glyph-sample`, `--scenario fallback`. Done when: the
fallback and config tests pass; `--scenario fallback` < 2 MB on first
use and idle Private Bytes unchanged (no factory at idle); the glyph
sample's captures in both themes show ♦, the control pictures, the
symbols, CJK and Korean in their cells, the emoji as a mask and the
Nerd Font icons (or *Results* records that the font is missing),
reviewed in *Results*; vttest menu 3 shows ♦ and the control pictures;
a CJK tab title draws in the tab; 0 allocations per frame with
`alloc-count` on the glyph sample.

## Design

Today `Text::rasterize` tries the styled Hack face, then Hack
Regular, then draws Hack's `.notdef`. Sprites (milestone 5) cover box drawing,
blocks, Powerline and the scan lines before Hack is asked. UI text counts
every char as one advance (milestone 6). Cell widths come from `brizna-term`'s
wcwidth; wide cells carry `cell_flags::WIDE`.

- Lookup, on a glyph cache miss for a char no sprite covers: the styled Hack
  face, Hack Regular, the families in the new `font.fallback = [...]`
  config, then the system fallback. The first face that has the char draws
  it; none draws Hack's `.notdef`. The cache key does not change: the entry
  for `(ch, font)` holds whatever face drew it.
  - Configured families (for Nerd Font icons, which live in the Private
    Use Area that system fallback does not map): `FindFamilyName` in the
    system font collection, `GetFirstMatchingFont` at the cell's weight
    and style, `HasCharacter`.
  - System fallback: `IDWriteFactory2::GetSystemFontFallback` and
    `MapCharacters` over the one char, with no base collection or family,
    the cell's weight and style, and the user's locale
    (`GetUserDefaultLocaleName`, which picks the CJK variant). It needs an
    `IDWriteTextAnalysisSource`, implemented in `brizna-render` with the
    `windows` crate's `#[implement]` (`windows-implement` is already in
    the dependency tree; no crate is added).
  - Bold and italic ask the family for that weight and style; when it has
    none the regular face draws, with no synthetic bold or slant.
- Faces:
  - The chosen font's file: `CreateFontFace`, `GetFiles`, the reference
    key and `IDWriteLocalFontFileLoader::GetFilePathFromKey`. A font that
    is not a local file is skipped.
  - The file is opened and mapped read-only (`CreateFileMappingW`,
    `MapViewOfFile`): file-backed shared pages, not private memory. swash
    reads it with the face's index (`GetIndex`), so `.ttc` collections
    work.
  - Known faces are a small list of (path, index); at most 8 of them are
    mapped at a time, least recently used unmapped first. Glyphs already
    in the atlas are bitmaps and stay.
  - A map `char → Option<face>` remembers every answer, misses included,
    so a char nobody has costs one lookup.
- Placement:
  - Rasterized at the terminal size (or the UI size for `UI_*` ids). If
    the glyph's advance is wider than `span` cells (2 for a wide char, by
    wcwidth) or its box is taller than the cell, the size goes down by that
    ratio and it is rasterized again. It is centered in its cells on Hack's
    baseline. Cell widths stay wcwidth, as decided in Phase 1.
  - The span comes with the miss: `push_pane` passes 2 for `WIDE` cells,
    and UI text uses `unicode-width` (already in the workspace for
    `brizna-term`; now also a dependency of `brizna-render`). `text::fit`
    counts wide chars as two advances.
- Monochrome only: color fonts (Segoe UI Emoji) draw their outline glyphs as
  masks in the text color; the RGBA emoji atlas is out of scope.
- The DirectWrite factory (`DWriteCreateFactory(SHARED)`) and the system
  fallback are created on the first char Hack lacks, so idle does not change.
- `font.fallback` is a list of family names, empty by default, with parse
  tests; a reload that changes it clears the fallback state and the glyph
  cache, as a font change does.
- New `windows` features in `brizna-render`: `Win32_Graphics_DirectWrite`,
  `Win32_Globalization` (`GetUserDefaultLocaleName`), `Win32_Storage_FileSystem`
  and `Win32_System_Memory`.
- Review sample: `glyph-sample` gains a fallback block: ♦ and the vttest
  menu 3 control pictures (`ESC ( 0` then `` ` `` and `b`–`e`, `h`, `i`),
  ✓ ✗ ★ → ⏎, Japanese, Chinese and Korean text, an emoji, and Nerd Font
  icons (U+E0A0, U+F115, U+E7A8, U+F07B). `cargo xtask screenshot` writes
  `font.fallback = ["Symbols Nerd Font Mono"]` into its config; if that font
  is not installed, *Results* says so and the icons draw `.notdef`.
- `cargo xtask mem-bench --scenario fallback` (`bench-shell`, new command
  `fallback` that prints the same block): idle, then the block, its title
  ack and a stable sample. The first use costs < 2 MB private.
- Tests:
  - The placement for wide and narrow glyphs at the six cell sizes of
    milestone 5 (never past its cells, centered, scaled only when needed).
  - The LRU of mapped faces, and that an unmapped face's glyphs stay
    cached.
  - 'あ' resolves through the system fallback to a face that rasterizes a
    non-empty mask; a Private Use Area char with nothing configured is a
    cached miss (the second lookup does not reach DirectWrite).
  - Config: `font.fallback` parses, defaults to empty, rejects a non-list.
- Memory and allocations: fallback state is created once and the maps grow
  with new chars only; a steady frame allocates nothing.
- Left open: complex shaping with `rustybuzz` and color emoji (see
  [*Scope*](README.md#scope)); fonts installed while brizna runs are seen
  on the next start.
