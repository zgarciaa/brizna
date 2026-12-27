# Phase 5, milestone 6 — Gate round and 0.2.0

[Phase 5](README.md) · Proposed 2026-12-21 · Round done 2026-12-25 ·
0.2.1 published 2026-12-27 · [One measurement pending](#left-for-the-owner)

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

## Results

2026-12-25: Windows 11 build 26300, Intel UHD (low-power adapter), 1920×1080 at
125 %, plugged in, pwsh 7, Ubuntu on WSL 2, the bundled ConPTY
1.25.261109001. `brizna.exe` is the one of the
[dry run](https://github.com/zgarciaa/brizna/actions/runs/51730047288)
(SHA-256 `ab47db68…`), unless a row says otherwise.

**How the installer was tried here.** This machine has a brizna put by hand, in
the default folder and in the Start menu, and it was open: the setup file to be
published would have replaced its shortcut. So that file was installed only in
CI. Here, the same script was compiled around the dry run's files with another
`AppId` and name, and the wizard was driven with the real mouse and keyboard.

| Criterion | Result |
|---|---|
| On a second, standard account | **Not run**: creating one takes an administrator. In its place, the same life on the owner's account without elevation, in an empty profile (`APPDATA` and `LOCALAPPDATA` in a folder of its own): 0.1.0's files installed with the wizard, a command and a setting, update, uninstall keeping the data, install again, uninstall deleting them. **Pass**, and nothing asked for an administrator |
| The same on a standard account, later that day | **Pass**, on a hosted runner ([installer](https://github.com/zgarciaa/brizna/actions/runs/51746868657), [zip](https://github.com/zgarciaa/brizna/actions/runs/51746411180)) with the draft's files: an account that is not an administrator and cannot write to Program Files. Every step of `installer-check --published`, silent but for the uninstaller's questions, and the zip in portable mode, typing a command. The wizard was not tried there |
| Someone who does not use a terminal | **Pass** for installing, as reported by the owner on 2026-12-27: another person installed brizna on their own PC and everything worked. Updating and uninstalling were not reported |
| An update keeps the settings, the history and the folder | **Pass**: in a folder that is not the default one, `config.toml` and `history` are the same, and the arrow up brings the old command. `window.toml` too, byte for byte, in `installer-check` |
| An open brizna, with a command counting in it | **Pass**. Installer and uninstaller ask; *Try again* asks again while it is open and goes on once it is closed; *Cancel* changes nothing. Silent, they end with 7 and 1. No file changed and the command went on counting each time. A portable copy in use blocked nothing, and neither did the owner's brizna |
| Uninstalling never deletes what is not brizna's; silent, it keeps the data | **Pass** (`installer-check`) |
| CI checked the very file of the draft | **Pass** in the dry run: `build` and `installer`, with tokens that only read. The `draft` job ran with the tag `v0.2.0` ([run](https://github.com/zgarciaa/brizna/actions/runs/51743015666)): the draft's setup file has the hash that `installer` tested |
| The zip is as before | **Pass**: `dist --check` on the dry run's `brizna.exe` |
| *Open brizna here* | **Pass** with real clicks through *Show more options*: a folder with spaces, accents and `&`, its background, `C:\` and its background; the shell starts in each. The network and WSL folders are [milestone 5](m05-open-here.md#results)'s |
| SmartScreen, on the published file marked as downloaded | It warns as the README says. *Run anyway* was not pressed, for the reason above |
| The wizard and the uninstaller at 100 and 150 %, light and dark | **Pass**: 24 captures, nothing cut |
| Every `mem-bench` scenario, both ConPTYs | **Pass** (table below), `minimized` after a rerun |
| Idle, the installed copy | **Pass**: **9.6 MB**, as from the zip |
| First frame, the installed copy | **Pass**: 20 of 20 under 150 ms, median **108 ms**, 2 ms over 0.1.0's (below) |
| Shell integration live tests | **Pass**: the seven of `brizna-app` with each ConPTY, the two of `brizna-pty` |
| Tests, clippy with all features, `cargo fmt --check`, `cargo deny check` | **Pass**: 475 tests |

### Startup

First frames in ms, bundled ConPTY. The machine was at most 7 % busy in the
first two rows, which are one round, alternated:

| Round | Median | Maximum | Over 150 ms |
|---|---|---|---|
| The installed copy | **108** | **114** | **0 of 20** |
| 0.1.0's zip | 106 | 112 | 0 of 20 |
| The zip's, launches 30 s apart | 98 | 106 | 0 of 10 |

The last row settles what [milestone 2](m02-startup.md#results) left open: a GPU
driver that has gone idle does not make brizna slower.

The launch before the first round, which is in no count, took 165 ms: new files, as
milestone 2 explains.

### Memory and speed

| Scenario | Inbox | Bundled |
|---|---|---|
| Idle | 9.6 MB | 9.6 MB |
| `scrollback` | +9.8 MB, 0.6 MB above idle after `clear` | +9.2 MB, 0.3 MB |
| `tabs` | 0.26 MB per tab, 0.21 MB per pane | 0.29 / 0.22 MB |
| `windows` | 0.38 MB per window, 18.4 MB of GPU memory | 0.49 MB, 18.5 MB |
| `minimized` | 19.5 MB of GPU memory freed, restore 2 ms | the same |
| `fallback` | +0.70 MB | +0.83 MB |
| `blocks` | 52.7 B per block, the leak check +42.6 B | 52.7 B, +56.5 B |
| `search` | 55 / 46 ms, the longest frame 0.6 ms | 52 / 47 ms, 0.6 ms |
| `links` | +10.9 MB | +10.4 MB |
| `history` | 2.1 ms to load, +0.41 MB, a suggestion in 76–79 µs | 2.2 ms, +0.55 MB, 54–74 µs |
| `throughput` | 9.8 MiB/s, the longest frame 2.2 ms | 49.5 MiB/s, 2.4 ms |
| `latency`, the editor | p99 8.1 ms | p99 8.2 ms |
| `emoji` | +0.57 MB | +0.73 MB |

- `minimized` with the bundled ConPTY failed *private while cloaked not above
  visible* once, by less than the 0.1 MB the table shows, then passed three
  times in a row. Its twin did the same in the
  [Phase 4 gate](../phase-4/m10-gate.md#results): the check has no slack.
- `throughput` with the bundled ConPTY was 18.6 MiB/s in the Phase 4 gate.
  Nothing in this phase touches that path, and why it is faster now was not
  looked into.

### Found

- **`dist --no-build` packed an old exe under the new version's name**, right
  after the version changed. It now fails. The release workflow always builds,
  so it was never exposed to this.
- With Windows in light mode the uninstaller's questions are Windows' own
  dialogs, with its buttons in the language of Windows. `installer-check`
  presses *Yes* by its text, so on a machine in light mode and in another
  language it would wait and fail. CI is in English. Not changed.
- In the light theme, the arguments of a command already run in pwsh are
  almost unreadable: PSReadLine paints them white. It was so in 0.1.0
  ([Phase 2, milestone 4](../phase-2/m04-themes.md)). Not changed.

### Left for the owner

The first frame of 0.2.1 on a quiet machine
(`cargo xtask mem-bench --scenario startup`): the owner published without it
and left it for 2026-12-28.

### 0.2.1 replaces 0.2.0

Before 0.2.0 was published, a bug turned up: with keys typed before the prompt,
the shell could run another command than the one on screen
([phase 3, milestone 7](../phase-3/m07-input-editor.md)). 0.2.1 is 0.2.0 with
that fix, and 0.2.0 was never published: its draft is deleted, its tag stays. The round above was not run again. What
was, for 0.2.1:

| | Result |
|---|---|
| Tests, clippy, fmt, `cargo deny` | **Pass** |
| The draft's setup file, installed, updated and uninstalled in CI | **Pass** ([run](https://github.com/zgarciaa/brizna/actions/runs/52059656313)) |
| Idle, inbox ConPTY, local release build | **9.3 MB** private: **Pass** |
| First frame, 20 launches alternated with 0.2.0 | **Over the budget, both**: 191 ms (median) against 198.5 ms, all 40 over 150 ms, with the machine about 25 % busy. No slower than 0.2.0; not repeated on a quiet machine |
