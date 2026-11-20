//! `chrome-check`: drives the title bar of a running terminal and checks it.
//!
//! The shell is `bench-shell`, and two more tabs are opened with
//! `bench:tab-new`, so the bar has three tabs.
//! - Hit tests: `WM_NCHITTEST` sent at points of the top band and its
//!   corners (one over a tab), the drag area, a tab, the gap after it, the
//!   new-tab button, each caption button, the pane and the side and bottom
//!   frames.
//! - Hover: the real cursor is moved onto the maximize and close buttons
//!   (so the system generates the non-client messages), then onto a tab,
//!   its ✕ and the new-tab button, and onto the drag area (the hover must
//!   clear); each state acknowledged by the app's `bench op=chrome` or
//!   `bench op=tab-hover` line and captured.
//! - The inactive bar (`WM_NCACTIVATE`), captured.
//! - Tabs with the real mouse: a click on another tab activates it, the
//!   new-tab button opens a fourth one, a click on a ✕ and a middle click
//!   close two; a right click on the drag area opens the system menu (closed
//!   with Esc).
//! - The buttons and the caption clicked with the real mouse: maximize (the
//!   client area must then be the monitor's work area, with no top band),
//!   restore, a double click on the caption, minimize, and close (the
//!   terminal must exit).
//!
//! The geometry comes from the app's `bench op=layout` line, so nothing is
//! duplicated here. Captures go to
//! `target\screenshots\chrome-<theme>-<scale>-<state>.bmp`. The check moves
//! the mouse: leave the machine alone while it runs.

use crate::screenshot::{SETTLE, capture, theme_named, write_bmp};
use crate::{Commands, Launched, Opts, Scenario, client_size, field, show, terminal_exe, window_of, workspace_root};
use brizna_theme::{Rgba, Theme};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, HTBOTTOM, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT,
    HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic,
    IsWindowVisible, SW_RESTORE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetCursorPos, SetWindowPos, WM_NCACTIVATE,
    WM_NCHITTEST, WindowFromPoint,
};
use windows::core::w;

const TIMEOUT: Duration = Duration::from_secs(10);

/// The bar's geometry, from `bench op=layout bar=<px> buttons=<x> ...`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    bar: i32,
    buttons: i32,
    button_w: i32,
    band: i32,
    tab_x0: i32,
    tab_w: i32,
    tab_pitch: i32,
    tabs: i32,
    new_tab: i32,
    new_w: i32,
    drag_x0: i32,
    /// The pill's distance to the bar's top and bottom.
    pill: i32,
    /// The ✕ slot's left edge from its tab's left edge, and its side.
    close_dx: i32,
    close_w: i32,
}

impl Layout {
    fn parse(line: &str) -> Option<Self> {
        let get = |k| field(line, k).map(|v| v as i32);
        Some(Self {
            bar: get("bar")?,
            buttons: get("buttons")?,
            button_w: get("button_w")?,
            band: get("band")?,
            tab_x0: get("tab_x0")?,
            tab_w: get("tab_w")?,
            tab_pitch: get("tab_pitch")?,
            tabs: get("tabs")?,
            new_tab: get("new_tab")?,
            new_w: get("new_w")?,
            drag_x0: get("drag_x0")?,
            pill: get("pill")?,
            close_dx: get("close_dx")?,
            close_w: get("close_w")?,
        })
    }

    /// Below the top band, in the middle of what is left of the bar.
    fn mid_y(&self) -> i32 {
        (self.band + self.bar) / 2
    }

    /// Center of button `i` (0 minimize, 1 maximize, 2 close), below the
    /// top band.
    fn button(&self, i: i32) -> (i32, i32) {
        (self.buttons + i * self.button_w + self.button_w / 2, self.mid_y())
    }

    /// A point of the drag area, below the top band.
    fn caption(&self) -> (i32, i32) {
        ((self.drag_x0 + self.buttons) / 2, self.mid_y())
    }

    fn tab_x(&self, i: i32) -> i32 {
        self.tab_x0 + i * self.tab_pitch
    }

    /// The middle of tab `i`'s title area, below the top band.
    fn tab(&self, i: i32) -> (i32, i32) {
        (self.tab_x(i) + self.close_dx / 2, self.mid_y())
    }

