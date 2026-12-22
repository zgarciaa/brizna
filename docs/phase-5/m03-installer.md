# Phase 5, milestone 3 — Installer

[Phase 5](README.md) · Proposed 2026-12-21

## Goal

One file that installs brizna for the current user, updates it and leaves an
uninstaller in Windows' Settings. Done when: `cargo xtask dist` also produces
`target\dist\brizna-<version>-x86_64-setup.exe` and its `.sha256`; installing
asks for no administrator; an update keeps the data and the folder; an open
brizna is never closed; the uninstaller asks before deleting any data, and
keeps it in silent mode; the zip has the same files as before.

## First: the compiler without installing it

The question to settle before writing the script is how to get `ISCC.exe`,
Inno Setup's command-line compiler. It ships inside Inno Setup's own
installer, and the documentation read for this has no page about getting it
out. Its source has a way: [`setup.iss`](https://github.com/jrsoftware/issrc/blob/is-7_1_1/setup.iss)
and [`isportable.iss`](https://github.com/jrsoftware/issrc/blob/is-7_1_1/isportable.iss)
of 7.1.1 define `/PORTABLE=1`, a mode that the installer lists in its `/HELP`
and that creates no uninstall entry, no icons and no file association.

`cargo xtask fetch-inno`, like [`fetch-conpty`](../phase-4/m05-openconsole.md):

- Version and SHA-256 are constants in the xtask. For
  `innosetup-7.1.1-x64.exe`, GitHub gives this hash in the
  [`is-7_1_1` release](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1):
  `8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0`.
- System32's `curl.exe` downloads it, `certutil` checks it, and a mismatch
  deletes the file and fails.
- It runs with `/PORTABLE=1 /CURRENTUSER /VERYSILENT /SUPPRESSMSGBOXES
  /NORESTART /DIR=<root>\target\inno\7.1.1`. Later calls find `ISCC.exe` there
  and do nothing.

This does run a downloaded program. The first task of the milestone is to run
it once on a CI runner and compare the user's `Uninstall` keys, Start menu and
profile folders before and after. If it leaves anything outside its folder:

- **Alternative:** the NuGet package
  [`Tools.InnoSetup` 7.1.1](https://www.nuget.org/packages/Tools.InnoSetup/7.1.1),
  which `tar.exe` unpacks without running anything, as with the ConPTY. It is
  unofficial, so it comes second.
- Not an option: the Inno Setup on GitHub's
  [Windows runner](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-Readme.md)
  (6.7.1). Its version changes with the image.

## Design

### Where things go

| What | Where |
|---|---|
| The program | `{autopf}\brizna`, which for one user is normally `%LOCALAPPDATA%\Programs\brizna`; the wizard lets the user change it |
| The data | where it is today: `%APPDATA%\brizna` and `%LOCALAPPDATA%\brizna` |
| Shortcuts | the user's Start menu; the desktop if its box is ticked (it starts unticked) |
| The uninstaller | the program's folder, with an entry under `HKCU`'s `Uninstall` key |

- `installer\brizna.iss`, checked in. The xtask passes it the version and the
  staging folder. It installs `brizna.exe`, `conpty.dll`, `OpenConsole.exe`,
  the two licenses and `THIRD-PARTY.md`: the zip's files but `README.txt`,
  which explains the zip.
- `PrivilegesRequired=lowest` with no override, so there is no "for all users"
  option. `MinVersion=10.0.17763`, x64 Windows only.
- `AppId=zgarciaa.brizna`, never to change: an update finds the previous
  installation [by it](https://jrsoftware.org/ishelp/topic_setup_appid.htm),
  and so will winget.
- The wizard is short: folder, the optional boxes, install, *Launch brizna*. An
  update [does not ask for the folder again](https://jrsoftware.org/ishelp/topic_setup_disabledirpage.htm).
- **A folder that is not for the program is refused**, also when it comes from
  `/DIR`: the two data folders or anything inside them, and a folder with a
  `portable` file and no installed brizna, which is someone's portable copy.
- Every install replaces every file, whatever its version (`ignoreversion`), so
  an older installer run on purpose gives a consistent older brizna. A file
  that a release stops shipping is deleted by name.

### An open brizna is never closed

By default Inno Setup [closes the programs that use its files](https://jrsoftware.org/ishelp/topic_setup_closeapplications.htm)
through the Restart Manager, without asking when silent. In a terminal that
kills whatever is running. So:

- `CloseApplications=no`. Setup does not use the Restart Manager unless whoever
  runs it writes `/CLOSEAPPLICATIONS`, and the check below runs first even
  then.
- **The check is on the files, not on a mutex.** Before it copies anything
  (`PrepareToInstall`) and before it removes anything (`InitializeUninstall`),
  the script opens the `brizna.exe`, `conpty.dll` and `OpenConsole.exe` of its
  own folder for writing. Windows refuses while a process has them loaded.
- Interactive: *brizna is open. Close its windows when you are done with what
  is running in them, then choose Retry. Cancel leaves brizna as it is.*
- Silent with `/SUPPRESSMSGBOXES`, as winget does: it takes Cancel, changes
  nothing and ends with an error, [exit code 7](https://jrsoftware.org/ishelp/topic_setupexitcodes.htm)
  for the installer.
- An antivirus can hold a file for a moment: the check insists for two seconds
  before it says that brizna is open.

Why not [`AppMutex`](https://jrsoftware.org/ishelp/topic_setup_appmutex.htm),
the usual way:

| | Files in use | `AppMutex` |
|---|---|---|
| Changes in `brizna.exe` | none | creates a mutex, and has to know whether it is the installed copy |
| Portable copies and development builds | cannot block: they are other files | block, unless brizna tells them apart |
| An `OpenConsole.exe` left behind by a crash | seen | not seen: the copy fails halfway |
| Silent exit code | 7, "cannot proceed" | 1, any failure to start |
| In the script | a function and its two messages | one line, and the message comes at the start |

Either way, a brizna opened in the instant after the check makes the copy
fail. Setup then offers to retry, or gives up when silent, which can leave
files of two versions together. Running the installer again fixes it.

### Uninstalling

- It removes what it installed, its shortcuts and its registry keys. The
  folder goes only if it is empty.
- Interactive only, one question at the end, with *No* as the default: *Delete
  your brizna settings and command history too? Copies of brizna that are not
  portable use them as well.* Silent uninstalling never asks and never deletes.
- *Yes* deletes by name: `config.toml` and `window.toml`; `history`; the seven
  scripts of `shell\`; and the `history.*.tmp` and `shell\*.tmp` that an
  interrupted write leaves. Then each folder, only if it is empty. Anything
  else a user put there stays. A data folder that is really a link to another
  place is left alone.
- An installed brizna that someone made portable keeps its `portable` file and
  its `data` folder, and the question is not asked: the data in the profile is
  not this copy's.
- The list of files lives in the script and in Rust (`DataFile`, `FILES` in
  `shell.rs`). A test compares them, so a new file cannot be forgotten.

### Docs

`README.md`: the installer first, the zip as *Portable*, how to update and
uninstall, SmartScreen, and the Smart App Control note of
[milestone 8](m08-signing.md#what-unsigned-means-for-a-user). `CONTRIBUTING.md`
and `CLAUDE.md` get `fetch-inno`; `THIRD-PARTY.md` gets Inno Setup's license.

## Tests

- Unit, in `xtask`: the script's `AppId`, `CloseApplications` and
  `PrivilegesRequired`; its list of data files against brizna's.
- `dist` fails if the files staged for the installer and for the zip differ in
  anything but `README.txt`.
- Install, update and uninstall for real:
  [milestone 4](m04-installer-check.md).
- By hand: the wizard at 100 and 150 %, light and dark.

## Checked and assumed

Checked on 2026-12-21, in the linked documentation unless it says otherwise:

- `/PORTABLE=1`, by reading 7.1.1's source. It was not run.
- `/CLOSEAPPLICATIONS` wins over `CloseApplications=no`: `Setup.MainFunc.pas`
  of 7.1.1. A silent run stopped by `PrepareToInstall` exits with 7:
  `Setup.WizardForm.pas`.
- Opening a running exe, or a loaded DLL, for writing fails with error 32, and
  works for a copy of it in another folder: tried with a small program.
- The NuGet package has an `ISCC.exe` with a valid signature by Pyrsys B.V. It
  is still to be compared with the official file.

Assumed, to be checked in the milestone:

- That the script can catch the error of a file in use when it opens it with
  Inno Setup's `TFileStream`.
- That Setup's `{userappdata}` and `{localappdata}` are the folders in the
  `APPDATA` and `LOCALAPPDATA` variables brizna reads. A user can change those.
