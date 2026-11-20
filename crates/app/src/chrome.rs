//! The custom title bar: brizna draws the caption itself, in the top
//! `TITLEBAR_PX` of the client area.
//!
//! The window keeps `WS_OVERLAPPEDWINDOW`, so the native resize borders,
//! Aero Snap, the DWM shadow, border and rounded corners keep working. A
//! window subclass (it runs before winit's window procedure):
//! - removes the caption and the top border in `WM_NCCALCSIZE`, keeping the
//!   side and bottom frames;
//! - answers `WM_NCHITTEST` for the bar: a top resize band, the caption
//!   buttons (`HTMAXBUTTON` brings up Snap Layouts on Windows 11) and
//!   `HTCAPTION` for the rest;
//! - handles the caption buttons' non-client pointer messages, which
//!   `DefWindowProc` would answer by painting the classic buttons.
//!
//! The layout and the hit test are pure functions of the client width and
//! the scale. The app writes the current layout into the shared
//! `ChromeState` and draws the bar from it; the subclass writes the hovered
//! and pressed buttons and asks for a redraw with `UserEvent::Chrome`.

use crate::app::UserEvent;
use brizna_render::{Prim, Rect, Scene, UiMetrics};
use brizna_theme::{Rgba, Theme};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_SPACE,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    EnableMenuItem, GWL_EXSTYLE, GWL_STYLE, GetSystemMenu, GetWindowLongW, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON,
    HTMINBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED, NCCALCSIZE_PARAMS,
    PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE, SM_CXPADDEDBORDER, SM_CYSIZEFRAME,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetMenuDefaultItem, SetWindowPos, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST,
    WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCRBUTTONDBLCLK,
    WM_NCRBUTTONDOWN, WM_NCRBUTTONUP, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN,
};
use winit::event_loop::EventLoopProxy;

const SUBCLASS_ID: usize = 0x6272_7a63; // "brzc"

/// Height of the title bar, logical px.
pub const TITLEBAR_PX: f32 = 36.0;
/// Width of each caption button, logical px.
pub const BUTTON_PX: f32 = 46.0;
/// Left inset of the title, logical px.
const TITLE_INSET_PX: f32 = 12.0;
/// Side of a caption button's icon, logical px.
const ICON_PX: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

impl Button {
    const ALL: [Button; 3] = [Button::Minimize, Button::Maximize, Button::Close];

    pub fn name(b: Option<Button>) -> &'static str {
        match b {
            Some(Button::Minimize) => "min",
            Some(Button::Maximize) => "max",
            Some(Button::Close) => "close",
            None => "none",
        }
    }

    /// The button a non-client hit-test code names.
    fn from_hit(code: usize) -> Option<Button> {
        match code as u32 {
            HTMINBUTTON => Some(Button::Minimize),
            HTMAXBUTTON => Some(Button::Maximize),
            HTCLOSE => Some(Button::Close),
            _ => None,
        }
    }
}

/// The title bar in physical px, all edges on whole pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChromeLayout {
    /// Client width.
    pub width: f32,
    /// Bar height; the pane starts below it.
    pub bar: f32,
    /// Left edge of the minimize button; maximize and close follow.
    pub buttons_x: f32,
    pub button_w: f32,
    /// Top resize band (the frame thickness at the window's DPI), unused
    /// while maximized.
    pub band: f32,
    /// Left edge of the title.
    pub title_x: f32,
}

impl ChromeLayout {
    pub fn button(&self, b: Button) -> Rect {
        let i = b as usize as f32;
        Rect::new(self.buttons_x + i * self.button_w, 0.0, self.button_w, self.bar)
    }
}

/// The bar for a client `width` px wide at `scale`; `frame` is the frame
/// thickness (`frame_px`).
pub fn layout(width: u32, scale: f64, frame: u32) -> ChromeLayout {
    let s = |v: f32| (v * scale as f32).round();
    let width = width as f32;
    let button_w = s(BUTTON_PX);
    ChromeLayout {
        width,
        bar: s(TITLEBAR_PX),
        // Too narrow for the buttons: they keep their size from the left
        // edge (the minimum window size avoids that).
        buttons_x: (width - 3.0 * button_w).max(0.0),
        button_w,
        band: frame as f32,
        title_x: s(TITLE_INSET_PX),
    }
}

/// What a client point of the bar is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Client,
    Caption,
    Top,
    TopLeft,
    TopRight,
    Button(Button),
}