    /// A pixel of tab `i`'s pill that no text covers: just inside its top.
    fn tab_fill(&self, i: i32) -> (i32, i32) {
        (self.tab_x(i) + self.close_dx / 2, self.pill + 2)
    }

    /// Center of tab `i`'s ✕ slot.
    fn close(&self, i: i32) -> (i32, i32) {
        (self.tab_x(i) + self.close_dx + self.close_w / 2, (self.bar - self.close_w + 1) / 2 + self.close_w / 2)
    }

    fn new_tab_center(&self) -> (i32, i32) {
        (self.new_tab + self.new_w / 2, self.bar / 2)
    }
}

fn wait_layout(t: &mut Launched) -> Result<Layout, String> {
    let line = t.wait_line("bench op=layout ", TIMEOUT)?.ok_or("no `bench op=layout` line")?;
    Layout::parse(&line).ok_or_else(|| format!("bad layout line: {line}"))
}

/// Waits for an ack line; reports it and returns whether it came.
fn ack(t: &mut Launched, prefix: &str, what: &str) -> Result<bool, String> {
    let ok = t.wait_line(prefix, TIMEOUT)?.is_some();
    println!("  {what}: acked {}", verdict(ok));
    Ok(ok)
}

fn screen(hwnd: HWND, x: i32, y: i32) -> POINT {
    let mut p = POINT { x, y };
    let _ = unsafe { ClientToScreen(hwnd, &mut p) };
    p
}

/// `WM_NCHITTEST` at a client point.
fn hit_at(hwnd: HWND, x: i32, y: i32) -> u32 {
    let p = screen(hwnd, x, y);
    let lp = (p.x as u16 as u32 | (p.y as u16 as u32) << 16) as i32 as isize;
    unsafe { SendMessageW(hwnd, WM_NCHITTEST, None, Some(LPARAM(lp))) }.0 as u32
}

fn hit_name(code: u32) -> &'static str {
    match code {
        HTCLIENT => "HTCLIENT",
        HTCAPTION => "HTCAPTION",
        HTMINBUTTON => "HTMINBUTTON",
        HTMAXBUTTON => "HTMAXBUTTON",
        HTCLOSE => "HTCLOSE",
        HTTOP => "HTTOP",
        HTTOPLEFT => "HTTOPLEFT",
        HTTOPRIGHT => "HTTOPRIGHT",
        HTLEFT => "HTLEFT",
        HTRIGHT => "HTRIGHT",
        HTBOTTOM => "HTBOTTOM",
        _ => "other",
    }
}

fn verdict(ok: bool) -> &'static str {
    if ok { "OK" } else { "FAIL" }
}

/// Moves the real cursor to a client point; fails if another window covers
/// it there.
fn point_at(hwnd: HWND, x: i32, y: i32) -> Result<(), String> {
    let p = screen(hwnd, x, y);
    unsafe {
        let under = GetAncestor(WindowFromPoint(p), GA_ROOT);
        if under != hwnd {
            return Err(format!("another window covers the terminal at ({x}, {y}); leave it on top"));
        }
        SetCursorPos(p.x, p.y).map_err(|e| format!("SetCursorPos: {e}"))
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } },
    };
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

/// A click at the cursor with the button whose down and up flags these are.
fn click_with(down: MOUSE_EVENT_FLAGS, up: MOUSE_EVENT_FLAGS) {
    mouse(down);
    std::thread::sleep(Duration::from_millis(30));
    mouse(up);
}

/// A left click at the cursor.
fn click() {
    click_with(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
}

/// A press and release of `vk`.
fn key(vk: VIRTUAL_KEY) {
    let input = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    };
    unsafe { SendInput(&[input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
}

/// A popup menu (the system menu) is open.
fn menu_open() -> bool {
    unsafe { FindWindowW(w!("#32768"), None) }.is_ok_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
}

fn wait_for(cond: impl Fn() -> bool) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < TIMEOUT {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// The client area in screen coordinates and the work area of its monitor.
fn client_and_work_area(hwnd: HWND) -> (RECT, RECT) {
    let mut c = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut c) };
    let tl = screen(hwnd, c.left, c.top);
    let br = screen(hwnd, c.right, c.bottom);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) };
    (RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y }, mi.rcWork)
}

