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
//! - Tab drags with the real mouse (down, steps, up): tab 0 to the third
//!   slot (the order acked), and a drag cancelled with Esc.
//! - Tabs with the real mouse: a click on another tab activates it, the
//!   new-tab button opens a fourth one, a click on a ✕ and a middle click
//!   close two (their widths stay frozen until the pointer leaves the
//!   strip); a right click on the drag area opens the system menu (closed
//!   with Esc).
//! - Overflow: 20 tabs, the last one active and whole, nothing drawn outside
//!   the strip (also with a tab cut at its end, hovered); wheel notches
//!   over it; a drag to each end, which scrolls the strip there; down to 6
//!   tabs and three of them closed by clicks on one spot (frozen widths).
//! - Splits on the driver's tab (right, then down): the divider color, the
//!   dim over the unfocused driver's pane (a block of reverse-video cells
//!   it prints), the resize cursors over both dividers (`GetCursorInfo`), a
//!   drag of the vertical divider 5 columns left and a click that focuses
//!   the driver's pane, with the real mouse.
//! - The scrollbar in the driver's pane: a few screens printed,
//!   `bench:scroll-page` shows the thumb (its color over the background);
//!   with the real mouse, the thumb dragged to the top and a press on the
//!   track below it; `bench:scroll-end`, the thumb gone about 1 s later,
//!   and no frames while nothing changes.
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
use crate::{
    Commands, Conpty, Launched, Opts, Scenario, client_size, field, show, terminal_exe, window_of, workspace_root,
};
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
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSORINFO, FindWindowW, GA_ROOT, GetAncestor, GetClassNameW, GetClientRect, GetCursorInfo, GetCursorPos, HTBOTTOM,
    HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_SIZENS, IDC_SIZEWE, IsIconic, IsWindowVisible, LoadCursorW,
    SW_RESTORE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetCursorPos, SetWindowPos, WM_NCACTIVATE, WM_NCHITTEST,
    WindowFromPoint,
};
use windows::core::{PCWSTR, w};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);

/// The bar's geometry, from `bench op=layout bar=<px> buttons=<x> ...`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Layout {
    pub(crate) bar: i32,
    pub(crate) buttons: i32,
    pub(crate) button_w: i32,
    pub(crate) band: i32,
    pub(crate) tab_x0: i32,
    pub(crate) tab_w: i32,
    pub(crate) tab_pitch: i32,
    pub(crate) tabs: i32,
    pub(crate) new_tab: i32,
    pub(crate) new_w: i32,
    pub(crate) drag_x0: i32,
    /// The pill's distance to the bar's top and bottom.
    pub(crate) pill: i32,
    /// The ✕ slot's left edge from its tab's left edge, and its side.
    pub(crate) close_dx: i32,
    pub(crate) close_w: i32,
    /// The visible strip's width from `tab_x0`, its scroll and how far it
    /// can scroll.
    pub(crate) strip_w: i32,
    pub(crate) scroll: i32,
    pub(crate) max_scroll: i32,
    /// The tab width is frozen (after a close with the ✕): 0 or 1.
    pub(crate) frozen: i32,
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
            strip_w: get("strip_w")?,
            scroll: get("scroll")?,
            max_scroll: get("max_scroll")?,
            frozen: get("frozen")?,
        })
    }

    /// Below the top band, in the middle of what is left of the bar.
    pub(crate) fn mid_y(&self) -> i32 {
        (self.band + self.bar) / 2
    }

    /// Center of button `i` (0 minimize, 1 maximize, 2 close), below the
    /// top band.
    pub(crate) fn button(&self, i: i32) -> (i32, i32) {
        (self.buttons + i * self.button_w + self.button_w / 2, self.mid_y())
    }

    /// A point of the drag area, below the top band.
    pub(crate) fn caption(&self) -> (i32, i32) {
        ((self.drag_x0 + self.buttons) / 2, self.mid_y())
    }

    /// Left edge of tab `i`, with the scroll.
    fn tab_x(&self, i: i32) -> i32 {
        self.tab_x0 + i * self.tab_pitch - self.scroll
    }

    fn strip_end(&self) -> i32 {
        self.tab_x0 + self.strip_w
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

pub(crate) fn wait_layout(t: &mut Launched) -> Result<Layout, String> {
    let line = t.wait_line("bench op=layout ", TIMEOUT)?.ok_or("no `bench op=layout` line")?;
    Layout::parse(&line).ok_or_else(|| format!("bad layout line: {line}"))
}

/// Waits for a layout that `want` accepts, skipping the others (each
/// scroll step logs one).
fn wait_layout_until(t: &mut Launched, what: &str, want: impl Fn(&Layout) -> bool) -> Result<Layout, String> {
    let t0 = Instant::now();
    while let Some(left) = TIMEOUT.checked_sub(t0.elapsed()) {
        let Some(line) = t.wait_line("bench op=layout ", left)? else { break };
        let l = Layout::parse(&line).ok_or_else(|| format!("bad layout line: {line}"))?;
        if want(&l) {
            return Ok(l);
        }
    }
    Err(format!("no layout with {what}"))
}

/// Waits for an ack line; reports it and returns whether it came.
fn ack(t: &mut Launched, prefix: &str, what: &str) -> Result<bool, String> {
    let ok = t.wait_line(prefix, TIMEOUT)?.is_some();
    println!("  {what}: acked {}", verdict(ok));
    Ok(ok)
}

pub(crate) fn screen(hwnd: HWND, x: i32, y: i32) -> POINT {
    let mut p = POINT { x, y };
    let _ = unsafe { ClientToScreen(hwnd, &mut p) };
    p
}

/// `WM_NCHITTEST` at a client point.
pub(crate) fn hit_at(hwnd: HWND, x: i32, y: i32) -> u32 {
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

pub(crate) fn verdict(ok: bool) -> &'static str {
    if ok { "OK" } else { "FAIL" }
}

/// Brings the window to the top, so the cursor and the clicks reach it (a
/// window launched from the background, or restored, may be behind others).
pub(crate) fn raise(hwnd: HWND) {
    for after in [HWND_TOPMOST, HWND_NOTOPMOST] {
        let _ = unsafe { SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE) };
    }
}

