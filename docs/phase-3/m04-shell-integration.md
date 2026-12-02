# Phase 3, milestone 4 — Shell integration

[Phase 3](README.md) · Done 2026-11-30

## Goal

Injected shell integration for pwsh 7, Windows PowerShell 5.1, and bash
and zsh in WSL, so every prompt emits the marks of
[milestone 3](m03-semantic-prompts.md) without the user editing their
profile. Done when: the checklist below passes on the four shells; a user
profile and `~/.bashrc` / `~/.zshrc` still load; turning
`[shell] integration` off spawns the shell exactly as today; new tabs and
splits start in the focused pane's cwd; idle unchanged.

## Design

Changed from the proposal while building it:

- **A is printed once per prompt, not from the prompt text.** readline and
  zle print PS1 again when they redraw the line (a completion list, a
  bracketed paste), and PSReadLine writes the prompt text again on some
  redraws. An `A` inside the text would make each redraw look like a new
  prompt (`Term::prompt_count`, which the editor of
  [milestone 7](m07-input-editor.md) uses to step back in after a
  handover). So `A` (and `D`) is printed by `PROMPT_COMMAND` in bash, the
  last `precmd` hook in zsh and `[Console]::Write` inside the wrapped
  `prompt` in PowerShell; only `B` stays at the end of PS1 or the returned
  prompt text. Found by the live bash test: a multi-line bracketed paste
  redrew the prompt before the command ran.
- **C comes from `PSConsoleHostReadLine`, not from an Enter handler.** The
  host calls that function for every command line; brizna wraps
  PSReadLine's (loaded first if `-Command` ran before the host loaded it)
  or defines one on `$Host.UI.ReadLine()` without PSReadLine. It works
  whatever Enter is bound to, and `C` lands at the start of the output.
- **D only when a command line was read.** An empty line or Ctrl+C at the
  prompt prints a new prompt with no `C` and no `D`; the next `A` replaces
  the open block (milestone 3). bash learns that a line was read from PS0,
  whose expansion sets a variable through the arithmetic in an empty
  substring's length (`${__brizna_none:0:$((__brizna_ran=1, 0))}`), so no
  DEBUG trap is needed.
- **bash reads a login shell's files itself.** WSL starts the login shell,
  and `--rcfile` cannot be combined with `--login`, so `brizna.bash`
  sources `/etc/profile` and the first of `~/.bash_profile`,
  `~/.bash_login`, `~/.profile` (`brizna.sh` sets `BRIZNA_LOGIN`).
- **zsh has four files, not one.** `zsh/.zshenv`, `.zprofile`, `.zshrc` and
  `.zlogin` each source the user's file of the same name with ZDOTDIR set
  back to theirs (a ZDOTDIR their `.zshenv` sets is kept), then point it
  back to brizna's directory so zsh returns for the next one. The hooks go
  in after the user's `.zshrc`; the last file puts the user's ZDOTDIR back.
- **Prompts with marks of their own are told by their text.** No guard
  variable is reliable across oh-my-posh and starship versions: if the
  prompt text (pwsh) or PS1 (bash, zsh) already holds `133;A`, brizna adds
  none of its marks to it (no `D`, `A`, `B` or, in pwsh and zsh, `C`).
- **The WSL entry** is `-e sh -c 'exec sh "$BRIZNA_SHELL_DIR/brizna.sh"'`:
  `-e` runs no shell that would expand the variable, so `sh -c` does.
- **`brizna-pty` passes an environment** (`PtyConfig::env`): this
  process's variables with the overrides, sorted by name, in a
  `CREATE_UNICODE_ENVIRONMENT` block. Only set when there are overrides.
- **`[shell] integration` reloads live** for the panes opened afterwards;
  the other `[shell]` keys still need a restart.

As proposed:

