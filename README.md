# brizna

A light, fast terminal for Windows, written in Rust. It sits idle at 9.5 MB
of memory, with tabs, splits, command cards and its own input editor.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/light.png">
  <img alt="brizna with four finished commands, each a card with its duration and exit code, and a command half typed in the editor at the bottom, with a suggestion after it" src="docs/images/dark.png">
</picture>

- **Command cards.** Each command shows how long it took and its exit code.
  Jump between prompts, or click a card's header to select its output.
- **An input editor at the prompt**, with several lines, syntax colors,
  history and suggestions. Tab and Ctrl+R still use your shell's own.
- **It sets itself up** in PowerShell 7, Windows PowerShell, and bash and zsh
  in WSL, without touching your profile files.
- **Tabs, split panes and windows** in one process, scrollback search, a
  command palette, links, color emoji, dark and light themes.
- **No telemetry, no accounts, no network access.**

## How light

Memory is a [budget the project has to meet](docs/ROADMAP.md#ram-budget-a-requirement-not-a-goal),
measured with `cargo xtask mem-bench` on Windows 11 with an Intel UHD GPU.
It counts the private memory of `brizna.exe`; your shell and its console host
(about 40 MB with PowerShell 7) come on top in any terminal.

| | Budget | Measured |
|---|---|---|
| One window, one tab, idle | < 35 MB | 9.5 MB |
| Each extra tab | < 3 MB | 0.25–0.28 MB |
| Each extra window | < 8 MB | 0.35–0.37 MB, plus 18.4 MB of GPU memory |
| 100,000 lines of scrollback | < 15 MB | 9.4 MB |
| Start to first frame | < 150 ms | 111 ms (median) |
| From a key to the frame that shows it | next frame | 7.8 ms (99th percentile) |

## Install

> The first release, 0.1.0, is not out yet. Until then,
> [build it from source](#build-from-source).

It needs Windows 10 1809 or later, x64.

1. Download `brizna-<version>-x86_64-windows.zip` from the
   [latest release](https://github.com/zgarciaa/brizna/releases/latest).
2. Unpack it anywhere and run `brizna.exe`. There is nothing to install.

The program is not signed, so the first time SmartScreen says *Windows
protected your PC*: choose *More info*, then *Run anyway*. To check the
download first, compare this with the `.sha256` file next to the zip:

```powershell
Get-FileHash .\brizna-<version>-x86_64-windows.zip
```

**Portable mode:** create an empty file named `portable` (no extension) next
to `brizna.exe`, and brizna keeps its settings and history in a `data` folder
beside it instead of your user profile.

To remove brizna, delete its folder, `%APPDATA%\brizna` and
`%LOCALAPPDATA%\brizna`.

## Configure

Press Ctrl+Shift+P and choose *Open the config file*. Most changes apply when
you save.

```toml
theme = "system"          # follows Windows

[shell]
program = "wsl.exe"       # PowerShell when left out
args = ["-d", "Ubuntu", "--cd", "~"]

[keys]
"alt+enter" = "split_right"
```

Every setting, action and default key: [docs/config.md](docs/config.md).

## Build from source

Requirements: Rust stable (MSVC toolchain), the Visual Studio C++ build tools
and the Windows SDK (for `fxc.exe`).

```powershell
cargo run --release
cargo xtask fetch-conpty  # optional: Windows Terminal's faster console host
cargo xtask dist          # the release zip, in target\dist
```

## Status

What each release brings is in the [changelog](CHANGELOG.md); the plan, the
design and every measurement, in the [roadmap](docs/ROADMAP.md). Phases 0 to
3 are done, and [Phase 4](docs/phase-4/README.md), which ends with the first
release, is at its last step.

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
