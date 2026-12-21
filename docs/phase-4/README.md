# Phase 4 — Polish and a first release

Proposed 2026-12-05, done 2026-12-21. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md).

Windows Terminal's ConPTY (`conpty.dll` + `OpenConsole.exe`) as an option
next to the inbox one, a Tracy profiling build, the throughput and latency
numbers the roadmap promises, configurable keybindings, color emoji, a
portable zip built by `cargo xtask dist` and published by a release
workflow, and the docs a first public release needs. *Gate: idle still
< 35 MB with the bundled ConPTY; the first color emoji < 2 MB and none at
idle; key-to-pixel ≤ 1 frame; a `cat` of 100 MB never freezes the UI; the
release binary carries no profiling code; the zip runs from any folder
without touching %APPDATA%.*

## Scope

One new dependency: `tracy-client`, behind the `profile` feature, off by
default, so it is never in a release binary (no `tracing`, no `dhat`:
`alloc-count` already finds the frames that allocate). The ConPTY files
come from Windows Terminal's NuGet package, fetched and hashed by the xtask
with Windows' own `curl.exe`, `certutil` and `tar.exe`; no binary is checked
in. Color emoji use swash's color sources, already in the tree.

Out of scope: complex shaping with `rustybuzz` (ligatures, emoji ZWJ
sequences, skin-tone modifiers drawn joined, flags), tearing a tab off into
a new window, regex search, own completions, coloring unknown commands,
cmd.exe integration, an installer (MSIX, winget), code signing, auto-update
(no network at runtime), ARM64 builds, keyboard hints for links, `file://`
links from WSL.

## Milestones

Each milestone has its own file: its goal and *Done when*, its design and,
once done, its results.

| # | Milestone | Status |
|---|---|---|
| 1 | Phase 4 design (these documents) | Proposed 2026-12-05 |
| 2 | [Measurement first](m02-measurement.md) | Done 2026-12-15 |
| 3 | [Profiling build](m03-profiling.md) | Done 2026-12-15 |
| 4 | [Throughput and latency](m04-throughput-latency.md) | Done 2026-12-15 (vtebench against Windows Terminal after 5) |
| 5 | [Windows Terminal's ConPTY](m05-openconsole.md) | Done 2026-12-15 |
| 6 | [Configurable keybindings](m06-keybindings.md) | Done 2026-12-16 |
| 7 | [Color emoji](m07-color-emoji.md) | Done 2026-12-16 |
| 8 | [Portable build](m08-portable.md) | Done 2026-12-17 (second Windows user by hand) |
| 9 | [Docs and release workflow](m09-release.md) | Done 2026-12-21 (first real run with the `v0.1.0` tag) |
| 10 | [Gate round](m10-gate.md) | Done 2026-12-21 (second Windows user by hand) |

Milestone 2 comes first. 3 → 4 and 5 → 8 → 9 depend on each other; 6 and 7
only need 2 and can go in any order after it. 4 measures with the inbox
ConPTY, and with both once 5 has landed.

### Before milestone 2: update `windows`

The `windows` crate goes from 0.62 to the current release (0.101 as of
2026-12-05) in its own `chore:` pull request, before any Phase 4 code. The
phase adds Win32 code (loading `conpty.dll`, the RGBA atlas in D3D11, the
version resource) that should not be written against an API about to
change, and milestone 2's baseline should measure the build the phase
starts from. It does not remove `cargo deny`'s duplicate warnings, which
are build-time crates only: `windows-implement` and `windows-interface`
0.101 still pull `syn` 2 next to the `syn` 3 of `serde_derive` and
`bytemuck_derive`, and `windows-link` 0.101 now sits next to the 0.2 that
`parking_lot_core` uses. The update touches every crate that uses `windows` (`brizna-pty`,
`brizna-render`, `brizna-app`, `xtask`) and passes the whole check, as if
it were a gate round: `cargo test --workspace` and clippy, the `live_`
tests, every `mem-bench` scenario, `chrome-check` and `window-check`, and
the `screenshot` samples in both themes, compared with the
[Phase 3 gate](../phase-3/m14-gate.md#results).

## Keybindings

No new key in the phase. The fixed table of `crates/app/src/keymap.rs`
(Phases 1–3) becomes the default of a `[keys]` table in the config
([milestone 6](m06-keybindings.md)); the clipboard keys join it. The editor
keys stay fixed.

## Budget

The roadmap budget stays. Additions (measured at the gate):

| Scenario | Target |
|---|---|
| Idle with the bundled ConPTY | < 35 MB (`conpty.dll` mapped in brizna; `OpenConsole.exe` reported with the children, like conhost) |
| First color emoji | < 2 MB, none at idle, freed when every window is minimized |
| Keymap with a user `[keys]` table | < 4 KiB |
| `profile` feature | 0 B in a release build (compiled out) |
| Key-to-pixel with the editor active (local echo) | ≤ 1 frame |
| `cat` of 100 MB | no UI frame > 50 ms, a key answered within one frame meanwhile, memory back within 1 MB of idle after `clear` |
| vtebench | recorded against Windows Terminal and Alacritty on the same machine; not slower than Windows Terminal |

## Gate criteria

- `cargo xtask mem-bench`: every scenario within its budget with the inbox
  and the bundled ConPTY; idle < 35 MB and first frame < 150 ms, also with
  the `dist` binary (x86-64-v2); `--scenario emoji`: < 2 MB, nothing at
  idle, freed when minimized; `--scenario throughput` and
  `--scenario latency` within the rows above.
- 0 allocations per frame (`alloc-count`) with color emoji on screen (after
  their first draw) and through a `cat` of 100 MB once the scrollback is
  full.
- The `profile` build shows frames and spans in Tracy; `brizna.exe` from
  `cargo build --release` has no Tracy symbol or string.
- The shell integration live tests (`live_`) and vttest menus 1, 2, 3, 6
  and 8 with the bundled ConPTY; the inbox conhost's quirks found in earlier
  phases rechecked there (SGR 58 forms, OSC 8 ids, DECCOLM).
- Keybindings: a rebind, an unbind and a hot reload by hand; the palette
  shows the effective keys.
- The zip from `cargo xtask dist`, unpacked into a new folder under a
  second Windows user: it runs, keeps the config, the window state and the
  history beside the exe in portable mode, and writes nothing under
  %APPDATA% or %LOCALAPPDATA%.
- Rendering checklist: `cargo xtask screenshot --sample emoji` and every
  earlier sample in both themes at 100, 125 and 150 %.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets
  --all-features -- -D warnings`, `cargo fmt --all --check` and
  `cargo deny check` clean.

Results of the gate round: [milestone 10](m10-gate.md).
