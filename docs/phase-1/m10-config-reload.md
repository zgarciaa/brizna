# Phase 1, milestone 10 — Config hot-reload

[Phase 1](README.md) · Done 2026-11-18

## Goal

Config hot-reload.

## Design

- A `config-watch` thread (256 KiB stack, one per process) runs
  `ReadDirectoryChangesW` on `%APPDATA%\brizna`, debounces ~100 ms, reparses
  and sends `UserEvent::ConfigChanged`.
- Applied live: font size, line height, padding, cursor shape, scrollback
  lines. Restart required (logged): `gpu`, `shell`, window size. A parse error
  keeps the previous config and reports it.
- The directory is created at startup if missing, so a config written later
  is picked up. Only records naming `config.toml` (case-insensitive) count;
  an editor's temp file + rename arrives as a rename to it. A buffer
  overflow (no records) reloads anyway. The thread blocks in a synchronous
  `ReadDirectoryChangesW` for the life of the process.
- One save brings several notifications, hence several reloads: a reload
  equal to the running config does nothing, and the same error or restart
  notice is logged once. Restart-only fields keep their running values in
  the app's config, so a later DEVICE_LOST recreates the device as before.
- Font or padding changes go through the same path as a DPI change
  (`set_font`, padding, grid fit, PTY resize); a new scrollback cap evicts
  the oldest rows at once (`Term::set_scrollback_lines`, 0 drops them all),
  keeps the view on its row when it survives and drops a selection that
  reached evicted rows.

## Results

Config hot-reload (milestone 10, 2026-11-18): idle 9.1 MB private (28.5 MB
WS) with the extra `config-watch` thread, first frame 133 ms;
`--scenario scrollback` +11.6 MB over idle (88.8 B/line), 3.0 MB above idle
after `clear` (the known residue). Checked live against the debug build,
rewriting `config.toml` while pwsh logs its console size: `scrollback.lines`
1000 → 50 cuts 272 rows to 50 at once; `font.size` 24 refits 93×29 to 67×21
and `window.padding` 40 to 63×19; an invalid value keeps the size and logs
one parse error; changing `gpu` and `window.width` logs one restart notice;
a temp file renamed over `config.toml` (defaults) brings 93×29 back. The
cursor shape change was not checked visually.