/// Moves the real cursor to a client point; fails if another window covers
/// it there.
pub(crate) fn point_at(hwnd: HWND, x: i32, y: i32) -> Result<(), String> {
    let p = screen(hwnd, x, y);
    unsafe {
        let under = GetAncestor(WindowFromPoint(p), GA_ROOT);
        if under != hwnd {
            let mut class = [0u16; 128];
            let n = GetClassNameW(under, &mut class).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            return Err(format!("another window ({class}) covers the terminal at ({x}, {y}); leave it on top"));
        }
        SetCursorPos(p.x, p.y).map_err(|e| format!("SetCursorPos: {e}"))
    }
}

pub(crate) fn mouse(flags: MOUSE_EVENT_FLAGS) {
    let input =
        INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } } };
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

/// A click at the cursor with the button whose down and up flags these are.
fn click_with(down: MOUSE_EVENT_FLAGS, up: MOUSE_EVENT_FLAGS) {
    mouse(down);
    std::thread::sleep(Duration::from_millis(30));
    mouse(up);
}

/// Moves the cursor from `x0` to `x1` at height `y` in steps, with the
/// button held or not.
fn drag_to(hwnd: HWND, x0: i32, x1: i32, y: i32) -> Result<(), String> {
    for k in 1..=12 {
        point_at(hwnd, x0 + (x1 - x0) * k / 12, y)?;
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

/// `n` notches of the vertical wheel at the cursor, up (away from the user)
/// when positive.
fn wheel(n: i32) {
    for _ in 0..n.abs() {
        let data = if n > 0 { 120i32 } else { -120 };
        let mi = MOUSEINPUT { dwFlags: MOUSEEVENTF_WHEEL, mouseData: data as u32, ..Default::default() };
        let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } };
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A left click at the cursor.
pub(crate) fn click() {
    click_with(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
}

/// A press and release of `vk`.
pub(crate) fn key(vk: VIRTUAL_KEY) {
    let input = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    };
    unsafe { SendInput(&[input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
}

/// A popup menu (the system menu) is open.
pub(crate) fn menu_open() -> bool {
    unsafe { FindWindowW(w!("#32768"), None) }.is_ok_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
}

pub(crate) fn wait_for(cond: impl Fn() -> bool) -> bool {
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
pub(crate) fn client_and_work_area(hwnd: HWND) -> (RECT, RECT) {
    let mut c = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut c) };
    let tl = screen(hwnd, c.left, c.top);
    let br = screen(hwnd, c.right, c.bottom);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) };
    (RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y }, mi.rcWork)
}

pub(crate) fn rgb(c: Rgba) -> (u8, u8, u8) {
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
    capture_regions(hwnd, dir, theme, scale, state, checks, &[])
}

/// A region of client px, `x0..x1` × `y0..y1`, that must be all one color.
type Region<'a> = (i32, i32, i32, i32, Rgba, &'a str);

/// `capture_check`, and every pixel of each region.
fn capture_regions(
    hwnd: HWND,
    dir: &Path,
    theme: &str,
    scale: u32,
    state: &str,
    checks: &[(i32, i32, Rgba, &str)],
    regions: &[Region],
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
    for &(x0, x1, y0, y1, want, what) in regions {
        let h = px.len() as i32 / 4 / w as i32;
        let off = (x0.max(0)..x1.min(w as i32))
            .flat_map(|x| (y0.max(0)..y1.min(h)).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                let i = (y as usize * w as usize + x as usize) * 4;
                (px[i + 2], px[i + 1], px[i]) != rgb(want)
            })
            .count();
        ok &= off == 0;
        let (r, g, b) = rgb(want);
        println!("    {what}, ({x0}, {y0})-({x1}, {y1}): {off} px off #{r:02x}{g:02x}{b:02x}  {}", verdict(off == 0));
    }
    Ok(ok)
}

