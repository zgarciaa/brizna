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
```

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
| 100k scrollback lines × 120 cols | < 15 MB |

- Only the terminal process counts against the budget; children are reported
  for context.
- Most idle memory is the GPU driver's user-mode DLLs. If idle regresses,
  check the GPU preference first (`gpu = "low-power"` is the default; the
  NVIDIA UMD is far heavier than Intel's).
- Startup target: first frame < 150 ms.

## Report

Always give: Private Bytes, Working Set, first-frame time, children's totals,
pass/fail per budget line, and the delta against the previous measurement if
one is known. Never round a failure into a pass.
