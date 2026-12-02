# Phase 2, milestone 4 — Themes

[Phase 2](README.md) · Done 2026-11-19

## Goal

Dark and light themes, chrome tokens, contrast tests,
`theme = "dark" | "light" | "system"` with hot-reload, `xtask
screenshot`; the provisional theme removed. Done when: the contrast
tests pass for both themes, changing `theme` in `config.toml` recolors
the window without a restart (also while minimized, seen on restore),
`system` follows the Windows app mode live, screenshots of both themes
are reviewed and recorded in *Results*, idle Private Bytes unchanged.
**Done 2026-11-19** (see *Results*; a real change of the Windows app
mode is still to be tried by hand).

## Design

Today `brizna-theme` has one provisional constant,
`PHENOMENON`, with approximated values; the renderer holds the text
contrast boost as a constant (`TEXT_CONTRAST = 0.6` in `d3d11.rs`), and the
window asks winit for a dark native title bar.

- `brizna-theme` ships `pub const DARK` (the default) and `pub const LIGHT`,
  both designed for brizna. `PHENOMENON`, the `TEXT_CONTRAST` constant and
  every comment that refers to the provisional theme or to another
  terminal's settings go away (`d3d11.rs`, `crates/config`, and the
  provisional note in `CLAUDE.md`).
- `Theme` tokens:
  - Terminal: `background`, `foreground`, `cursor`, `cursor_text` (the
    glyph under a block cursor; today it is the background), `selection`
    (a translucent accent, blended with `over` as now) and `ansi[16]`.
    Indexes 16–255 stay the xterm palette in both themes.
  - Chrome: `accent`, `titlebar`, `tab_active`, `tab_hover`, `tab_text`,
    `tab_text_inactive`, `divider`, `button_hover`, `close_hover`,
    `scrollbar`, `pane_dim`. Nothing draws them until milestones 6–11, but
    they get values and contrast tests now, so both themes are designed as
    a whole.
  - `text_contrast: f32` (the shader's boost: dark text on a light
    background needs less thickening) and `dark: bool` (for winit and DWM).
  - `surface`, `border` and `error` are dropped: nothing uses them, and
    Phase 3 adds the block card tokens it needs.