pub fn chrome_check(args: &[String]) -> Result<bool, String> {
    let mut themes = vec!["dark", "light"];
    let mut verbose = false;
    let mut opts = Opts {
        build: true,
        settle: 0,
        exe: None,
        budget: None,
        scenario: Scenario::Idle,
        lines: 0,
        conpty: Conpty::Inbox,
        startup: Default::default(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--theme" => {
                let t = it.next().map(String::as_str).filter(|t| theme_named(t).is_some());
                themes = vec![t.ok_or("--theme needs dark or light")?];
            }
            "--no-build" => opts.build = false,
            // Every line the terminal logged, `bench` ones too (the order of
            // `alloc-count` lines among the steps).
            "--verbose" => verbose = true,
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
        let r = check_theme(&exe, theme, verbose);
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

fn check_theme(exe: &Path, theme: &str, verbose: bool) -> Result<bool, String> {
    let t_theme: &Theme = theme_named(theme).unwrap();
    let dir = workspace_root().join("target").join("chrome-check");
    let shots = workspace_root().join("target").join("screenshots");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    std::fs::create_dir_all(&shots).map_err(|e| format!("create {}: {e}", shots.display()))?;
    write_config(&dir, theme)?;

    let mut t = Launched::spawn(exe, &[("APPDATA", &dir)])?;
    t.log_matched = verbose;
    // The log is printed also when a step fails midway.
    let r = drive(&mut t, &dir, &shots, theme, t_theme);
    let (_, log) = t.finish();
    if verbose {
        log.iter().for_each(|l| println!("  log: {l}"));
    } else {
        crate::print_log(&log);
    }
    r
}

fn drive(t: &mut Launched, dir: &Path, shots: &Path, theme: &str, t_theme: &Theme) -> Result<bool, String> {
    wait_layout(t)?;
    let mut cmds = Commands { dir: dir.to_path_buf(), next: 0 };
    tab_new(t, &mut cmds)?;
    let mut l = tab_new(t, &mut cmds)?;
    let t0 = Instant::now();
    let hwnd = loop {
        match window_of(t.pid) {
            Some(h) if client_size(h).0 > 0 => break h,
            _ if t0.elapsed() > TIMEOUT => return Err("no visible window found for the terminal".into()),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    raise(hwnd);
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
    ok &= capture_check(hwnd, shots, theme, scale, "idle", &[bar_px, active_px, (ix, iy, titlebar, "inactive tab")])?;
    for (i, name) in [(1, "max"), (2, "close")] {
        let (x, y) = l.button(i);
        point_at(hwnd, x, y)?;
        ok &= ack(t, &format!("bench op=chrome hover={name} "), &format!("hover {name}"))?;
        // Shorter than `SETTLE`: Snap Layouts opens over a maximize button
        // hovered for the mouse hover time (400 ms) and takes its hover.
        std::thread::sleep(Duration::from_millis(150));
        // A corner of the button, away from the icon.
        let corner = (l.buttons + i * l.button_w + 2, l.bar - 2);
        let fill = if i == 2 { t_theme.close_hover } else { t_theme.button_hover.over(titlebar) };
        ok &= capture_check(
            hwnd,
            shots,
            theme,
            scale,
            &format!("hover-{name}"),
            &[(corner.0, corner.1, fill, "hovered button"), bar_px],
        )?;
    }
    point_at(hwnd, w / 2, (l.bar + h) / 2)?;
    ok &= ack(t, "bench op=chrome hover=none ", "hover leaves")?;

    // Hover on the strip: a tab, its ✕, the new-tab button.
    point_at(hwnd, tx, ty)?;
    ok &= ack(t, "bench op=tab-hover tab=0 close=false new=false", "hover tab 0")?;
    std::thread::sleep(SETTLE);
    ok &= capture_check(
        hwnd,
        shots,
        theme,
        scale,
        "hover-tab",
        &[(ix, iy, t_theme.tab_hover, "hovered tab"), active_px],
    )?;
    let (kx, ky) = l.close(0);
    point_at(hwnd, kx, ky)?;
    ok &= ack(t, "bench op=tab-hover tab=0 close=true new=false", "hover tab 0's ✕")?;
    std::thread::sleep(SETTLE);
    // Inside the circle, off the ✕'s strokes.
    let circle = t_theme.button_hover.over(t_theme.tab_hover);
    ok &= capture_check(
        hwnd,
        shots,
        theme,
        scale,
        "hover-tab-close",
        &[(kx, ky - l.close_w * 3 / 10, circle, "hovered ✕"), (ix, iy, t_theme.tab_hover, "its tab")],
    )?;
    point_at(hwnd, nx, ny)?;
    ok &= ack(t, "bench op=tab-hover tab=none close=false new=true", "hover new-tab button")?;
    std::thread::sleep(SETTLE);
    let new_px = (l.new_tab + 3, (l.bar - l.new_w + 1) / 2 + l.new_w / 2);
    ok &= capture_check(
        hwnd,
        shots,
        theme,
        scale,
        "hover-new-tab",
        &[(new_px.0, new_px.1, t_theme.button_hover.over(titlebar), "hovered new-tab button")],
    )?;
    // Onto the drag area (`HTCAPTION`): the client area's leave clears it.
    point_at(hwnd, cx, cy)?;
    ok &= ack(t, "bench op=tab-hover tab=none close=false new=false", "hover leaves for the drag area")?;

    // Inactive.
    unsafe { SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(0)), None) };
    let inactive = t.wait_line("bench op=focus focused=false", TIMEOUT)?.is_some();
    std::thread::sleep(SETTLE);
    ok &= inactive && capture_check(hwnd, shots, theme, scale, "inactive", &[bar_px, active_px])?;
    unsafe { SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(1)), None) };
    let active = t.wait_line("bench op=focus focused=true", TIMEOUT)?.is_some();
    ok &= active;
    println!("  inactive and back: {}", verdict(inactive && active));

    // Drag tab 0 to the third slot with the real mouse: down, steps, up.
    // Panes 0 (the driver's), 1 and 2 become 1, 2, 0.
    point_at(hwnd, tx, ty)?;
    ok &= ack(t, "bench op=tab-hover tab=0 close=false", "hover tab 0")?;
    mouse(MOUSEEVENTF_LEFTDOWN);
    ok &= ack(t, "bench op=tab-active active=0 tabs=3", "a press on tab 0 activates it")?;
    drag_to(hwnd, tx, tx + 2 * l.tab_pitch, ty)?;
    ok &= ack(t, "bench op=tab-drag state=move tab=0 slot=2", "tab 0 dragged to slot 2")?;
    std::thread::sleep(SETTLE);
    let (sx, sy) = l.tab_fill(2);
    ok &= capture_check(
        hwnd,
        shots,
        theme,
        scale,
        "drag",
        &[(sx, sy, t_theme.tab_active, "the dragged tab at slot 2"), (ix, iy, titlebar, "tab 1, shifted to slot 0")],
    )?;
    mouse(MOUSEEVENTF_LEFTUP);
    ok &= ack(t, "bench op=tabs order=1,2,0 active=2", "the release moves it (order acked)")?;
    // A cancelled drag: tab 1 (pane 2) toward slot 0, then Esc.
    let (t1x, _) = l.tab(1);
    point_at(hwnd, t1x, ty)?;
    ok &= ack(t, "bench op=tab-hover tab=1 close=false", "hover tab 1")?;
    mouse(MOUSEEVENTF_LEFTDOWN);
    ok &= ack(t, "bench op=tab-active active=1 tabs=3", "a press on tab 1 activates it")?;
    // Not back onto tab 0's point: winit sends no `CursorMoved` for the
    // position it saw last, and the next step points there.
    drag_to(hwnd, t1x, t1x - l.tab_pitch + 7, ty)?;
    ok &= ack(t, "bench op=tab-drag state=move tab=1 slot=0", "tab 1 dragged to slot 0")?;
    let seen = t.log.len();
    key(VK_ESCAPE);
    ok &= ack(t, "bench op=tab-drag state=cancel tab=1", "Esc cancels the drag")?;
    mouse(MOUSEEVENTF_LEFTUP);
    std::thread::sleep(SETTLE);
    let (fx, fy) = l.tab_fill(1);
    ok &= capture_check(
        hwnd,
        shots,
        theme,
        scale,
        "drag-cancelled",
        &[
            (fx, fy, t_theme.tab_active, "tab 1, back in its slot"),
            (ix, iy, t_theme.tab_hover, "tab 0, under the pointer"),
        ],
    )?;
    point_at(hwnd, cx, cy)?;
    ok &= ack(t, "bench op=tab-hover tab=none close=false new=false", "hover leaves for the drag area")?;
    let moved = t.log[seen..].iter().any(|l| l.starts_with("bench op=tabs "));
    ok &= !moved;
    println!("  the cancelled drag kept the order: {}", verdict(!moved));

    // Tabs with the real mouse. Each click waits for the hover ack: winit
    // gives buttons no position, so the app must have seen the pointer
    // arrive (`SetCursorPos` and an immediate `SendInput` can race).
    point_at(hwnd, tx, ty)?;
    ok &= ack(t, "bench op=tab-hover tab=0 close=false", "hover tab 0")?;
    click();
    ok &= ack(t, "bench op=tab-active active=0 tabs=3", "click on tab 0 activates it")?;
    point_at(hwnd, nx, ny)?;
    ok &= ack(t, "bench op=tab-hover tab=none close=false new=true", "hover new-tab button")?;
    click();
    l = wait_layout(t)?;
    ok &= ack(t, "bench op=tab-new ", "click on the new-tab button opens a tab")?;
    ok &= ack(t, "bench op=tab-active active=3 tabs=4", "the new tab is active")?;
    // Tab 1's ✕ shows under the pointer.
    let (kx, ky) = l.close(1);
    point_at(hwnd, kx, ky)?;
    ok &= ack(t, "bench op=tab-hover tab=1 close=true", "hover tab 1's ✕")?;
    click();
    l = wait_layout(t)?;
    ok &= ack(t, "bench op=close ", "click on tab 1's ✕ closes it")?;
    let (mx, my) = l.tab(0);
    point_at(hwnd, mx, my)?;
    ok &= ack(t, "bench op=tab-hover tab=0 close=false", "hover tab 0")?;
    click_with(MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP);
    l = wait_layout(t)?;
    ok &= ack(t, "bench op=close ", "middle click on tab 0 closes it")?;
    ok &= l.tabs == 2;
    std::thread::sleep(SETTLE);
    ok &= capture_check(hwnd, shots, theme, scale, "two-tabs", &[bar_px])?;
    // The system menu from the drag area, closed with Esc. Leaving the strip
    // lays out the tabs that the ✕ and the middle click froze.
    let (cx, cy) = l.caption();
    point_at(hwnd, cx, cy)?;
    let lu = wait_layout_until(t, "frozen=0", |l| l.frozen == 0)?;
    ok &= lu.tabs == 2;
    println!("  leaving the strip lays the frozen tabs out again: {}", verdict(lu.tabs == 2));
    l = lu;
    click_with(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP);
    let opened = wait_for(menu_open);
    key(VK_ESCAPE);
    let closed = wait_for(|| !menu_open());
    ok &= opened && closed;
    println!("  right click on the drag area opens the system menu, Esc closes it: {}", verdict(opened && closed));

    // Overflow: 20 tabs, the last one active and whole at the strip's end,
    // and nothing of a tab drawn outside the strip. Panes 0 and 3 are open;
    // these are 4..=21.
    point_at(hwnd, w / 2, (l.bar + h) / 2)?;
    for _ in 0..18 {
        cmds.send(&format!("title tab-new#{}", cmds.next))?;
        t.wait_line("bench op=tab-new ", TIMEOUT)?.ok_or("no ack for bench:tab-new")?;
    }
    let lo = wait_layout_until(t, "20 tabs scrolled to the end", |l| l.tabs == 20 && l.scroll == l.max_scroll)?;
    let overflows = lo.max_scroll > 0;
    ok &= overflows;
    let (sw, s, max) = (lo.strip_w, lo.scroll, lo.max_scroll);
    println!("  20 tabs overflow: strip {sw} px, scroll {s} of {max}  {}", verdict(overflows));
    let pill = (lo.pill, lo.bar - lo.pill);
    std::thread::sleep(SETTLE);
    let (ax, ay) = lo.tab_fill(19);
    let last = [(ax, ay, t_theme.tab_active, "the last tab, active")];
    ok &= capture_regions(
        hwnd,
        shots,
        theme,
        scale,
        "overflow",
        &last,
        &[
            (0, lo.tab_x0, pill.0, pill.1, titlebar, "left of the strip"),
            (lo.strip_end(), lo.new_tab, pill.0, pill.1, titlebar, "between the strip and the new-tab button"),
        ],
    )?;
    // Wheel notches over a tab of the strip: one tab each.
    let i = (lo.strip_w / 2 + lo.scroll) / lo.tab_pitch;
    let (hx, hy) = lo.tab(i);
    point_at(hwnd, hx, hy)?;
    ok &= ack(t, &format!("bench op=tab-hover tab={i} close=false"), "hover a tab of the strip")?;
    for (notches, want, what) in [
        (1, lo.max_scroll - lo.tab_pitch, "a notch up scrolls one tab back"),
        (40, 0, "more notches up stop at the start"),
        (-1, lo.tab_pitch.min(lo.max_scroll), "a notch down scrolls one tab on"),
        (1, 0, "and a notch up back"),
    ] {
        wheel(notches);
        let got = wait_layout_until(t, &format!("scroll={want}"), |l| l.scroll == want).is_ok();
        ok &= got;
        println!("  {what} (scroll {want}): {}", verdict(got));
    }
    let l0 = Layout { scroll: 0, ..lo };
    // The tab cut at the strip's end, hovered: its pill stops at the end.
    let k = l0.strip_w / l0.tab_pitch;
    let vis = l0.strip_end() - l0.tab_x(k);
    if vis > 0 && vis < l0.tab_w {
        point_at(hwnd, l0.tab_x(k) + (vis / 2).min(l0.close_dx / 2), l0.mid_y())?;
        ok &= ack(t, &format!("bench op=tab-hover tab={k} close=false"), "hover the tab cut at the end")?;
        std::thread::sleep(SETTLE);
        let end = l0.strip_end();
        let cut = [(end - 1, pill.0 + 2, t_theme.tab_hover, "the cut tab, hovered, at the strip's end")];
        ok &= capture_regions(
            hwnd,
            shots,
            theme,
            scale,
            "overflow-cut",
            &cut,
            &[
                (end, l0.new_tab, pill.0, pill.1, titlebar, "past the strip's end"),
                (0, l0.tab_x0, pill.0, pill.1, titlebar, "left of the strip"),
            ],
        )?;
    } else {
        println!("  no tab is cut at the strip's end at this width");
    }
    // A drag to the end of the overflowing strip, which scrolls it there,
    // and back to its start. Tab 1 is pane 3.
    let mut ids: Vec<u32> = [0, 3].into_iter().chain(4..=21).collect();
    let order = |ids: &[u32]| ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let (dx, dy) = l0.tab(1);
    point_at(hwnd, dx, dy)?;
    ok &= ack(t, "bench op=tab-hover tab=1 close=false", "hover tab 1")?;
    mouse(MOUSEEVENTF_LEFTDOWN);
    ok &= ack(t, "bench op=tab-active active=1 tabs=20", "a press on tab 1 activates it")?;
    drag_to(hwnd, dx, l0.new_tab + l0.new_w / 2, dy)?;
    let end = t.wait_line("bench op=tab-drag state=move tab=1 slot=19", Duration::from_secs(30))?.is_some();
    ok &= end;
    println!("  held at the strip's end, it scrolls to the last slot: {}", verdict(end));
    mouse(MOUSEEVENTF_LEFTUP);
    let v = ids.remove(1);
    ids.push(v);
    ok &= ack(t, &format!("bench op=tabs order={} active=19", order(&ids)), "dropped at the end")?;
    let (ex, ey) = lo.tab(19);
    point_at(hwnd, ex, ey)?;
    ok &= ack(t, "bench op=tab-hover tab=19 close=false", "hover tab 19")?;
    mouse(MOUSEEVENTF_LEFTDOWN);
    drag_to(hwnd, ex, 1, ey)?;
    let start = t.wait_line("bench op=tab-drag state=move tab=19 slot=0", Duration::from_secs(30))?.is_some();
    ok &= start;
    println!("  held at the strip's start, it scrolls to the first slot: {}", verdict(start));
    mouse(MOUSEEVENTF_LEFTUP);
    let v = ids.pop().unwrap();
    ids.insert(0, v);
    ok &= ack(t, &format!("bench op=tabs order={} active=0", order(&ids)), "dropped at the start")?;

    // Down to 6 tabs (the newest go), then a row of tabs closed with repeated
    // clicks on one spot: the widths stay frozen, so the next ✕ comes under
    // the pointer each time.
    let mut l6 = lo;
    for _ in 0..14 {
        cmds.send(&format!("title close#{}", cmds.next))?;
        l6 = wait_layout(t)?;
        t.wait_line("bench op=close ", TIMEOUT)?.ok_or("no ack for bench:close")?;
    }
    ok &= l6.tabs == 6;
    let (kx, ky) = l6.close(2);
    point_at(hwnd, kx, ky)?;
    ok &= ack(t, "bench op=tab-hover tab=2 close=true", "hover tab 2's ✕")?;
    for n in 0..3 {
        click();
        let lc = wait_layout(t)?;
        let line = t.wait_line("bench op=close ", TIMEOUT)?.unwrap_or_default();
        let same = field(&line, "tab") == Some(2) && lc.frozen == 1 && lc.tab_w == l6.tab_w && lc.close(2) == (kx, ky);
        ok &= same;
        let (n, w) = (n + 1, lc.tab_w);
        println!("  click {n} on the same spot closes tab 2, widths frozen at {w} px: {}", verdict(same));
        ok &= ack(t, "bench op=tab-hover tab=2 close=true", "the next ✕ is under the pointer")?;
        l6 = lc;
    }
    std::thread::sleep(SETTLE);
    let past = [(l6.strip_end() + 1, pill.0 + 2, titlebar, "past the frozen strip")];
    ok &= capture_check(hwnd, shots, theme, scale, "frozen", &past)?;
    point_at(hwnd, w / 2, (l.bar + h) / 2)?;
    let lu = wait_layout_until(t, "frozen=0", |l| l.frozen == 0)?;
    let wider = lu.tab_w > l6.tab_w && lu.tabs == 3;
    ok &= wider;
    println!("  leaving the strip lays the tabs out again ({} px): {}", lu.tab_w, verdict(wider));
    l = lu;

    // Splits on the driver's tab: right, then down (`bench:split` alternates).
    // The driver's pane, unfocused, prints a block of reverse-video cells.
    let driver = ids.iter().position(|&i| i == 0).unwrap_or(0) as i32;
    let (split_ok, panes) = split_step(t, &mut cmds, hwnd, shots, theme, scale, &l, driver, t_theme)?;
    ok &= split_ok;

    // The scrollbar in the driver's pane, now focused.
    ok &= scrollbar_step(t, &mut cmds, hwnd, shots, theme, scale, driver, &panes, t_theme)?;

    // Maximize with the button.
    let (x, y) = l.button(1);
    point_at(hwnd, x, y)?;
    click();
    let lm = wait_layout(t)?;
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
    println!(
        "  maximized, top row over a tab: {}, expected HTCLIENT  {}",
        hit_name(top_tab),
        verdict(top_tab == HTCLIENT)
    );
    ok &= capture_check(hwnd, shots, theme, scale, "maximized", &[(lm.caption().0, 0, titlebar, "top row")])?;
    // Restore with the same button.
    let (x, y) = lm.button(1);
    point_at(hwnd, x, y)?;
    click();
    let lr = wait_layout(t)?;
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
        let got = wait_layout(t)?;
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
    // Restored is not on top: another window may cover the close button.
    raise(hwnd);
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
    Ok(ok)
}

