# Phase 6, milestone 4 — Shells

[Phase 6](README.md) · Proposed 2026-12-27 · For 0.3.0

## Goal

A tab with any shell of the machine, from the palette, without touching the
config. Done when: PowerShell 7, Windows PowerShell, cmd and each WSL
distribution open from it, each with its integration (cmd has none); a split
repeats the shell of its pane; the palette's budget holds with 20 shells.

## Design

### Finding them

When the palette opens, and only then ([decision 2](README.md#decisions)):

| Shell | Where | Name |
|---|---|---|
| PowerShell 7 | `pwsh.exe` on the PATH | PowerShell |
| Windows PowerShell, cmd | the system folder | Windows PowerShell, Command Prompt |
| WSL | `DistributionName` of each key under `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss` | the distribution's |

A distribution runs as `wsl.exe -d <name>`. Asking `wsl.exe` for the list would
start a process, and the palette would wait for it. Those of Docker Desktop
(`docker-desktop`, `docker-desktop-data`) are left out: they are not for working
in.

### Adding others

```toml
[[shells]]
name = "Work"
program = "wsl.exe"
args = ["-d", "Ubuntu", "--cd", "~/work"]
cwd = 'C:\src'        # optional
```

`name` and `program` are required. An entry with the name of a found shell takes
its place. It applies live, since the list is made on each open. `integration`
and `conpty` stay in `[shell]`, for all of them.

A config with `[[shells]]` is rejected whole by 0.2.1, which does not know the
key. `docs/config.md` already says that about any unknown key.

### In the palette

*New tab: Ubuntu*, after *New tab*. `ITEMS` is a static table with `&'static str`
labels; the shells are a second list that the open palette owns, and an item is an
index into one or the other. `PaletteAction` gains `Shell(u16)`. A name too long
for the 64 characters the scorer takes is cut.

### Which shell a pane gets

`Session::spawn` reads `[shell]` from the config. It takes the shell as an
argument, and `Pane` keeps the one it was started with, shared with `Rc`.

| | Shell | Folder |
|---|---|---|
| New tab, new window | `[shell]` | the focused pane's, as today |
| *New tab: X* | X | its `cwd` if it has one, else the focused pane's |
| Split | the focused pane's ([decision 3](README.md#decisions)) | the focused pane's |

A folder inside WSL means nothing to a Windows shell, which starts in the user's
folder, as today. A `--cd` in the arguments wins, also as today.

The history and the colors of the editor already go by the kind of shell of each
pane. A shell that does not start leaves a line on standard error and no tab.

## Tests

- Unit: the list from a fake PATH and registry (none, several, Docker's), the
  replacement by name, the order; a query over both lists; which shell and folder
  each way of opening gets.
- Config: `[[shells]]` parses, asks for `name` and `program`, defaults to none.
  `config_md.rs` learns to walk a list of tables, so that the four keys must be in
  `docs/config.md`.
- `live_`: a tab of each shell found on the machine reaches its prompt.
- `mem-bench --scenario search`: the palette with 20 shells, < 0.5 MB, back on
  close; opening it takes less than a frame.
- By hand: a WSL split from a WSL tab opened from the palette, with `[shell]` in
  PowerShell; a distribution removed while brizna runs.

## Checked and assumed

- Checked here: the registry key has the one distribution installed, by name. The
  `Win32_System_Registry` feature is already on.
- Assumed: Docker Desktop's names, which come from memory and not from a machine
  that has it; that `pwsh.exe` from the Microsoft Store, an alias on the PATH,
  starts like the other.

## Results

Measured 2026-12-27 on the release build, with the inbox ConPTY.

| Check | Result |
|---|---|
| Unit and config tests | **Pass** |
| `live_found_shells`: a session of each shell found here reaches its prompt | **Pass**: PowerShell 7, Windows PowerShell and Ubuntu with the integration's marks, cmd with its own prompt |
| Palette with 20 shells of the config and the 4 found | **Pass**: +0.01 MB open (budget 0.5), nothing left on close |
| Opening it | **Pass**: 1.1 ms, with the search for the shells (budget: a frame, 16 ms) |
| Bundled ConPTY | not measured; left for the gate |
| By hand | **pending** |

- **A folder inside WSL is not given to another distribution.** The design did not
  foresee it: `wsl.exe --cd` with a folder that is not there prints an error and
  starts in `/`. Only the same distribution gets it, or any if it is under `/mnt/`.
- `wsl.exe -d` with a distribution that is gone does start, says so and ends with
  -1: that tab opens and closes, instead of never opening.
- `pwsh.exe` from the Microsoft Store is an alias that cannot be opened as a file,
  so the PATH is searched without following links. Here the other one comes first
  on the PATH; starting the alias is still not checked.