fn rgb(c: Rgba) -> (u8, u8, u8) {
    (c.r(), c.g(), c.b())
}

/// Captures the window into `chrome-<theme>-<scale>-<state>.bmp` and checks
/// the color of each `(x, y, expected, what)`.
fn capture_check(
    hwnd: HWND,
    dir: &Path,
    theme: &str,
    scale: u32,
    state: &str,
    checks: &[(i32, i32, Rgba, &str)],
) -> Result<bool, String> {
    let (w, _, px) = capture(hwnd)?;
    let name = format!("chrome-{theme}-{scale}-{state}.bmp");
    write_bmp(&dir.join(&name), w, px.len() as u32 / 4 / w, &px)?;
    println!("  {name}");
    let mut ok = true;
    for &(x, y, want, what) in checks {
        let i = (y as usize * w as usize + x as usize) * 4;
        let got = (px[i + 2], px[i + 1], px[i]);
        let pass = got == rgb(want);
        ok &= pass;
        println!(
            "    {what} at ({x}, {y}): #{:02x}{:02x}{:02x}, expected #{:02x}{:02x}{:02x}  {}",
            got.0,
            got.1,
            got.2,
            want.r(),
            want.g(),
            want.b(),
            verdict(pass)
        );
    }
    Ok(ok)
}

pub fn chrome_check(args: &[String]) -> Result<bool, String> {
    let mut themes = vec!["dark", "light"];
    let mut opts = Opts { build: true, settle: 0, exe: None, budget: None, scenario: Scenario::Idle, lines: 0 };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--theme" => {
                let t = it.next().map(String::as_str).filter(|t| theme_named(t).is_some());
                themes = vec![t.ok_or("--theme needs dark or light")?];
            }
            "--no-build" => opts.build = false,
            "--exe" => opts.exe = Some(it.next().ok_or("--exe needs a path")?.into()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let exe = terminal_exe(&opts)?;
    // Physical px everywhere: client points, screen points, the cursor.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut cursor = POINT::default();
    let _ = unsafe { GetCursorPos(&mut cursor) };
    let mut ok = true;
    for theme in themes {
        let r = check_theme(&exe, theme);
        let _ = unsafe { SetCursorPos(cursor.x, cursor.y) };
        ok &= r?;
    }
    Ok(ok)
}

/// The config of a run: the theme, and `bench-shell` driven through `dir`.
fn write_config(dir: &Path, theme: &str) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    // TOML literal strings: no escaping needed for Windows paths.
    let config = format!(
        "theme = '{theme}'\n\n[window]\nwidth = 1400\nheight = 800\n\n[shell]\nprogram = '{}'\nargs = ['bench-shell', '{}']\n",
        me.display(),
        dir.display()
    );
    std::fs::write(dir.join("brizna").join("config.toml"), config).map_err(|e| format!("write config: {e}"))
}

/// Opens a tab through the driver: the layout changes, then the ack.
fn tab_new(t: &mut Launched, cmds: &mut Commands) -> Result<Layout, String> {
    cmds.send(&format!("title tab-new#{}", cmds.next))?;
    let l = wait_layout(t)?;
    t.wait_line("bench op=tab-new ", TIMEOUT)?.ok_or("no ack for bench:tab-new")?;
    Ok(l)
}

