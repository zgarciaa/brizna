# Phase 5, milestone 5 — Open brizna here

[Phase 5](README.md) · Proposed 2026-12-21 · For 0.2.0, can be put off

## Goal

Right-click a folder in Explorer and start brizna in it. Done when: with its
box ticked in the installer, *Open brizna here* shows on a folder, on the
background of an open folder and on a drive, and the shell starts there, also
at `C:\` and in names with spaces and accents; uninstalling removes it; without
the box, nothing is written. If it is not ready for the gate, 0.2.0 ships
without it and nothing else changes.

## Design

### The argument

`brizna.exe --cwd <folder>`: the first pane starts there. It is the only
argument brizna takes.

- It becomes a `StartDir::Windows` for the first window, the path a new tab
  takes today, and wins over `[shell] cwd`. New tabs keep following the focused
  pane.
- With `wsl.exe`, the shell starts in the folder's `/mnt/…`. Today a `--cd` or
  `~` in `[shell] args` decides the folder, and the README's own example has
  one. A folder chosen by hand must win, so with `--cwd` those are taken out of
  the first pane's arguments.
- A folder that does not exist, or any other argument, gets a line on standard
  error and brizna starts as usual, as with a mistake in the config.

### The quotes

Explorer replaces `%V` with the folder, and a drive's root ends in a
backslash. `"%V"` becomes `"C:\"`, where `\"` is
[a literal quote](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-commandlinetoargvw),
and brizna gets `C:"`. So the command is:

```
"<program folder>\brizna.exe" --cwd "%V\."
```

`C:\\.` and `C:\src\.` are the same folders with an ending that no quote can
break. brizna turns the path into its plain form (`std::path::absolute`), so
the shell shows `C:\` and `C:\src`. It also drops a quote at the end, which no
path can have, for whoever writes `--cwd "C:\"` by hand.

### In the installer

- A box, *Add "Open brizna here" to Explorer*, unticked. An update
  [keeps what was chosen](https://jrsoftware.org/ishelp/topic_setup_useprevioustasks.htm).
- Three keys under `HKCU\Software\Classes`, with brizna's icon, deleted by the
  uninstaller: `Directory\shell\brizna`, `Directory\Background\shell\brizna`
  and `Drive\shell\brizna`. The zip does not add them.
- On Windows 11 the entry is under *Show more options*. The first menu is for
  apps with [package identity](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer),
  which means a signed package and a COM server: out of scope.
- Each use starts another brizna process, about 9.5 MB. Opening a tab in the
  one already running needs a single instance: out of scope.

## Tests

- Unit: `--cwd` with a folder, `C:\\.`, `C:"`, a missing folder, no value, an
  unknown argument; the WSL arguments with and without `--cd` and `~`.
- `installer-check`: with the box, the three commands are exactly these; after
  uninstalling, none is left; without the box, none is written. The test
  variant uses a key name of its own.
- By hand at the gate: the three places, `C:\`, a folder with spaces and
  accents, a network folder, `\\wsl.localhost\…`; pwsh and WSL.
- `mem-bench` at idle: no change.

## Checked and assumed

- Checked with a small Rust program: `"C:\"` arrives as `C:"`; `"C:\\."` and
  `"C:\Program Files\."` arrive whole, and `absolute` gives `C:\` and
  `C:\Program Files`.
- Checked in Microsoft's announcement: older entries
  [stay under *Show more options*](https://blogs.windows.com/windowsdeveloper/2021/07/19/extending-the-context-menu-and-share-dialog-in-windows-11/).
- Assumed: that `%V` carries the folder in the three places. The documentation
  read for this only shows `%1`.
