# Phase 5, milestone 7 — winget

[Phase 5](README.md) · Proposed 2026-12-21

## Goal

`winget install zgarciaa.brizna` and `winget upgrade` work. Done when: the
manifest of 0.2.0 is merged in
[microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs); installing,
listing and uninstalling with it work on a real machine; and
`CONTRIBUTING.md` has the steps for the next version. It starts once 0.2.0 is
published, because the manifest needs the final URL and its SHA-256.

## Design

- Three YAML files (version, installer, `en-US` locale), written by hand from
  the published release: no new tool. The parts that matter:

  | Field | Value |
  |---|---|
  | `PackageIdentifier` | `zgarciaa.brizna`, for good: another name would be another package |
  | `InstallerType`, `Scope` | `inno`, `user` |
  | `InstallerUrl` | the setup file of the `v0.2.0` release, never `latest` |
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

## Tests

- `winget validate --manifest <folder>`.
- On the second account, after the merge: install, `winget list`, upgrade with
  brizna open and closed, uninstall. The upgrade needs a later version, so its
  result may have to wait for one.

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
