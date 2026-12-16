# Phase 4, milestone 5 — Windows Terminal's ConPTY

[Phase 4](README.md) · Done 2026-12-15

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

2026-12-15: Windows Terminal's ConPTY **1.25.261109001** (NuGet
`Microsoft.Windows.Console.ConPTY`, `.nupkg` SHA-256 `3d77f535…496f09`),
release build of this milestone's branch, Intel UHD (low-power adapter),
Windows 11 build 26300, pwsh 7.6.11, vttest 2.7 (20251205) in WSL Ubuntu
26.04, the benches' window 1400×800 logical.

| Done when | Result |
|---|---|
| With the two files next to `brizna.exe`, `auto` uses them; without them, the inbox ConPTY | **Pass**: `live_bundled_echo` (`brizna-pty`) finds `OpenConsole.exe` as the only console host for `bundled` and `auto`, `conhost.exe` for `inbox`; `"bundled"` with no files, and with a `conpty.dll` that has no `Conpty*` exports (System32's `version.dll` renamed), logs one line and starts pwsh on conhost |
| `cargo xtask fetch-conpty` fetches a pinned, hashed version | **Pass**: downloads, checks the hash, extracts the x64 files and copies them next to `target\{debug,release,profiling}\brizna.exe`; a second run prints *up to date* and copies nothing |
| Idle < 35 MB with the DLL loaded | **Pass**: **9.5 MB** private, as with the inbox ConPTY (9.3–9.5 MB in both); `OpenConsole.exe` 2.2–2.3 MB private against conhost's 1.4 MB |
| The shell integration live tests pass with it | **Pass**: all five `live_` tests (pwsh, oh-my-posh, PowerShell 5.1, WSL bash and zsh with vim and htop) with `BRIZNA_LIVE_CONPTY=bundled` |
| vttest menus 1, 2, 3, 6 and 8 pass with it | **Pass** at 80 columns, after two `brizna-term` fixes (below); the 132-column screens still garble, as with the inbox ConPTY (below) |
| The inbox conhost's quirks rechecked, *Results* says which are gone | **Pass**: all of them are gone (below) |

### What changed in the design

- **Package layout.** The package puts `OpenConsole.exe` under
  `build/native/runtimes/x64/` and its MSBuild targets copy it into an
  `x64\` folder beside `conpty.dll`. `conpty.dll` looks for
  `OpenConsole.exe` beside itself first, then in `<arch>\`, and **falls
  back to the system's conhost without a word** when it finds neither
  (its strings: `OpenConsole.exe`, `arm64`, `\conhost.exe`). So
  `fetch-conpty` puts both files flat next to the exe, `auto` checks both
  before loading the DLL, and the live test and `mem-bench` check which
  host actually runs.
- **Exports.** `dumpbin /exports` on 1.25.261109001 lists 14 names: each of
  `CreatePseudoConsole`, `ResizePseudoConsole`, `ClosePseudoConsole`,
  `ClearPseudoConsole`, `ReleasePseudoConsole` both plain and with the
  `Conpty` prefix, plus `ConptyCreatePseudoConsoleAsUser`,
  `ConptyShowHidePseudoConsole`, `ConptyReparentPseudoConsole` and
  `ConptyPackPseudoConsole`. `brizna-pty` resolves the prefixed create,
  resize and close, with the signatures of the package's `inc/conpty.h`.
- **Width flag.** The bundled ConPTY is created with
  `PSEUDOCONSOLE_GLYPH_WIDTH_WCSWIDTH` (`0x10`, from `conpty.h`): its
  layout per codepoint with wcswidth's widths is the one `brizna-term`
  uses (`grapheme.rs`). The inbox ConPTY gets no flag, as before.
- **A failed create falls back too.** If `ConptyCreatePseudoConsole`
  returns an error, `Pty::spawn` logs it and creates an inbox pseudo console
  on the same pipes.
- **The DLL is loaded once** per process and stays loaded; `Pty` keeps a
  `&'static` table of the create, resize and close entries (the inbox
  ones are small wrappers over the `windows` crate's functions).
  `Pty::conpty()` says which one a pane got.
- **mem-bench.** Every scenario's config now names `[shell] conpty`
  explicitly, because once `fetch-conpty` has run the release build has
  the files beside it and `auto` would pick them. Idle now runs in its own
  `APPDATA` holding only that key (before, it used the user's, whose
  `window.toml` changes with every resize). Every scenario prints its
  console host and fails when it is not the one `--conpty` asked for.
  `--conpty bundled` runs `fetch-conpty` first, also for `--exe`.
- **Downloads use System32's tools** by full path: in Git Bash, `tar`
  is GNU tar, which cannot read the `.nupkg` (a zip). `certutil`'s output
  is localized, so the hash is taken as the line of 64 hex digits.

### The quirks, rechecked

`live_probe` (`brizna-pty`) writes each sequence from a child with VT
processing on and prints what comes out of each ConPTY. OpenConsole 1.25
passes everything through **byte for byte**; conhost re-renders it:

| Sent | Inbox conhost | Bundled OpenConsole |
|---|---|---|
| `CSI 4;58:2:255:0:0 m` | `CSI 4m` (the color dropped) | unchanged |
| `CSI 4;58:2::255:0:0 m` | `CSI 58:2::255:0:0m CSI 4m` | unchanged |
| `CSI 4;58:5:1 m` | `CSI 58:5:1m CSI 4m` | unchanged |
| `CSI 4;58;5;1 m` | `CSI 1m CSI 4m CSI 5m` (bold, underline, blink) | unchanged |
| `CSI 4;58;2;255;0;0 m` | nothing (dim and the rest dropped) | unchanged |
| `OSC 8;id=probe7;https://example.com/ ST` | `id=u-probe7%9282124333340911318` | unchanged |
| `OSC 133;A`, `OSC 133;D;0`, `OSC 7` | unchanged | unchanged |
| `CSI > 1 u`, `CSI < u` (kitty push and pop) | passed, but moved ahead of the text written before them | unchanged, in order |
| `CSI ? 40 h`, `CSI ? 3 h/l` (DECCOLM) | dropped | unchanged |

win32-input-mode still reaches the shell: the `live_` tests type through
it. Two more differences, found by vttest:

- **Replies come from brizna now.** conhost answered DA1, DA3 and
  DECREQTPARM itself; OpenConsole forwards them, so `brizna-term` answers.
  vttest's menu 6 failed DECREQTPARM (*Bad format*) and DA3 (*not
  supported*), and since brizna's DA1 says VT220, vttest's menu 3 became
  its VT220 *Character-Set Tests* submenu, where the British set, G1 with
  SO and the alternate ROM graphics set printed plain ASCII: conhost had
  been translating those, too. Fixed in `brizna-term`: G0–G3
  designations (`ESC ( ) * +` with `B`, `0`, `A`, `1`, `2`), SI/SO, the
  British set, all saved with DECSC as in xterm; DECREQTPARM 0 and 1 with
  xterm's answer; DA3 as `DCS ! | 00000000 ST`. Menu 3's VT100 sets and
  SI/SO tests then match xterm's screen; its VT220 locking-shift test maps
  8-bit bytes into GR and shows `�` (brizna reads UTF-8, as xterm does in
  UTF-8 mode). Menu 6 passes every report; DA1's `52` (OSC 52) is
  *BAD VALUE* to vttest 2.7, which predates it.
