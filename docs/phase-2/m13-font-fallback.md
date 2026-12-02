# Phase 2, milestone 13 — Font fallback

[Phase 2](README.md) · Done 2026-11-23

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

## Results

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %. Captures: 1400×800 logical (1750×1000 physical, 13×26 px cells
at the default line height, 13×32 at 1.5).

| Done when | Result |
|---|---|
| Fallback tests pass | **Pass**: `fallback.rs` (5: the LRU of 8 mapped files on real temporary files, 'あ' through the system fallback to a face swash reads and that has the glyph, a cached miss for U+F115 with nothing configured, a missing family skipped, nothing created before a lookup); `text.rs` (5: placement at the six cell sizes of milestone 5, あ 한 ␉ ␤ 😀 rasterized inside their cells and centered at six font sizes, あ unscaled in two cells and scaled in one, bold, UI text in its advances, a family change starting over, `.notdef` for a char nobody has and one lookup for it, `fit` counting wide chars as two); WARP (2: a wide 'あ' drawn inside its two cells, drawn again identically after its file is unmapped with no new lookup, dropped by a new fallback list; a wide UI char taking two advances) |
| Config tests pass | **Pass**: `font.fallback` parses, defaults to empty, rejects a string and a list of numbers |
| `--scenario fallback` < 2 MB on first use | **Pass**: **+0.45 MB** (9.7 → 10.1 MB; +0.46 in a second run); DirectWrite set up on first use, in 1 ms, not before the idle sample |
| Idle Private Bytes unchanged | **9.3 MB** in two runs (9.2 in milestone 12), first frame 128 and 141 ms; nothing at idle needs the fallback, so no factory |
| Glyph sample captures, both themes | **Pass** (below), at line height 1.2 and 1.5 |
| Nerd Font icons | Symbols Nerd Font Mono is **not installed** here: U+F115, U+E7A8 and U+F07B draw `.notdef` (U+E0A0 is Hack's own). With `--fallback "JetBrainsMono Nerd Font Mono"`, which is installed, all three draw in their cells |
| vttest menu 3 shows ♦ and the control pictures | **Not run**: WSL (where vttest is installed) printed nothing, not even an `echo`, in a brizna started from the agent's session with `APPDATA` redirected, which is a problem with that setup, not with brizna. The same bytes (`ESC ( 0` then `` ` `` `b`–`e` `h` `i`) go through ConPTY in the glyph sample and draw ◆ ␉ ␌ ␍ ␊ ␤ ␋ |
| A CJK tab title draws in the tab | **Pass**: `bench:sample 漢字タブ` in the glyph sample's tab, `bench:fallback 漢字タブ` acked in the scenario |
| 0 allocations per frame | **Pass** (below) |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets` | **Pass**, clippy clean |
| `--scenario tabs` unchanged | **Pass**: 0.25 MB per tab, 0.20 MB per pane, 0.2 MB above idle after closing, 0 frames in the hidden tab, threads 2 / 18 / 2 |

The captures (`cargo xtask screenshot --sample glyphs [--line-height
1.5]`), dark and light: ♦, ◆ and ✓ ✗ ★ → ⏎ (from Hack or the system
fallback; which face drew each was not logged) sit on Hack's baseline;
日本語のテキスト, 中文文本 and 한국어 텍스트 fill their two cells,
centered, unscaled, and line up with each other; 😀 is the color font's
outline drawn as a mask in the text color. The control pictures (␉ ␌ ␍ ␊
␤ ␋) are two-letter glyphs wider than a cell in the font the system
fallback picks, and wcwidth gives them one cell, so they are scaled down to
fit it: small but readable (HT FF CR LF NL VT). With a
Nerd Font configured, that font goes first and draws them and ✓ ✗ a little
larger. The underline sample's 漢字, `.notdef` before this milestone,
draws now, with its underlines across both cells. Nothing else in the
sample moved, and it still fits at line height 1.5.

Allocations, with `--features alloc-count`: a pwsh script as the shell
redrew the fallback block, a curly-underlined, a bold and an italic CJK
word and a counter from the top-left corner every 100 ms for 15 s, with
`font.fallback = ["JetBrainsMono Nerd Font Mono"]` and a CJK title. Of
141 frames, frame 1 (startup), 3 and 5 (the first fallback glyphs and the
title) and 141 (the `bench:stats` title that ends the run, 5 allocations
for its strings) allocated; frames 6 to 140 did not.

Implementation notes, beyond *Design*:

- `#[implement]`'s expansion names the `windows_core` crate, so
  `brizna-render` depends on `windows-core` directly (same 0.62.2 that
  `windows` already pulls in: no crate added to `Cargo.lock`). A
  `OneChar` source is created for each lookup that reaches the system
  fallback.
- `windows` features: `Win32_Security` (which `CreateFileMappingW` needs)
  instead of `Win32_Storage_FileSystem`: the font file is opened with
  `std::fs::File` and mapped from its handle; the view keeps the file
  open. `brizna-render` now also depends on `unicode-width`, as planned.
- The answers are keyed by `(char, style)` (bold, italic): bold can pick
  another face. Configured families come first for every char, so a Nerd
  Font also draws the symbols it has.
- Placement also scales a glyph whose ink box is wider than its cells,
  not only one whose advance is; after scaling it is rasterized again (up
  to four times, 2 % smaller each time, since hinting can round up a
  pixel), then centered across its cells and moved vertically only as far
  as needed to stay inside them. Hack's own glyphs are placed as before.
- `Renderer::set_fallback` (new) takes the family list; the app calls it
  when it creates the GPU, after a device loss and on a config reload that
  changes the font. A different list replaces the fallback state and
  clears the glyph cache; the same list does nothing.
- `font: fallback ready in <n> ms` is logged when DirectWrite is set up,
  and `font: fallback family "<name>" is not installed` for each
  configured family not found.
- `cargo xtask screenshot` gains `--fallback <family>` (default Symbols
  Nerd Font Mono), to review the icons with whatever Nerd Font is
  installed. `bench-shell` gains an `ascii` argument for its warm-up: the
  corpus has CJK words, so the `tabs`, `minimized` and `windows`
  scenarios now set the fallback up during their warm-up, which puts it in
  their idle sample but not in their deltas.

## Later changes

2026-12-02, from Claude Code's status line and tab titles:

- **The ink box fits, not the advance.** Symbol fonts give their glyphs
  wide side bearings: fitting the advance drew Claude Code's ⏵ at 5×9 px
  in a 13×26 cell. Now only the ink box is fitted (8×14 px), and a glyph
  scaled down keeps the middle of its ink where it was at full size,
  instead of shrinking toward the baseline, so arrows and triangles stay
  level with the text.
- **Segoe UI Symbol before Segoe UI Emoji.** The system fallback gives
  chars that are text by default but have an emoji form (✳ U+2733, ❤, ⚠)
  to Segoe UI Emoji, whose outlines are layers meant for color: as one
  mask ✳ became a filled box with the asterisk cut out. When the system
  picks that font and Segoe UI Symbol has the char, Segoe UI Symbol draws
  it. The glyph sample's fallback row and tab title show ⏵⏵ ✳ ◐.
  `fallback` scenario: +1.48 MB on first use (budget 2 MB); idle 9.3 MB.
