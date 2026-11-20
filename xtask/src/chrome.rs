//! `chrome-check`: drives the title bar of a running terminal and checks it.
//!
//! - Hit tests: `WM_NCHITTEST` sent at points of the top band and its
//!   corners, the empty bar, each caption button, the pane and the side and
//!   bottom frames.
//! - Hover: the real cursor is moved onto the maximize and close buttons
//!   (so the system generates the non-client messages), each state
//!   acknowledged by the app's `bench op=chrome` line and captured.
//! - The inactive bar (`WM_NCACTIVATE`), captured.
//! - The buttons and the caption clicked with the real mouse: maximize (the
//!   client area must then be the monitor's work area, with no top band),
//!   restore, a double click on the caption, minimize, and close (the
//!   terminal must exit).
//!
//! The geometry comes from the app's `bench op=layout` line, so nothing is
//! duplicated here. Captures go to
//! `target\screenshots\chrome-<theme>-<scale>-<state>.bmp`. The check moves
//! the mouse: leave the machine alone while it runs.

use crate::screenshot::{SETTLE, Shot, capture, theme_named, write_bmp, write_config};
use crate::{Launched, Opts, Scenario, client_size, field, show, terminal_exe, window_of, workspace_root};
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
    INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, HTBOTTOM, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON,
    HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, SW_RESTORE,
    SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetCursorPos, SetWindowPos, WM_NCACTIVATE, WM_NCHITTEST, WindowFromPoint,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// The bar's geometry, from `bench op=layout bar=<px> buttons=<x>
/// button_w=<px> band=<px>`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    bar: i32,
    buttons: i32,
    button_w: i32,
    band: i32,
}

impl Layout {
    fn parse(line: &str) -> Option<Self> {
        let get = |k| field(line, k).map(|v| v as i32);
        Some(Self { bar: get("bar")?, buttons: get("buttons")?, button_w: get("button_w")?, band: get("band")? })
    }

    /// Center of button `i` (0 minimize, 1 maximize, 2 close), below the
    /// top band.
    fn button(&self, i: i32) -> (i32, i32) {
        (self.buttons + i * self.button_w + self.button_w / 2, (self.band + self.bar) / 2)
    }

    /// A point of the empty bar, below the top band.
    fn caption(&self) -> (i32, i32) {
        (self.buttons / 2, (self.band + self.bar) / 2)
    }
}

fn wait_layout(t: &mut Launched) -> Result<Layout, String> {
    let line = t.wait_line("bench op=layout ", TIMEOUT)?.ok_or("no `bench op=layout` line")?;
    Layout::parse(&line).ok_or_else(|| format!("bad layout line: {line}"))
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

/// A left click at the cursor.
fn click() {
    mouse(MOUSEEVENTF_LEFTDOWN);
    std::thread::sleep(Duration::from_millis(30));
    mouse(MOUSEEVENTF_LEFTUP);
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

fn check_theme(exe: &Path, theme: &str) -> Result<bool, String> {
    let t_theme: &Theme = theme_named(theme).unwrap();
    let dir = workspace_root().join("target").join("chrome-check");
    let shots = workspace_root().join("target").join("screenshots");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    std::fs::create_dir_all(&shots).map_err(|e| format!("create {}: {e}", shots.display()))?;
    let shot = Shot { shell: "theme-sample", prefix: "", line_height: None, ready: "bench title=bench:sample" };
    write_config(&dir, theme, &shot)?;

    let mut t = Launched::spawn(exe, &[("APPDATA", &dir)])?;
    let l = wait_layout(&mut t)?;
    if t.wait_line(shot.ready, TIMEOUT)?.is_none() {
        return Err("the sample did not set its title".into());
    }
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
    println!("chrome-check: {theme} at {scale} %, client {w}x{h}, {l:?}");
    let mut ok = true;

    // Hit tests.
    let (cx, cy) = l.caption();
    let mut hits = vec![
        ("top band", cx, 0, HTTOP),
        ("top band, last row", cx, l.band - 1, HTTOP),
        ("top-left corner", 0, 0, HTTOPLEFT),
        ("top-right corner", w - 1, 0, HTTOPRIGHT),
        ("top band over close", w - l.button_w / 2, 0, HTTOP),
        ("empty bar", cx, cy, HTCAPTION),
        ("empty bar, first row below the band", cx, l.band, HTCAPTION),
        ("empty bar, last row", cx, l.bar - 1, HTCAPTION),
        ("left of minimize", l.buttons - 1, cy, HTCAPTION),
        ("minimize, left column", l.buttons, cy, HTMINBUTTON),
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

    // Hover with the real cursor.
    let titlebar = t_theme.titlebar;
    let bar_px = (l.buttons / 2, l.bar - 2, titlebar, "empty bar");
    ok &= capture_check(hwnd, &shots, theme, scale, "idle", &[bar_px])?;
    for (i, name) in [(1, "max"), (2, "close")] {
        let (x, y) = l.button(i);
        point_at(hwnd, x, y)?;
        let acked = t.wait_line(&format!("bench op=chrome hover={name} "), TIMEOUT)?.is_some();
        ok &= acked;
        println!("  hover {name}: acked {}", verdict(acked));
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
    let left = t.wait_line("bench op=chrome hover=none ", TIMEOUT)?.is_some();
    ok &= left;
    println!("  hover leaves: acked {}", verdict(left));

    // Inactive.
    unsafe { SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(0)), None) };
    let inactive = t.wait_line("bench op=focus focused=false", TIMEOUT)?.is_some();
    std::thread::sleep(SETTLE);
    ok &= inactive && capture_check(hwnd, &shots, theme, scale, "inactive", &[bar_px])?;
    unsafe { SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(1)), None) };
    let active = t.wait_line("bench op=focus focused=true", TIMEOUT)?.is_some();
    ok &= active;
    println!("  inactive and back: {}", verdict(inactive && active));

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
    ok &= capture_check(hwnd, &shots, theme, scale, "maximized", &[(lm.buttons / 2, 0, titlebar, "top row")])?;
    // Restore with the same button.
    let (x, y) = lm.button(1);
    point_at(hwnd, x, y)?;
    click();
    let lr = wait_layout(&mut t)?;
    ok &= lr == l;
    println!("  restored by the button: {}", verdict(lr == l));
    // A double click on the caption maximizes and restores.
    let (x, y) = l.caption();
    for (what, want) in [("maximizes", lm), ("restores", l)] {
        std::thread::sleep(SETTLE);
        point_at(hwnd, x, y)?;
        click();
        std::thread::sleep(Duration::from_millis(60));
        click();
        let got = wait_layout(&mut t)?;
        ok &= got == want;
        println!("  double click on the caption {what}: {}", verdict(got == want));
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
    // Close with the button: the terminal exits.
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
