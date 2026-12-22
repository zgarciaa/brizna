//! `window-check`: the milestone 7 window checklist on a second window.
//!
//! The terminal starts with `bench-shell` (1000×600 logical); a real
//! Ctrl+Shift+N in the first window opens the second, which every check
//! below drives with the real mouse and keyboard (each point
//! `WindowFromPoint`-guarded):
//! - resize from every edge and corner, the top band included (each drag
//!   moves only its own edges, by the drag);
//! - a drag of the bar moves the window by the drag;
//! - Win+Left snaps it to the left half of the work area; Win+Up maximizes
//!   it (the client area is the work area: nothing spills onto another
//!   monitor), Win+Down restores it;
//! - a double click on the drag area maximizes and restores; so do the
//!   maximize and restore buttons;
//! - hovering maximize opens the Snap Layouts flyout (the screen below the
//!   button changes);
//! - a right click on the bar and Alt+Space open the system menu;
//! - a theme change in `config.toml` reaches both windows' bars;
//! - the minimize button trims only that window's surface, and the restore
//!   draws within 50 ms;
//! - Alt+F4, Ctrl+Shift+W on its last tab and the close button each close
//!   only that window (a new one is opened for each); the first window's
//!   close button then ends the process with exit code 0.
//!
//! A DPI change needs a second monitor at another scale: not done here.
//! The check moves the mouse: leave the machine alone while it runs.

use crate::chrome::{
    Layout, TIMEOUT, click, client_and_work_area, key, menu_open, point_at, raise, rgb, screen, verdict, wait_for,
    wait_layout,
};
use crate::screenshot::{SETTLE, capture, theme_named};
use crate::{Conpty, Launched, Opts, Scenario, field, show, terminal_exe, window_of, workspace_root};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_F4, VK_LEFT, VK_LWIN, VK_MENU, VK_N, VK_SHIFT, VK_SPACE, VK_UP, VK_W,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    IsIconic, IsWindow, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetCursorPos, SetWindowPos,
    WM_NCHITTEST,
};

/// How far each resize and move drag goes, physical px.
const DRAG: i32 = 50;

pub fn window_check(args: &[String]) -> Result<bool, String> {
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
    let dir = workspace_root().join("target").join("window-check");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    write_config(&dir, "dark")?;
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let r = drive(&mut t, &dir);
    let _ = unsafe { SetCursorPos(cursor.x, cursor.y) };
    let (_, log) = t.finish();
    crate::print_log(&log);
    r
}

fn write_config(dir: &Path, theme: &str) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    // TOML literal strings: no escaping needed for Windows paths.
    let config = format!(
        "theme = '{theme}'\n\n[window]\nwidth = 1000\nheight = 600\n\n[shell]\nprogram = '{}'\nargs = ['bench-shell', '{}']\n",
        me.display(),
        dir.display()
    );
    std::fs::write(dir.join("brizna").join("config.toml"), config).map_err(|e| format!("write config: {e}"))
}

/// Presses `keys` in order and releases them in reverse.
fn chord(keys: &[VIRTUAL_KEY]) {
    let input = |vk, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    };
    let mut v: Vec<INPUT> = keys.iter().map(|&k| input(k, KEYBD_EVENT_FLAGS(0))).collect();
    v.extend(keys.iter().rev().map(|&k| input(k, KEYEVENTF_KEYUP)));
    unsafe { SendInput(&v, size_of::<INPUT>() as i32) };
    std::thread::sleep(Duration::from_millis(50));
}

fn window_rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    r
}

fn client_screen(hwnd: HWND) -> RECT {
    client_and_work_area(hwnd).0
}

fn fmt(r: RECT) -> String {
    format!("({}, {})-({}, {})", r.left, r.top, r.right, r.bottom)
}

/// `WM_NCHITTEST` at a screen point.
fn hit_screen(hwnd: HWND, p: POINT) -> u32 {
    let lp = (p.x as u16 as u32 | (p.y as u16 as u32) << 16) as i32 as isize;
    unsafe { SendMessageW(hwnd, WM_NCHITTEST, None, Some(LPARAM(lp))) }.0 as u32
}

