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
- **A new dependency:** open an issue first. Dependencies are added only
  after discussion, and `cargo deny` enforces licenses and bans.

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
