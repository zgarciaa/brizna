# Phase 1, milestone 9 — win32-input-mode

[Phase 1](README.md) · Done 2026-11-18

## Goal

win32-input-mode.

## Design

- Track `CSI ? 9001 h/l`. While on, encode key press **and** release as
  `CSI Vk;Sc;Uc;Kd;Cs;Rc _`: scancode from winit's `PhysicalKeyExtScancode`,
  VK from `MapVirtualKeyW(MAPVK_VSC_TO_VK_EX)`, `Cs` from modifiers and lock
  keys. IME commits are sent as plain text. Otherwise the xterm encoder is used.
- ConPTY sends `CSI ? 9001 h` at startup, so with pwsh (and WSL, through
  conhost) every key takes this path; conhost turns the records back into
  VT for VT-input clients.
- VK: the scan code cannot tell a numpad digit under NumLock from Home and
  similar keys, so winit's message hook (`with_msg_hook`) keeps the last
  `WM_(SYS)KEY{DOWN,UP}` and its VK is used when its scan code matches the
  event (`win32key.rs`); `MapVirtualKeyW` (left/right folded) is the
  fallback. Modifiers alone are sent too (VK_SHIFT/CONTROL/MENU).
- `Uc` is winit's `text_with_all_modifiers` on presses (Ctrl+C → 3,
  Ctrl+Backspace → 0x7F, AltGr+Q → `@`, a dead key → 0, then the composed
  char on the next key) and 0 on releases. `Cs` comes from `GetKeyState`,
  which matches the message being dispatched, plus `ENHANCED_KEY` for 0xE0
  scan codes. AltGr gives `LEFT_CTRL | RIGHT_ALT` (winit drops the fake
  LCtrl press itself). `Rc` is 1 (autorepeat arrives as separate events).
- Sent as plain text instead: keys without a scan code (`VK_PACKET`, emoji
  panel) and presses producing more than one UTF-16 unit (a dead key plus a
  key it does not combine with). Paste, mouse and focus reports stay plain
  VT; conhost accepts both mixed.
- Clipboard and scrollback keys are still handled locally on press (their
  releases are sent, which is harmless). Synthetic key events (keys held
  while focus changes) are ignored, and only presses of non-modifier keys
  scroll to the prompt and clear the selection, so Shift + click still
  extends it.

## Results

win32-input-mode (milestone 9, 2026-11-18): idle 9.1 MB private (28.5 MB
WS), first frame 149 ms; `--scenario scrollback` +11.4 MB over idle
(88.8 B/line), 2.8 MB above idle after `clear`: unchanged. Checked live with
real keystrokes (`keybd_event`, Latin American layout) into the debug build:
`[Console]::ReadKey` in pwsh sees `a`, Shift+A, Ctrl+Backspace (char 127,
Control), NumPad7 under NumLock, Ctrl+C (char 3), AltGr+Q (`@`, Alt+Control),
the dead acute (Oem1, char 0) then `á` on A, Escape, F5, Ctrl+Shift+Left and
Enter. PSReadLine `ReadLine` returns `uno tres` for `uno dos`, Ctrl+Backspace,
`tres`; `aXb` for `ab`, Left, `X`; `@á`; and Ctrl+Left moves by words. A WSL
program in raw mode reads `a ESC[A ^C ESC b á ESC[1;5D ESC[15~ \r DEL \b`
(the last one Ctrl+Backspace), and Ctrl+V pastes UTF-8 text into PSReadLine.