/// Moves the real cursor to a screen point over `hwnd`, with the same
/// guard as `point_at`.
fn point_screen(hwnd: HWND, p: POINT) -> Result<(), String> {
    let c = screen(hwnd, 0, 0);
    point_at(hwnd, p.x - c.x, p.y - c.y)
}

/// A left drag from `p` by (`dx`, `dy`) in steps.
fn drag(hwnd: HWND, p: POINT, dx: i32, dy: i32) -> Result<(), String> {
    point_screen(hwnd, p)?;
    crate::chrome::mouse(MOUSEEVENTF_LEFTDOWN);
    std::thread::sleep(Duration::from_millis(60));
    for k in 1..=10 {
        let q = POINT { x: p.x + dx * k / 10, y: p.y + dy * k / 10 };
        let _ = unsafe { SetCursorPos(q.x, q.y) };
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(60));
    crate::chrome::mouse(MOUSEEVENTF_LEFTUP);
    std::thread::sleep(SETTLE);
    Ok(())
}

/// The screen's pixels in `r` (BGRA rows): what any window shows there,
/// shell windows included.
fn screen_pixels(r: RECT) -> Vec<u8> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    unsafe {
        let screen_dc = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let mut px = Vec::new();
        if let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            let prev = SelectObject(dc, bmp.into());
            if BitBlt(dc, 0, 0, w, h, Some(screen_dc), r.left, r.top, SRCCOPY).is_ok() {
                let _ = GdiFlush();
                px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
            }
            SelectObject(dc, prev);
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen_dc);
        px
    }
}

fn check(ok: &mut bool, pass: bool, what: &str) {
    *ok &= pass;
    println!("  {what}  {}", verdict(pass));
}

/// Opens a window with a real Ctrl+Shift+N in `from` (a click in its pane
/// activates it first); returns its HWND once shown.
fn new_window(t: &mut Launched, from: HWND) -> Result<HWND, String> {
    raise(from);
    let (w, h) = crate::client_size(from);
    point_at(from, w as i32 / 2, h as i32 * 3 / 4)?;
    click();
    std::thread::sleep(SETTLE);
    chord(&[VK_CONTROL, VK_SHIFT, VK_N]);
    let ack = t.wait_line("bench op=window-new ", TIMEOUT)?.ok_or("Ctrl+Shift+N opened no window")?;
    let hwnd = HWND(field(&ack, "hwnd").ok_or_else(|| format!("bad ack: {ack}"))? as isize as *mut _);
    std::thread::sleep(SETTLE);
    raise(hwnd);
    Ok(hwnd)
}

/// Waits for a window to be gone while the process keeps running.
fn closed_alone(t: &mut Launched, hwnd: HWND) -> Result<bool, String> {
    let acked = t.wait_line("bench op=window-close ", TIMEOUT)?;
    let gone = wait_for(|| !unsafe { IsWindow(Some(hwnd)) }.as_bool());
    let alive = matches!(t.child.try_wait(), Ok(None));
    Ok(acked.is_some_and(|l| field(&l, "windows") == Some(1)) && gone && alive)
}

/// Presses the caption button `i` (0 minimize, 1 maximize, 2 close) of a
/// window `w` px wide.
fn press_button(hwnd: HWND, l: &Layout, i: i32) -> Result<(), String> {
    let w = crate::client_size(hwnd).0 as i32;
    let (_, y) = l.button(i);
    let x = w - (3 - i) * l.button_w + l.button_w / 2;
    point_at(hwnd, x, y)?;
    click();
    Ok(())
}

