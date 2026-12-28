---
name: mem-bench
description: Measure brizna's RAM (Private Bytes / Working Set) against the project budget with `cargo xtask mem-bench`. Use after any change that can affect memory (grid, scrollback, renderer, atlas, fonts, threads, dependencies, allocator, manifest) and before committing it, or when asked how much RAM the terminal uses.
---

# mem-bench

The RAM budget in `docs/ROADMAP.md` is a hard requirement. This skill runs the
benchmark, interprets it and reports it.

## Run

```powershell
cargo xtask mem-bench                 # builds release, launches brizna, measures
cargo xtask mem-bench --no-build      # reuse target\release\brizna.exe
cargo xtask mem-bench --settle 8      # wait longer for the shell to go idle
cargo xtask mem-bench --exe <path>    # measure another terminal for comparison
cargo xtask mem-bench --scenario scrollback            # 100k-line scrollback budget
cargo xtask mem-bench --scenario scrollback --lines 20000
cargo xtask mem-bench --scenario tabs                  # per tab / per pane, returned on close
cargo xtask mem-bench --scenario minimized             # visible vs minimized vs restored
cargo xtask mem-bench --scenario windows               # per window, returned on close
cargo xtask mem-bench --scenario fallback              # first use of the font fallback
cargo xtask mem-bench --scenario blocks                # per OSC 133 block, returned on clear
cargo xtask mem-bench --scenario search                # search and palette, open / closed
cargo xtask mem-bench --scenario links                 # 100k lines with OSC 8 links
cargo xtask mem-bench --scenario quick-select          # labels on a full screen of paths
cargo xtask mem-bench --scenario history               # 10k history entries loaded
cargo xtask mem-bench --scenario throughput            # 100 MiB flood, pings, frames
cargo xtask mem-bench --scenario latency               # key to present at a pwsh prompt
cargo xtask mem-bench --scenario emoji                 # emoji drawn, glyph atlases
cargo xtask mem-bench --scenario text-size             # text size there and back, full scrollback
cargo xtask mem-bench --scenario startup               # first frame, 20 launches; --exe twice to compare
cargo xtask mem-bench --conpty bundled                 # Windows Terminal's ConPTY (default: inbox)
```

The `blocks`, `search` and `links` scenarios (Phase 3) also use
`bench-shell`. `blocks` prints 10k command blocks without and then with
OSC 133 / OSC 7 marks (same text, same seed), in three rounds that
alternate which run goes first. The < 64 B budget is checked on
`bench:blocks` (the `BlockList`'s own heap: ~52.7 B per block at 10k,
exact); the private delta at full scrollback (median of the rounds) is a
leak check that fails only above 128 B, since heap noise moves it by
±30 B per block.
`search` prints 100k corpus lines and runs `bench:search <text>`,
`bench:search-next`, `bench:search-close`, then `bench:palette <filter>`
and `bench:palette-close`; it checks memory while open and after closing
(the search twice: the first may keep < 1 MB, paid once, the second nothing),
the match count against the corpus, < 250 ms per search and
`frame_max_us` from `bench:stats` < 16 ms. `links` is the `scrollback`
scenario with an OSC 8 link on every line. An op no milestone answers yet
gets no ack and is reported as `skipped` after 2 s (10 s for a search),
not as a failure. Design: `docs/phase-3/m02-measurement.md`.
`history` writes 10k commands (~40 B, one in fifty multi-line) to the
scenario's history file (`BRIZNA_HISTORY`, which `xtask` sets inside the
scenario directory for every launch with its own `APPDATA`), checks with
`bench:history` that nothing is loaded at idle, loads it as the first
keystroke would (`bench:history load`: < 20 ms, < 1 MB over idle), looks up
the editor's suggestion over it with a match and with none
(`bench:history suggest <text>`: < 1 ms each), then minimizes the window
and checks that it was dropped. Design: `docs/phase-3/m08-history.md`,
`docs/phase-3/m12-suggestions.md`.

Phase 4 (`docs/phase-4/m02-measurement.md`): `throughput` has
`bench-shell flood 100` write 100 MiB of corpus with a `bench:ping` title
in the stream every 250 ms; `bench:ping` acks with the µs from the reader
parsing the title to the end of the frame that took it. Passes with no
frame > 50 ms, every ping within 17 ms, memory within 1 MB of idle after
`clear`; MB/s is reported. `latency` runs a real pwsh (`-NoProfile`, the
shell integration on): `xtask bench-attach` attaches to pwsh's console and
sets the titles, so the keys stay pwsh's. `bench:key <c>` / `bench:key BS`
types into the editor (or, with it off, sends the key to the shell) and
acks with `us=` and `presents=` once a present shows it (for the shell:
the cursor moved by the echo). Passes with p99 shown by the next present
within 17 ms; the second launch, editor off, is unbudgeted. `emoji` warms
up with ASCII, prints 200 lines of emoji and reads `bench:atlas` (bytes of
the R8 and RGBA atlases) at idle, drawn and minimized: < 2 MB over idle,
an RGBA atlas once they are drawn and none at idle or minimized.

