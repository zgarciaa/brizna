# Phase 3, milestone 14 — Gate round

[Phase 3](README.md) · Done 2026-12-05

## Goal

Gate round: every item of [*Gate criteria*](README.md#gate-criteria),
each with its command (`mem-bench` idle, `tabs`, `windows`, `minimized`,
`fallback`, `scrollback`, `blocks`, `search` and `links`; `alloc-count`
typing in the editor, through search matches in cold pages and with the
palette filtering; idle CPU at a prompt; the shell integration checklist on
pwsh 7, Windows PowerShell 5.1, bash and zsh in WSL; vttest menus 1, 2, 3,
6 and 8; `screenshot --sample blocks|ui|editor` at 100, 125 and 150 %, the
scale changed by hand). Results go to *Results*; the roadmap's budget table
gets the Phase 3 rows with their measured values, Phase 3 is marked done in
its [*Status*](../ROADMAP.md#status), and `CLAUDE.md` lists the new xtask
scenarios and samples.

## Results

2026-12-04: release build, Intel UHD (low-power adapter), Windows 11
(build 26300), one 1920×1080 monitor at 125 %, changed by hand to 100 and
150 % for the captures; the benches' window is 1400×800 logical. pwsh
7.6.10, Windows PowerShell 5.1.26100, Ubuntu on WSL 2 with bash 5.3, zsh
5.9 (installed for this round), vim 9.1, htop 3.4.1, vttest 2.7
(20251205), oh-my-posh 24.8.0 (upgraded from 12.13.3 for this round).

| Criterion | Result |
|---|---|
| `cargo test --workspace`, `cargo clippy --workspace --all-targets` | **Pass**: 421 tests (5 live ones ignored, run below), clippy and `cargo fmt` clean, `cargo deny check` ok |
| Idle < 35 MB with the integration and the editor dock | **Pass**: **9.3 MB** private (31.5 MB WS) in four runs, 9.3–9.6 MB in ten more, pwsh with the user's profile, the integration and the dock |
| First frame < 150 ms | **Pass**: **122–150 ms** in 20 launches on a quiet machine (median 129, mean 130); the Phase 2 binary alternated with it, 10 each: the same (below) |
| `--scenario tabs` | **Pass**: **0.25 MB** per tab, **0.21 MB** per pane; 0.2 MB above idle after closing; a tab-next round 0.08 MB; a hidden tab under output: 0 frames over 3.5 s, 14 background ticks, 0 ms of UI thread CPU; `pty-*` threads 2 / 18 / 2 |
| `--scenario windows` | **Pass**: **0.40 MB** per window (18.4 MB of GPU memory each, outside Private Bytes); 0.18 MB above idle and +0.1 MB of GPU memory after closing; the minimize frees 18.4 MB of GPU memory, restore 2 ms; `pty-*` threads 2 / 6 / 2 |
| `--scenario minimized` | **Pass**: 19.5 MB of GPU memory freed, restore 3 ms, 0 frames minimized or cloaked, 15 ms of UI thread CPU over 6 s. A first run, with the machine loaded (the event loop took 55 ms to start, 4–7 ms otherwise), failed the restore (96 ms) and the cloaked CPU (93 ms); the rerun passed every check |
| `--scenario fallback` < 2 MB | **Pass**: **+0.44 MB** (+0.50 MB in the loaded run); DirectWrite set up on first use, in 1 ms |
| `--scenario scrollback` < 15 MB | **Pass**: **+9.5 MB** (89.1 B/line, 99 966 lines), 0.6 MB above idle after `clear` |
| `--scenario blocks` < 64 B per block | **Pass**: **+35.2 B** private per block over the output alone (+0.0 B by `Term` accounting, 7.33 MB of heap in both runs); `bench:blocks` 527 184 B for 10 000 blocks, **52.7 B** each; 0.2 MB above idle after `clear`; prompt jumps: 9997 up and 9997 down, all on a prompt |
| `--scenario search` | **Pass**: `zqxjv` 0 matches in **69 ms**, `:59:` 790 in **67 ms** (< 250 ms); open −0.14 and −0.12 MB (< 1 MB); −0.22 MB from before it opened after closing; 50 of 50 `search-next`; the longest frame 587 µs over 107 frames |
| Command palette < 0.5 MB, returned | **Pass** (`search`): +0.00 MB open, +0.00 MB after closing |
| `--scenario links` < 15 MB | **Pass**: **+10.7 MB** (99.3 B/line), 0.8 MB above idle after `clear`; ingest 3.6 s |
| `--scenario history` | **Pass**: nothing read before the first keystroke; 10 000 entries loaded in 3.4 ms, **+0.43 MB** (0.42 MB of heap by its own accounting); a suggestion in 201 µs with a match and 194 µs without; dropped with every window minimized |
| 0 allocations per frame | **Pass** (below) |
| 0 % idle CPU at a prompt with the editor active | **Pass**: the user's pwsh with oh-my-posh at its prompt, the dock showing it: 0 ms and 31 ms of CPU (every thread) over 30 s in two runs |
| Shell integration checklist | **Pass** on pwsh 7, Windows PowerShell 5.1, bash and zsh (below), after two fixes |
| vttest menus 1, 2, 3, 6 and 8 | **Pass**, the known failures of [Phase 1](../phase-1/m11-gate.md#vttest-round) (below) |
| Rendering checklist at 100, 125 and 150 % | **Pass**: every sample in both themes and after a switch while minimized, 30 captures per scale (below) |
| Theme tokens and highlight colors pass the WCAG tests | **Pass** (`brizna-theme` tests, unchanged since milestone 12) |

**First frame.** The runs right after the release build gave 150–259 ms
in every scenario, and 119–198 ms in ten idle runs later (two above 150,
two at 150). The Phase 2 gate's binary, rebuilt from `d8037f5` and
alternated with this one 8 times each: 111–303 ms against 118–283 ms,
means without the one spike each 128 and 133 ms. A second round of 15
each came out at medians of 284 and 260 ms, with a game sharing the
integrated GPU, so the machine's state moves it far more than the build.

Measured again on 2026-12-05. With the game still open, 11 launches gave
164–196 ms, the renderer ready at 135–156 ms. With it closed and nothing
else running (CPU load 3 %), 20 launches gave **122–150 ms**, median 129
and mean 130, the renderer ready at 92–116 ms, idle at 9.5–9.6 MB private.
The Phase 2 binary rebuilt from `d8037f5` and alternated with this one, 10
launches each: 122–159 ms (mean 134) against 126–148 ms (mean 135). The
build costs nothing at startup; this machine is about 10 ms slower than at
the Phase 2 gate (101–141 ms), all of it in device creation.

**Allocations**, with `--features alloc-count` (built into
`target\alloc`) and `BRIZNA_BENCH`:

- Typing: `screenshot --sample editor`'s shell, launched straight on the
  `alloc-count` binary for 40 s with its history, typing a char every
  100 ms with a suggestion and highlighting shown: 199 keystrokes. Every
  frame that redrew the dock allocated nothing; the frames that took each
  `bench:` title (and typed its char) allocated 4, the bench's own sync,
  as in [milestone 12](m12-suggestions.md#results). The exceptions are
  milestone 12's: the first keystroke (46, the history loaded), the frame
  that first drew the suggestion (1), and the one where the buffer's
  `String` grew (1).
- Search and palette: `--scenario search` on the `alloc-count` binary. The
  50 `search-next` through cold pages alternate a frame that takes the
  title (3) and one that draws the move (0); the palette's frames, with
  `tab` filtered, allocate only in the title frames.

**Shell integration checklist.** As `#[ignore]` tests through ConPTY with
the injection (`cargo test -p brizna-app -- --ignored live_`), all five
passing, plus the editor driven by hand in the release build:

| Check | pwsh 7 | PowerShell 5.1 | bash (WSL) | zsh (WSL) |
|---|---|---|---|---|
| Blocks with exit codes | **Pass** | **Pass** | **Pass** | **Pass** |
| The cwd reported | **Pass** | **Pass** | **Pass** | **Pass** |
| Editor submit and a multi-line submit (one block) | **Pass** | **Pass** | **Pass** | **Pass** |
| Tab handover completes in the shell's line | **Pass** | **Pass** | **Pass** | **Pass** |
| A TUI app with the editor out of the way (vim, htop) | — | — | **Pass** | **Pass** |
| A prompt with its own OSC 133 marks | **Pass** (oh-my-posh, real and simulated) | **Pass** (simulated) | — | — |

`live_wsl_zsh` is new: WSL sets `SHELL` from the passwd entry whatever
`WSLENV` says, so the test runs the WSL wrapper with `SHELL` set to zsh
inside the distro, which then takes its zsh branch as for a user whose
login shell is zsh. Its first run found that the zsh integration had never
worked: `status` is a read-only special parameter in zsh, so
`local status=$?` failed in `__brizna_precmd` and no prompt got its marks
(zsh was not installed at [milestone 4](m04-shell-integration.md#results)).
Fixed by renaming the variable. The editor check now waits for bracketed
paste: zle turns it on after its prompt's B mark comes through ConPTY,
long before the editor reads the mode at Enter.

The TUI step runs `vim -u NONE -N` and `htop`: each on the alternate
screen with `dock::active_prompt` empty, and the next prompt bringing the
editor back with the block's exit code.

`live_pwsh_oh_my_posh` sets oh-my-posh up with `shell_integration` the way
a profile does before brizna's script wraps it. The installed 12.13.3
predates `shell_integration` and emitted no marks; with 24.8.0 brizna
added none, each mark came once, and the test found a second bug: the
prompt wrapper made `$?` false for the original prompt and then reset it
with an assignment before calling it, so every prompt saw success (a
prompt coloring a failure never did, and oh-my-posh's own D said 0 after
`cmd /c exit 4`). Fixed, with a check in `live_pwsh`: a prompt that shows
`FAIL>` after a failed command, which fails without the fix.

By hand in the release build, the user's pwsh with oh-my-posh, keys sent
with `SendInput` and each step captured: a history entry suggested as a
ghost after `Write-Output sugg`, accepted with Right and run; a two-line
buffer (Shift+Enter) run as one block; `Get-ChildI` completed by Tab to
`Get-ChildItem` in the same color as in the editor, with PSReadLine
coloring what was typed after; Ctrl+R opening PSReadLine's reverse search
on the line; `cd C:\Windows`, then a new tab and a split, both starting in
`C:\Windows`.

**vttest.** Menus 1, 2, 3, 6 and 8 at 80×24 through ConPTY into a
`Term`, from a throwaway runner (outside the repo) that pressed Enter
through every screen and every item of a sub-menu and dumped each screen
as text: 60 screens. Each was compared with tmux 3.6 rendering the same
prefix of ConPTY's output at 80×24: all 60 identical. The screens match
[Phase 1](../phase-1/m11-gate.md#vttest-round): menu 1's border, autowrap,
controls inside sequences and leading zeros at 80 columns; menu 2's
wraparound, tabs, scrolling regions, origin mode and the SGR pattern;
menu 3's installed sets in G0 and G1 (US ASCII, British, DEC special
graphics with ♦ ▒ ␉ ␌ ␍ ␊ ␤ ␋ ⎺ ⎻ ─ ⎼ ⎽, the ROM sets); menu 6's
reports (answered by conhost) and LNM (`<13> <10> -- OK`); menu 8's
accordion, insert mode and staggered column. Known failures as before: the
132-column screens (conhost ignores DECCOLM) and double-width lines drawn
single width.

**Rendering.** `screenshot --sample themes|glyphs|ui|editor|dock|blocks|
search|palette|links` and `blocks --padding 0`, dark, light and dark after
a switch while minimized, at 125 %, then at 100 % and 150 % with the scale
changed by hand: every padding check passed and each capture was
reviewed. The cards (padded and not, the pinned header, durations, exit
2), the editor dock with highlighting and a suggestion, the search bar
with matches across the soft wrap and next to CJK, the filtered palette,
the hovered link over two rows, the glyph sample and the UI sample's
shapes and pane scissor all draw sharp at each scale (1400×800,
1750×1000 and 2100×1200 px). The Nerd Font icons are tofu: the
fallback family is not installed, as in Phase 2.

Added in this round for the checklist: `screenshot --sample dock`, the
dock with a three-line buffer, a selection from its end back across a
line break and an IME pre-edit at the cursor (what milestone 7 left
uncaptured), driven by the new `bench:editor-newline`,
`bench:editor-select <n>` and `bench:editor-preedit <text>`. At 100 % the
search sample's match no longer crossed the soft wrap (138 columns there,
the sample assumed 132): the search and links samples now place their
wraps from the console's width.