- Starting values, which the contrast tests and the screenshot review
  adjust. Both themes share a near-neutral, slightly cool gray and a blue
  accent.

  | Token | Dark | Light |
  |---|---|---|
  | `background` | `#141518` | `#f7f8fa` |
  | `foreground` | `#d8dce4` | `#24272e` |
  | `accent` | `#6e9cf7` | `#2f63c8` |
  | `cursor` | `#8fb0f7` | `#2f63c8` |
  | `selection` | accent, alpha `0x50` | accent, alpha `0x50` |
  | ANSI 0–7 | `#1e2026 #ef6b73 #8ccf7e #e5c76b #6e9cf7 #c792ea #67cbe7 #b9bec9` | `#24272e #c4313b #2b7a2f #8a6200 #2f63c8 #8e44ad #11798a #d3d6dc` |
  | ANSI 8–15 | `#636a78 #ff8a92 #a6e394 #f2d88a #93b6fa #dab0f5 #8adcf0 #eef0f4` | `#5f6672 #b8303a #23802a #7d5c00 #2a5bd8 #9a3cc0 #0b7d8f #eceef2` |
  | `text_contrast` | 0.6 (today's value) | 0.2 |

  In the light theme the bright colors are more saturated rather than
  lighter, so they stay readable as text; white and bright white are light
  grays, used as backgrounds.
- Unit tests in `brizna-theme` check WCAG contrast ratios (relative
  luminance, `fn contrast(a, b)`) for both themes:
  - `foreground` on `background` ≥ 7:1.
  - ANSI ≥ 4.5:1 on `background`, except the pair on the background's side:
    0 and 8 in the dark theme, 7 and 15 in the light one. Bright black in
    the dark theme still needs ≥ 3:1, since pwsh draws comments and
    parameters with it; in the light theme it is ordinary text (≥ 4.5:1).
  - `foreground` on `selection.over(background)` ≥ 4.5:1.
  - `cursor` on `background` ≥ 3:1 (a non-text element), `cursor_text` on
    `cursor` ≥ 4.5:1.
  - `tab_text` on `tab_active` and on `titlebar` ≥ 4.5:1,
    `tab_text_inactive` on `titlebar` ≥ 3:1, `divider` on `background`
    ≥ 1.5:1 (visible without weight).

  The starting values above pass all of these (dark: foreground 13.3:1,
  ANSI 6.1–16:1, bright black 3.4:1; light: foreground 14.1:1, ANSI
  4.6–14:1).
- Config `theme = "dark" | "light" | "system"` at the top level
  (`ThemeChoice`, kebab-case, default `dark`), with parse tests and an
  unknown value as an error.
- The app keeps the resolved `&'static Theme`. The window is always built
  with a forced theme (`with_theme(Some(..))`), which makes winit darken or
  lighten the native title bar until milestone 7 draws our own. `system`
  does not go through winit: in winit 0.30.13 `ThemeChanged` only reaches a
  window built with `with_theme(None)`, `set_theme` does not change that
  later, and such a window gets its frame reset to the system theme on
  every `WM_SETTINGCHANGE`, even while brizna forces one. Instead
  `crates/app/src/system_theme.rs` reads `AppsUseLightTheme` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`
  (`RegGetValueW`; a missing value means light) and installs a window
  subclass (`SetWindowSubclass`) that sends `UserEvent::SystemTheme` on
  `WM_SETTINGCHANGE` with `"ImmersiveColorSet"`. That adds the `windows`
  features `Win32_System_Registry` and `Win32_UI_Shell` (the latter was
  planned for milestone 7); no crates.
- A theme change, from a reload or `SystemTheme`: `set_theme` on the
  window, `mark_all_dirty`, one redraw. The snapshot already resolves the
  colors and `default_bg` for every dirty row, so nothing else is needed.
  While minimized only the theme is stored; the restore marks everything
  dirty anyway. DECSCNM keeps inverting on top of either theme.
- `text_contrast` reaches the renderer as a field of `Frame`, set by the
  snapshot (one `f32` copy, no allocation) and written into `Globals` in
  `render` as the constant is today.
- Screenshots for the review:
  - `cargo xtask theme-sample` prints a fixed screen: the 16 ANSI colors
    as text and as backgrounds, normal, bold, dim, italic, underlined and
    struck text, the 256-color cube and grays, a truecolor gradient, a
    sample diff and directory listing, a PSReadLine prediction
    (`\x1b[97;2;3m`) and a prompt with the cursor; then it sets the title
    `bench:sample`.
  - `cargo xtask screenshot [--theme dark|light]` launches the release
    build with a `config.toml` under `target\screenshots` whose shell is
    `xtask theme-sample`, waits for the title's ack, captures the window
    with `PrintWindow(PW_RENDERFULLCONTENT)` (a GDI screen capture is not
    valid for flip-model windows, see milestone 3) and writes
    `target\screenshots\<theme>-<scale>.bmp` (BMP needs no dependency). It
    uses the current monitor's scale; 100, 125 and 150 % are covered in the
    gate round.
  - Known: PSReadLine's default prediction color is dim bright white,
    unreadable on a light background in any light theme. *Results* records
    the `Set-PSReadLineOption -Colors` line for the profile; the theme does
    not compensate for it.
- Memory: themes are `const` data (no heap), and `Frame` grows by 4 B, not
  per cell. Idle Private Bytes must not move (9.1 MB).

## Results

Release build, Intel UHD, 1400×800 logical at 125 % (1750×1000 physical).

| Done when | Result |
|---|---|
| Contrast tests pass for both themes | **Pass** (`terminal_contrast`, `chrome_contrast`) |
| Changing `theme` recolors without a restart | **Pass**: `cargo xtask screenshot` switches dark → light through `config.toml`; the capture's padding is `#f7f8fa` |
| Also while minimized, seen on restore | **Pass**: light → dark while minimized, the first capture after `SW_RESTORE` is `#141518` |
| `system` follows the Windows app mode | Partly checked: with `AppsUseLightTheme = 0` the window starts dark, and a broadcast `WM_SETTINGCHANGE` "ImmersiveColorSet" reaches the subclass (`bench op=system-theme light=false`). Flipping the real setting was not tried, because it changes the whole desktop |
| Screenshots reviewed | Dark and light at 125 % (below) |
| Idle Private Bytes unchanged | **9.1 MB** (was 9.1) |

Contrast of the shipped values: dark foreground 13.3:1, ANSI 6.1–16:1
(bright black 3.4:1); light foreground 14.1:1, ANSI 4.6–14:1; the
foreground on the selection 7.7:1 (dark) and 9.0:1 (light).

Screenshot review (`cargo xtask screenshot`, `target\screenshots`):

- Both themes read well: the 16 colors are distinct as text and as
  backgrounds, dim and italic stay legible, the diff, the directory listing
  and PSReadLine's token colors look as intended. Light text at
  `text_contrast` 0.2 has the same apparent weight as dark text at 0.6.
- The native title bar follows a live switch (a full-window
  `PrintWindow` after the reload shows it light).
- Light theme: bright white text, and so PSReadLine's default inline
  prediction (`\x1b[97;2;3m`), is unreadable, as expected for the exempt
  pair. With the light theme, set a darker prediction in the profile:
  ``Set-PSReadLineOption -Colors @{ InlinePrediction = "`e[90;3m" }``.
- Curly, dotted and dashed underlines and the SGR 58 color still draw as a
  plain underline in the foreground color (milestone 5).

The other scenarios are unchanged: `minimized` passes every check (GPU
21.5 → 1.9 MB, 0 frames, restore 2 ms), Private Bytes 9.3–9.6 MB. First
frame 183–301 ms, over 150 ms at startup as before this milestone.

## Later changes

2026-12-02: **minimum contrast on app backgrounds.** `ls` draws an
other-writable directory (`ow=34;42`, every directory on a Windows drive
in WSL) as blue on green: 1.45:1 in the dark theme, unreadable.
`brizna_theme::readable` moves a cell's text toward the theme's
background or foreground, whichever contrasts more with the cell's
background, just far enough to reach `MIN_CONTRAST` (4.5:1, WCAG AA), so
it keeps its hue. `snapshot::frame_cell` applies it only where the app
chose a background (not the terminal's own, so dim hints and gray
suggestions stay as set), not to hidden text (fg = bg) and not to chars
drawn as shapes (box drawing, blocks, braille, sextants, the Private Use
Area: a Powerline arrow keeps its segment's color). The last answer is
memoized, so a colored row computes it once per color pair. The theme
sample's `ls` line ends with such a directory (`shared`).
