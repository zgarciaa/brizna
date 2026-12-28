# Changelog

What changes in each release of brizna, for the people who use it. The format
is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions
follow [Semantic Versioning](https://semver.org/): before 1.0, a minor
version can change the config or a default.

## [Unreleased]

### Added

- Maximize pane (Ctrl+Shift+Z, or the palette): the focused pane fills its tab
  and goes back to its place with the same key. The tab shows a mark meanwhile.
- Text size: Ctrl and the wheel, or Ctrl++ and Ctrl+-, make the text of a
  window larger or smaller, and Ctrl+0 resets it. It lasts until the window
  closes, and larger text loses none of the scrollback.
- Shells in the palette: *New tab: PowerShell*, *Command Prompt*, *Ubuntu* and
  so on, one for each shell and WSL distribution brizna finds. `[[shells]]` in
  the config adds others.
- Notices: a tab gets a mark when a command of 10 seconds or more finishes in
  it, or a program asks for attention, while you are not looking; the taskbar
  button flashes if the window does not have the focus. `[notices]` in the
  config changes or turns them off.
- Quick select (Ctrl+Shift+Space, or the palette): a letter on every link, path
  and hash in the pane. Typing it copies the text, and with Shift it also pastes
  it at the prompt.

### Changed

- A split runs the shell of the pane it divides, instead of the one in
  `[shell]`.
- Ctrl+Shift+Z no longer redoes in the input editor; Ctrl+Y does, as before.
- Ctrl and the wheel no longer scroll nor reach a program that reads the mouse,
  and Ctrl++, Ctrl+- and Ctrl+0 no longer reach the shell. `"ctrl+minus" =
  "none"` in `[keys]` gives a key back.

### Fixed

- With the window minimized, a pane whose shell ended left the panes beside it
  one character wide: they stopped responding, also after restoring it.

## [0.2.1] - 2026-12-26

It has everything of 0.2.0, which was not published.

### Added

- An installer, `brizna-<version>-x86_64-setup.exe`: for your user only, with
  no administrator. It updates an installed brizna and keeps its settings,
  history and folder, never closes one that is open, and its uninstaller asks
  before deleting your data. The zip stays as the portable version.
- *Open brizna here* in Explorer, on folders, their background and drives: a
  box in the installer, unticked. It uses the new `brizna.exe --cwd <folder>`,
  which starts the first pane in that folder.

### Fixed

- Keys typed before the prompt was ready (a shell still starting, a command
  still running) no longer stay hidden in the shell's line: `claudep` could
  run as `cclaudep` after erasing and typing it again. The whole line now
  goes to the shell, which edits it until the next prompt.

## [0.1.0] - 2026-12-21

The first release: a light, fast terminal for Windows 10 1809 and later, x64.
The program is not signed, so SmartScreen warns the first time: *More info*,
then *Run anyway*.

### Terminal

- Its own grid and VT parser state: 24-bit color, wide characters and
  grapheme clusters, all the underline styles, mouse reporting, bracketed
  paste, the kitty keyboard protocol and win32-input-mode.
- Scrollback of 10,000 lines by default. Old pages are compressed: 100,000
  lines of typical text take less than 15 MB.
- Lines wrap again when the window changes size.
- Selection and clipboard. Programs can write to the clipboard (OSC 52) but
  not read it.
- Links: OSC 8 and plain URLs, opened with Ctrl+click.
- Search in the scrollback (Ctrl+Shift+F).

### Windows, tabs and panes

- Tabs that can be dragged and renamed, split panes, and several windows in
  one process. New ones start in the folder of the focused pane.
- Its own title bar, with Snap Layouts, and dark and light themes, or the one
  Windows uses.
- A command palette with every action and its keys (Ctrl+Shift+P).

### Shell integration

- Loaded by itself into PowerShell 7, Windows PowerShell, and bash and zsh in
  WSL, without touching your profile files.
- Each command is a card with its duration and exit code. Ctrl+Shift+Up and
  Ctrl+Shift+Down jump between prompts, a click on a card's header selects
  the output, and the palette copies the last command or its output.
- An input editor at the bottom of the pane: several lines, mouse selection,
  syntax colors, history, and a suggestion from it as you type. Tab and
  Ctrl+R hand the line to the shell's own completion and search.

### Text and drawing

- Direct3D 11 renderer that draws only when something changes, with the Hack
  font embedded and box drawing, blocks and Powerline symbols drawn to fit
  the cell.
- Characters Hack lacks come from the families you list, then from the ones
  Windows suggests. Emoji are in color.

### Configuration and packaging

- `config.toml`, applied when you save it, with keys you can rebind.
- A zip with nothing to install, and a portable mode that keeps every file
  beside the program.
- Windows Terminal's console host (`conpty.dll` and `OpenConsole.exe`) in the
  zip, used by default; the one in Windows is a setting away.
- No telemetry and no network access.

### Known limits

- No ligatures. Emoji made of several joined ones (families, skin tones,
  flags) are drawn as their parts.
- The input editor and the cards need the shell integration, so cmd.exe does
  not have them.
- Searches are literal: no regular expressions.

[0.2.1]: https://github.com/zgarciaa/brizna/releases/tag/v0.2.1
[0.1.0]: https://github.com/zgarciaa/brizna/releases/tag/v0.1.0