fn check_theme(exe: &Path, theme: &str) -> Result<bool, String> {
    let t_theme: &Theme = theme_named(theme).unwrap();
    let dir = workspace_root().join("target").join("chrome-check");
    let shots = workspace_root().join("target").join("screenshots");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    std::fs::create_dir_all(&shots).map_err(|e| format!("create {}: {e}", shots.display()))?;
    write_config(&dir, theme)?;

    let mut t = Launched::spawn(exe, &[("APPDATA", &dir)])?;
    wait_layout(&mut t)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    tab_new(&mut t, &mut cmds)?;
    let mut l = tab_new(&mut t, &mut cmds)?;
    let t0 = Instant::now();
    let hwnd = loop {
        match window_of(t.pid) {
            Some(h) if client_size(h).0 > 0 => break h,
            _ if t0.elapsed() > TIMEOUT => return Err("no visible window found for the terminal".into()),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // A window launched from the background may open behind others: raise
    // it, so the cursor and the clicks reach it.
    for after in [HWND_TOPMOST, HWND_NOTOPMOST] {
        let _ = unsafe { SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE) };
    }
    let scale = unsafe { GetDpiForWindow(hwnd) } * 100 / 96;
    std::thread::sleep(SETTLE);
    let (w, h) = client_size(hwnd);
    let (w, h) = (w as i32, h as i32);
    // Raised is not active: another app may keep the foreground, and then
    // the inactive step changes nothing. A real click in the pane activates
    // the window (an empty selection in the driver's tab).
    point_at(hwnd, w / 2, h * 3 / 4)?;
    click();
    let _ = t.wait_line("bench op=focus focused=true", Duration::from_secs(1))?;
    println!("chrome-check: {theme} at {scale} %, client {w}x{h}, {l:?}");
    let mut ok = l.tabs == 3;

    // Hit tests.
    let (cx, cy) = l.caption();
    let (tx, ty) = l.tab(0);
    let (nx, ny) = l.new_tab_center();
    let mut hits = vec![
        ("top band", cx, 0, HTTOP),
        ("top band, last row", cx, l.band - 1, HTTOP),
        ("top-left corner", 0, 0, HTTOPLEFT),
        ("top-right corner", w - 1, 0, HTTOPRIGHT),
        ("top band over close", w - l.button_w / 2, 0, HTTOP),
        ("top band over a tab", tx, 0, HTTOP),
        ("drag area", cx, cy, HTCAPTION),
        ("drag area, first row below the band", cx, l.band, HTCAPTION),
        ("drag area, last row", cx, l.bar - 1, HTCAPTION),
        ("drag area, left column", l.drag_x0, cy, HTCAPTION),
        ("left of minimize", l.buttons - 1, cy, HTCAPTION),
        ("minimize, left column", l.buttons, cy, HTMINBUTTON),
        ("left of the first tab", l.tab_x0 - 1, cy, HTCAPTION),
        ("tab 0", tx, ty, HTCLIENT),
        ("tab 0, first row below the band", tx, l.band, HTCLIENT),
        ("tab 0's ✕", l.close(0).0, l.close(0).1, HTCLIENT),
        ("gap after tab 0", l.tab_x0 + l.tab_w, cy, HTCAPTION),
        ("tab 2", l.tab(2).0, cy, HTCLIENT),
        ("new-tab button", nx, ny, HTCLIENT),
        ("pane, first row", cx, l.bar, HTCLIENT),
        ("pane", w / 2, (l.bar + h) / 2, HTCLIENT),
        ("left frame", -2, h / 2, HTLEFT),
        ("right frame", w + 1, h / 2, HTRIGHT),
        ("bottom frame", w / 2, h + 1, HTBOTTOM),
    ];
    for (i, code) in [HTMINBUTTON, HTMAXBUTTON, HTCLOSE].into_iter().enumerate() {
        let (x, y) = l.button(i as i32);
        hits.push((["minimize", "maximize", "close"][i], x, y, code));
    }
    for (what, x, y, want) in hits {
        let got = hit_at(hwnd, x, y);
        ok &= got == want;
        println!("  hit {what} ({x}, {y}): {}, expected {}  {}", hit_name(got), hit_name(want), verdict(got == want));
    }

    // Hover with the real cursor: the caption buttons.
    let titlebar = t_theme.titlebar;
    let bar_px = (cx, l.bar - 2, titlebar, "drag area");
    let (ax, ay) = l.tab_fill(2);
    let (ix, iy) = l.tab_fill(0);
    let active_px = (ax, ay, t_theme.tab_active, "active tab");
    ok &= capture_check(hwnd, &shots, theme, scale, "idle", &[
        bar_px,
        active_px,
        (ix, iy, titlebar, "inactive tab"),
    ])?;
    for (i, name) in [(1, "max"), (2, "close")] {
        let (x, y) = l.button(i);
        point_at(hwnd, x, y)?;
        ok &= ack(&mut t, &format!("bench op=chrome hover={name} "), &format!("hover {name}"))?;
        std::thread::sleep(SETTLE);
        // A corner of the button, away from the icon.
        let corner = (l.buttons + i * l.button_w + 2, l.bar - 2);
        let fill = if i == 2 { t_theme.close_hover } else { t_theme.button_hover.over(titlebar) };
        ok &= capture_check(hwnd, &shots, theme, scale, &format!("hover-{name}"), &[
            (corner.0, corner.1, fill, "hovered button"),
            bar_px,
        ])?;
    }
    point_at(hwnd, w / 2, (l.bar + h) / 2)?;
    ok &= ack(&mut t, "bench op=chrome hover=none ", "hover leaves")?;

    // Hover on the strip: a tab, its ✕, the new-tab button.
    point_at(hwnd, tx, ty)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=0 close=false new=false", "hover tab 0")?;
    std::thread::sleep(SETTLE);
    ok &= capture_check(hwnd, &shots, theme, scale, "hover-tab", &[
        (ix, iy, t_theme.tab_hover, "hovered tab"),
        active_px,
    ])?;
    let (kx, ky) = l.close(0);
    point_at(hwnd, kx, ky)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=0 close=true new=false", "hover tab 0's ✕")?;
    std::thread::sleep(SETTLE);
    // Inside the circle, off the ✕'s strokes.
    let circle = t_theme.button_hover.over(t_theme.tab_hover);
    ok &= capture_check(hwnd, &shots, theme, scale, "hover-tab-close", &[
        (kx, ky - l.close_w * 3 / 10, circle, "hovered ✕"),
        (ix, iy, t_theme.tab_hover, "its tab"),
    ])?;
    point_at(hwnd, nx, ny)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=none close=false new=true", "hover new-tab button")?;
    std::thread::sleep(SETTLE);
    let new_px = (l.new_tab + 3, (l.bar - l.new_w + 1) / 2 + l.new_w / 2);
    ok &= capture_check(hwnd, &shots, theme, scale, "hover-new-tab", &[(
        new_px.0,
        new_px.1,
        t_theme.button_hover.over(titlebar),
        "hovered new-tab button",
    )])?;
    // Onto the drag area (`HTCAPTION`): the client area's leave clears it.
    point_at(hwnd, cx, cy)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=none close=false new=false", "hover leaves for the drag area")?;

    // Inactive.
    unsafe { SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(0)), None) };
    let inactive = t.wait_line("bench op=focus focused=false", TIMEOUT)?.is_some();
    std::thread::sleep(SETTLE);
    ok &= inactive && capture_check(hwnd, &shots, theme, scale, "inactive", &[bar_px, active_px])?;
    unsafe { SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(1)), None) };
    let active = t.wait_line("bench op=focus focused=true", TIMEOUT)?.is_some();
    ok &= active;
    println!("  inactive and back: {}", verdict(inactive && active));

    // Tabs with the real mouse. Each click waits for the hover ack: winit
    // gives buttons no position, so the app must have seen the pointer
    // arrive (`SetCursorPos` and an immediate `SendInput` can race).
    point_at(hwnd, tx, ty)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=0 close=false", "hover tab 0")?;
    click();
    ok &= ack(&mut t, "bench op=tab-active active=0 tabs=3", "click on tab 0 activates it")?;
    point_at(hwnd, nx, ny)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=none close=false new=true", "hover new-tab button")?;
    click();
    l = wait_layout(&mut t)?;
    ok &= ack(&mut t, "bench op=tab-new ", "click on the new-tab button opens a tab")?;
    ok &= ack(&mut t, "bench op=tab-active active=3 tabs=4", "the new tab is active")?;
    // Tab 1's ✕ shows under the pointer.
    let (kx, ky) = l.close(1);
    point_at(hwnd, kx, ky)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=1 close=true", "hover tab 1's ✕")?;
    click();
    l = wait_layout(&mut t)?;
    ok &= ack(&mut t, "bench op=close ", "click on tab 1's ✕ closes it")?;
    let (mx, my) = l.tab(0);
    point_at(hwnd, mx, my)?;
    ok &= ack(&mut t, "bench op=tab-hover tab=0 close=false", "hover tab 0")?;
    click_with(MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP);
    l = wait_layout(&mut t)?;
    ok &= ack(&mut t, "bench op=close ", "middle click on tab 0 closes it")?;
    ok &= l.tabs == 2;
    std::thread::sleep(SETTLE);
    ok &= capture_check(hwnd, &shots, theme, scale, "two-tabs", &[bar_px])?;
    // The system menu from the drag area, closed with Esc.
    let (cx, cy) = l.caption();
    point_at(hwnd, cx, cy)?;
    click_with(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP);
    let opened = wait_for(menu_open);
    key(VK_ESCAPE);
    let closed = wait_for(|| !menu_open());
    ok &= opened && closed;
    println!("  right click on the drag area opens the system menu, Esc closes it: {}", verdict(opened && closed));

    // Maximize with the button.
    let (x, y) = l.button(1);
    point_at(hwnd, x, y)?;
    click();
    let lm = wait_layout(&mut t)?;
    std::thread::sleep(SETTLE);
    let (client, work) = client_and_work_area(hwnd);
    let fits = client == work;
    ok &= fits;
    println!(
        "  maximized: client ({}, {})-({}, {}), work area ({}, {})-({}, {})  {}",
        client.left,
        client.top,
        client.right,
        client.bottom,
        work.left,
        work.top,
        work.right,
        work.bottom,
        verdict(fits)
    );
    let top = hit_at(hwnd, lm.caption().0, 0);
    ok &= top == HTCAPTION;
    println!("  maximized, top row: {}, expected HTCAPTION  {}", hit_name(top), verdict(top == HTCAPTION));
    let top_tab = hit_at(hwnd, lm.tab(0).0, 0);
    ok &= top_tab == HTCLIENT;
    println!("  maximized, top row over a tab: {}, expected HTCLIENT  {}", hit_name(top_tab), verdict(top_tab == HTCLIENT));
    ok &= capture_check(hwnd, &shots, theme, scale, "maximized", &[(lm.caption().0, 0, titlebar, "top row")])?;
    // Restore with the same button.
    let (x, y) = lm.button(1);
    point_at(hwnd, x, y)?;
    click();
    let lr = wait_layout(&mut t)?;
    ok &= lr == l;
    println!("  restored by the button: {}", verdict(lr == l));
    // A double click on the drag area maximizes and restores.
    let (x, y) = l.caption();
    for (what, want) in [("maximizes", lm), ("restores", l)] {
        std::thread::sleep(SETTLE);
        point_at(hwnd, x, y)?;
        click();
        std::thread::sleep(Duration::from_millis(60));
        click();
        let got = wait_layout(&mut t)?;
        ok &= got == want;
        println!("  double click on the drag area {what}: {}", verdict(got == want));
    }
    // Minimize with the button, then restore.
    std::thread::sleep(SETTLE);
    let (x, y) = l.button(0);
    point_at(hwnd, x, y)?;
    click();
    let minimized = t.wait_line("bench op=minimized", TIMEOUT)?.is_some() && unsafe { IsIconic(hwnd) }.as_bool();
    ok &= minimized;
    println!("  minimized by the button: {}", verdict(minimized));
    show(hwnd, SW_RESTORE);
    let restored = t.wait_line("bench op=restored ", TIMEOUT)?.is_some();
    ok &= restored;
    println!("  restored: {}", verdict(restored));
    // Close with the button: the terminal exits, both tabs with it.
    std::thread::sleep(SETTLE);
    let (x, y) = l.button(2);
    point_at(hwnd, x, y)?;
    click();
    let t0 = Instant::now();
    let exited = loop {
        match t.child.try_wait() {
            Ok(Some(st)) => break Some(st),
            _ if t0.elapsed() > TIMEOUT => break None,
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let closed = exited.is_some_and(|s| s.success());
    ok &= closed;
    println!("  closed by the button: {exited:?}  {}", verdict(closed));
    let (_, log) = t.finish();
    crate::print_log(&log);
    Ok(ok)
}
