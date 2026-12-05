# Phase 4, milestone 9 — Docs and release workflow

[Phase 4](README.md) · Proposed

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

_Pending._
