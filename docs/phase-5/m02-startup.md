# Phase 5, milestone 2 — Startup, measured

[Phase 5](README.md) · Done 2026-12-22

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
  launch of the round is one more, shown apart and in no count.
- Added while measuring: how busy the whole machine was in the pause before
  each launch, the time from the creation of the process (the app counts from
  its `main`), and three flags, `--launches <n>`, `--pause <secs>` and
  `--fresh` (a new copy of the exe for each launch).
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

The README says *108 ms (median)*, and this milestone measured the same.

## Tests

- A unit test of the summary (median, maximum, count over the budget) on fixed
  numbers.
- The scenario runs to the end with one exe and with two.

## Results

2026-12-22: Intel UHD (low-power adapter), Windows 11 build 26300, plugged in,
the high-performance power plan, Defender on. The zip is the published one,
its SHA-256 checked; the release build is of the same source. First frame, in
ms; 20 launches a row unless it says otherwise:

| Round | Median | Maximum | Over 150 ms | Median from the launch |
|---|---|---|---|---|
| **0.1.0's zip**, bundled ConPTY | **108** | **128** | **0 of 20** | 120 |
| Release build, alternated with it | 105 | 131 | 0 of 20 | 118 |
| Release build, bundled | 110.5 | 115 | 0 of 20 | 122 |
| Release build, inbox | 108 | 116 | 0 of 20 | 120 |
| A fresh copy each launch, bundled | 142.5 | 149 | 0 of 20 | 282 |
| A fresh copy each launch, inbox | 112 | 151 | 1 of 20 | 232 |
| Four of the eight logical CPUs kept busy, bundled, 10 launches | 194 | 222 | 10 of 10 | 215.5 |

**On a quiet machine brizna meets its budget.** Two causes
of slow launches were found, both with evidence:

- **A busy machine.** With four CPUs kept busy every mark is late, creating the
  window too (32 ms against 17), and most of the extra time goes to the device
  (`renderer ready` at 159 ms against 84.5). The one miss of the *fresh copy,
  inbox* round came with the machine 29 % busy; all but one of its other launches had
  it under 10 %. Two earlier rounds, before the scenario measured the load,
  had the same shape over several launches in a row, up to 317 and 626 ms, and are not
  in the table; repeated on a quiet machine, neither had a miss.
- **Files Windows has not run before.** A fresh copy costs 32 ms more with the
  bundled ConPTY and 4 ms with the inbox one, so nearly all of it is
  `conpty.dll` and `OpenConsole.exe`, and it shows at `shell spawned`. Another
  110-130 ms goes before `main`, outside the budget's count but not outside
  what the user waits for. That fits the antivirus reading new unsigned files;
  it was not proved, since that takes turning it off. It is paid once, by the
  first launch after unpacking or updating: the first launches of the rounds
  that began with new files gave 160 and 177 ms.

The bundled ConPTY alone, once its files have run, costs about 2 ms: cleared.

**Not answered then: launches 30 s apart** (answered at the
[gate](m06-gate.md#startup): 98 ms, 106 at most, on a quiet machine). Three rounds were tried (8, 5 and 8
launches), and in all three other work, Rust builds in the one where the
processes were logged, kept the machine 18-92 % busy. They gave medians of
279, 264 and 200 ms with 19 of 21 launches over the budget, and most of the
extra time in the device. The load is enough to explain slow launches, but the
rounds do not tell it from the driver going idle, so this suspect stayed open.
What settles it, on a machine with nothing else running:
`cargo xtask mem-bench --scenario startup --conpty bundled --pause 30`.

No fix in brizna comes out of this. The gate should run its round on a quiet machine
and read the *machine busy* line before blaming a build.

## Checked and assumed

- Checked: the numbers above are the owner's measurement and the Phase 4
  gate's; the app already prints the startup marks (`open_window` in
  `crates/app/src/app.rs`). Nothing was measured again for this proposal.
- Assumed: the three suspects, tested since ([*Results*](#results)).