- **DEC graphics are drawn by brizna.** conhost turned `` ` `` into ♦
  (U+2666); OpenConsole forwards `ESC ( 0`, and `brizna-term` draws ◆
  (U+25C6), the DEC glyph.

**DECCOLM** now reaches brizna, but `brizna-term` does not implement it
(neither does Alacritty), so vttest's 132-column screens in menus 1, 2
and 8 still garble. Implementing it means resizing the pane from the
terminal: no milestone has it.

vttest was driven headless, as in the
[Phase 1 gate](../phase-1/m11-gate.md#vttest-round): `wsl.exe -e vttest`
through `brizna-pty` into a `Term`, Enter after each screen, every screen
dumped as text and both ConPTYs compared. Menus 1, 2 and 8 give the same
screens on both.

### mem-bench, both ConPTYs

Every scenario ran on each ConPTY. All pass on the bundled one. On the
inbox one, `search`'s *search closed* check failed (+0.28 MB, the known
failure of milestones 2 and 3), and `minimized`'s *private while cloaked
not above visible* failed once by 0.1 MB, then passed in three reruns.

| Scenario | Inbox | Bundled |
|---|---|---|
| Idle | 9.5 MB | 9.5 MB |
| `scrollback` | +9.4 MB | +9.2 MB |
| `tabs` | 0.28 MB per tab, 0.21 MB per pane | 0.28 / 0.21 MB |
| `windows` | 0.43 MB per window | 0.47 MB |
| `fallback` | +0.43 MB | +0.50 MB |
| `blocks` | 52.7 B per block, the leak check +60.6 B | 52.7 B, +52.0 B |
| `search` | 114 / 120 ms | 120 / 72 ms |
| `links` | +10.8 MB | +10.3 MB |
| `history` | 3.2 ms to load, +0.40 MB | 2.3 ms, +0.54 MB |
| `throughput` | **4.3–5.2 MiB/s** (three runs), the longest frame 1.5–11.5 ms | **9.0–13.4 MiB/s** (three runs), 1.9–9.1 ms; pings within a frame |
| `latency`, editor | p99 13.3 ms | p99 13.1 ms |
| `latency`, the shell's echo | p50 13.9 ms, p99 20.1 ms | p50 11.9 ms, p99 24.8 ms |
| `emoji` | +0.28 MB | +0.57 MB |
| Console host | conhost 1.4–1.8 MB private | OpenConsole 2.2–2.6 MB |

Three more bundled `throughput` runs drew no frame during the flood and
answered the pings at ~200 ms, the background tick of an occluded window:
another window covered the bench's. They are left out.

First frames ranged from 110 to 448 ms in this round, on both ConPTYs and
on `main` alike: alternating `main` (`ce9bbc2`) and this branch at idle
gave 298, 268, 223 ms and 448, 211, 290 ms. The machine was busier than in
milestone 2's round, which gave 112–123 ms. The gate measures it again.