- Scripts in `assets/shell/` (`brizna.ps1`, `brizna.bash`, `brizna.zsh`,
  plus `zsh/.zshenv` for the `ZDOTDIR` trick), embedded with
  `include_str!` in `brizna-app` (a few KB of image pages, not private).
  On spawn they are written to `%LOCALAPPDATA%\brizna\shell\` only when
  missing or different (compared by length and content), so a running
  shell never sees a half-written file: write to a temporary name, then
  rename.
- Which shell is which comes from the program's file stem, as
  `shell_candidates` already computes (`crates/app/src/session.rs`):
  - `pwsh`, `powershell`: the args become
    `-NoLogo -NoExit -Command ". '<path>\brizna.ps1'"` (the user's own args
    first; a `-Command`, `-File` or `-c` in them disables injection: the
    user asked for something else). The script runs after the profile,
    wraps the existing `prompt` function (emits `OSC 133;D;<exit>` for the
    previous command, `OSC 133;A`, the original prompt, `OSC 9;9` with the
    cwd, `OSC 133;B`), and wraps PSReadLine's `AcceptLine` key handler (and
    `PSConsoleHostReadLine` when PSReadLine is absent) to emit
    `OSC 133;C`. The exit code is `$LASTEXITCODE` when the last command was
    native, otherwise `0` / `1` from `$?`.
  - `wsl`: the script path is passed in an environment variable
    `BRIZNA_SHELL_DIR` listed in `WSLENV` with the `/p` flag, so WSL
    translates it to `/mnt/c/...`. bash gets
    `-e bash --rcfile "$BRIZNA_SHELL_DIR/brizna.bash" -i`: that rcfile
    sources `~/.bashrc` first, then hooks `PROMPT_COMMAND` (D, OSC 7, A)
    and `PS1`'s end (B) and uses `PS0` (C). zsh gets `ZDOTDIR` pointed at
    `$BRIZNA_SHELL_DIR/zsh`, whose `.zshenv` restores the user's `ZDOTDIR`,
    sources their files and adds `precmd` / `preexec` hooks. Which login
    shell WSL runs is not known in advance: the injection is a wrapper
    `brizna.sh` run with `-e sh` that `exec`s the user's `$SHELL` with the
    right arguments, or the shell plainly when it is neither bash nor zsh.
    A `wsl` command line that already names a program (`-e`, `--exec`, or
    a trailing command) disables injection.
  - Anything else (cmd, nu, a custom program): no injection; blocks only
    appear if the shell emits OSC 133 itself.
- Prompts that already emit OSC 133 (oh-my-posh, starship with its shell
  integration) keep working: the scripts check for a guard variable those
  set and skip their own `prompt` wrap, keeping only what is missing.
- Config: `[shell] integration = true` (default). It is read at spawn; a
  hot reload affects new panes only.
- cwd: the focused pane's `Term::cwd()` is the `cwd` of a new tab, split or
  window when it is a Windows path; a POSIX cwd from WSL goes to the new
  `wsl` shell as `--cd <path>`. The tab title falls back to the cwd's last
  part when the shell sets no title (pwsh sets its own).
- Checklist (by hand, recorded in *Results*): for each of the four shells,
  a successful and a failing command (exit code on the card), `cd` shown in
  a new tab's start directory, Ctrl+C at an empty prompt, a multi-line
  command, a prompt redrawn on resize (one block, not two), a nested shell
  (`pwsh` inside `pwsh`: the inner shell has no integration unless its own
  profile adds it; its output belongs to the outer block), `exit`.
- Memory: nothing in brizna beyond writing the files once; the scripts run
  in the shell's process.

## Results

2026-11-30: pwsh 7.6, Windows PowerShell 5.1, Ubuntu on WSL 2 with bash
5.3 and the user's real profile. zsh is not installed in the distro, so
its files are written but not run.

The checklist runs as `#[ignore]` tests that start each shell through
ConPTY with the injection and parse its output with a `Term`
(`cargo test -p brizna-app -- --ignored live_`, in `shell.rs`):