fn drive(t: &mut Launched, dir: &Path) -> Result<bool, String> {
    let l = wait_layout(t)?;
    let t0 = Instant::now();
    let first = loop {
        match window_of(t.pid) {
            Some(h) if crate::client_size(h).0 > 0 => break h,
            _ if t0.elapsed() > TIMEOUT => return Err("no visible window found for the terminal".into()),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    std::thread::sleep(SETTLE);
    let mut ok = true;
    let hwnd = new_window(t, first)?;
    let (r1, r2) = (window_rect(first), window_rect(hwnd));
    println!("window-check: first {}, second {}", fmt(r1), fmt(r2));
    check(
        &mut ok,
        hwnd != first && (r1.left, r1.top) != (r2.left, r2.top),
        "the second window cascades from the first",
    );
    // Somewhere with room on every side for the drags.
    let (_, work) = client_and_work_area(hwnd);
    let (ww, wh) = (r2.right - r2.left, r2.bottom - r2.top);
    let home =
        POINT { x: work.left + (work.right - work.left - ww) / 2, y: work.top + (work.bottom - work.top - wh) / 2 };
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    let _ = unsafe { SetWindowPos(hwnd, None, home.x, home.y, ww, wh, flags) };
    std::thread::sleep(SETTLE);
    raise(hwnd);

    // Resize from every edge and corner, inward by `DRAG`.
    let edges: [(&str, u32, i32, i32); 8] = [
        ("left edge", HTLEFT, 1, 0),
        ("right edge", HTRIGHT, -1, 0),
        ("top band", HTTOP, 0, 1),
        ("bottom edge", HTBOTTOM, 0, -1),
        ("top-left corner", HTTOPLEFT, 1, 1),
        ("top-right corner", HTTOPRIGHT, -1, 1),
        ("bottom-left corner", HTBOTTOMLEFT, 1, -1),
        ("bottom-right corner", HTBOTTOMRIGHT, -1, -1),
    ];
    for (what, code, sx, sy) in edges {
        let r = window_rect(hwnd);
        let (mx, my) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        // Walk in from the edge until the hit test names it.
        let start = |k: i32| POINT {
            x: match sx {
                1 => r.left + k,
                -1 => r.right - 1 - k,
                _ => mx,
            },
            y: match sy {
                1 => r.top + k,
                -1 => r.bottom - 1 - k,
                _ => my,
            },
        };
        let Some(p) = (0..20).map(start).find(|&p| hit_screen(hwnd, p) == code) else {
            check(&mut ok, false, &format!("{what}: no point with its hit code"));
            continue;
        };
        drag(hwnd, p, sx * DRAG, sy * DRAG)?;
        let n = window_rect(hwnd);
        let want = RECT {
            left: r.left + if sx == 1 { DRAG } else { 0 },
            right: r.right - if sx == -1 { DRAG } else { 0 },
            top: r.top + if sy == 1 { DRAG } else { 0 },
            bottom: r.bottom - if sy == -1 { DRAG } else { 0 },
        };
        check(&mut ok, n == want, &format!("resize from the {what}: {} -> {}, expected {}", fmt(r), fmt(n), fmt(want)));
    }

    // A drag of the bar moves the window.
    let r = window_rect(hwnd);
    let (cx, cy) = (l.drag_x0 + 20, l.mid_y());
    drag(hwnd, screen(hwnd, cx, cy), -DRAG, DRAG)?;
    let n = window_rect(hwnd);
    let moved = RECT { left: r.left - DRAG, right: r.right - DRAG, top: r.top + DRAG, bottom: r.bottom + DRAG };
    check(&mut ok, n == moved, &format!("drag of the bar: {} -> {}, expected {}", fmt(r), fmt(n), fmt(moved)));
    let restored_rect = n;

    // Win+Left: the left half of the work area (the client area within the
    // DWM's 1 px visible border).
    chord(&[VK_LWIN, VK_LEFT]);
    std::thread::sleep(Duration::from_millis(800));
    // Snap Assist may offer the other half: dismiss it.
    key(VK_ESCAPE);
    std::thread::sleep(SETTLE);
    let (c, work) = client_and_work_area(hwnd);
    let half = RECT { right: work.left + (work.right - work.left) / 2, ..work };
    let near = |a: i32, b: i32| (a - b).abs() <= 2;
    let snapped =
        near(c.left, half.left) && near(c.right, half.right) && near(c.top, half.top) && near(c.bottom, half.bottom);
    check(&mut ok, snapped, &format!("Win+Left: client {}, left half {}", fmt(c), fmt(half)));
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            restored_rect.left,
            restored_rect.top,
            restored_rect.right - restored_rect.left,
            restored_rect.bottom - restored_rect.top,
            flags,
        )
    };
    std::thread::sleep(SETTLE);
    // Win+Up maximizes to the work area, Win+Down restores.
    raise(hwnd);
    let (x, y) = (l.drag_x0 + 20, l.mid_y());
    point_at(hwnd, x, y)?;
    click();
    std::thread::sleep(SETTLE);
    chord(&[VK_LWIN, VK_UP]);
    std::thread::sleep(Duration::from_millis(800));
    let (c, work) = client_and_work_area(hwnd);
    let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
    check(&mut ok, zoomed && c == work, &format!("Win+Up maximizes: client {}, work area {}", fmt(c), fmt(work)));
    chord(&[VK_LWIN, VK_DOWN]);
    std::thread::sleep(Duration::from_millis(800));
    let n = window_rect(hwnd);
    check(
        &mut ok,
        !unsafe { IsZoomed(hwnd) }.as_bool() && n == restored_rect,
        &format!("Win+Down restores: {}", fmt(n)),
    );

    // A double click on the drag area maximizes, another restores.
    raise(hwnd);
    for (what, want) in [("maximizes", true), ("restores", false)] {
        point_at(hwnd, x, y)?;
        click();
        std::thread::sleep(Duration::from_millis(60));
        click();
        std::thread::sleep(Duration::from_millis(800));
        let z = unsafe { IsZoomed(hwnd) }.as_bool();
        let fits = !z || client_screen(hwnd) == client_and_work_area(hwnd).1;
        check(&mut ok, z == want && fits, &format!("double click on the drag area {what}"));
    }
    // The maximize button, then restore.
    press_button(hwnd, &l, 1)?;
    std::thread::sleep(Duration::from_millis(800));
    let (c, work) = client_and_work_area(hwnd);
    check(&mut ok, unsafe { IsZoomed(hwnd) }.as_bool() && c == work, &format!("maximize button: client {}", fmt(c)));
    press_button(hwnd, &l, 1)?;
    std::thread::sleep(Duration::from_millis(800));
    check(&mut ok, window_rect(hwnd) == restored_rect, "restore button");

    // Snap Layouts: the flyout covers the pane below maximize while it is
    // hovered (the pane itself does not change: its shell is idle).
    let w = crate::client_size(hwnd).0 as i32;
    let max_x = w - 2 * l.button_w + l.button_w / 2;
    let below = {
        let (a, b) = (screen(hwnd, max_x - 150, l.bar + 8), screen(hwnd, max_x + 50, l.bar + 160));
        RECT { left: a.x, top: a.y, right: b.x, bottom: b.y }
    };
    point_at(hwnd, x, y + l.bar)?;
    std::thread::sleep(SETTLE);
    let before = screen_pixels(below);
    point_at(hwnd, max_x, l.mid_y())?;
    std::thread::sleep(Duration::from_millis(2000));
    let during = screen_pixels(below);
    let changed = before.chunks(4).zip(during.chunks(4)).filter(|(a, b)| a != b).count();
    let total = before.len() / 4;
    check(
        &mut ok,
        !before.is_empty() && changed * 4 > total,
        &format!("hovering maximize opens Snap Layouts: {changed} of {total} px below it changed"),
    );
    point_at(hwnd, x, y + l.bar)?;
    key(VK_ESCAPE);
    std::thread::sleep(SETTLE);

    // The system menu: a right click on the bar, then Alt+Space.
    point_at(hwnd, x, y)?;
    crate::chrome::mouse(MOUSEEVENTF_RIGHTDOWN);
    std::thread::sleep(Duration::from_millis(30));
    crate::chrome::mouse(MOUSEEVENTF_RIGHTUP);
    let m = wait_for(menu_open);
    key(VK_ESCAPE);
    check(&mut ok, m, "right click on the bar opens the system menu");
    wait_for(|| !menu_open());
    point_at(hwnd, x, y + l.bar)?;
    click();
    std::thread::sleep(SETTLE);
    chord(&[VK_MENU, VK_SPACE]);
    let m = wait_for(menu_open);
    key(VK_ESCAPE);
    check(&mut ok, m, "Alt+Space opens the system menu");
    wait_for(|| !menu_open());

    // A theme change reaches both bars.
    write_config(dir, "light")?;
    let themed = t.wait_line("bench op=theme name=light", TIMEOUT)?.is_some();
    std::thread::sleep(Duration::from_millis(800));
    let light = theme_named("light").unwrap();
    for (what, h) in [("first", first), ("second", hwnd)] {
        raise(h);
        std::thread::sleep(SETTLE);
        let (cw, _, px) = capture(h)?;
        let i = ((l.mid_y() as usize) * cw as usize + (l.drag_x0 + 20) as usize) * 4;
        let got = (px[i + 2], px[i + 1], px[i]);
        check(
            &mut ok,
            themed && got == rgb(light.titlebar),
            &format!("light theme on the {what} window's bar: {got:?}"),
        );
    }

    // The minimize button trims this surface only; the restore draws fast.
    raise(hwnd);
    press_button(hwnd, &l, 0)?;
    let min = t.wait_line("bench op=minimized ", TIMEOUT)?;
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    check(
        &mut ok,
        iconic && min.as_deref().is_some_and(|m| field(m, "gpu_trim") == Some(0) && field(m, "window") == Some(1)),
        &format!("minimize button, only its surface trimmed: {}", min.as_deref().unwrap_or("no ack")),
    );
    show(hwnd, SW_RESTORE);
    let restored = t.wait_line("bench op=restored ", TIMEOUT)?;
    let fast = restored.as_deref().and_then(|r| field(r, "frame_ms")).is_some_and(|ms| ms < 50);
    check(&mut ok, fast, &format!("restored: {}", restored.as_deref().unwrap_or("no ack")));

    // Alt+F4 closes this window only.
    raise(hwnd);
    point_at(hwnd, x, y + l.bar)?;
    click();
    std::thread::sleep(SETTLE);
    chord(&[VK_MENU, VK_F4]);
    let c = closed_alone(t, hwnd)?;
    check(&mut ok, c, "Alt+F4 closes the second window only");
    // Its last tab closing (Ctrl+Shift+W) closes a new one.
    let hwnd = new_window(t, first)?;
    let (w, h) = crate::client_size(hwnd);
    point_at(hwnd, w as i32 / 2, h as i32 * 3 / 4)?;
    click();
    std::thread::sleep(SETTLE);
    chord(&[VK_CONTROL, VK_SHIFT, VK_W]);
    let c = closed_alone(t, hwnd)?;
    check(&mut ok, c, "Ctrl+Shift+W on its last tab closes that window only");
    // So does the close button.
    let hwnd = new_window(t, first)?;
    std::thread::sleep(SETTLE);
    press_button(hwnd, &l, 2)?;
    let c = closed_alone(t, hwnd)?;
    check(&mut ok, c, "the close button closes that window only");
    // The first window's close button ends the process.
    raise(first);
    std::thread::sleep(SETTLE);
    press_button(first, &l, 2)?;
    let t0 = Instant::now();
    let exited = loop {
        match t.child.try_wait() {
            Ok(Some(st)) => break Some(st),
            _ if t0.elapsed() > TIMEOUT => break None,
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    check(&mut ok, exited.is_some_and(|s| s.success()), &format!("the last window's close button exits: {exited:?}"));
    Ok(ok)
}
