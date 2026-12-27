# Phase 6, milestone 5 — Notices

[Phase 6](README.md) · Proposed 2026-12-27 · For 0.3.0

## Goal

Know that something finished, or wants attention, where one is not looking. Done
when: the three sources below mark the right tab with both ConPTYs; nothing marks
a pane in view; seeing the pane clears its mark; and a brizna at rest with a mark
on draws 0 frames.

## Design

### What gives one

| Source | Mark |
|---|---|
| A command that ran for `after` seconds or more finishes ([decision 4](README.md#decisions)) | done, or failed if its exit code is not 0 |
| `OSC 9;<text>`, `OSC 777;notify;<title>;<text>` | attention |
| BEL, which brizna ignores today | attention |

The first needs no cooperation from any program: the shell integration already
reports when a command ends, its time and its exit code. cmd has no integration,
so only the other two work there.

- `OSC 9` is shared. `9;9` is the folder, as today. A number and another
  parameter after it (`9;4;1;50`,
  [a progress bar](https://learn.microsoft.com/en-us/windows/terminal/tutorials/progress-bar-sequences))
  is one of ConEmu's commands and gives nothing. The rest is a text.
- Only panes out of view get a mark: in another tab, covered by a
  [maximized one](m02-maximize-pane.md), or in a window without the focus.

### From the terminal to the tab

- `Term` keeps a flag for a pending notice and, for the commands, the longest that
  finished since the UI last asked, with its exit code. The UI looks at a hidden
  pane 4 times a second, and a short command right after a long one must not hide
  it.
- `Outbox` takes both under the lock it already takes, in a frame and in the
  background tick. `BlockEvents::FINISHED` gets there today and nobody reads it.
- `Pane` gains `mark: Option<Mark>`. A failure wins over a success, and both over
  attention. A tab shows the strongest of its panes. It is cleared when the pane is
  in view in a window with the focus.

### What the user sees

- **The tab:** a dot where the ✕ goes, which the tabs that are neither active nor
  hovered leave empty. In a window without the focus the active tab can have a mark
  too, and there the dot takes the place of its ✕. Attention is a dot in the accent
  color, done in green, and failed a red square: the shape tells it apart without
  the color.
- **The taskbar:** if the window does not have the focus, `FlashWindowEx` with
  `FLASHW_TRAY` and
  [`FLASHW_TIMERNOFG`](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-flashwinfo),
  once until the window gets it.

No sound, and the text of the two OSC is not kept.

### Why not a toast

It would show that text, but Windows
[asks for a Start menu shortcut](https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid)
that carries an application id. The zip has no shortcut, and a portable brizna
must not write one.

### Config

```toml
[notices]
after = 10       # seconds; 0: no notice when a command finishes
bell = true
```

Both live. The two OSC have no key: a program that sends them means it.

## Tests

- Byte level (`brizna-term`): `OSC 9` with a text, with `9`, with `4;1;50`, with a
  number alone, with `;` in the text; `OSC 777` with `notify` and with another
  word; BEL alone, and as the end of an OSC, which is not one; the longest of two
  commands that finish together.
- Unit (`brizna-app`): which mark wins, in view and out of view, cleared by a tab
  switch, by restoring the panes and by the window's focus.
- `mem-bench --scenario tabs`: a mark on a hidden tab, then 0 frames.
- `cargo xtask screenshot`: the three marks on a hovered tab and on others. The
  colors pass the 3:1 of WCAG for graphics over the bar and both pills, in
  `brizna-theme`'s tests.
- By hand: a build in another tab, one that fails, `echo -e '\a'` in WSL, Claude
  Code asking for permission in a hidden tab, the taskbar with several windows.

## Checked and assumed

- Checked 2026-12-27, with `live_probe` and five more probes in a scratch copy:
  both ConPTYs pass `OSC 9;<text>` (ended by BEL or by ST), `OSC 777;notify`,
  `OSC 9;4` and BEL. The inbox one moves them ahead of the text before them, which
  does not matter here. The probes join the test in this milestone.
- Assumed: that the dot in the place of the active tab's ✕, in a window without
  the focus, does not bother: a click there still closes the tab. The captures
  decide.