impl Hit {
    fn code(self) -> u32 {
        match self {
            Hit::Client => HTCLIENT,
            Hit::Caption => HTCAPTION,
            Hit::Top => HTTOP,
            Hit::TopLeft => HTTOPLEFT,
            Hit::TopRight => HTTOPRIGHT,
            Hit::Button(Button::Minimize) => HTMINBUTTON,
            Hit::Button(Button::Maximize) => HTMAXBUTTON,
            Hit::Button(Button::Close) => HTCLOSE,
        }
    }
}

/// Hit test of a client point (physical px).
pub fn hit(l: &ChromeLayout, x: f32, y: f32, maximized: bool) -> Hit {
    if y >= l.bar {
        return Hit::Client;
    }
    if !maximized && y < l.band {
        return if x < l.band {
            Hit::TopLeft
        } else if x >= l.width - l.band {
            Hit::TopRight
        } else {
            Hit::Top
        };
    }
    if x >= l.buttons_x {
        let i = ((x - l.buttons_x) / l.button_w).floor().clamp(0.0, 2.0) as usize;
        return Hit::Button(Button::ALL[i]);
    }
    Hit::Caption
}

/// Shared by the app and the subclass, on the UI thread only.
pub struct ChromeState {
    /// Written by the app after each layout.
    pub layout: Cell<ChromeLayout>,
    /// Written by the subclass.
    pub hover: Cell<Option<Button>>,
    pub pressed: Cell<Option<Button>>,
    /// `TrackMouseEvent` asked for `WM_NCMOUSELEAVE`.
    tracking: Cell<bool>,
    proxy: EventLoopProxy<UserEvent>,
}

impl ChromeState {
    fn set(&self, hover: Option<Button>, pressed: Option<Button>) {
        if (hover, pressed) != (self.hover.get(), self.pressed.get()) {
            self.hover.set(hover);
            self.pressed.set(pressed);
            let _ = self.proxy.send_event(UserEvent::Chrome);
        }
    }

    /// Forgets the pointer (a minimize or a focus loss may skip the leave).
    pub fn clear(&self) {
        self.hover.set(None);
        self.pressed.set(None);
        self.tracking.set(false);
    }
}

/// Frame thickness at the window's DPI: the side and bottom resize border,
/// and how far a maximized window spills past the monitor.
pub fn frame_px(hwnd: HWND) -> u32 {
    // SAFETY: plain queries on a live window.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        (GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)).max(0) as u32
    }
}

pub fn is_maximized(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd) }.as_bool()
}

/// Installs the subclass on a window that is not shown yet and sizes it so
/// that its client area, bar included, is `width` × `height` physical px.
pub fn install(hwnd: HWND, proxy: EventLoopProxy<UserEvent>, width: u32, height: u32) -> Rc<ChromeState> {
    let state = Rc::new(ChromeState {
        layout: Cell::default(),
        hover: Cell::new(None),
        pressed: Cell::new(None),
        tracking: Cell::new(false),
        proxy,
    });
    let data = Rc::into_raw(state.clone());
    // SAFETY: `hwnd` is a live window of this thread; `data` is released in
    // `WM_NCDESTROY`, or right away if the subclass was not installed.
    unsafe {
        if !SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, data as usize).as_bool() {
            drop(Rc::from_raw(data));
            eprintln!("chrome: cannot subclass the window");
            return state;
        }
        // The frame without the caption and the top border: only the left,
        // right and bottom frames are outside the client area.
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
        let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        let mut r = RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, ex, GetDpiForWindow(hwnd));
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        if let Err(e) = SetWindowPos(hwnd, None, 0, 0, r.right - r.left, r.bottom, flags) {
            eprintln!("chrome: apply the frame: {e}");
        }
    }
    state
}

/// Opens the system menu at a screen point and runs the chosen command.
/// `DefWindowProc` does not open it for a window without a caption (right
/// click on the bar), and winit keeps Alt+Space from reaching it.
fn system_menu(hwnd: HWND, x: i32, y: i32) {
    // SAFETY: plain calls on a live window of this thread.
    unsafe {
        let menu = GetSystemMenu(hwnd, false);
        if menu.is_invalid() {
            return;
        }
        // The item states `DefWindowProc` would set.
        let max = is_maximized(hwnd);
        let state = |enabled: bool| MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED };
        let items = [(SC_RESTORE, max), (SC_MOVE, !max), (SC_SIZE, !max), (SC_MINIMIZE, true), (SC_MAXIMIZE, !max)];
        for (item, enabled) in items.into_iter().chain([(SC_CLOSE, true)]) {
            let _ = EnableMenuItem(menu, item, state(enabled));
        }
        let _ = SetMenuDefaultItem(menu, SC_CLOSE, 0);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, None, hwnd, None).0;
        if cmd != 0 {
            let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
        }
    }
}

