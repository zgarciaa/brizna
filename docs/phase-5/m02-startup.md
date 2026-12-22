# Phase 5, milestone 2 — Startup, measured

[Phase 5](README.md) · Proposed 2026-12-21

## Goal

Know whether brizna meets its startup budget (first frame < 150 ms), and why
when it does not, in a bounded amount of work. Done when: one command gives
the first frames of several builds, alternated, with where the time went; the
numbers of 0.1.0's zip are in *Results*; and the slow launches have either a
cause with evidence or a line saying that none was found. One day of work: past
it, what is known is written down and the phase goes on.

## Where it stands

- On 2026-12-21 the published zip gave **132–183 ms** in seven launches, three
  of them over 150 ms. A local build gave similar numbers. Nobody looked for
  the cause.
- The [Phase 4 gate](../phase-4/m10-gate.md#results), the same day, gave
  102–110 ms in ten launches after its fixes, but also 178 and 203 ms in the
  first two launches of the round and 167 ms in one of the scenarios.
- Earlier rounds point at
  [creating the D3D11 device](../ROADMAP.md#known-risks), most of the startup,
  which moves with the state of the driver and with what else uses the GPU.

So most launches are inside the budget and the slow ones are not. It is not
known whether those come from brizna or from the machine.

## Design

- `cargo xtask mem-bench --scenario startup [--exe <path>]...`: 20 launches of
  each exe, alternated, each closed after its first frame. It prints the
  median, the maximum, how many went over 150 ms, and for those the
  `startup <mark>` lines the app already prints with `BRIZNA_BENCH`. The first
  launch of the round is shown apart.
- Runs: 0.1.0's zip against the local release build, on a quiet machine
  plugged in. Then one change at a time, only while there are slow launches to
  explain:

  | Suspect | How it would show |
  |---|---|
  | Creating the device, by the driver's state | the extra time is before `renderer ready`; launches 30 s apart against launches in a row |
  | The antivirus reading a new unsigned exe | a fresh copy of the exe for each launch against the same file |
  | `conpty.dll` and starting OpenConsole | `--conpty inbox` against `bundled`; the extra time is at `shell spawned` |

- A small fix with a clear cause goes in its own `perf:` pull request, with the
  numbers before and after. A large one goes to the roadmap's known risks for a
  later phase.

### How the gate judges it

The budget does not move: a launch over 150 ms is a miss.

- 20 launches of the installed copy, alternated with 0.1.0's zip.
- **Pass:** all of them under 150 ms.
- **Miss, written as a miss:** any over it. The gate table says how many and
  where the time went, and the owner decides whether 0.2.0 ships like that.
- **Stops the release:** a median more than 5 ms above 0.1.0's. Nothing in
  this phase should make brizna slower.

The README says *108 ms (median)*; it gets whatever this milestone measures.

## Tests

- A unit test of the summary (median, maximum, count over the budget) on fixed
  numbers.
- The scenario runs to the end with one exe and with two.

## Checked and assumed

- Checked: the numbers above are the owner's measurement and the Phase 4
  gate's; the app already prints the startup marks (`open_window` in
  `crates/app/src/app.rs`). Nothing was measured again for this proposal.
- Assumed: the three suspects. None has been tested.
