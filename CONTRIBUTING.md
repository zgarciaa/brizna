# Contributing to brizna

Thanks for your interest. brizna is a Windows-only terminal with a hard RAM
budget; the plan, the budget and the design rationale are in
[docs/ROADMAP.md](docs/ROADMAP.md), and each phase's milestones in
`docs/phase-N/`. Read them before proposing a large change; an issue first
saves work on both sides.

## How changes land

- `main` is the only long-lived branch. It is protected: no force pushes, no
  deletion, and every change goes through a pull request with green CI.
- Work on a branch in your fork (`feat/ligatures`, `fix/osc8-wrap`) and open
  a pull request against `main`.
- Pull requests are merged with **rebase**, so every commit of the branch
  lands on `main` as it is. Clean up the branch before review (squash fixups,
  reword) so that each commit stands on its own.
- History stays linear: rebase on `main` instead of merging it into your
  branch.

## Commits

[Conventional Commits](https://www.conventionalcommits.org/), one logical
change per commit:

```
feat(term): support DECSCUSR cursor shapes
fix(pty): close the pipe when the shell exits first
perf(render): reuse the instance buffer across frames
test(term): cover OSC 8 links across a wrap
docs: record phase 3 milestone 11
ci: cache the Windows SDK lookup
chore: bump the windows crate
```

- Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `chore`.
- The scope is the crate name without the `brizna-` prefix: `app`, `pty`,
  `term`, `render`, `theme`, `config`, `xtask`. Changes that are not in one
  crate (docs, CI, workspace files) go without a scope.
- Subject in the imperative, lower case, no trailing period, under about
  72 characters. The body explains why, when the subject does not.
- Everything (code, comments, identifiers, docs, commit messages) is in
  English.

## Before you open a pull request

Requirements: Windows 10 1809+ (ConPTY), Rust stable (MSVC toolchain), Visual
Studio C++ build tools and the Windows SDK (`fxc.exe`). Run what CI runs:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check          # needs cargo-deny
```

And, depending on the change:

- **Anything that can affect memory** (grid, scrollback, renderer, glyph
  atlas, tabs, windows, dependencies, build profiles): measure with
  `cargo xtask mem-bench` and the relevant `--scenario`, and paste the
  numbers before and after in the pull request. The
  [RAM budget](docs/ROADMAP.md#ram-budget-a-requirement-not-a-goal) is a
  requirement, not a goal.
- **Terminal behavior** (escape sequences, modes, OSC): a byte-level unit
  test in `brizna-term`, with xterm's ctlseqs as the reference.
- **Anything visible:** captures with `cargo xtask screenshot` in both
  themes; theme colors keep passing the WCAG contrast tests in
  `crates/theme`.
- **A config key or a default binding:** its row in
  [docs/config.md](docs/config.md). `cargo test` fails while a key, an enum
  value, a default or an action is missing or wrong there.
- **Something a user will notice:** a line in [CHANGELOG.md](CHANGELOG.md),
  under `## [Unreleased]` (add it above the last version if it is not there).
- **A new dependency:** open an issue first. Dependencies are added only
  after discussion, and `cargo deny` enforces licenses and bans.

The tasks that need more than the unit tests, all under `cargo xtask`:

| Command | For |
|---|---|
| `mem-bench --scenario <name>` | one budget row: `scrollback`, `tabs`, `minimized`, `windows`, `fallback`, `blocks`, `search`, `links`, `history`, `throughput`, `latency`, `emoji` |
| `mem-bench --conpty bundled` | the same, on Windows Terminal's ConPTY |
| `fetch-conpty` | that ConPTY, pinned and hashed, next to your local builds |
| `fetch-inno` | Inno Setup's compiler, pinned and hashed, in `target\inno`; `dist` runs it by itself |
| `screenshot --sample <name>` | captures: `themes`, `glyphs`, `ui`, `editor`, `dock`, `blocks`, `readme`, `search`, `palette`, `links`, `emoji` |
| `chrome-check`, `window-check` | the title bar and window checklists (they move the mouse) |
| `profile` | the Tracy build (below) |
| `dist` | the release zip and installer; `dist --check` runs it in portable mode (it types and clicks) |
| `installer-check` | after `dist`: installs, updates and uninstalls a test variant of the installer, which shares no name with your brizna; its logs go to `target\installer-check\logs` |

The pictures of the README are `docs/images/dark.png` and `light.png`:
`screenshot --sample readme` at 125 %, converted from BMP to PNG.

## Releases

The maintainer cuts them from `main`:

1. A pull request sets the version in `Cargo.toml` and gives the version's
   section of `CHANGELOG.md` its date: `## [0.1.0] - 2027-01-15`.
2. Once it is merged and `CI` has passed on `main`, tag that commit and push
   the tag: `git tag v0.1.0`, then `git push origin v0.1.0`.
3. The [Release workflow](.github/workflows/release.yml) builds the zip
   and the installer, runs `installer-check` on that installer and leaves a
   draft release with both, their `.sha256` and the changelog section.
   It stops if the commit is not on `main` or has not passed `check` and
   `deny`, or if the tag does not match the version or the date is missing.
4. Review the draft on GitHub, try the zip and the installer, and publish it.
5. Send the version to [winget](#winget).

The workflow run by hand, or by a pull request that touches the packaging, is
a dry run: it builds and checks the same files and keeps them as an artifact.

### winget

The manifest of the package `zgarciaa.brizna` is in `installer/winget/`. With
the release published, because winget needs its public URL:

1. In the three files, set `PackageVersion`; in `InstallerUrl` and
   `ReleaseNotesUrl`, the new tag; and in `InstallerSha256`, the hash in the
   release's `-setup.exe.sha256`.
2. `winget validate --manifest installer\winget`.
3. Copy them to a fork of
   [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs), in
   `manifests/z/zgarciaa/brizna/<version>/`, and open a pull request with that
   folder alone, *New package: zgarciaa.brizna version 0.2.0* the first time
   and *Update: zgarciaa.brizna to <version>* later. Say in it that
   uninstalling keeps the user's settings on purpose.

To try it before, `winget install --manifest installer\winget` needs
`winget settings --enable LocalManifestFiles` from an administrator, and
SmartScreen warns, which it should not when winget installs from its own
source.

## Profiling

`cargo xtask profile` builds brizna with the `profiling` profile (release
with line tables) and the `profile` feature, and runs it; connect the
[Tracy](https://github.com/wolfpld/tracy) profiler to it. The profiler's
version must match the Tracy client in `Cargo.lock`'s `tracy-client-sys`:
**Tracy 0.15.0** for `tracy-client-sys` 0.31. Nothing is collected until the
profiler connects, and the client listens on localhost only.

The spans, frame marks and plots come from the `brizna-trace` macros
(`span!`, `frame_mark!`, `plot!`), which expand to nothing without the
feature: call sites need no `cfg`, and `cargo xtask profile --check` makes
sure no Tracy symbol or string reaches a release build. Keep spans few and
coarse (a frame, a lock, a read), never one per cell or per byte.

## Rules the code follows

- No allocations per frame in steady state.
- No async runtime, webview, telemetry or heavy dependencies: plain threads.
- Windows only (D3D11, DXGI, ConPTY through the `windows` crate);
  backend-specific code stays behind the `Renderer` trait.
- Parsing never happens on the UI thread.
- Files use LF line endings (`.gitattributes`).

## Reporting bugs and security issues

Bugs and feature requests: [open an issue](https://github.com/zgarciaa/brizna/issues/new/choose).
Security vulnerabilities: privately, as described in
[SECURITY.md](SECURITY.md), never in a public issue.

This project follows a [code of conduct](CODE_OF_CONDUCT.md).

## License

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed under the MIT and Apache-2.0 licenses,
without any additional terms or conditions.