`startup` (`docs/phase-5/m02-startup.md`) launches each `--exe` 20 times,
alternated, and prints the median, the maximum and the launches at 150 ms or
more with their `startup <mark>` lines. Read *machine busy* first: a slow
launch on a busy machine says little about brizna, so repeat the round on a
quiet one, with nothing else running and no source file saved meanwhile
(rust-analyzer would build). `--fresh` copies the exe for each launch (the
first run of new files), `--pause <secs>` spaces them.

The `tabs`, `minimized` and `windows` scenarios use `xtask bench-shell` as the shell
(config under `target\mem-bench\<scenario>`) and drive it through command
files. `tabs` opens 4 tabs and 4 panes with `bench:tab-new#n` /
`bench:split#n` titles (unique: ConPTY drops a repeated title), waits for the
app's `bench op=<op>` ack after each, then closes all 8 with `bench:close#n`.
Until real tabs land (Phase 2 milestones 8 and 10) these open headless
sessions. `minimized` minimizes the window with `ShowWindow`, streams output
for 3 s and sets a title while minimized, then restores it. Besides Private
Bytes it samples the GPU memory of the process (PDH `GPU Process Memory`),
and it checks: 0 frames while minimized, UI thread CPU < 1 %, the title
reaches the window, the GPU memory drops by at least the back buffers and
the restore draws within 50 ms. Design: `docs/phase-2/m02-measurement.md`.
`windows` opens 2 windows with `bench:window-new#n` (a sample and the GPU
memory after each), minimizes and restores the newest (`gpu_trim=0`: the
first window is still visible, so only that surface is trimmed; restore
< 50 ms), then closes both with `bench:window-close#n`. Design:
`docs/phase-2/m12-windows.md`.
`fallback` runs `bench-shell <dir> ascii` (its warm-up drops the corpus's
CJK words, which would need the fallback), samples idle, then the shell
prints chars Hack lacks and sets a CJK title (`bench:fallback 漢字タブ`).
It checks that the app logs `font: fallback ready` only after the idle
sample, that the title arrives and that the first use adds < 2 MB. Design:
`docs/phase-2/m13-font-fallback.md`. Since the corpus has CJK words, the
`tabs`, `minimized` and `windows` scenarios set the fallback up during
their warm-up, so it is in their idle sample (not in their deltas).

The `scrollback` scenario points `APPDATA` at `target\mem-bench\scrollback`,
whose `config.toml` makes `xtask emit-corpus` the shell. It measures idle
first, then lets the shell print the deterministic corpus
(`brizna_term::corpus`), waits for the `bench:done` title (the app prints
its scrollback stats to stderr on `bench:*` titles), measures again, clears
screen + scrollback and measures a third time. The budget is the Private
Bytes delta over idle; "memory returned" checks the post-clear value. The
unit-level twin is `corpus::tests::scrollback_100k_lines_budget` (runs with
`cargo test`; add `--release budget -- --nocapture` to see its numbers).

The xtask launches the exe with `BRIZNA_BENCH=1` (the app prints
`first_frame_ms=<n>` to stderr), waits for the shell to settle, samples
`GetProcessMemoryInfo` several times and prints the terminal process plus its
child processes (conhost/OpenConsole, shell) separately. Exit code 1 means a
budget was exceeded.

## Interpret

| Scenario | Budget (Private Bytes, terminal process only) |
|---|---|
| 1 window, 1 tab, idle | < 35 MB |
| Each extra tab | < 3 MB |
| Each extra split pane | < 3 MB |
| After closing tabs and panes | within 1 MB of idle |
| Each extra window | < 8 MB (GPU memory per window recorded, not budgeted) |
| First use of the font fallback | < 2 MB, and DirectWrite not set up at idle |
| After closing windows | within 1 MB of idle, `pty-*` threads back to 2 |
| 100k scrollback lines × 120 cols | < 15 MB |

- Only the terminal process counts against the budget; children are reported
  for context.
- Most idle memory is the GPU driver's user-mode DLLs. If idle regresses,
  check the GPU preference first (`gpu = "low-power"` is the default; the
  NVIDIA UMD is far heavier than Intel's).
- Startup target: first frame < 150 ms.

## Report

For `scrollback`, also give the delta over idle, B/line, the line count the
terminal reports (expect `lines - (rows - 1)`) and whether a clear returned
the memory. For `tabs`, give the per-step deltas, per tab, per pane and the
residue after closing. For `windows`, give per window (Private and GPU),
the residue after closing (both), the minimize line and the restore ms. For `minimized`, give all four samples (Private, WS and GPU), the drop and
each check (frames, ticks, UI CPU, title, GPU freed vs back buffers, restore
ms). A "restored before the scenario restored it" error means something
else restored the window: run it again.
A child named like an unrelated tool (e.g. `vctip.exe`) is a reused parent
PID, not the terminal's.

Always give: Private Bytes, Working Set, first-frame time, children's totals,
pass/fail per budget line, and the delta against the previous measurement if
one is known. Never round a failure into a pass.
