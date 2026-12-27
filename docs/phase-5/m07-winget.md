# Phase 5, milestone 7 — winget

[Phase 5](README.md) · Proposed 2026-12-21 · Manifest written and tried
2026-12-25; sending it [waits for 0.2.1](#left-for-the-owner)

## Goal

`winget install zgarciaa.brizna` and `winget upgrade` work. Done when: the
manifest of 0.2.1 is merged in
[microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs); installing,
listing and uninstalling with it work on a real machine; and
`CONTRIBUTING.md` has the steps for the next version. It starts once 0.2.1 is
published, because the manifest needs the final URL and its SHA-256.

## Design

- Three YAML files (version, installer, `en-US` locale), written by hand from
  the published release: no new tool. The parts that matter:

  | Field | Value |
  |---|---|
  | `PackageIdentifier` | `zgarciaa.brizna`, for good: another name would be another package |
  | `InstallerType`, `Scope` | `inno`, `user` |
  | `InstallerUrl` | the setup file of the `v0.2.1` release, never `latest` |
  | `ProductCode` | `zgarciaa.brizna_is1`, the name Inno Setup [gives the uninstall key](https://jrsoftware.org/ishelp/topic_setup_appid.htm) |
  | `MinimumOSVersion` | `10.0.17763.0` |
  | `ExpectedReturnCodes` | `7` → `packageInUseByApplication` |

- winget runs Inno Setup installers with `/SUPPRESSMSGBOXES`, silent or with a
  progress bar
  ([its source](https://github.com/microsoft/winget-cli/blob/master/src/AppInstallerCommonCore/Manifest/ManifestCommon.cpp)).
  So an update with brizna open fails without touching it, and the return code
  above lets winget say why.
- **The case people will hit:** `winget upgrade` typed inside brizna. It cannot
  update the terminal it runs in. The README says to use another one, or the
  installer.
- `winget validate` on the files, then a pull request from the owner's account.
  Microsoft's checks install and uninstall the package and scan it.
- Later versions: a step after publishing a release, by hand. Automating it
  needs a token that can write to a fork; not worth it at this pace.

- The files are in [`installer/winget/`](../../installer/winget/), so the next
  version starts from them.

## Tests

- `winget validate --manifest <folder>`.
- On the second account, after the merge: install, `winget list`, upgrade with
  brizna open and closed, uninstall. The upgrade needs a later version, so its
  result may have to wait for one.

## Results

2026-12-25, with the setup file of the draft release (SHA-256 `2ddc9eab…`).
`winget validate` passes with winget 1.30. The rest ran on a hosted runner
([run](https://github.com/zgarciaa/brizna/actions/runs/51746632785)), with
winget 1.11 and a copy of the manifest that downloads from the runner itself,
because a draft has no public URL. The older version is the same staging built
as 0.1.99.

| | Result |
|---|---|
| `winget install` of 0.1.99, then `winget list` | **Pass**: listed with its version |
| `winget upgrade` with brizna open | **Pass**: refused (`0x8A150111`), *Files modified by the installer are currently in use by a different application*. brizna stays open and on 0.1.99 |
| `winget upgrade` with it closed | **Pass**: 0.2.0, and `config.toml` is the same |
| `winget uninstall`, by manifest and by `ProductCode` | **Pass**: the program is gone, the settings stay |
| `winget install --silent` | **Pass** |

- **SmartScreen stops a local manifest.** The first try waited for its dialog
  until it was cancelled. For a manifest that does not come from a trusted
  source, winget leaves the file marked as downloaded from the internet; from
  its own source it marks it as trusted
  ([its code](https://github.com/microsoft/winget-cli/blob/master/src/AppInstallerCLICore/Workflows/DownloadFlow.cpp)).
  The runs of the table have the runner's address as a trusted site, for that
  same mark. So `winget install zgarciaa.brizna` should not show the warning,
  which is not seen yet, and `winget install --manifest` does.
- winget 1.11 warns that the `$schema` line of the three files does not match
  its pattern; 1.30 does not. Packages already in the repository have the same
  line.
- Code 7 is also the one for a folder that Setup refuses, so winget says *in
  use* there too. Only `--location` can lead to it.

2026-12-27: the manifest points to 0.2.1, which
[replaces 0.2.0](m06-gate.md#021-replaces-020). `winget validate` passes; the
runs of the table were not repeated, since only the version, the URLs and the
hash changed.

### Left for the owner

1. Publish the 0.2.1 draft. Its installer's URL and SHA-256 are already in the
   manifest: if the file changes, so must they.
2. Send the pull request to `microsoft/winget-pkgs`, with the steps in
   [CONTRIBUTING.md](../../CONTRIBUTING.md#winget), and accept Microsoft's
   contributor agreement there.
3. Once it is merged: install, list and uninstall from winget on a real
   machine, and add winget to the README's *Install*, with the note about
   `winget upgrade` typed inside brizna.

## Checked and assumed

- Checked in [the repository's rules](https://learn.microsoft.com/en-us/windows/package-manager/package/repository):
  a package must install without questions, for administrators and for
  standard users, from the publisher's own site. The
  [schema](https://github.com/microsoft/winget-pkgs/blob/master/doc/manifest/schema/1.10.0/installer.md)
  has those fields.
- The rules read do not ask for a signature. That an unsigned installer of a
  new project passes the scans is not certain.
- Risk: the same page has a label for packages that do not clean up when
  uninstalled. Keeping the user's data is on purpose, and the pull request
  would say so.
- Assumed: that Microsoft's contributor agreement is the only paperwork.
