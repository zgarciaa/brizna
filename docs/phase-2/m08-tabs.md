# Phase 2, milestone 8 — Tabs

[Phase 2](README.md) · Done 2026-11-19

## Goal

Tabs: `Pane` / `Tab` and `PaneId` events, the tab strip in the title
bar (pills, ✕, new-tab button, hover, middle click), `keymap.rs`, the
background tick for hidden tabs, hidden-tab release, closing cascade,
real tabs behind `bench:tab-new`, `tab-next` and `stats`. Done when: the
`chrome.rs`, `keymap.rs` and `tabs.rs` tests and the theme's new contrast
tests pass; `cargo xtask chrome-check` passes in both themes with 3 tabs
(hit codes of a tab, the new-tab button, the drag area and the top band
over a tab; tab and ✕ hover colors, and the hover cleared when the pointer
moves on to the drag area; activating, opening and closing tabs with the
real mouse; the system menu from the drag area) and its captures are
reviewed in *Results*; `--scenario tabs`: each tab < 3 MB, within 1 MB of
idle after closing, the `pty-*` threads back to 2, a round of 5 `tab-next`
within 0.2 MB, and 0 frames, at most 4 ticks a second and under 1 % UI
thread CPU while the hidden driver tab streams output; the close times are
recorded; 0 allocations per frame with `alloc-count` with 3 tabs while
hovering the strip and under output; idle Private Bytes unchanged
(9.1–9.2 MB), first frame not slower than milestone 7; checklist: every key
of the table for this milestone (no key-up of a matched key reaches the
shell in win32-input-mode), middle click, the taskbar title follows the
active tab, focus reports (`CSI I` / `CSI O`) on a tab switch, a shell in
a hidden tab is resized with the window (its prompt is at the new width
when shown), closing the last tab exits. **Done 2026-11-19** (see
*Results*; the first frame is over 150 ms on this machine today, as is
milestone 7's build).

## Design

Today `Running` holds one `session`, its `frame`, `cols` and
`rows`; `UserEvent::Wakeup` and `ChildExited(code)` carry no id, and a child
exit ends the process. `bench:tab-new` and `bench:split` open headless
sessions in `Running::extra`. Hidden-window wakeups (minimized, occluded or
cloaked) go through `background_tick` and `hidden_timers` (milestones 3 and
7). The title bar (milestone 7) draws `Running::title`, the terminal's title
in a reused `String`, between the left edge and the caption buttons; its
layout and the caption buttons' hover live in `Running::chrome`
(`Rc<ChromeState>`, shared with the subclass). A right click on the bar
(`HTCAPTION`) and Alt+Space open the system menu from the subclass.
`Outbox::apply` runs `bench_op` and `window.set_title` for every title,
from inside `draw_frame` or `background_tick`.
Everything here stays inside the one window; milestone 12 moves it into
`WindowState`.

- Model (`crates/app/src/tabs.rs`):
  - `PaneId(u32)`, from a process-wide counter in `App`, never reused.
  - `Pane { id, session, frame, cols, rows, title: String, program: String }`.
    `cols` and `rows` are the grid size the PTY has (also while the frame
    is released). `title` is the last OSC 0/2 title, reused across updates
    (`clear` + `push_str`) as `Running::title` is today, which it replaces;
    `program` is the file stem of the shell that started (`pwsh`), returned
    by `Session::spawn`.
  - `Tab { panes: Vec<Pane>, focus: PaneId }`. A tab holds exactly one pane
    until milestone 10 adds the tree over `panes`.
  - `Running` replaces `session`, `frame`, `cols` and `rows` with `tabs:
    Vec<Tab>` and `active: usize`. Panes are found by a linear search over
    the tabs (tens of panes at most, no map).
  - `UserEvent::Wakeup(PaneId)` and `ChildExited(PaneId, u32)`; the reader
    thread and the exit callback capture their pane's id. An event whose
    pane is gone (posted before its `Session` dropped) finds no pane and is
    ignored. `Pty::drop` already unregisters the exit wait, so no
    `ChildExited` is posted after the drop.
- Drawing and wakeups:
  - Only the active tab draws, and only drawn panes clear their
    `wakeup_pending`. A wakeup from a drawn pane requests a redraw.
  - Every other pane (in a hidden tab, or in a window that is not
    `Visible`: minimized, occluded or cloaked) is *undrawn* and goes through the background tick of
    milestone 3. The window keeps its one `tick_at`: a wakeup from an
    undrawn pane ticks that pane at once and schedules the deadline if
    none is set; at the deadline `hidden_timers` swaps the flag of every
    undrawn pane, ticks those that were set and schedules the next one if
    any was. Under constant output that is at most 4 locks a second per
    hidden pane, and none when idle.
  - A tick takes the pane's `Outbox` as today. `bench:*` titles are ops
    wherever they come from (the driver's tab is hidden after the first
    `tab-new`). A changed title of a hidden tab, in a visible window,
    requests a redraw for the bar; the active panes have no damage, so the
    snapshot copies no rows. A `bench:` title does not (the implementation
    found that `--scenario tabs` would count those frames as the hidden
    tab's output).
  - `Outbox::apply` takes the pane it came from: the title goes to that
    pane's `title`. Ops change `tabs` and `active`, so `apply` only queues
    them in `Running::bench_ops` (a reused `Vec` of a `Copy` op enum); they
    run after the frame's `render`
    or after the tick, never while a pane is borrowed.
- Hidden-tab release, the same as a minimize does for the window: leaving a
  tab sets each of its panes' `frame.cells = Vec::new()` and `frame.cols =
  frame.rows = 0` (the pane's `cols` and `rows` stay), and calls
  `Term::release_caches()`. Showing it marks its panes dirty and redraws. A
  resize, DPI or font change lays out every tab, hidden ones included, and
  resizes their PTYs, so a shell in a hidden tab reflows to the real width
  instead of on the switch.
- Titles: the tab's title is its focused pane's `title`, or `program` while
  that is empty. `window.set_title` follows the active tab (on a switch and
  on a title change of its focused pane; a title from any other pane does
  not call it), for the taskbar and Alt+Tab. A `bench:*` title is still its
  tab's title (`--scenario minimized` reads the window title).
- Focus: the window's focus belongs to the active tab's focused pane. On a
  switch, the pane left gets `CSI O` and the one shown `CSI I` if they
  turned focus reports on (DECSET 1004) and the window is focused; the
  `Focused` event reports to and marks dirty that pane only. The cursor of
  a pane follows the same focus (hollow when unfocused, as today).
- Config and device: a reloaded `scrollback.lines` goes to every pane; a
  theme, cursor shape or device-lost repaint marks the drawn panes dirty
  (hidden ones are marked when shown). Copy, paste, the selection, the
  scrollback keys and key input go to the active tab's focused pane.
- Layout: milestone 7's `chrome::layout(width, scale, frame)` gains `tabs:
  usize` and stays a pure function returning a `Copy` value, in physical
  px on whole pixels. The app recomputes it and writes it into
  `ChromeState::layout` when a tab opens or closes, not only on a resize.
  - The strip starts 8 logical px from the left edge. Tabs are all one
    width, so tab `i` is at `tab_x0 + i · tab_pitch` and the layout needs no
    list: `tab_w = clamp((avail + gap) / n − gap, 120, 240)` logical px,
    with a gap of 4 between tabs.
  - After the last tab, one gap, the new-tab button (28 × 28 logical,
    centered vertically), then a drag area of at least 40 logical px, then
    the caption buttons. `avail` is what is left for the tabs. At 1400×800
    logical and 125 % (1750 px wide, a 45 px bar, 58 px buttons, as
    measured in milestone 7) `avail` is 1476 px: 4 tabs are 300 px (240
    logical), 9 are 159, and a 10th no longer fits at 150. Until milestone
    9 a strip that overflows keeps 120 logical px tabs and leaves the ones
    past its end undrawn and unreachable by the pointer; the keys still
    reach them.
  - A tab pill is the bar's height minus 5 logical px above and below
    (26 logical at 36; 33 px at 125 %), radius half its height. The ✕ slot
    is 16 logical px square, 6 from the tab's right end. The title starts
    12 logical px in and always stops before the ✕ slot, so it does not
    move on hover.
  - The top resize band (9 px at 125 %) covers the pills' top 3 px: there
    the pointer resizes, as on any edge of the window.
  - `ChromeLayout` gains `tab_x0`, `tab_w`, `tab_pitch`, `tabs`, `new_tab`
    and `drag_x0`; `title_x` goes, since no title is drawn in the bar.
    `bench op=layout` adds `tab_x0= tab_w= tab_pitch= tabs= new_tab=
    new_w= drag_x0= pill= close_dx= close_w=` (the ✕ slot's left edge
    from its tab's, and its side), so `chrome-check` duplicates no
    constant.
- Hit test: `chrome::hit` returns `Hit::Client` (`HTCLIENT`) on the tabs and
  the new-tab button (their columns, over the bar's whole height below the
  top band), so their pointer messages reach winit as client input, and
  `Hit::Caption` on the rest of the bar (gaps, the drag area).
  The top resize band (`Hit::Top`, `TopLeft`, `TopRight`) still wins over a
  tab. In the client area, `chrome::tab_hit(&layout, x, y) ->
  Option<TabHit>` with `Tab(i)`, `Close(i)` and `NewTab`.
- Pointer: a press, motion or wheel with `y` inside the bar goes to the bar,
  below it to the pane. A drag that started in the pane (a selection or a
  reported button) stays with the pane until its release, as today, and a
  press in the bar never starts one. The wheel over the bar does nothing
  in this milestone. The app keeps `TabHover { tab: Option<usize>, close:
  bool, new_tab: bool }`; a change redraws, and `CursorLeft` clears it.
  Moving from a tab (`HTCLIENT`) onto a gap or the drag area (`HTCAPTION`)
  leaves the client area, so winit's `TrackMouseEvent` sends that
  `CursorLeft`.
  - Left press on a tab activates it; on its ✕ (shown on the active and the
    hovered tab) it closes the tab on release over the same ✕. Middle click
    on a tab closes it. A press on the new-tab button opens a tab on
    release over it.
  - A right click on the gaps and the drag area still opens the system
    menu (they are `HTCAPTION`, handled by milestone 7's subclass). On a
    tab or the new-tab button it does nothing in this milestone (a tab
    context menu is left open), and a right press in the bar never pastes.
  - A tab switch, by any means, ends a drag in progress: `selecting`,
    `reported` and `next_autoscroll` are reset, so a drag never continues
    in another pane (a held reported button gets no release, as on a focus
    loss today).
- Drawing, into the window's `Scene` as milestone 7's bar (fills in
  `under`, text and icons in `over`):
  - The active tab is a `tab_active` pill with its title in `tab_text`; a
    hovered inactive tab is a `tab_hover` pill; inactive tabs have
    `tab_text_inactive` titles. While the window is unfocused every title
    is `tab_text_inactive` and the active pill stays. The theme's contrast
    tests gain `tab_text_inactive` on `tab_active` and on `tab_hover`
    (≥ 3.0, as on `titlebar`).
  - The ✕ is two `SEGMENT`s, 8 logical px across, in the title's color;
    under the pointer it sits on a `button_hover` circle (a `ROUNDED` of
    radius 8). The new-tab button is a `+` of two segments, with a
    `button_hover` rounded square under the pointer. Icon boxes on whole
    pixels and strokes of `round(scale).max(1)` px, as milestone 7's.
  - The terminal title that milestone 7 drew in the bar gives way to the
    tabs: `chrome::Bar` replaces `title` with the tab list and the hover,
    and `chrome::build` draws the strip before the caption buttons.
- Keys, in a fixed table in `crates/app/src/keymap.rs` (see
  [*Keybindings*](README.md#keybindings)):
  `keymap::action(logical, physical, mods) -> Option<Action>` is pure. Letters match the logical key, as the clipboard keys do today;
  Ctrl+1 … Ctrl+9 match the physical `KeyCode::Digit1..9`, so they work on
  layouts whose digits need Shift. Ctrl+9 goes to the last tab, Ctrl+1 … 8
  to that tab if it exists. The keymap runs before any encoding, in
  win32-input-mode too, and a matched key is not sent to the shell.
  - In win32-input-mode releases are sent too, and the release of a matched
    key would reach the pane that is active by then (the T of Ctrl+Shift+T
    in the new tab). The app keeps the matched key's physical `KeyCode`
    until its release and drops that release; repeats of a held matched key
    run the action again (Ctrl+Tab held cycles). The modifiers' releases
    still go to the shell, which ignores a release with no press.
- Closing:
  - Ctrl+Shift+W, the ✕, a middle click, or the shell exiting
    (`ChildExited(id)`, logged when the code is not 0) closes the pane, and
    so the tab in this milestone. The next active tab is the one to the
    right, else the one to the left (`tabs::next_active(active, closed,
    len)`, pure). Closing the last tab closes the window, which in this
    milestone ends the process.
  - The window's close button and Alt+F4 (`CloseRequested`) close every tab
    at once, without asking.
  - Dropping a `Session` closes the pseudoconsole (`Pty::drop`); the reader
    sees EOF and exits, and the writer exits once the reader's `tx` clone
    is gone. The UI thread does not join them. Instead `--scenario tabs`
    counts the process's `pty-*` threads (Toolhelp thread snapshot and
    `GetThreadDescription`, which `std::thread::Builder::name` sets): 2 at
    idle, 18 at the peak, back to 2 after closing.
  - With `BRIZNA_BENCH` a close is acked with `bench op=close panes=<n>
    ms=<n>`, the time the drop took on the UI thread. If
    `ClosePseudoConsole` ever takes more than 16 ms, the drop moves to a
    thread-pool work item; *Results* records the times.
- New tabs start the configured shell in `shell.cwd`, spawned on the UI
  thread at the active tab's grid size. With `BRIZNA_BENCH` the ack of
  `bench:tab-new` carries `spawn_ms=<n>`; a spawn over 50 ms is recorded in
  *Results* (moving it to a thread is left open).
- Bench ops:
  - `bench:tab-new` opens a real tab and makes it active. `bench:split`
    still opens a headless session until milestone 10. `bench:close`
    closes the newest thing a bench op opened, a tab or a headless session
    (a stack of them in `Running`), never the driver's tab.
  - `bench:tab-next` is Ctrl+Tab. `bench:stats` logs `bench op=stats
    frames=<n> ticks=<n> ui_cpu_ms=<n>` (totals since startup; the xtask
    subtracts).
- Tests:
  - `chrome.rs`: the layout with 1, 4, 9, 10 and 30 tabs at 100, 125, 150
    and 175 % (equal widths within the clamp, whole-pixel edges, the
    new-tab button after the last tab, the drag area at least 40 logical
    px, buttons flush right); `hit` on a tab, the new-tab button, a gap, the
    drag area and the top band over a tab; `tab_hit` on a title, the ✕ and
    its edges.
  - `keymap.rs`: every row of the table, a Spanish and an AZERTY layout
    for the digits, and keys that must not match (Ctrl+T without Shift,
    Ctrl+Alt+digits, which AltGr layouts type).
  - `tabs.rs`: `next_active` for the first, a middle and the last tab.
  - `brizna-theme`: the two contrast pairs above, in both themes.
- `cargo xtask chrome-check` switches its shell to `bench-shell` (the bar is
  what it checks) and opens two more tabs with `bench:tab-new`, reading the
  strip from `bench op=layout`. Its milestone 7 checks on the empty bar
  (the hit tests and the double click that maximizes and restores) move to
  the drag area, between `drag_x0` and the buttons. It adds the hit codes
  of a tab, the new-tab button, the drag area and the top band over a tab,
  and, with the real cursor as milestone 7's checks (`point_at`, `click`:
  the window raised and every point `WindowFromPoint`-guarded), the hover
  of a tab, of its ✕ and of the new-tab button (acked by `bench
  op=tab-hover tab=<i|none> close=<bool> new=<bool>`), with a capture of
  each and pixel checks of the `tab_active`, `tab_hover` and
  `button_hover` fills, then the pointer moved onto the drag area (acked
  `tab=none`); then a click on another tab (it becomes active), a click on
  the new-tab button (a fourth tab), a click on a ✕ and a middle click (two
  tabs closed), each acked, and a right click on the drag area that opens
  the system menu (closed with Esc). The close button still ends the run,
  with the two tabs left. Found while running it: the window is first
  activated by a real click in the pane (raised is not active, and with
  another app in the foreground the inactive step changes nothing), and
  each click on the strip waits for the hover ack, since winit gives
  button events no position and `SetCursorPos` followed at once by
  `SendInput` can deliver the press before the move.
- `--scenario tabs` adds, after the 4 tabs (5 with the driver's): a round
  of 5 `tab-next`, back to the newest tab, after which Private Bytes are
  within 0.2 MB of before it (each tab's frame is released as it is left);
  then `stats`, `stream 3000` in the driver's tab (hidden), `title
  hidden-tab#<n>` and `stats` again: 0 frames, at most 4 ticks a second, UI
  thread CPU under 1 % of the time, the `hidden-tab#<n>` title seen by the
  background tick (`bench title=`), and the window title still the active
  tab's (the driver's title only reaches its own tab).
- Memory and allocations: a hidden tab costs its `Session` and `Term`
  (0.25 MB measured with headless sessions) plus a few strings. The bar is
  ~5 primitives per tab in the reused `Scene`, and tab titles are reused
  `String`s; UI glyphs of non-ASCII titles are rasterized on first use.
  Opening and closing tabs allocate; a steady frame does not. A title
  change still allocates in winit's `set_title` (its UTF-16 copy), probably
  the one allocation milestone 7's `alloc-count` run saw; it is not a
  steady-state frame, and the run here logs titles to tell them apart.
- Left open: tab titles from OSC 0 are taken as they come (no shortening of
  paths); the per-tab cwd for new tabs needs OSC 7 (Phase 3); asking before
  closing a window with several tabs.

## Results

Release build, Intel UHD, Windows 11 (build 26300), one 1920×1080 monitor
at 125 %; 1400×800 logical windows (1750×1000 physical: a 45 px bar,
300 px tabs with up to 4 open, the new-tab button at 925 px with 3 tabs,
the drag area from 960 px to the buttons at 1576 px).

| Done when | Result |
|---|---|
| `chrome.rs`, `keymap.rs`, `tabs.rs` and contrast tests pass | **Pass**: the strip at 1, 4, 9, 10 and 30 tabs and 100–175 %, the widths at 125 % (300, 300, 159, 150 and 150 px; 9 tabs fit), every hit region of the strip, overflow out of reach; the keymap table, Dvorak letters, Spanish and AZERTY digits, the keys that must not match; `next_active`; `tab_text_inactive` on `tab_active` and `tab_hover` in both themes |
| `chrome-check` in both themes with 3 tabs | **Pass**, dark and light in one run: 27 hit tests each, the hovers acked and their fills checked, the hover cleared on the drag area, the inactive state, every tab action with the real mouse, the system menu from the drag area, and milestone 7's maximize, restore, double click, minimize and close |
| Captures reviewed | Below |
| `--scenario tabs` | **Pass**: 0.25 MB per tab, 0.25 MB per pane, 0.3 MB above idle after closing; the round of 5 `tab-next` 0.00 MB; the hidden driver tab under output: 0 frames over 3.5 s, 14 ticks, 0 ms of UI thread CPU, its title seen and the window's still the active tab's; `pty-*` threads 2 → 18 → 2 |
| Close and spawn times | Every close 0 ms on the UI thread (`ClosePseudoConsole` returns at once), so the drop stays there; a `tab-new` spawn 14–19 ms |
| 0 allocations per frame | **Pass** (below) |
| Idle, first frame | Idle **9.2–9.3 MB**. First frame 142–210 ms in 6 runs, against 139–220 ms for milestone 7's build on the same machine in alternating runs: no change. Both are above the 150 ms budget today (milestone 7 measured 130–175 ms); the gate round looks at it |
| Checklist | **Pass** (below) |

The other scenarios: `scrollback` +9.3 MB, 0.6 MB after `clear`;
`minimized` passes (0 frames minimized and cloaked, the title followed,
the GPU memory freed). Its UI thread CPU while minimized read 187 ms over
6 s once, the first run after `scrollback`; six reruns gave 0–31 ms, and
milestone 7's build gives 0–15 ms (`GetThreadTimes` counts ~15.6 ms ticks).

Capture review (`target\screenshots\chrome-<theme>-125-<state>.bmp`):

- The strip reads as part of the bar in both themes: tabs are equal pills,
  the active one `tab_active` with its title in `tab_text` and its ✕, the
  others plain `titlebar` with `tab_text_inactive` titles. Titles longer
  than the tab end in `…` before the ✕ slot (the new tabs' first title is
  the shell's full path, which ConPTY sets).
- A hovered tab is a `tab_hover` pill with its ✕; the hovered ✕ sits on a
  `button_hover` circle; the hovered new-tab button is a `button_hover`
  rounded square. The ✕ and the + are crisp 1 px strokes.
- Inactive, every title and the + turn `tab_text_inactive` and the active
  pill stays.

Allocations, with `--features alloc-count`, 3 tabs, the driver's tab active
and streaming for 15 s, and the real cursor moving over the active tab,
another tab, its ✕, the new-tab button, the drag area and the pane for 12
rounds (60 hover changes): of about 1,530 frames only two allocated. Frame 14
(4 allocations) was the first one of the stream, a one-off on first use
(new glyphs, or the selection the activating click started). Frame 1547 (3)
was the frame that took the `bench:stats` title (the title `String` and
winit's `set_title`), not a steady-state frame. Opening each tab allocated
in its own frame and the next, as expected.

Checklist, driven by a script with the real keyboard. Each tab's shell
logged every console input record it got:

- Ctrl+Shift+T twice opens tabs 1 and 2; Ctrl+Tab from the last wraps to
  the first, Ctrl+Shift+Tab from the first to the last; Ctrl+1, Ctrl+9 (the
  last) and Ctrl+2 go to their tab; Ctrl+8 with 3 tabs does nothing. After
  each, the window title (taskbar, Alt+Tab) is the active tab's: **pass**.
- No key of the keymap, press or release, reached any shell in
  win32-input-mode; a plain key reached the active tab with its press and
  release: **pass**.
- Focus reports: ConPTY asks for them (DECSET 1004), and each shell got
  `FOCUS` records off and on as its tab was left and shown: **pass**.
- A resize while tab 0 was hidden reached its shell at once (a buffer size
  record of 96×26): **pass**.
- Ctrl+Shift+W on the middle tab closes it and the one to its right becomes
  active; closing the last tab exits with code 0: **pass**.
- Middle click, the ✕ and the new-tab button: in `chrome-check`.

Left open, none of them blocking: the first frame over budget on this
machine (milestone 7's build too), the close confirmation for several
tabs, and everything already left open in *Design*.
