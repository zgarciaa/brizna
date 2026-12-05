# Phase 4, milestone 3 — Profiling build

[Phase 4](README.md) · Proposed

## Goal

A build that shows where a frame, a PTY chunk or a search tick spends its
time in [Tracy](https://github.com/wolfpld/tracy), with nothing of it in
the release build. Done when: `cargo build --profile profiling --features
profile` connects to the Tracy profiler and shows frames with the spans
below; `brizna.exe` from `cargo build --release` has no Tracy symbol or
string and its idle and first frame are unchanged; `cargo deny check`
passes with the new dependency.

## Design

- One dependency: `tracy-client` with `default-features = false` and the
  features `enable`, `ondemand` (nothing is collected until the profiler
  connects) and `only-localhost` (it never listens or broadcasts on the
  network). Not `tracing` + `tracing-tracy`: the spans are few and fixed,
  and a subscriber would add crates and a per-span cost for nothing.
- A small crate, `crates/trace` (`brizna-trace`), with three macros:
  `span!("name")` (a scope guard), `frame_mark!()` and
  `plot!("name", value)`. Without its `profile` feature they expand to
  nothing, so no call site needs a `cfg`. `brizna-term`, `brizna-render`
  and `brizna-app` depend on it; `brizna-app`'s `profile` feature turns on
  theirs. The crate is the only place that names `tracy-client`.
- Spans:
  - UI thread: the frame (with `frame_mark!` after the present), the
    `Term` lock and copy of the damaged rows, building the scene, the
    draw calls, the present (it waits for vsync, so it stays its own span
    and out of the frame's work), a search tick, the history load, a font
    fallback lookup, a config reload.
  - PTY reader: each `ReadFile` and the parse of its chunk under the lock,
    so lock contention between the reader and the UI shows as two spans
    that do not overlap.
  - Plots: the R8 atlas size, the scrollback's hot and cold pages, the
    bytes per read.
- Tracy shows the threads by the names they already have (`pty-reader`,
  `pty-writer`, `config-watch`, `gpu-init`); the UI thread is named `ui`
  for it.
- Build: the `profiling` profile already in `Cargo.toml` (release with
  line tables). `cargo xtask profile` builds it with the feature and
  launches it, as a shortcut; Tracy itself is installed by the developer
  (its version must match `tracy-client`'s, noted in `CONTRIBUTING.md`).
- CI: clippy also runs with `--all-features`, so the `profile` and
  `alloc-count` code keeps compiling (`tracy-client-sys` builds its C++
  with the runner's MSVC). `deny.toml` already checks every feature; the
  licenses (MIT OR Apache-2.0, BSD-3-Clause for Tracy) are on its list.
- Checking the release build: `cargo xtask profile --check` runs
  `dumpbin /symbols` and a string search over `target\release\brizna.exe`
  and fails on any `tracy` / `___tracy` match.

## Results

_Pending._
