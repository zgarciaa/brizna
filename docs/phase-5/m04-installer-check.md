# Phase 5, milestone 4 — Installer check and release

[Phase 5](README.md) · Done 2026-12-22

## Goal

CI has installed, updated and uninstalled the installer before any user
downloads it, and the check cannot harm the machine of whoever runs it at
home. Done when: a dry run of the release workflow tests the setup file it
built and leaves it as an artifact; the draft release needs that job and
carries the same file, by SHA-256; the build and check jobs only have a read
token; and run on a developer's machine, the check touches nothing that
belongs to a real brizna.

## Design

### Two ways to run it

`cargo xtask installer-check` runs the same steps with two sets of names:

| | On a developer's machine (the default) | In CI (`--published <setup.exe>`) |
|---|---|---|
| Installer | a test variant, built from the same script with one define | the file to be published |
| `AppId`, uninstall entry, Start menu | `zgarciaa.brizna.test`, *brizna (installer test)* | the real ones |
| Program folder | `target\installer-check\…` | the default one, then another |
| Data folders | `brizna-installer-test` under `%APPDATA%` and `%LOCALAPPDATA%` | the real ones, with files the check writes |

Neither starts `brizna.exe`, which would write to the real data folders.

`--published` refuses to start unless two locks open:

1. `GITHUB_ACTIONS` is `true` and
   [`RUNNER_ENVIRONMENT`](https://docs.github.com/en/actions/reference/workflows-and-actions/variables)
   is `github-hosted`: a machine that is thrown away afterwards.
2. There is no trace of brizna: no uninstall entry, data folder, program
   folder or Explorer entry. Someone who sets the variables by hand on a
   machine that has brizna still gets nothing but an error.

### Steps

Each one checks the files, the registry entry and the exit code:

1. **Install**, silent: every file has the hash of the staged one; the
   uninstall entry is under `HKCU` with the right version, and there is none
   under `HKLM`.
2. **Update** from an older version, in a folder that is not the default one:
   the folder stays, the files are the new ones, and the data files are the
   same byte for byte. For 0.2.0 the older version is the same staging built as
   0.1.99. From 0.3.0 on it is the last published installer, pinned by its
   SHA-256.
3. **Update and uninstall with brizna in use**, silent: the check keeps the
   installed `conpty.dll` loaded, which holds it as a running brizna would.
   Both must fail (the installer with 7), change no file, and leave the process
   that holds it running. With a copy in another folder in use, both must work.
4. **Folders that are refused**: each data folder, and one with a `portable`
   file.
5. **Uninstall**, silent: the program, the shortcut and the entry are gone. The
   data, an unknown file in the program's folder and a `data` folder there are
   still in place.
6. **Uninstall answering *Yes***: the check presses the button of the question
   with a window message. brizna's files are gone; an unknown file next to
   them, and its folder, are not. No runner has lacked a desktop for this so
   far, so there is no way to skip it: without one, the check fails.

### The workflow

```
build (contents: read)            dist: zip, setup, .sha256, notes; the 0.1.99 setup
  └─ installer (contents: read)   downloads the artifact, checks its hashes, --published
       └─ draft (contents: write) the same artifact: zip, setup, .sha256; no code of the repo
```

- One artifact goes through the three jobs and `draft` compares the hashes
  again, so what was tested is what is published. The 0.1.99 setup travels in
  an artifact of its own that `draft` never downloads.
- `build` and `installer` hold no token that can write and no secret.
  `fetch-inno` runs in `build`.
- The dry run also starts on pull requests that touch `installer/`, the
  `xtask` files of this phase, and `crates/config/src/lib.rs` or
  `crates/app/src/shell.rs`, where the list of data files lives.
- `docs/repo-settings.md` describes the new job. The checks that `main`
  requires do not change.

## Tests

- Unit: the two locks of `--published`, each closed on its own; the test
  variant shares no name with the real one.
- The check fails when it should: once with an installer that has
  `CloseApplications=yes` and no check of the files, once with one that deletes
  the data when silent. Both runs go to *Results*.
- A dry run by pull request, and one by `workflow_dispatch`.

## Results

2026-12-22. Locally, Windows 11 build 26300; in CI, `windows-latest`.

| | Result |
|---|---|
| The test variant, on the owner's machine | **Pass**, 32 s. The brizna put there by hand did not change |
| Dry run by `workflow_dispatch` ([run](https://github.com/zgarciaa/brizna/actions/runs/51112285053)) | **Pass**: the six steps on the real installer; the hash that `installer` tested is the one `build` printed |
| Dry run by pull request ([run](https://github.com/zgarciaa/brizna/actions/runs/51112292254)) | **Pass**, the same |
| An installer with `CloseApplications=yes` and no check of the files | **The check fails**, at step 3: with `/FORCECLOSEAPPLICATIONS` it closed what was using brizna, and the uninstaller ran |
| An installer that deletes the data when silent | **The check fails**, at step 5 and nowhere else: the data is not the same |
| `--published` on a developer's machine | **Refused**, without the variables and, with them set by hand, because of the brizna it finds |

- A runner's desktop is enough for step 6.
- The older installer has the same files as the new one, so the check changes
  the installed ones before each update: a file that is not replaced shows.
- The uninstaller that once could not remove everything
  ([milestone 3](m03-installer.md#results)) did not do it again. The check
  keeps the log of each run, and CI uploads them when it fails.

Not run yet: `draft`, with its comparison of hashes, which only a pushed tag
starts. The first one is 0.2.0's.

## Checked and assumed

- Checked: the [exit codes](https://jrsoftware.org/ishelp/topic_setupexitcodes.htm)
  and the [silent switches](https://jrsoftware.org/ishelp/topic_setupcmdline.htm);
  that a loaded DLL is held as a running exe is (tried); that
  `RUNNER_ENVIRONMENT` tells hosted runners apart.
- **What CI does not prove.** Hosted runners
  [work as an administrator with UAC off](https://docs.github.com/en/actions/reference/runners/github-hosted-runners),
  and Inno Setup [marks the uninstaller as needing one](https://jrsoftware.org/ishelp/topic_admininstallmode.htm)
  when a per-user install runs with those rights. Most people run without
  them, so the gate tests a standard account by hand.
- Assumed then, and so it was: that a runner's desktop is enough for step 6;
  that nothing in the image leaves a folder named `brizna`.