| Check | pwsh 7 | PowerShell 5.1 | bash (WSL) | zsh |
|---|---|---|---|---|
| A successful and a failing command, exit code on the block | **Pass** (`cmd /c exit 3` → 3, a missing path → 1, `Write-Output` → 0) | **Pass** | **Pass** (`false` → 1, `(exit 7)` → 7, `true` → 0) | not run |
| `cd` reported as the cwd | **Pass** (`C:\Windows`, OSC 9;9) | **Pass** | **Pass** (`/tmp`, OSC 7, POSIX) | not run |
| Empty line and Ctrl+C at the prompt: a new prompt, no block | **Pass** | **Pass** | **Pass** | not run |
| A multi-line command is one block | **Pass** (milestone 7's Shift+Enter) | **Pass** | **Pass** (`for … do … done`, and a bracketed paste) | not run |
| Tab handover completes in the shell's own line | **Pass** | **Pass** | **Pass** | not run |
| A prompt with its own OSC 133 marks keeps them, each mark once | **Pass** | **Pass** | not run | not run |
| The user's profile still loads | **Pass** (with `-NoLogo`, no `-NoProfile`) | **Pass** | **Pass** (the real `~/.bashrc`) | not run |
| `exit` | **Pass** | **Pass** | **Pass** | not run |

Not run live: a prompt redrawn on resize, a nested shell, a TUI app in a
live session (the dock's side is unit-tested in milestone 7), new tabs and
splits in the cwd by hand (`App::start_dir` → `shell::launch`, whose
`--cd` and `cwd` choice is unit-tested), oh-my-posh or starship installed
for real.

Unit tests (`shell.rs`, `brizna-pty`, `brizna-config`, `brizna-term`): the
PowerShell args (the user's first, `-NoLogo` once, the path quoted, every
`-Command` / `-File` / `-EncodedCommand` prefix refusing the injection), the
WSL args and `WSLENV` (options with values skipped, `-e`, `--exec`, `--`, a
trailing command and management commands refusing it), the start
directory (`cwd` for a Windows path, `--cd` for a POSIX one with `wsl`
unless the args choose one), the scripts written once and rewritten when
stale with no temporary file left and LF line ends, the environment block
(one entry per name whatever its case, sorted), `[shell] integration` and
`[editor] enabled`, and `Term::prompt_count`, `view_row` and
`screen_line` (byte-level).

| Done when | Result |
|---|---|
| The checklist passes on the four shells | **Pass on three** (above); zsh not run |
| A user profile and `~/.bashrc` still load | **Pass** |
| `integration = false` spawns the shell exactly as today | **Pass**: `shell::launch` returns the configured args and no environment (unit test) |
| New tabs and splits start in the focused pane's cwd | Implemented, unit-tested in parts, not checked by hand |
| Idle unchanged | **Pass**: **9.5 MB** with pwsh and the integration (9.3 MB at milestone 3); first frame 136 ms |

PSReadLine takes Ctrl+C as a key only as win32-input-mode records, which
is what brizna sends; a bare `^C` byte, or Ctrl+C before PSReadLine is
reading, becomes a console signal and nothing shows. The live test waits
300 ms at each new prompt for that reason.

The user's WSL `~/.bashrc` takes about 70 s to start an interactive shell,
in brizna or anywhere: it runs `source <(ng completion script)` twice, and
the Angular CLI takes 30 s each time when interactive. Nothing in brizna's
script adds to it measurably.

## Later changes

2026-12-02: **every shell gets `COLORTERM=truecolor`**, injected or not,
and wsl through `WSLENV` (with `BRIZNA_SHELL_DIR/p` when injected; a name
the inherited `WSLENV` already has is not added twice). Without it Claude
Code fell back to the 256-color palette: its diff lines came out as
palette 22 / 28 / 52 (`#005f00`, `#008700`, `#5f0000`) instead of its
24-bit `rgb(2,40,0)`, `rgb(4,71,0)` and `rgb(61,1,0)`, the colors Warp
(which sets the variable) shows. The live tests check it in pwsh,
PowerShell 5.1 and WSL bash.
