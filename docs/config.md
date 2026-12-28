# Configuration

brizna reads one TOML file, `%APPDATA%\brizna\config.toml`. It does not need
to exist: every key has a default, and a file with a single key changes only
that one. *Open the config file* in the command palette (Ctrl+Shift+P)
creates it with every key at its default, commented, and opens it.

```toml
theme = "system"

[font]
size = 15

[shell]
program = "wsl.exe"
args = ["-d", "Ubuntu", "--cd", "~"]
```

## Saving and mistakes

brizna watches the file and applies a save while it runs. Each table's
*Applies* column says when a key takes effect:

- **live**: in every open window, right after saving;
- **new panes**: in the tabs, splits and windows opened from then on;
- **restart**: the next time brizna starts.

A file that is not valid TOML, a key brizna does not know or a value of the
wrong type rejects the whole file: a running brizna keeps the config it had,
and one that is starting uses the defaults. A bad entry in `[keys]` is the
exception: it is skipped and the rest of the file applies.

Messages about the config go to standard error, which a normal launch does
not show. To read them, start brizna from PowerShell with:

```powershell
Start-Process .\brizna.exe -RedirectStandardError brizna.log
```

## Starting in a folder

`brizna.exe --cwd <folder>` starts the first pane in that folder, over `cwd` in
[`[shell]`](#shell) and over a `--cd` or `~` in the `args` of `wsl.exe`. It is
the only argument brizna takes. *Open brizna here*, which the installer can add
to Explorer, uses it. A folder that does not exist is skipped, with a message
on standard error.

## Portable mode

An empty file named `portable` (no extension) next to `brizna.exe` keeps
everything brizna writes in a `data` folder beside it, and nothing under
`%APPDATA%` or `%LOCALAPPDATA%`. It is read once, when brizna starts.

| File | Usual place | Portable |
|---|---|---|
| The config | `%APPDATA%\brizna\config.toml` | `data\config.toml` |
| The size of the last window closed | `%APPDATA%\brizna\window.toml` | `data\window.toml` |
| Command history of the input editor | `%LOCALAPPDATA%\brizna\history` | `data\history` |
| Shell integration scripts | `%LOCALAPPDATA%\brizna\shell\` | `data\shell\` |

The shells keep their own files where they always do (PowerShell's history,
for one).

## Top-level keys

They go before the first `[section]` of the file.

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `theme` | string | `"dark"` | live | `"dark"`, `"light"` or `"system"` (follows the Windows app mode). The palette's *Theme* commands change it until brizna closes or a different `theme` is saved. |
| `gpu` | string | `"low-power"` | restart | Which GPU to use when there are two: `"low-power"` (the integrated one: less memory and battery), `"high-performance"` or `"system"` (whatever Windows picks). |

## `[font]`

The font is Hack, embedded in the program; it cannot be changed yet.

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `size` | number | `17.0` | live | Size in logical pixels, multiplied by the monitor's scale. From 6 to 72; a value outside is moved to the nearest end. |
| `line_height` | number | `1.2` | live | Line height relative to the size, from 1 to 2.5. |
| `fallback` | list of strings | `[]` | live | Font families asked, in order, for a character Hack lacks, before the ones Windows suggests. For example, a Nerd Font for prompt icons. |
| `color_emoji` | boolean | `true` | live | Emoji in color. `false` draws them in the text color. |

## `[window]`

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `padding` | number | `12.0` | live | Space around the text, in logical pixels, from 0 to 64. |
| `width` | number | `1000.0` | restart | Width of a new window, in logical pixels. |
| `height` | number | `640.0` | restart | Height of a new window, in logical pixels. |

brizna remembers the size of the last window closed in `window.toml` and
opens new windows with it, so `width` and `height` only count until then.
Delete `window.toml` to go back to them.

## `[cursor]`

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `shape` | string | `"bar"` | live | `"bar"`, `"block"` or `"underline"`. A program can ask for another shape while it runs. |

## `[shell]`

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `program` | string | unset | restart | The program each pane runs. Unset: `pwsh.exe` (PowerShell 7), or `powershell.exe` when it is not installed. |
| `args` | list of strings | `[]` | restart | Arguments for `program`. Ignored while `program` is unset. |
| `cwd` | string | unset | restart | The folder a shell starts in. Unset: your user folder. A new tab, split or window starts in the focused pane's folder instead when its shell reports it (the shell integration does). Write Windows paths in single quotes: `'C:\src'`. |
| `integration` | boolean | `true` | new panes | Loads brizna's shell integration into pwsh, Windows PowerShell, and bash and zsh in WSL. It marks where each prompt, command and output starts, which the input editor, the block cards and the prompt jumps need. It changes nothing in your profile files. |
| `conpty` | string | `"auto"` | new panes | The Windows component that runs console programs. `"bundled"`: the `conpty.dll` and `OpenConsole.exe` of Windows Terminal, which come in brizna's zip; faster, and it passes more escape sequences through. `"inbox"`: the one in Windows. `"auto"`: the bundled one when both files are next to `brizna.exe`, else the one in Windows. |

With `"bundled"` and the files missing, brizna uses the one in Windows.

## `[[shells]]`

The command palette opens a tab with any shell of the machine: *New tab:* and
its name. brizna looks for them each time the palette opens: PowerShell 7,
Windows PowerShell, the Command Prompt and each WSL distribution. Each
`[[shells]]` adds one more, or replaces the one with the same name:

```toml
[[shells]]
name = "Work"
program = "wsl.exe"
args = ["-d", "Ubuntu", "--cd", "~/work"]

[[shells]]
name = "PowerShell"        # instead of the one brizna finds
program = "pwsh.exe"
args = ["-NoLogo", "-NoProfile"]
```

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `name` | string | required | live | Its name in the palette. |
| `program` | string | required | live | The program it runs. |
| `args` | list of strings | `[]` | live | Arguments for `program`. |
| `cwd` | string | unset | live | The Windows folder its tabs start in. Unset: the focused pane's, as any new tab. |

A split gets the shell of the pane it divides. New tabs and windows opened any
other way keep the one in `[shell]`, whose `integration` and `conpty` count for
all of them.

## `[scrollback]`

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `lines` | integer | `10000` | live | Lines kept above the screen in each pane. 100,000 lines of typical text take less than 15 MB. `0` keeps none. |

## `[editor]`

brizna's own line editor, at the bottom of the pane while the shell waits at
its prompt. It needs the shell integration.

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `enabled` | boolean | `true` | live | `false` sends every key to the shell. The palette's *Toggle the input editor in this pane* switches it for one pane. |
| `suggestions` | boolean | `true` | live | Shows the newest history entry that starts with what you typed; Right or End accepts it, Ctrl+Right its next word. |
| `highlight` | boolean | `true` | live | Colors the line by token: command, parameter, string, variable. |
| `anchor` | string | `"bottom"` | live | Where the shell's lines sit while they do not fill the pane: `"bottom"` (just above the editor) or `"top"`. |

## `[blocks]`

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `padding` | integer | `1` | live | Blank rows above and below each command's card: 0 or 1. |

## `[notices]`

A pane you are not looking at (in another tab, covered by a maximized one or in
a window without the focus) marks its tab when something happens in it: a green
dot when a long command finishes, a red square when it fails, a blue dot when a
program asks for attention. Without the focus, the window's taskbar button
flashes too. Looking at the pane clears its mark.

| Key | Type | Default | Applies | What it does |
|---|---|---|---|---|
| `after` | integer | `10` | live | Seconds a command has to run to give a notice when it finishes. `0`: none does. It needs the shell integration, so there is none from the Command Prompt. |
| `bell` | boolean | `true` | live | A program that rings the bell (BEL) asks for attention. |

Programs can also ask with `OSC 9;<text>` or `OSC 777;notify;<title>;<text>`.
The text is not shown.

## `[keys]`

Each entry is `"chord" = "action"`. Changes apply live.

```toml
[keys]
"ctrl+t" = "new_tab"          # Ctrl+Shift+T still works too
"ctrl+shift+w" = "none"       # the key goes to the shell
"alt+enter" = "split_right"
```

An entry replaces the default of its chord; the other defaults stay. An
action can have several chords, and the palette shows the first one, yours
before the defaults. `"none"` removes a chord.

### Actions

| Action | Default chords | What it does |
|---|---|---|
| `new_tab` | `ctrl+shift+t` | Opens a tab. |
| `close_pane` | `ctrl+shift+w` | Closes the focused pane, and its tab when it is the last one. |
| `next_tab` | `ctrl+tab` | Goes to the next tab. |
| `prev_tab` | `ctrl+shift+tab` | Goes to the previous tab. |
| `go_to_tab_1` | `ctrl+1` | Goes to the first tab. |
| `go_to_tab_2` | `ctrl+2` | Goes to the second tab. |
| `go_to_tab_3` | `ctrl+3` | Goes to the third tab. |
| `go_to_tab_4` | `ctrl+4` | Goes to the fourth tab. |
| `go_to_tab_5` | `ctrl+5` | Goes to the fifth tab. |
| `go_to_tab_6` | `ctrl+6` | Goes to the sixth tab. |
| `go_to_tab_7` | `ctrl+7` | Goes to the seventh tab. |
| `go_to_tab_8` | `ctrl+8` | Goes to the eighth tab. |
| `last_tab` | `ctrl+9` | Goes to the last tab. |
| `split_right` | `ctrl+shift+d` | Splits the pane, with the new one to the right. |
| `split_down` | `ctrl+shift+e` | Splits the pane, with the new one below. |
| `focus_pane_left` | `ctrl+alt+left` | Focuses the pane to the left. |
| `focus_pane_right` | `ctrl+alt+right` | Focuses the pane to the right. |
| `focus_pane_up` | `ctrl+alt+up` | Focuses the pane above. |
| `focus_pane_down` | `ctrl+alt+down` | Focuses the pane below. |
| `toggle_maximize_pane` | `ctrl+shift+z` | The focused pane fills its tab, or goes back to its place. Moving the focus or splitting also restores it. In the input editor, redo is Ctrl+Y. |
| `larger_text` | `ctrl+plus` | Makes the text of the window one pixel larger, up to 72. So does Ctrl and the wheel over a pane. |
| `smaller_text` | `ctrl+minus` | Makes it one pixel smaller, down to 6. |
| `reset_text_size` | `ctrl+0` | Goes back to `[font] size`. |
| `new_window` | `ctrl+shift+n` | Opens a window. |
| `prev_prompt` | `ctrl+shift+up` | Scrolls to the previous prompt. |
| `next_prompt` | `ctrl+shift+down` | Scrolls to the next prompt. |
| `search` | `ctrl+shift+f` | Opens the scrollback search. |
| `quick_select` | `ctrl+shift+space` | Puts a letter on every link, path and hash in the pane. The letter copies the text, and with Shift it also pastes it. Any other key closes it. |
| `palette` | `ctrl+shift+p` | Opens the command palette. |
| `copy` | `ctrl+shift+c`, `ctrl+c` | Copies the selection. With nothing selected, a chord without Shift goes on to the shell, so Ctrl+C still interrupts. |
| `paste` | `ctrl+v`, `ctrl+shift+v` | Pastes the clipboard. |

In a full-screen program such as vim, `search`, `prev_prompt` and
`next_prompt` do nothing and their keys go to the program.

The text size is the window's, for all its tabs, and lasts until it closes or
a different `[font] size` is saved. If a program uses one of its keys,
`"ctrl+minus" = "none"` gives it back. The wheel is not in `[keys]`: with Ctrl
it changes the size also over a program that reads the mouse, and with
Ctrl+Shift it scrolls.

### Chords

A chord is `ctrl`, `shift` and `alt` in any order, then one key, joined by
`+`. Case does not matter. The key is one of:

- a letter, by what the keyboard layout types;
- a digit of the top row, by its position, so Ctrl+1 works on layouts that
  need Shift to type a digit;
- `tab`, `enter`, `esc`, `space`, `backspace`, `up`, `down`, `left`, `right`,
  `home`, `end`, `pageup`, `pagedown`, `insert`, `delete`;
- `f1` to `f24`;
- `plus`, `minus`. They match with or without Shift, since layouts differ.

**AltGr is Ctrl+Alt.** On Spanish, German, Polish and many other layouts
AltGr types characters (`@`, `€`, `ł`) and Windows reports it as Ctrl+Alt. If
you bind `ctrl+alt+` and a letter or a digit, you lose the character that
AltGr types with that key.

The keys inside the input editor, the search bar, the palette and a tab's
rename field cannot be changed.
