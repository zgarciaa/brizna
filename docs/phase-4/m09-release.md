# Phase 4, milestone 9 — Docs and release workflow

[Phase 4](README.md) · Done 2026-12-21

## Goal

What a first public release needs besides the binary: a README that says
what brizna is today and how to install it, a reference of every config
key, a changelog, and a workflow that turns a `v*` tag into a GitHub
Release with the zip of [milestone 8](m08-portable.md). Done when: the
README, `docs/config.md` and `CHANGELOG.md` are written; the test that
checks the config reference against `Config` passes; a dry run of the
release workflow (`workflow_dispatch`) has built the zip and its `.sha256`
and uploaded them as an artifact. The first real run is the `v0.1.0` tag
after the gate ([milestone 10](m10-gate.md)).

## Design

- `README.md`: status (Phases 0–4, the numbers of the budget table),
  screenshots from `cargo xtask screenshot` (dark and light, blocks and
  the editor dock) under `docs/images/`, install from the zip (unpack, run
  `brizna.exe`; portable mode; SmartScreen warns because the exe is not
  signed: "More info" → "Run anyway"), build from source as today, the
  config example trimmed to a few lines with a link to `docs/config.md`.
- `docs/config.md`: every section and key of `config.toml` with its type,
  default and what it does, including `[keys]` with the action and key
  names of [milestone 6](m06-keybindings.md) and the AltGr note,
  `[shell] conpty`, `[font] color_emoji`, and portable mode. A test in
  `brizna-config` serializes `Config::default()` and checks that every
  key path appears in the file, so a new key cannot ship undocumented.
- `CHANGELOG.md`: [Keep a Changelog](https://keepachangelog.com/) format,
  one `0.1.0` entry written by hand from the phases' scopes (not every
  commit); later entries are added with each release.
- `.github/workflows/release.yml`:
  - On a pushed tag `v*` (and `workflow_dispatch` for a dry run that
    uploads the zip as an artifact instead of releasing).
  - `windows-latest`, the stable toolchain, `cargo xtask dist`, then
    `gh release create <tag> --draft --verify-tag --notes-file <the
    changelog's section>` with the zip and `.sha256`; the owner reviews
    the draft and publishes it.
  - `permissions: contents: write` on this job only; the CI workflow
    keeps `contents: read`.
  - The tag's commit must have passed `check` and `deny` on `main`; the
    workflow checks the commit is on `main` and stops otherwise.
- The version stays `0.1.0` in the workspace `Cargo.toml`. On a tag run,
  `cargo xtask dist --tag <tag>` fails if the tag is not `v` plus that
  version; the dry run passes no tag.
- `CLAUDE.md` and `CONTRIBUTING.md` list the new commands (`dist`,
  `fetch-conpty`, `profile`, the new scenarios and the emoji sample).
- Repo settings: a description and topics on GitHub, set by the owner;
  [docs/repo-settings.md](../repo-settings.md) records them.

## Results

2026-12-21, on this milestone's branch.

| Done when | Result |
|---|---|
| The README, `docs/config.md` and `CHANGELOG.md` are written | **Done**. The changelog's 0.1.0 section says *Unreleased* until the gate dates it, and the README says that the release is not out yet |
| The test that checks the config reference against `Config` passes | **Pass**: `crates/config/tests/config_md.rs` (3 tests) and `the_reference_lists_the_actions_and_keys` in `keymap.rs`. With the `color_emoji` row removed and the default of `size` changed, they fail and name both |
| A dry run of the release workflow has built the zip and its `.sha256` and uploaded them as an artifact | **Pass**, by the pull request that adds the workflow ([run 50901816988](https://github.com/zgarciaa/brizna/actions/runs/50901816988)): 2 min 21 s, an artifact with the zip (2.30 MB), its `.sha256`, which matches, and the release notes; `draft` skipped. By `workflow_dispatch`: once it is on `main`, where GitHub needs the file to be |

`cargo test --workspace`, clippy with all features, `cargo fmt --check`
and `cargo deny check` clean. `brizna.exe`'s code did not change, so
`mem-bench` was not run.

Not run yet: the workflow on a real tag. Its draft job only exists there;
its script was rehearsed locally with `gh` replaced by a stub, and the
query for CI's results was tried on `main`'s last commit.

### What changed in the design

- **The reference test does not serialize.** `toml` is built without its
  serializer, and serializing `Config::default()` would miss the keys that
  are unset (`program`, `cwd`). The test runs `Config`'s `Deserialize` on
  a deserializer that records the fields each struct asks for. It also
  gets the values of every enum, and the documented defaults are parsed
  back and compared with `Config::default()`. The actions, their default
  chords and the key names are checked in `brizna-app`, where they live.
- **Two jobs.** `build` compiles every dependency with a read-only token;
  `draft`, the only one with `contents: write`, checks the hash and
  creates the release without running code of the repo.
- **CI's result is checked**, not only that the commit is on `main`: the
  owner can push to `main` without a pull request.
- **Pull requests that touch the packaging are dry runs too**
  (`release.yml`, `dist.rs`, `conpty.rs`). `workflow_dispatch` only works
  once the workflow is on `main`, and a change there should be tried
  before it is merged.
- **`dist` writes the release notes**, `brizna-<version>-notes.md`, from
  the changelog. `--tag` also refuses a section without a date, and both
  checks run before the build.
- **One picture instead of two.** `screenshot --sample readme` shows the
  cards and the editor with a suggestion together; the `editor` sample is
  mostly empty and its text is chosen to test wide characters. The README
  follows the reader's light or dark mode.
- **Found while writing the reference:** `[shell] args` is ignored while
  `program` is unset, and a normal launch shows no config error (they go
  to standard error). Both are documented as they are.
