# Phase 4, milestone 5 — Windows Terminal's ConPTY

[Phase 4](README.md) · Proposed

## Goal

Windows Terminal's own ConPTY (`conpty.dll` + `OpenConsole.exe`, MIT) as
an option next to the one inbox in Windows, so brizna gets a newer console
host than the one the installed Windows ships. Done when: with the two
files next to `brizna.exe`, `[shell] conpty = "auto"` uses them and falls
back to the inbox ConPTY without them; `cargo xtask fetch-conpty` fetches
a pinned, hashed version; idle stays < 35 MB with the DLL loaded; the
shell integration live tests and vttest menus 1, 2, 3, 6 and 8 pass with
it; the inbox conhost's known quirks are rechecked there and *Results*
says which ones are gone.

## Design

- Loading (`brizna-pty`): `LoadLibraryExW("conpty.dll",
  LOAD_LIBRARY_SEARCH_APPLICATION_DIR)`, so the DLL is only ever taken
  from the exe's folder, never from the current directory or the PATH.
  Its `Conpty*` exports (create, resize, close; the exact names and
  signatures checked with `dumpbin /exports` on the pinned version) are
  resolved once with `GetProcAddress` into a small table of function
  pointers; the inbox `CreatePseudoConsole` family stays the other entry
  of the same table, so the rest of `brizna-pty` does not change.
  `conpty.dll` starts `OpenConsole.exe` from its own folder.
- Config: `[shell] conpty = "auto" | "inbox" | "bundled"`, default
  `"auto"` (the bundled one when both files are next to the exe, else the
  inbox one). `"bundled"` without the files, or a DLL that fails to load
  or lacks an export, logs one line and uses the inbox ConPTY: a terminal
  that cannot start a shell is worse than an old console host. A change
  applies to new tabs, not to running ones.
- `cargo xtask fetch-conpty`:
  - The package version and the SHA-256 of its `.nupkg` are constants in
    the xtask; updating them is a reviewed commit.
  - `curl.exe -fL` (in Windows 10 1803+) downloads
    `https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/<version>`
    into `target\conpty\`, `certutil -hashfile <file> SHA256` checks it
    (a mismatch deletes the file and fails), `tar.exe -xf` (also inbox)
    extracts the x64 `conpty.dll` and `OpenConsole.exe` to
    `target\conpty\<version>\`, and it copies both next to
    `target\debug\brizna.exe` and `target\release\brizna.exe` when those
    exist. No new dependency and nothing binary in the repo.
  - A second run with the files present and hashed does nothing.
- `mem-bench --conpty bundled` ([milestone 2](m02-measurement.md)) runs
  `fetch-conpty` first. Reported: brizna's private bytes with the DLL
  mapped (its code pages are image-backed, not private; its data is
  counted), and `OpenConsole.exe`'s private bytes against conhost's.
- Rechecked with the bundled ConPTY, each with a probe through
  `brizna-pty` like the ones that found them:
  - SGR 58 (underline color): the inbox conhost drops `58:2:r:g:b` and
    splits the semicolon forms ([Phase 2, milestone 5](../phase-2/m05-glyphs.md#results)).
  - OSC 8: the inbox conhost rewrites the `id` parameter
    ([Phase 3, milestone 2](../phase-3/m02-measurement.md#results)).
  - DECCOLM: the inbox conhost ignores it, so vttest's 132-column screens
    fail ([Phase 1 gate](../phase-1/m11-gate.md#vttest-round)).
  - OSC 133, OSC 7 and the kitty keyboard protocol bytes still pass
    through untouched, and win32-input-mode still reaches the shell.
- Licensing: Windows Terminal is MIT; its license text goes with the two
  files wherever they are distributed ([milestone 8](m08-portable.md)).

## Results

_Pending._
