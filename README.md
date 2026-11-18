# wispterm

A light, fast terminal for Windows, written in Rust, with Warp's look.

- **Low RAM by design:** < 35 MB idle, < 3 MB per extra tab, 100k scrollback
  lines in < 15 MB ([budget](docs/ROADMAP.md#ram-budget-a-requirement-not-a-goal)).
- Direct D3D11 renderer, own compact grid (8-byte cells), ConPTY.
- Warp-style blocks and input editor (planned, Phase 3).

Status: **Phase 0** (skeleton + measurement). See [docs/ROADMAP.md](docs/ROADMAP.md).

## Build

Requirements: Windows 10 1809+ (ConPTY), Rust stable (MSVC toolchain), Visual
Studio C++ build tools, Windows SDK (for `fxc.exe`).

```powershell
cargo run --release
cargo xtask mem-bench
```

Config: `%APPDATA%\wisp\config.toml`, for example:

```toml
gpu = "low-power"   # "low-power" | "high-performance" | "system"

[font]
size = 17
line_height = 1.2

[shell]
program = "wsl.exe"
args = ["-d", "Ubuntu", "--cd", "~"]
```

## License

Dual-licensed under MIT or Apache-2.0 (to be added before going public).
Bundled Hack font: MIT + Bitstream Vera license, see
[assets/fonts/LICENSE-Hack.md](assets/fonts/LICENSE-Hack.md).