/// A tab's panes, from `bench op=panes tab=<t> focus=<id> cell=<w>x<h>
/// pad=<p> panes=<id>:<x>,<y>,<w>,<h>,<cols>x<rows>;… dividers=…`.
#[derive(Clone, Debug, Default)]
struct Panes {
    cell: (i32, i32),
    pad: i32,
    /// (id, x, y, w, h, cols, rows).
    panes: Vec<(u32, i32, i32, i32, i32, i32, i32)>,
    /// (x, y, w, h, vertical).
    dividers: Vec<(i32, i32, i32, i32, bool)>,
}

impl Panes {
    fn parse(line: &str) -> Option<Self> {
        let value = |k: &str| line.split_whitespace().find_map(|kv| kv.strip_prefix(k)?.strip_prefix('='));
        let nums = |s: &str| {
            s.split([',', ':', 'x']).map(|n| n.parse::<f32>().ok().map(|v| v as i32)).collect::<Option<Vec<_>>>()
        };
        let cell = nums(value("cell")?)?;
        let mut p = Panes {
            cell: (*cell.first()?, *cell.get(1)?),
            pad: value("pad")?.parse::<f32>().ok()? as i32,
            ..Default::default()
        };
        for s in value("panes")?.split(';').filter(|s| !s.is_empty()) {
            let v = nums(s)?;
            let &[id, x, y, w, h, c, r] = v.as_slice() else { return None };
            p.panes.push((id as u32, x, y, w, h, c, r));
        }
        for s in value("dividers").unwrap_or("").split(';').filter(|s| !s.is_empty()) {
            let (rect, dir) = s.rsplit_once(',')?;
            let v = nums(rect)?;
            let &[x, y, w, h] = v.as_slice() else { return None };
            p.dividers.push((x, y, w, h, dir == "r"));
        }
        Some(p)
    }

