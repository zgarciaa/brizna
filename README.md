# brizna

A light, fast terminal for Windows, written in Rust, with a dark theme by
default.

- **Low RAM by design:** < 35 MB idle, < 3 MB per extra tab, 100k scrollback
  lines in < 15 MB ([budget](docs/ROADMAP.md#ram-budget-a-requirement-not-a-goal)).
- Direct D3D11 renderer, own compact grid (8-byte cells), ConPTY.
- Command blocks, an input editor docked at the prompt, command history,
  scrollback search, a command palette and hyperlinks.

Status: **Phases 0–3 done**: own grid and VT (9 MB private idle, 100k
scrollback lines in +9.5 MB, vttest menus 1, 2, 3, 6 and 8 pass), the
window, tabs, splits and themes, then shell integration, block cards, the
input editor with history and suggestions, scrollback search, the command
palette and OSC 8 links, still at 9.3 MB private idle. Phase 4 (polish and
a first release) is in design. No releases yet: build from source. See
[docs/ROADMAP.md](docs/ROADMAP.md) and
[docs/phase-4/](docs/phase-4/README.md).

## Build

Requirements: Windows 10 1809+ (ConPTY), Rust stable (MSVC toolchain), Visual
Studio C++ build tools, Windows SDK (for `fxc.exe`).

```powershell
cargo run --release
cargo xtask mem-bench
```

Config: `%APPDATA%\brizna\config.toml` (in portable mode, with a file named
`portable` beside `brizna.exe`: `data\config.toml` there), for example:

```toml
theme = "dark"      # "dark" | "light" | "system" (follows Windows)
gpu = "low-power"   # "low-power" | "high-performance" | "system"

[font]
size = 17
line_height = 1.2

[shell]
program = "wsl.exe"
args = ["-d", "Ubuntu", "--cd", "~"]
integration = true  # inject OSC 133 / cwd marks into pwsh, PowerShell, WSL bash/zsh
conpty = "auto"     # Windows Terminal's conpty.dll + OpenConsole.exe when next to brizna.exe; "inbox", "bundled"

[editor]
enabled = true      # brizna's line editor, docked at the bottom at a prompt
anchor = "bottom"   # the shell's lines stack up from the editor ("top": from the pane's top)

[blocks]
padding = 1         # blank rows above and below every command's card (0 or 1)
```

## Contributing

Issues and pull requests are welcome; read [CONTRIBUTING.md](CONTRIBUTING.md)
first (Conventional Commits, PRs merged by rebase, the RAM budget). Security
issues: [SECURITY.md](SECURITY.md). This project follows a
[code of conduct](CODE_OF_CONDUCT.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.

Bundled Hack font: MIT + Bitstream Vera license, see
[assets/fonts/LICENSE-Hack.md](assets/fonts/LICENSE-Hack.md).
