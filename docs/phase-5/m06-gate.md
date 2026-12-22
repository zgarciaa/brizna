# Phase 5, milestone 6 — Gate round and 0.2.0

[Phase 5](README.md) · Proposed 2026-12-21

## Goal

Every item of [*Gate criteria*](README.md#gate-criteria), on the files of a dry
run of the release workflow and not on a local build. Done when: the results
are here, what fails is written as a failure, the owner has decided what to do
with it, and 0.2.0 is published.

## Design

1. **By hand, on a second standard Windows account**, with the installer
   downloaded by a browser, so SmartScreen has its say: the whole life of an
   installation, as the criteria list it. The same account runs the zip in
   portable mode, which [Phase 4 left pending](../phase-4/m10-gate.md#left-for-the-owner).
2. **Someone who does not use a terminal** installs brizna, opens it and
   uninstalls it with only the README. Where they stop or ask goes to
   *Results*: it is the goal of the phase and no other check covers it.
3. **An open brizna**, with a long command running in it: installer and
   uninstaller, with Cancel, with Retry after closing it, and silent.
4. **Measurements**: every `mem-bench` scenario with both ConPTYs, idle also on
   the installed copy, and the startup as [milestone 2](m02-startup.md#how-the-gate-judges-it)
   judges it.
5. The rest of the list, each item with its command.

The gate's pull request has the version and the date of 0.2.0 in `Cargo.toml`
and `CHANGELOG.md`, the README with the installer, the measured values in the
roadmap and the new commands in `CLAUDE.md`. The owner then tags `v0.2.0`,
reviews the draft, tries its installer and publishes it, as in
[CONTRIBUTING.md](../../CONTRIBUTING.md#releases).

## Tests

The round is the test. A fix made during it repeats the items it touches, and
the table says which build each number is from.
