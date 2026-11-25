# Phase 3, milestone 4 — Shell integration

[Phase 3](README.md) · Proposed

## Goal

Injected shell integration for pwsh 7, Windows PowerShell 5.1, and bash
and zsh in WSL, so every prompt emits the marks of
[milestone 3](m03-semantic-prompts.md) without the user editing their
profile. Done when: the checklist below passes on the four shells; a user
profile and `~/.bashrc` / `~/.zshrc` still load; turning
`[shell] integration` off spawns the shell exactly as today; new tabs and
splits start in the focused pane's cwd; idle unchanged.

## Design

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

_Pending._
