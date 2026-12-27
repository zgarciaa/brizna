# Phase 5 — Installing on Windows

Proposed 2026-12-21, for release 0.2.0. Scope, budget and the other phases are
in the [roadmap](../ROADMAP.md).

An installer that needs no administrator, next to the zip, which stays as the
portable version; the same file tested in CI and published with the release;
an optional *Open brizna here* in Explorer; a winget package once 0.2.0 is
out; and code signing after it, if SignPath accepts the project. *Gate:
someone who does not use a terminal installs, updates and uninstalls brizna
without help; an update keeps the settings, the history and the folder; an
open brizna is never closed without its user; uninstalling keeps the data
unless told otherwise; idle still < 35 MB and first frame < 150 ms.*

## Scope

- A per-user installer built with [Inno Setup](https://jrsoftware.org/isinfo.php)
  from the files the zip already carries ([milestone 3](m03-installer.md)).
- Its test in CI, on the file that gets published
  ([milestone 4](m04-installer-check.md)).
- `brizna.exe --cwd <folder>` and the Explorer entry that uses it
  ([milestone 5](m05-open-here.md)). Planned for 0.2.0, but it can move to a
  later release without touching the rest.
- The winget package ([milestone 7](m07-winget.md)) and code signing
  ([milestone 8](m08-signing.md)), both after 0.2.0 is published.
- A short, bounded look at the startup time ([milestone 2](m02-startup.md)):
  the published 0.1.0 does not always meet its budget.

Out of scope: auto-update (no network at runtime), ARM64, installing for all
users, MSIX, the Microsoft Store, adding brizna to the PATH, making it the
default terminal, translations of the installer (brizna is in English), and
any terminal feature that is not about installing.

### New dependencies

No crate. One build tool, approved by the owner on 2026-12-21, which never
reaches `brizna.exe`:

| What | Version | Where it runs | License |
|---|---|---|---|
| Inno Setup, from its GitHub release, pinned by version and SHA-256 | 7.1.1 (2026-10-28, the current stable) | `cargo xtask dist`, in the release workflow and locally | [Its own, permissive](https://jrsoftware.org/files/is/license.txt): any use, commercial included |

Inno Setup [asks commercial users to buy a license](https://jrsoftware.org/isorder.php)
and says that it is not strictly required. By that page's definition
(for-profit work above USD 5,000 a year, donations included) a free project
with no income is not a commercial user.

Milestone 8 would add SignPath's GitHub action, only if they accept the
project. It is approved then, not now.

### Why Inno Setup

| | Inno Setup 7 | WiX 7 (MSI) | MSIX |
|---|---|---|---|
| Per user, no administrator | [`PrivilegesRequired=lowest`](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm) | possible | yes |
| Works unsigned | yes, with SmartScreen's warning | yes, the same | no: [it must be signed](https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview); [unsigned packages](https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package) are for testing and need an administrator |
| Asks about the data when uninstalling | a few lines of its script | custom actions | the system removes the app's data |
| Cost for brizna | none | none: its [maintenance fee](https://docs.firegiant.com/wix/osmf/) starts at USD 10,000 of yearly revenue | a certificate |

Inno Setup asks for the least and does what the phase needs. WiX pays off when
companies deploy an MSI by policy, which nobody has asked for. The WiX and
MSIX cells without a link are general knowledge, not checked for this
proposal.

## Decisions

Taken by the owner on 2026-12-21:

| | Decision | Where |
|---|---|---|
| 1 | Inno Setup 7.1.1 builds the installer | [above](#new-dependencies) |
| 2 | `ISCC.exe` comes from the official installer, pinned by SHA-256, with `/PORTABLE=1`; the NuGet package only if that leaves anything outside its folder | [milestone 3](m03-installer.md#first-the-compiler-without-installing-it) |
| 3 | An open brizna is detected by its files in use, not by a mutex | [milestone 3](m03-installer.md#an-open-brizna-is-never-closed) |
| 4 | *Open brizna here* goes in 0.2.0, its box unticked, and moves to a later release if it would delay the gate | [milestone 5](m05-open-here.md) |
| 5 | 0.2.0 ships unsigned; SignPath is asked afterwards, and no certificate with a personal name is bought | [milestone 8](m08-signing.md#design) |
| 6 | A launch over 150 ms at the gate is written as a miss and the owner decides; a median more than 5 ms above 0.1.0's stops the release | [milestone 2](m02-startup.md#how-the-gate-judges-it) |
| 7 | The winget package is `zgarciaa.brizna` | [milestone 7](m07-winget.md) |

## Milestones

Each milestone has its own file: its goal and *Done when*, its design, its
tests, and what is checked and what is assumed.

| # | Milestone | Needs | Status |
|---|---|---|---|
| 1 | Phase 5 design (these documents) | — | Done 2026-12-21 |
| 2 | [Startup, measured](m02-startup.md) | — | Done 2026-12-22 |
| 3 | [Installer](m03-installer.md) | — | Done 2026-12-22 |
| 4 | [Installer check and release](m04-installer-check.md) | 3 | Done 2026-12-22 |
| 5 | [Open brizna here](m05-open-here.md) (can be put off) | 3, 4 | Done 2026-12-22 |
| 6 | [Gate round and 0.2.0](m06-gate.md) | 2, 3, 4, and 5 if it is in | Round done 2026-12-25, for 0.2.0; [0.2.1 replaces it](m06-gate.md#021-replaces-020); [one item and the release](m06-gate.md#left-for-the-owner) are the owner's |
| 7 | [winget](m07-winget.md) | 6, with 0.2.1 published | Manifest written and tried 2026-12-25; [sending it](m07-winget.md#left-for-the-owner) waits for the release |
| 8 | [Code signing](m08-signing.md) | 6, and an answer from outside | Proposed |

2 and 3 can go in either order. The phase closes with 7. Milestone 8 depends
on a third party that may say no, so nothing waits for it.

## Budget

The roadmap budget stays. Additions (measured at the gate):

| Scenario | Target |
|---|---|
| Idle, the installed copy | < 35 MB, as from the zip: the same `brizna.exe` |
| First frame, the installed copy | < 150 ms, and not slower than 0.1.0 ([how it is judged](m02-startup.md#how-the-gate-judges-it)) |
| `brizna.exe --cwd <folder>` | no memory or startup cost that can be measured |
| Memory, threads or files brizna needs because an installer exists | none |
| Size of the installer | reported next to the zip's 2.3 MB, no limit |

## Gate criteria

- On a second, standard Windows account: install with the wizard, run, change
  a setting, update, uninstall keeping the data, install again and find the
  settings and the history there, uninstall deleting them. No administrator
  prompt at any point.
- An update keeps `config.toml`, `window.toml`, `history` and a folder other
  than the default one.
- With brizna open, the installer and the uninstaller ask and wait; in silent
  mode they stop without changing a file. The open brizna and what runs in it
  are still there in every case. A portable copy or a development build that is
  open blocks neither.
- Uninstalling never deletes a file brizna did not create, nor a portable
  `data` folder; silent uninstalling keeps the data.
- CI ran the installer check on the very file attached to the draft release
  (same SHA-256), in a job whose token only reads.
- The zip is as before: `cargo xtask dist --check` passes.
- *Open brizna here*, if it is in: a folder, a folder's background, a drive's
  root, names with spaces and accents.
- Every `mem-bench` scenario within its budget; the first frame as milestone 2
  says.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets
  --all-features -- -D warnings`, `cargo fmt --all --check` and
  `cargo deny check` clean.

winget and signing have their own *Done when*: they come after the release.
