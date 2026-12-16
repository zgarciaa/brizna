# Phase 4, milestone 3 — Profiling build

[Phase 4](README.md) · Done 2026-12-15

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

Release and `profiling` builds, Intel UHD (low-power adapter), 1400×800
logical window. `tracy-client` 0.19.1 with `tracy-client-sys` 0.31.0,
which bundles the **Tracy 0.15.0** client; the profiler tools are Tracy
0.15.0's Windows release (SHA-256 checked against the release's digest).
Commits `ce111ff`, `8ecad63`, `ed54f63`, `12a5a23`, `4152e1b`, `729c325`,
`bd0cb4d`, `aa1da35`.

| Done when | Result |
|---|---|
| `cargo build --profile profiling --features profile` connects to Tracy and shows frames with the spans | **Pass**: `tracy-capture` connected to the profiling build in four runs (below), `tracy-csvexport` read back the frames, the spans of the UI thread and of `pty-reader`, and the four plots |
| `brizna.exe` from `cargo build --release` has no Tracy symbol or string | **Pass**: `cargo xtask profile --check`: 0 matches of `tracy` (any case) in `target\release\brizna.exe` and in `brizna.pdb`; 24 in the profiling build's exe, the control |
| Idle and first frame unchanged | **Pass**: **9.5 MB** private in three runs, alternating with `main` (`ee937fa`) built the same day: 9.5 MB in all three; first frame 122, 130, 134 ms (`main`: 160, 135, 115 ms) |
| `cargo deny check` with the new dependency | **Pass**: advisories, bans, licenses and sources ok. New crates, all behind the feature: `tracy-client`, `tracy-client-sys` ((MIT OR Apache-2.0) AND BSD-3-Clause), `once_cell`, `cc`, `find-msvc-tools`, `shlex` |
| CI: clippy with `--all-features` | **Pass** locally; a second clippy step in `ci.yml` |
| `cargo test --workspace`, clippy (with and without `--all-features`), `cargo fmt --check` | **Pass** |

The captures, each a `mem-bench` scenario run with `--exe
target\profiling\brizna.exe` while `tracy-capture -a 127.0.0.1` waited:

| Capture | Frames | Spans seen (count) |
|---|---|---|
| `throughput` (100 MiB flood) | 1860 | UI: `frame`, `term lock wait`, `pane rows`, `scene`, `draw`, `present` (1856 each), `glyph miss` (95), `fallback lookup` (15). `pty-reader`: `pty read` (3366), `term lock wait`, `parse` (3367), `scrollback compress` (10 033) |
| `search` (100k lines) | 263 | as above, and `search tick` (123) |
| `history` (10k entries) | 11 | as above, and `history load` (1, 3.2 ms) |
| `screenshot` (themes switched live) | 5 | as above, and `config reload` (4) |

Plots in the `throughput` capture: `atlas r8 KiB` (1857 points),
`pty read bytes` (3367), `scrollback hot pages` and `scrollback cold pages`
(10 034 each). Frame marks come after each present, so a frame in Tracy runs
from one present to the next.

The design changed in four places:

- `Renderer::render` became `draw` and `present` (`8ecad63`), so the
  `frame` span can end before the present and the present is a span of its
  own beside it, not inside it.
- More spans than listed: `term lock wait` on both sides of the `Term`
  lock (so the wait shows next to the work done under it, which is what
  `pane rows` and `parse` time), `glyph miss` (rasterizing and uploading a
  glyph) and `scrollback compress`. All are per frame, per read or per
  page, never per cell.
- `brizna-trace` has a fourth item, `name_thread`, to name the main thread
  `ui`. The other threads keep the names `std::thread::Builder` gives them,
  which Tracy reads with `GetThreadDescription`. `csvexport` shows thread
  ids only (the UI is thread 1, `pty-reader` thread 2), so the names
  themselves still need a look in the profiler's window.
- `profile --check` searches the bytes of the exe and of its PDB, not the
  output of `dumpbin /symbols`: an MSVC-linked exe has no COFF symbol
  table, so its symbols are all in the PDB.

The `scrollback` plots are global: with several panes they mix every
`Term`'s pages.

The profiling build's idle is **168.9 MB** private, 159 MB over the release
build, and its first frame 161 ms: the cost of the Tracy client, not broken
down further. This build has no budget; the release build carries none of
it.

**Found with it.** The `throughput` capture showed a 91.2 ms frame 13.3 s
into the flood, all of it in `draw`: three glyph misses of 24.0, 22.5 and
44.5 ms. In the same run `bench:stats` reported 2 ms, because
`frame_max_us` stopped before the renderer and so never counted the draw.
`aa1da35` moves it after the draw. Release runs with the fix gave a
longest frame of 1.1 ms (`throughput`, 1781 frames) and 0.6–0.7 ms
(`search`, three runs), nowhere near 91 ms. Why one glyph can take 44 ms
to rasterize is left to [milestone 4](m04-throughput-latency.md), which
owns the 50 ms budget.

`--scenario search` reports *search closed* +0.43 and +0.45 MB on `main`
(FAIL, the check is within 0.2 MB) and −0.08 MB twice on this branch:
steady within each build, different between them. Nothing in this branch
touches the search's memory, and the check already fails on `main`, so it
is recorded here and not looked into further.