fn x_of(lparam: LPARAM) -> i32 {
    lparam.0 as u32 as u16 as i16 as i32
}

fn y_of(lparam: LPARAM) -> i32 {
    (lparam.0 as u32 >> 16) as u16 as i16 as i32
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let ptr = data as *const ChromeState;
    if msg == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID);
            drop(Rc::from_raw(ptr));
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
    }
    // SAFETY: `data` is the `Rc` leaked in `install`, alive until
    // `WM_NCDESTROY`.
    let st = unsafe { &*ptr };
    match msg {
        WM_NCCALCSIZE if wparam.0 != 0 => unsafe {
            // SAFETY: with `wParam = TRUE`, `lParam` points to the params;
            // no reference is held across the call that writes them.
            let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
            let top = (*params).rgrc[0].top;
            let r = DefSubclassProc(hwnd, msg, wparam, lparam);
            // Put the top edge back: no caption, no top border. A maximized
            // window spills past the monitor by the frame thickness.
            (*params).rgrc[0].top = top + if is_maximized(hwnd) { frame_px(hwnd) as i32 } else { 0 };
            r
        },
        WM_NCHITTEST => {
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            if r.0 as u32 != HTCLIENT {
                return r;
            }
            let mut p = POINT { x: x_of(lparam), y: y_of(lparam) };
            let _ = unsafe { ScreenToClient(hwnd, &mut p) };
            LRESULT(hit(&st.layout.get(), p.x as f32, p.y as f32, is_maximized(hwnd)).code() as isize)
        }
        WM_NCMOUSEMOVE => {
            let b = Button::from_hit(wparam.0);
            if b.is_some() && !st.tracking.get() {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                st.tracking.set(unsafe { TrackMouseEvent(&mut t) }.is_ok());
            }
            // Moving off the pressed button cancels the press.
            let pressed = st.pressed.get().filter(|&p| Some(p) == b);
            st.set(b, pressed);
            if b.is_some() {
                return LRESULT(0);
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_NCMOUSELEAVE => {
            st.tracking.set(false);
            st.set(None, None);
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        // A fast second click arrives as a double click: it presses too.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => match Button::from_hit(wparam.0) {
            Some(b) => {
                st.set(Some(b), Some(b));
                LRESULT(0)
            }
            None => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
        },
        WM_NCLBUTTONUP => {
            let b = Button::from_hit(wparam.0);
            let run = b.is_some() && st.pressed.get() == b;
            st.set(st.hover.get(), None);
            if run {
                let cmd = match b {
                    Some(Button::Minimize) => SC_MINIMIZE,
                    Some(Button::Maximize) if is_maximized(hwnd) => SC_RESTORE,
                    Some(Button::Maximize) => SC_MAXIMIZE,
                    _ => SC_CLOSE,
                };
                // Through the system command, so the animations, Snap and
                // `CloseRequested` work as for the native buttons.
                let _ = unsafe { PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0)) };
            }
            if b.is_some() {
                return LRESULT(0);
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        // `DefWindowProc` would track the right button itself and never open
        // the menu: take the press, open it on the release.
        WM_NCRBUTTONDOWN | WM_NCRBUTTONDBLCLK if wparam.0 as u32 == HTCAPTION => LRESULT(0),
        WM_NCRBUTTONUP if wparam.0 as u32 == HTCAPTION => {
            system_menu(hwnd, x_of(lparam), y_of(lparam));
            LRESULT(0)
        }
        // Alt+Space (not Ctrl+Alt+Space): the key goes to neither winit nor
        // the terminal, and its char opens the system menu below the bar.
        WM_SYSKEYDOWN if wparam.0 == VK_SPACE.0 as usize && unsafe { GetKeyState(VK_CONTROL.0 as i32) } >= 0 => {
            LRESULT(0)
        }
        WM_SYSCHAR if wparam.0 == ' ' as usize && unsafe { GetKeyState(VK_CONTROL.0 as i32) } >= 0 => {
            let mut p = POINT { x: 0, y: st.layout.get().bar as i32 };
            let _ = unsafe { ClientToScreen(hwnd, &mut p) };
            system_menu(hwnd, p.x, p.y);
            LRESULT(0)
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
    }
}

const WHITE: u32 = 0xffff_ffff;

/// A caption button's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// A line of text centered vertically in `r`, `inset` px from its left
/// edge and cut at its right edge minus `inset`.
pub fn label(scene: &mut Scene, um: UiMetrics, r: Rect, inset: f32, s: &str, color: u32, bold: bool) {
    let y = r.y + ((r.h - um.height as f32) / 2.0).round();
    let p = scene.text(s, r.x + inset, y, r.w - 2.0 * inset, color, bold);
    scene.over.push(p);
}

/// A ✕ of side `k` centered on (cx, cy).
pub fn cross(scene: &mut Scene, cx: f32, cy: f32, k: f32, width: f32, color: u32) {
    let h = k / 2.0;
    scene.over.push(Prim::Segment { a: [cx - h, cy - h], b: [cx + h, cy + h], width, color });
    scene.over.push(Prim::Segment { a: [cx - h, cy + h], b: [cx + h, cy - h], width, color });
}

/// A caption button in `b`: its fill (if hovered or pressed) and its icon
/// in `color`. `bg` is the opaque color behind the icon, which the restore
/// icon's front window is filled with.
pub fn button(scene: &mut Scene, b: Rect, icon: Icon, fill: Option<u32>, bg: u32, color: u32, scale: f64) {
    let s = |v: f32| (v * scale as f32).round();
    // Physical px for strokes: 1 px at 100 and 125 %, 2 px at 150 %.
    let line = (scale as f32).round().max(1.0);
    let k = s(ICON_PX);
    if let Some(fill) = fill {
        scene.over.push(Prim::Rect { rect: b, color: fill });
    }
    let cx = b.x + (b.w / 2.0).round();
    let cy = b.y + b.h / 2.0;
    // The icon's box, on whole pixels so its 1 px outlines stay crisp.
    let (ix, iy) = ((cx - k / 2.0).round(), (cy - k / 2.0).round());
    let outline = |scene: &mut Scene, r: Rect, fill: u32| {
        scene.over.push(Prim::Rounded { rect: r, radius: line, fill, border: color, border_width: line });
    };
    match icon {
        // A line centered on a pixel row.
        Icon::Minimize => {
            let ly = (cy - line / 2.0).round() + line / 2.0;
            scene.over.push(Prim::Segment { a: [ix, ly], b: [ix + k, ly], width: line, color });
        }
        Icon::Maximize => outline(scene, Rect::new(ix, iy, k, k), 0),
        // The back window, then the front one filled to hide the overlap.
        Icon::Restore => {
            let o = s(2.0);
            outline(scene, Rect::new(ix + o, iy, k - o, k - o), 0);
            outline(scene, Rect::new(ix, iy + o, k - o, k - o), bg);
        }
        Icon::Close => cross(scene, cx, cy, k, line, color),
    }
}

/// What the bar shows besides the layout.
pub struct Bar<'a> {
    pub title: &'a str,
    pub focused: bool,
    pub maximized: bool,
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
}

/// Draws the bar into `scene`: its background under the panes, the title
/// and the caption buttons over them.
pub fn build(scene: &mut Scene, l: &ChromeLayout, theme: &Theme, um: UiMetrics, scale: f64, bar: &Bar) {
    let titlebar = theme.titlebar;
    scene.under.push(Prim::Rect { rect: Rect::new(0.0, 0.0, l.width, l.bar), color: titlebar.0 });
    let text = if bar.focused { theme.tab_text } else { theme.tab_text_inactive };
    let title = Rect::new(l.title_x, 0.0, (l.buttons_x - l.title_x).max(0.0), l.bar);
    label(scene, um, title, 0.0, bar.title, text.0, false);
    for b in Button::ALL {
        let lit = bar.hover == Some(b) || bar.pressed == Some(b);
        let (fill, color) = match b {
            Button::Close if lit => (Some(theme.close_hover), Rgba(WHITE)),
            _ if lit => (Some(theme.button_hover), text),
            _ => (None, text),
        };
        let bg = fill.map_or(titlebar, |f| f.over(titlebar));
        let icon = match b {
            Button::Minimize => Icon::Minimize,
            Button::Maximize if bar.maximized => Icon::Restore,
            Button::Maximize => Icon::Maximize,
            Button::Close => Icon::Close,
        };
        button(scene, l.button(b), icon, fill.map(|f| f.0), bg.0, color.0, scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [f64; 4] = [1.0, 1.25, 1.5, 1.75];

    fn whole(v: f32) -> bool {
        v.fract() == 0.0
    }

    #[test]
    fn layout_on_whole_pixels() {
        for scale in SCALES {
            let frame = (8.0 * scale).round() as u32;
            for width in [1401, 1750, 2100, 2451] {
                let l = layout(width, scale, frame);
                for v in [l.bar, l.buttons_x, l.button_w, l.band, l.title_x] {
                    assert!(whole(v), "{v} at {scale}");
                }
                // Flush with the right edge.
                let close = l.button(Button::Close);
                assert_eq!(close.x + close.w, width as f32);
                assert_eq!(l.button(Button::Maximize).x + l.button_w, close.x);
                assert_eq!(l.bar, (36.0 * scale as f32).round());
            }
        }
    }

    #[test]
    fn narrow_window_keeps_the_buttons_inside() {
        let l = layout(100, 1.0, 8);
        assert_eq!(l.buttons_x, 0.0);
        assert_eq!(hit(&l, 0.0, 20.0, false), Hit::Button(Button::Minimize));
        assert_eq!(hit(&l, 50.0, 20.0, false), Hit::Button(Button::Maximize));
        // Close is cut by the window's edge, still reachable.
        assert_eq!(hit(&l, 99.0, 20.0, false), Hit::Button(Button::Close));
    }

    #[test]
    fn hit_regions() {
        for scale in SCALES {
            let frame = (8.0 * scale).round() as u32;
            let l = layout(1750, scale, frame);
            let f = frame as f32;
            let mid = l.buttons_x / 2.0;
            // Top band and its corners.
            assert_eq!(hit(&l, mid, 0.0, false), Hit::Top);
            assert_eq!(hit(&l, mid, f - 1.0, false), Hit::Top);
            assert_eq!(hit(&l, 0.0, 0.0, false), Hit::TopLeft);
            assert_eq!(hit(&l, f - 1.0, 0.0, false), Hit::TopLeft);
            assert_eq!(hit(&l, l.width - 1.0, 0.0, false), Hit::TopRight);
            assert_eq!(hit(&l, l.width - f, 0.0, false), Hit::TopRight);
            assert_eq!(hit(&l, l.width - 1.0, f - 1.0, false), Hit::TopRight);
            // The band takes precedence over the buttons.
            assert_eq!(hit(&l, l.buttons_x + 1.0, 0.0, false), Hit::Top);
            // Below the band: caption, then buttons.
            assert_eq!(hit(&l, mid, f, false), Hit::Caption);
            assert_eq!(hit(&l, 0.0, f, false), Hit::Caption);
            assert_eq!(hit(&l, l.buttons_x - 1.0, f, false), Hit::Caption);
            assert_eq!(hit(&l, mid, l.bar - 1.0, false), Hit::Caption);
            for b in Button::ALL {
                let r = l.button(b);
                assert_eq!(hit(&l, r.x, l.bar - 1.0, false), Hit::Button(b));
                assert_eq!(hit(&l, r.x + r.w - 1.0, f, false), Hit::Button(b));
            }
            // The pane.
            assert_eq!(hit(&l, mid, l.bar, false), Hit::Client);
            assert_eq!(hit(&l, l.width - 1.0, l.bar, false), Hit::Client);
            // Maximized: no band.
            assert_eq!(hit(&l, mid, 0.0, true), Hit::Caption);
            assert_eq!(hit(&l, 0.0, 0.0, true), Hit::Caption);
            assert_eq!(hit(&l, l.width - 1.0, 0.0, true), Hit::Button(Button::Close));
        }
    }

    #[test]
    fn hit_codes() {
        let codes = [
            (Hit::Client, HTCLIENT),
            (Hit::Caption, HTCAPTION),
            (Hit::Top, HTTOP),
            (Hit::TopLeft, HTTOPLEFT),
            (Hit::TopRight, HTTOPRIGHT),
            (Hit::Button(Button::Minimize), HTMINBUTTON),
            (Hit::Button(Button::Maximize), HTMAXBUTTON),
            (Hit::Button(Button::Close), HTCLOSE),
        ];
        for (h, c) in codes {
            assert_eq!(h.code(), c);
        }
        for b in Button::ALL {
            assert_eq!(Button::from_hit(Hit::Button(b).code() as usize), Some(b));
        }
        assert_eq!(Button::from_hit(HTCAPTION as usize), None);
    }

    #[test]
    fn screen_point_from_lparam() {
        // Negative coordinates (a monitor left of the primary one).
        let lp = LPARAM(((-5i16 as u16 as u32) | ((-7i16 as u16 as u32) << 16)) as isize);
        assert_eq!((x_of(lp), y_of(lp)), (-5, -7));
        let lp = LPARAM((1200 | (300 << 16)) as isize);
        assert_eq!((x_of(lp), y_of(lp)), (1200, 300));
    }
}
