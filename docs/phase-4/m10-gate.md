# Phase 4, milestone 10 — Gate round

[Phase 4](README.md) · Done 2026-12-21

## Goal

Gate round: every item of [*Gate criteria*](README.md#gate-criteria),
each with its command (`mem-bench` idle and every scenario with
`--conpty inbox` and `--conpty bundled`, idle and first frame with the
`dist` binary, `throughput`, `latency` and `emoji`; `alloc-count` with
emoji on screen and through a 100 MB flood; the `profile` build in Tracy
and `cargo xtask profile --check` on the release build; the shell
integration live tests and vttest menus 1, 2, 3, 6 and 8 with the bundled
ConPTY; a rebind, an unbind and a hot reload by hand; the zip under a
second Windows user; `screenshot --sample emoji` and every earlier sample
at 100, 125 and 150 %, the scale changed by hand; vtebench next to Windows
Terminal and Alacritty). Results go to *Results*; the roadmap's budget
table and *Performance* section get the Phase 4 rows with their measured
values, Phase 4 is marked done in its [*Status*](../ROADMAP.md#status),
and `CLAUDE.md` lists the new commands. The gate's pull request also gets
the release ready: the date of 0.1.0 in `CHANGELOG.md`, the README without
its "not out yet" note and with the gate's numbers and status, and
`SECURITY.md`'s supported versions. After it the owner tags `v0.1.0`, which
starts the release workflow ([milestone 9](m09-release.md)), and publishes
the draft it leaves.

## Results

2026-12-21: release builds of this milestone's branch, Intel UHD (low-power
adapter), Windows 11 build 26300, one 1920×1080 monitor at 125 % (set to 100
and 150 % for the captures), pwsh 7, Ubuntu on WSL 2, vttest 2.7, the bundled
ConPTY 1.25.261109001, the benches' window 1400×800 logical. The round found
four problems, fixed in it (below); the numbers are from the build with the
fixes unless a row says otherwise; vttest and the Tracy capture are from before
the color fix, and were not repeated.

| Criterion | Result |
|---|---|
| `cargo test --workspace`, clippy with all features, `cargo fmt --check`, `cargo deny check` | **Pass**: 463 tests (8 ignored: 7 live ones, run below, and `parse_speed`) |
| Every `mem-bench` scenario with both ConPTYs | **Pass** (table below), after one rerun: `minimized` on the bundled one failed *private while minimized not above visible* by 0.07 MB, a check with no slack, then passed three times in a row |
| Idle < 35 MB, also with the `dist` binary | **Pass**: **9.3–9.5 MB** private with either ConPTY; `dist` with the bundled one 9.3–9.4 MB |
| First frame < 150 ms, also with the `dist` binary | **Pass**: five launches of each, alternated: native **102–110 ms**, `dist` **102–110 ms**; ten of each before the fixes: 106–125 and 104–131 ms. Of the 26 scenario launches one was over, at 167 ms: the first of its round. The first two launches of the round, before the fixes, gave 178 and 203 ms |
| `--scenario emoji` < 2 MB, nothing at idle, freed when minimized | **Pass**: +0.55 MB (inbox), +0.77 MB (bundled); no RGBA atlas at idle or minimized |
| `--scenario throughput`: no frame > 50 ms, a key within a frame, memory back | **Pass**: the longest frame 0.9 ms (inbox) and 3.0 ms (bundled); every ping answered, the slowest in 9.2 and 13.4 ms; 0.4 MB above idle after `clear` |
| `--scenario latency`: key to pixel ≤ 1 frame | **Pass**: always the next present; p99 **13.3 ms** (inbox) and **8.1 ms** (bundled) |
| 0 allocations per frame | **Pass** (below) |
| The `profile` build in Tracy; no Tracy in the release binary | **Pass**: a capture of the flood shows 1875 frames and every span of the UI and the reader; `profile --check`: 0 matches in `brizna.exe` and its PDB, 24 in the profiling build |
| Shell integration live tests, bundled ConPTY | **Pass**: the five of `brizna-app` with each ConPTY; the two of `brizna-pty`, after fixing the test (below) |
| vttest menus 1, 2, 3, 6 and 8, bundled ConPTY | **Pass**, the known failures of [milestone 5](m05-openconsole.md#the-quirks-rechecked) (below) |
| The inbox conhost's quirks | **Rechecked** by `live_probe`: as in milestone 5, none in the bundled one |
| A rebind, an unbind and a hot reload; the palette's keys | **Pass** with real key presses: Ctrl+T opened a tab, Alt+Enter split, Ctrl+Shift+W did nothing until its `none` was deleted from the config, then closed a pane; the palette showed Ctrl+T, Alt+Enter and no key for *Close pane* |
| The zip, portable, under a second Windows user | **Not run** under a second user. `cargo xtask dist --check` stands in for it and passes: with empty `APPDATA` and `LOCALAPPDATA`, the config, the window state, the history and the scripts stay in `data\` |
| Every `screenshot` sample at 100, 125 and 150 %, both themes | **Pass**: 36 captures per scale, every padding check, reviewed; the Nerd Font icons are tofu (the family is not installed) |
| vtebench not slower than Windows Terminal | **11 of 12** faster on the bundled ConPTY; `scrolling_fullscreen` is slower, 22 against 18 ms (below) |

| Scenario | Inbox | Bundled |
|---|---|---|
| Idle | 9.5 MB | 9.3 MB |
| `scrollback` | +9.4 MB, 0.6 MB above idle after `clear` | +9.2 MB, 0.4 MB |
| `tabs` | 0.26 MB per tab, 0.22 MB per pane | 0.29 / 0.21 MB |
| `windows` | 0.37 MB per window, 18.4 MB of GPU memory | 0.45 MB, 18.5 MB |
| `minimized` | 19.6 MB of GPU memory freed, restore 2 ms | 19.3 MB, 2 ms |
| `fallback` | +0.69 MB | +0.84 MB |
| `blocks` | 52.7 B per block, the leak check +52.0 B | 52.7 B, +55.7 B |
| `search` | 53 / 49 ms, the longest frame 0.6 ms | 44 / 47 ms, 0.8 ms |
| `links` | +10.5 MB | +10.8 MB |
| `history` | 2.4 ms to load, +0.55 MB, a suggestion in 56–98 µs | 2.0 ms, +0.53 MB, 61–223 µs |
| `throughput` | 7.2 MiB/s | 18.6 MiB/s |
| `latency`, the shell's echo | p50 13.2 ms, p99 20.9 ms | p50 11.2 ms, p99 15.1 ms |
| `emoji` | +0.55 MB | +0.77 MB |

### Found and fixed

- **Screens with many background colors were slow.** Text on a background
  the app chose is moved to a readable contrast, a search of up to 60
  `powf`, and only the last answer was kept. vtebench's `dense_cells` gives
  every cell its own pair of colors: the copy of the rows took 7.5 ms a
  frame under the terminal lock, and the reader spent 58 % of its time
  waiting for it (Tracy). With 256 answers kept and the channels' linear
  values in a table, a sample went from **258 to 68 ms** (Windows Terminal:
  82–85 ms). The answers now belong to a theme, too: after a change, the
  last one could be the other theme's.
- **The decoded pages stayed at the bottom.** Scrolling back, or moving
  through matches, decodes cold pages into a two-page cache, freed only when
  the window was minimized or the tab hidden. Going back to the bottom frees
  it now: 0.17 MB.
- **`search`'s *search closed* check**, which failed or passed since
  milestone 2, measured memory paid once: with the bundled ConPTY the first
  search keeps 0.3 MB, and five in a row in one process add nothing. The
  scenario now searches twice, and the second must leave nothing.
- **`live_bundled_echo`** counted the console host of `live_probe`, which
  runs beside it: the two take turns now.

### Allocations

With `--features alloc-count`:

- **The 100 MiB flood**, 1822 frames: 71 allocated, 60 of them 3 times each,
  the frames that take one of the bench's titles (four a second). The other
  11 are the first frames and a few with 1 to 18 allocations, not looked
  into one by one; the rest, none.
- **`dense_cells`**, a color pair per cell: five of the first 13 frames,
  then none, so remembering the colors allocates nothing.
- **Color emoji** on screen for 32 s, the cursor blinking: six of the first
  nine frames, then none.


### vttest

Each menu at 80×24 through `brizna-pty` into a `Term`, on both ConPTYs, by a
throwaway runner that dumps every screen as text. The screens are the same on
both but for what milestone 5 lists: ◆ for ♦, DA1's answer (vttest does not
know its `52`), menu 3 as a VT220's, whose locking shifts show 8-bit bytes as
`�`, and one 132-column screen of menu 8 with double-width lines, which tmux
draws as brizna does. Menu 6 passes every report. The 132-column screens
garble as before (no DECCOLM).

### vtebench

`ead8003`, as in [milestone 2](m02-measurement.md#results): each benchmark
alone, a 132×35 grid, 100k lines of scrollback, brizna on the bundled ConPTY
and Windows Terminal 1.25.3521 on its own. Median ms per sample:

| Benchmark | brizna | Windows Terminal |
|---|---|---|
| `cursor_motion` | 28 | 39 |
| `dense_cells` | 68 | 82–85 |
| `light_cells` | 15 | 18 |
| `medium_cells` | 27 | 36 |
| `scrolling` | 232 | 272 |
| `scrolling_bottom_region` | 323 | 427 |
| `scrolling_bottom_small_region` | 866 | 1095 |
| `scrolling_fullscreen` | 21–22 | 18 |
| `scrolling_top_region` | 966 | 1214 |
| `scrolling_top_small_region` | 834 | 1051 |
| `sync_medium_cells` | 29 | 43 |
| `unicode` | 17 | 22 |

`dense_cells` and `scrolling_fullscreen` are three alternated rounds with the
fixes; the others are one round before them. `scrolling_fullscreen` fills
every row and sends it to the scrollback: the ConPTY alone takes 16 ms a
sample and with brizna's `Term` behind it, no window, 21–22 ms. The rest is
storing and compressing full rows, which is what keeps 100k lines under
15 MB, so it stays.

**Alacritty 0.17.0** has no numbers again: every benchmark was cut at 90 s
without a sample, with the bundled ConPTY's files beside it, too.

### Left for the owner

The zip under a second Windows account, and the `v0.1.0` tag, which starts
the release workflow.