    fn pane(&self, id: u32) -> Option<(u32, i32, i32, i32, i32, i32, i32)> {
        self.panes.iter().copied().find(|p| p.0 == id)
    }

    /// The center of cell (`col`, `row`) of pane `id`, client px.
    fn cell_center(&self, id: u32, col: i32, row: i32) -> Option<(i32, i32)> {
        let (_, x, y, ..) = self.pane(id)?;
        Some((x + self.pad + col * self.cell.0 + self.cell.0 / 2, y + self.pad + row * self.cell.1 + self.cell.1 / 2))
    }
}

/// Waits for a `bench op=panes` line of tab `tab` that `want` accepts.
fn wait_panes(t: &mut Launched, tab: i32, what: &str, want: impl Fn(&Panes) -> bool) -> Result<Panes, String> {
    let t0 = Instant::now();
    let prefix = format!("bench op=panes tab={tab} ");
    while let Some(left) = TIMEOUT.checked_sub(t0.elapsed()) {
        let Some(line) = t.wait_line(&prefix, left)? else { break };
        let p = Panes::parse(&line).ok_or_else(|| format!("bad panes line: {line}"))?;
        if want(&p) {
            return Ok(p);
        }
    }
    Err(format!("no panes line with {what}"))
}

/// The system cursor shown now is `id` (an `IDC_*`).
fn cursor_is(id: PCWSTR) -> bool {
    let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    let shown = unsafe { GetCursorInfo(&mut ci) }.is_ok();
    let want = unsafe { LoadCursorW(None, id) }.ok();
    shown && want.is_some_and(|w| w == ci.hCursor)
}

