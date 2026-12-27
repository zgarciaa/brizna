# Phase 6, milestone 8 — Gate round and 0.3.0

[Phase 6](README.md) · Proposed 2026-12-27

## Goal

Every item of [*Gate criteria*](README.md#gate-criteria), on the files of a dry run
of the release workflow and not on a local build. Done when: the results are here,
what fails is written as a failure, the owner has decided what to do with it, and
0.3.0 is published.

## Design

1. **What is in.** If the [font family](m07-font-family.md) is not ready, it is
   left out here, before the round, with its criteria.
2. **Measurements:** every `mem-bench` scenario with both ConPTYs, the new ones
   (`text-size`, `quick-select`, `font`) included; idle and the first frame against
   0.2.1, alternated, on a quiet machine, judged as in
   [Phase 5](../phase-5/m02-startup.md#how-the-gate-judges-it).
3. **A working day** with 0.3.0 as the owner's terminal, with PowerShell, WSL and
   Claude Code. The six features are for everyday use, and no other check covers
   that. What bothers goes to *Results*.
4. **The features together:** a notice from a pane covered by a maximized one, quick
   select with a pane maximized, the text size with a configured font, a split of a
   WSL tab at another size.
5. **From 0.2.1:** the installer updates it, and its config, history and folder
   stay.
6. The rest of the list, each item with its command.

The gate's pull request has the version and the date of 0.3.0 in `Cargo.toml` and
`CHANGELOG.md`, the README with what is new, the measured values in the roadmap and
the new commands in `CLAUDE.md`. The owner then tags `v0.3.0`, reviews the draft,
tries its installer and publishes it, as in
[CONTRIBUTING.md](../../CONTRIBUTING.md#releases).

## Tests

The round is the test. A fix made during it repeats the items it touches, and the
table says which build each number is from.
