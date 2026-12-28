# Phase 6 — Everyday use

Proposed 2026-12-27, for release 0.3.0. Scope, budget and the other phases are
in the [roadmap](../ROADMAP.md).

Six things a terminal is missed for every day, five of them taken from a
comparison with [WezTerm](https://github.com/wezterm/wezterm): a pane that
fills its tab for a while, text that grows and shrinks with Ctrl and the wheel,
a choice of shells in the palette, a notice when something finishes out of
sight, copying what is on screen without the mouse, and a font other than Hack.
*Gate: each of the six works from the keyboard or with one line of config; none
of them costs memory at idle or while it is closed; a configured font < 2 MB;
idle still < 35 MB and first frame < 150 ms, also with a configured font.*

## Scope

- **Maximize pane** ([milestone 2](m02-maximize-pane.md)): the focused pane takes
  its whole tab, and gives it back. The text keeps its size.
- **Text size** ([milestone 3](m03-text-size.md)): Ctrl and the wheel, or the
  keyboard, make the text of a window larger or smaller. The panes keep their
  place.
- **Shells** ([milestone 4](m04-shells.md)): PowerShell, cmd and each WSL
  distribution in the command palette, and the ones the config adds.
- **Notices** ([milestone 5](m05-notices.md)): a mark on the tab and the taskbar
  button when a long command finishes, or a program asks for attention, where the
  user is not looking.
- **Quick select** ([milestone 6](m06-quick-select.md)): a letter on every link,
  path and hash in the pane; typing it copies the text.
- **Font family** ([milestone 7](m07-font-family.md)): `[font] family`, any
  installed monospaced family. It can move to a later release without touching the
  rest.

Out of scope:

- **Ligatures and joined emoji.** They need `rustybuzz` and a change in how a
  row becomes glyphs. The font family comes first: it is what brings fonts
  with ligatures.
- **Images** (kitty, iTerm2, Sixel). They need a memory budget of their own and
  a check of what each ConPTY lets through.
- **Regular expressions**, in the search or as the user's own quick select
  patterns: a new dependency.
- **Toast notifications** ([why](m05-notices.md#why-not-a-toast)) and a progress
  bar (`OSC 9;4`).
- **A key for one given shell**, and environment variables per shell.
- **A scripting language, a built-in SSH client and a remote multiplexer.**
  They go against what brizna is: no heavy dependencies, no network access.

### New dependencies

None. No crate, and no build tool.

## Decisions

Taken by the owner on 2026-12-27:

| | Decision | Where |
|---|---|---|
| 1 | Moving the focus with a pane maximized restores the panes, then moves, as WezTerm does with [`unzoom_on_switch_pane`](https://wezterm.org/config/lua/config/unzoom_on_switch_pane.html) | [milestone 2](m02-maximize-pane.md#the-action) |
| 2 | brizna finds the shells by itself, when the palette opens; `[[shells]]` adds to them | [milestone 4](m04-shells.md#finding-them) |
| 3 | A split gets the focused pane's shell; new tabs and windows keep the one in `[shell]` | [milestone 4](m04-shells.md#which-shell-a-pane-gets) |
| 4 | The commands that ran for 10 s or more give a notice | [milestone 5](m05-notices.md#what-gives-one) |
| 5 | In quick select, an uppercase letter pastes the text at the prompt, [as in WezTerm](https://wezterm.org/quickselect.html), instead of opening the link | [milestone 6](m06-quick-select.md#using-it) |
| 6 | The interface's text (tabs, palette) stays in Hack with a configured font | [milestone 7](m07-font-family.md#which-face-draws) |
| 7 | The text size changes with Ctrl and the wheel, `Ctrl++`, `Ctrl+-` and `Ctrl+0`, for the whole window and until it closes, without writing the config | [milestone 3](m03-text-size.md#controls) |
| 8 | The pane that fills its tab is called *maximize*, not *zoom*, so that nobody takes one for the other | [milestone 2](m02-maximize-pane.md#the-action) |

## Milestones

Each milestone has its own file: its goal and *Done when*, its design, its
tests, and what is checked and what is assumed.

| # | Milestone | Needs | Status |
|---|---|---|---|
| 1 | Phase 6 design (these documents) | — | Done 2026-12-27 |
| 2 | [Maximize pane](m02-maximize-pane.md) | — | Implemented 2026-12-27; by hand pending |
| 3 | [Text size](m03-text-size.md) | — | Implemented 2026-12-27; by hand pending |
| 4 | [Shells](m04-shells.md) | — | Implemented 2026-12-27; by hand pending |
| 5 | [Notices](m05-notices.md) | 2 | Implemented 2026-12-27; by hand pending |
| 6 | [Quick select](m06-quick-select.md) | 2 | Implemented 2026-12-27; 100 and 150 % pending |
| 7 | [Font family](m07-font-family.md) (can be put off) | — | Proposed |
| 8 | [Gate round and 0.3.0](m08-gate.md) | 2 to 6, and 7 if it is in | Proposed |

2 comes first because it changes what "a pane that is not drawn" means, which 5
and 6 use. The rest can go in any order. 7 is the largest and the least certain.

## Budget

The roadmap budget stays. Additions (measured at the gate):

| Scenario | Target |
|---|---|
| Idle, nothing configured | < 35 MB, and no more than 0.1 MB over 0.2.1 |
| A maximized pane | no more memory than the same tab with every pane in view |
| Text size, from 6 to 72 and back with the wheel | within 1 MB of before |
| Palette open with 20 shells | < 0.5 MB, returned on close, as today |
| A mark on a tab | 0 frames and 0 % CPU while nothing changes |
| Quick select open on a full screen | < 0.5 MB, returned on close |
| Quick select, from the key to its labels | the next frame |
| A configured font family | < 2 MB private |
| First frame with a configured font family | < 150 ms; the cost over Hack is reported |

`mem-bench` gains the scenarios `text-size`, `quick-select` and `font`; `tabs`
gains a maximized pane and a mark, and `search` (which measures the palette) the
20 shells.

## Gate criteria

- Each milestone's *Done when*, on the release build.
- Every `mem-bench` scenario within its budget with the inbox and the bundled
  ConPTY, and the rows above.
- 0 allocations per frame (`alloc-count`): a maximized pane with output in
  a covered one, a text size that has settled, a mark on a tab, quick select
  open, a configured font.
- The `live_` shell tests, and vttest menus 1, 2, 3, 6 and 8, with a configured
  font and without.
- `cargo xtask screenshot`: every earlier sample unchanged with Hack; new ones
  for the maximized pane, the marks and the quick select labels, in both themes
  at 100, 125 and 150 %. The new colors pass the WCAG tests.
- `docs/config.md` has every new key and action, and `CHANGELOG.md` a line for
  each of the six.
- A 0.2.1 config works as it is, and the installer updates 0.2.1 to 0.3.0.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets
  --all-features -- -D warnings`, `cargo fmt --all --check` and
  `cargo deny check` clean.

If the font family is put off, its rows and criteria go with it.