/// Captures into `chrome-<theme>-<scale>-<state>.bmp` and checks each
/// `(x, y, expected, what)` within ±2 per channel (blended colors).
fn capture_near(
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
        let near = |a: u8, b: u8| a.abs_diff(b) <= 2;
        let pass = near(got.0, want.r()) && near(got.1, want.g()) && near(got.2, want.b());
        ok &= pass;
        println!(
            "    {what} at ({x}, {y}): #{:02x}{:02x}{:02x}, expected #{:02x}{:02x}{:02x} ±2  {}",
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

/// Prints the driver's block and waits until the terminal has parsed it
/// (a title after it is seen).
fn print_block(t: &mut Launched, cmds: &mut Commands) -> Result<(), String> {
    cmds.send("block")?;
    let sync = format!("sync#{}", cmds.next + 1);
    cmds.send(&format!("title {sync}"))?;
    t.wait_line(&format!("bench title=bench:{sync} "), TIMEOUT)?.ok_or("the block was not printed")?;
    std::thread::sleep(SETTLE);
    Ok(())
}

/// The split state, on the driver's tab (tab `driver`, pane 0): two
/// splits, the divider and dim colors, the resize cursors, a divider drag
/// and a click to focus with the real mouse. Returns the tab's panes after
/// the drag.
#[allow(clippy::too_many_arguments)]
fn split_step(
    t: &mut Launched,
    cmds: &mut Commands,
    hwnd: HWND,
    shots: &Path,
    theme: &str,
    scale: u32,
    l: &Layout,
    driver: i32,
    t_theme: &Theme,
) -> Result<(bool, Panes), String> {
    let mut ok = true;
    let (tx, ty) = l.tab(driver);
    point_at(hwnd, tx, ty)?;
    ok &= ack(t, &format!("bench op=tab-hover tab={driver} close=false"), "hover the driver's tab")?;
    click();
    ok &= ack(t, &format!("bench op=tab-active active={driver} tabs=3"), "a click activates the driver's tab")?;
    let mut panes = Panes::default();
    for (n, dir) in [(2, "right"), (3, "down")] {
        cmds.send(&format!("title split#{}", cmds.next))?;
        panes = wait_panes(t, driver, &format!("{n} panes"), |p| p.panes.len() == n)?;
        ok &= ack(t, "bench op=split panes=", &format!("split {dir}"))?;
    }
    let (dw, dh) = (panes.dividers.len(), panes.panes.len());
    let shape = dh == 3 && dw == 2 && panes.dividers[0].4 && !panes.dividers[1].4;
    ok &= shape;
    println!("  two splits: {dh} panes, {dw} dividers (vertical, then horizontal): {}", verdict(shape));
    if !shape {
        return Ok((false, panes));
    }
    print_block(t, cmds)?;
    let (vx, vy, _, vh, _) = panes.dividers[0];
    let (hx, hy, hw, _, _) = panes.dividers[1];
    let dimmed = t_theme.pane_dim.over(t_theme.foreground);
    let (bx, by) = panes.cell_center(0, 6, 1).unwrap_or_default();
    ok &= capture_near(
        hwnd,
        shots,
        theme,
        scale,
        "split",
        &[
            (vx, vy + vh / 2, t_theme.divider, "the vertical divider"),
            (hx + hw / 2, hy, t_theme.divider, "the horizontal divider"),
            (bx, by, dimmed, "the block in the unfocused driver's pane, dimmed"),
        ],
    )?;

    // The resize cursors over the hit zones, the arrow over a pane.
    for (x, y, icon, id, what) in [
        (vx + 1, vy + vh / 4, "col-resize", IDC_SIZEWE, "over the vertical divider"),
        (hx + hw / 2, hy - 1, "row-resize", IDC_SIZENS, "over the horizontal divider"),
        (hx + hw / 2, hy + 3 * panes.cell.1, "default", IDC_ARROW, "over a pane"),
    ] {
        point_at(hwnd, x, y)?;
        ok &= ack(t, &format!("bench op=cursor icon={icon}"), &format!("cursor {what}"))?;
        std::thread::sleep(Duration::from_millis(50));
        let shown = cursor_is(id);
        ok &= shown;
        println!("  the system shows the {icon} cursor {what}: {}", verdict(shown));
    }

    // Drag the vertical divider 5 columns left with the real mouse.
    let cols = |p: &Panes, id: u32| p.pane(id).map_or(0, |p| p.5);
    let before = panes.clone();
    let right = before.panes.iter().find(|p| p.0 != 0).map_or(0, |p| p.0);
    let (x, y) = (vx, vy + vh / 2);
    point_at(hwnd, x, y)?;
    ok &= ack(t, "bench op=cursor icon=col-resize", "cursor on the divider")?;
    mouse(MOUSEEVENTF_LEFTDOWN);
    ok &= ack(t, "bench op=divider state=press dir=r", "a press on the divider holds it")?;
    let to = x - 5 * panes.cell.0;
    drag_to(hwnd, x, to, y)?;
    let want0 = cols(&before, 0) - 5;
    let after = wait_panes(t, driver, &format!("{want0} columns"), |p| cols(p, 0) == want0);
    let moved = after.as_ref().is_ok_and(|p| cols(p, right) == cols(&before, right) + 5);
    ok &= moved;
    println!(
        "  dragged 5 columns left: the driver's pane {} → {want0}, the right side {} → {}: {}",
        cols(&before, 0),
        cols(&before, right),
        cols(&before, right) + 5,
        verdict(moved)
    );
    std::thread::sleep(SETTLE);
    ok &= capture_near(
        hwnd,
        shots,
        theme,
        scale,
        "split-drag",
        &[(to, vy + vh / 2, t_theme.accent, "the dragged divider")],
    )?;
    mouse(MOUSEEVENTF_LEFTUP);
    ok &= ack(t, "bench op=divider state=release", "the release drops it")?;
    let panes = after.unwrap_or(before);

    // A click in the driver's pane focuses it: its block is no longer
    // dimmed. The shrink may have reflowed it, so it is printed again.
    print_block(t, cmds)?;
    let (_, px, py, pw, ph, ..) = panes.pane(0).unwrap_or_default();
    point_at(hwnd, px + pw / 2, py + ph * 3 / 4)?;
    // The app must have seen the pointer leave the divider before the
    // press (`SetCursorPos` and an immediate `SendInput` can race).
    ok &= ack(t, "bench op=cursor icon=default", "the pointer in the driver's pane")?;
    click();
    ok &= ack(t, &format!("bench op=pane-focus tab={driver} pane=0"), "a click focuses the driver's pane")?;
    std::thread::sleep(SETTLE);
    let (bx, by) = panes.cell_center(0, 6, 1).unwrap_or_default();
    ok &= capture_near(
        hwnd,
        shots,
        theme,
        scale,
        "split-focus",
        &[(bx, by, t_theme.foreground, "the block in the focused driver's pane")],
    )?;
    Ok((ok, panes))
}

/// A pane's thumb, from `bench op=scrollbar tab=<t> pane=<id> offset=<n>
/// len=<n> thumb=<x>,<y>,<w>,<h>|none`.
#[derive(Clone, Copy, Debug)]
struct Thumb {
    offset: u64,
    len: u64,
    rect: Option<(i32, i32, i32, i32)>,
}

impl Thumb {
    fn parse(line: &str) -> Option<Self> {
        let rect = line.split_whitespace().find_map(|kv| kv.strip_prefix("thumb="))?;
        let rect = match rect {
            "none" => None,
            r => {
                let v = r.split(',').map(|n| n.parse::<f32>().ok().map(|v| v as i32)).collect::<Option<Vec<_>>>()?;
                let &[x, y, w, h] = v.as_slice() else { return None };
                Some((x, y, w, h))
            }
        };
        Some(Self { offset: field(line, "offset")?, len: field(line, "len")?, rect })
    }

    fn center(&self) -> (i32, i32) {
        self.rect.map_or((0, 0), |(x, y, w, h)| (x + w / 2, y + h / 2))
    }
}

/// Waits for a `bench op=scrollbar` line of pane `pane` in tab `tab` that
/// `want` accepts.
fn wait_thumb(
    t: &mut Launched,
    tab: i32,
    pane: u32,
    what: &str,
    want: impl Fn(&Thumb) -> bool,
) -> Result<Thumb, String> {
    let t0 = Instant::now();
    let prefix = format!("bench op=scrollbar tab={tab} pane={pane} ");
    while let Some(left) = TIMEOUT.checked_sub(t0.elapsed()) {
        let Some(line) = t.wait_line(&prefix, left)? else { break };
        let th = Thumb::parse(&line).ok_or_else(|| format!("bad scrollbar line: {line}"))?;
        if want(&th) {
            return Ok(th);
        }
    }
    Err(format!("no scrollbar line with {what}"))
}

/// Moves the cursor from `y0` to `y1` at `x` in steps.
fn drag_y(hwnd: HWND, x: i32, y0: i32, y1: i32) -> Result<(), String> {
    for k in 1..=12 {
        point_at(hwnd, x, y0 + (y1 - y0) * k / 12)?;
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

/// The scrollbar in the driver's pane (pane 0 of tab `driver`, focused):
/// a few screens printed, `bench:scroll-page` shows the thumb (its color
/// over the background); with the real mouse, a drag of the thumb to the
/// top and a press on the track below it (a page on); `bench:scroll-end`,
/// and 1.5 s later the thumb gone, and no frames while nothing changes.
#[allow(clippy::too_many_arguments)]
fn scrollbar_step(
    t: &mut Launched,
    cmds: &mut Commands,
    hwnd: HWND,
    shots: &Path,
    theme: &str,
    scale: u32,
    driver: i32,
    panes: &Panes,
    t_theme: &Theme,
) -> Result<bool, String> {
    let mut ok = true;
    let thumb_color = t_theme.scrollbar.over(t_theme.background);
    let (_, px, py, pw, ph, ..) = panes.pane(0).unwrap_or_default();
    let away = (px + pw / 2, py + ph / 2);
    for _ in 0..5 {
        cmds.send("fill")?;
    }
    let sync = format!("sync#{}", cmds.next + 1);
    cmds.send(&format!("title {sync}"))?;
    t.wait_line(&format!("bench title=bench:{sync} "), TIMEOUT)?.ok_or("the screens were not printed")?;

    // One page back: the thumb shows, one page above the bottom.
    cmds.send(&format!("title scroll-page#{}", cmds.next))?;
    let line = t.wait_line("bench op=scroll-page ", TIMEOUT)?.ok_or("no ack for bench:scroll-page")?;
    let (offset, len, rows) = (field(&line, "offset"), field(&line, "len"), field(&line, "rows"));
    let paged = offset.is_some() && offset == rows.map(|r| r - 1) && len.is_some_and(|l| l > 2 * rows.unwrap_or(0));
    ok &= paged;
    println!("  bench:scroll-page: {line}  {}", verdict(paged));
    let len = len.unwrap_or(0);
    let rows = rows.unwrap_or(1);
    let shown = wait_thumb(t, driver, 0, "a thumb", |th| th.rect.is_some())?;
    std::thread::sleep(SETTLE);
    let (cx, cy) = shown.center();
    ok &= capture_near(hwnd, shots, theme, scale, "scrollbar", &[(cx, cy, thumb_color, "the thumb")])?;

    // Drag the thumb to the top with the real mouse: the oldest line.
    point_at(hwnd, cx, cy)?;
    ok &= ack(t, "bench op=scrollbar-hover pane=0", "the pointer in the hit zone")?;
    mouse(MOUSEEVENTF_LEFTDOWN);
    ok &= ack(t, "bench op=thumb state=press pane=0", "a press on the thumb holds it")?;
    let (_, ty, _, th) = shown.rect.unwrap_or_default();
    drag_y(hwnd, cx, cy, cy - (ty - py) - 20)?;
    let top = wait_thumb(t, driver, 0, &format!("offset={len}"), |th| th.offset == th.len && th.len == len);
    let at_top = top.as_ref().is_ok_and(|th| th.rect.is_some_and(|r| r.1 < ty));
    ok &= at_top;
    println!("  the thumb dragged to the top: offset {len} of {len}: {}", verdict(at_top));
    std::thread::sleep(SETTLE);
    let top = top.ok().and_then(|th| th.rect).unwrap_or_default();
    ok &= capture_near(
        hwnd,
        shots,
        theme,
        scale,
        "scrollbar-drag",
        &[(cx, top.1 + th / 2, thumb_color, "the thumb at the top")],
    )?;
    mouse(MOUSEEVENTF_LEFTUP);
    ok &= ack(t, "bench op=thumb state=release", "the release drops it")?;

    // A press on the track below the thumb: one page on.
    point_at(hwnd, away.0, away.1)?;
    ok &= ack(t, "bench op=scrollbar-hover pane=none", "the pointer out of the hit zone")?;
    // Halfway down: a 1000 px client area can run under the taskbar.
    point_at(hwnd, cx, (top.1 + th + py + ph) / 2)?;
    ok &= ack(t, "bench op=scrollbar-hover pane=0", "the pointer on the track below the thumb")?;
    click();
    let want = len - (rows - 1);
    let paged = wait_thumb(t, driver, 0, &format!("offset={want}"), |th| th.offset == want).is_ok();
    ok &= paged;
    println!("  a press below the thumb pages on: offset {want}: {}", verdict(paged));

    // Back to the bottom with the pointer away: the thumb stays 1 s, then
    // goes with no input.
    point_at(hwnd, away.0, away.1)?;
    ok &= ack(t, "bench op=scrollbar-hover pane=none", "the pointer out of the hit zone")?;
    cmds.send(&format!("title scroll-end#{}", cmds.next))?;
    let line = t.wait_line("bench op=scroll-end ", TIMEOUT)?.ok_or("no ack for bench:scroll-end")?;
    let t0 = Instant::now();
    let bottom = field(&line, "offset") == Some(0);
    ok &= bottom;
    println!("  bench:scroll-end: {line}  {}", verdict(bottom));
    let last = wait_thumb(t, driver, 0, "the thumb at the bottom", |th| th.offset == 0 && th.rect.is_some())?;
    let gone = wait_thumb(t, driver, 0, "no thumb", |th| th.rect.is_none()).is_ok();
    let ms = t0.elapsed().as_millis();
    let timely = gone && (900..1400).contains(&ms);
    ok &= timely;
    println!("  the thumb goes {ms} ms after the scroll (1 s): {}", verdict(timely));
    std::thread::sleep(Duration::from_millis(1500).saturating_sub(t0.elapsed()));
    let (lx, ly) = last.center();
    ok &= capture_near(
        hwnd,
        shots,
        theme,
        scale,
        "scrollbar-hidden",
        &[(lx, ly, t_theme.background, "where the thumb was")],
    )?;

    // Nothing changes: no frames but each `bench:stats` title's own.
    let a = crate::bench_stats(t, cmds)?;
    std::thread::sleep(Duration::from_secs(1));
    let b = crate::bench_stats(t, cmds)?;
    let still = b.frames - a.frames <= 1;
    ok &= still;
    println!(
        "  hidden and nothing changes: {} frame(s) in {} ms (the title's)  {}",
        b.frames - a.frames,
        (b.at - a.at).as_millis(),
        verdict(still)
    );
    Ok(ok)
}
