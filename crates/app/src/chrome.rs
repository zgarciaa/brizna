//! The custom title bar: brizna draws the caption itself, in the top
//! `TITLEBAR_PX` of the client area.
//!
//! The window keeps `WS_OVERLAPPEDWINDOW`, so the native resize borders,
//! Aero Snap, the DWM shadow, border and rounded corners keep working. A
//! window subclass (it runs before winit's window procedure):
//! - removes the caption and the top border in `WM_NCCALCSIZE`, keeping the
//!   side and bottom frames;
//! - answers `WM_NCHITTEST` for the bar: a top resize band, the caption
//!   buttons (`HTMAXBUTTON` brings up Snap Layouts on Windows 11),
//!   `HTCLIENT` on the tabs and the new-tab button (the app handles them as
//!   client pointer input) and `HTCAPTION` for the rest;
//! - handles the caption buttons' non-client pointer messages, which
//!   `DefWindowProc` would answer by painting the classic buttons.
//!
//! The layout and the hit test are pure functions of the client width and
//! the scale. The app writes the current layout into the shared
//! `ChromeState` and draws the bar from it; the subclass writes the hovered
//! and pressed buttons and asks for a redraw with `UserEvent::Chrome`.

use crate::app::{UserEvent, WinKey};
use crate::notices::Mark;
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
    EnableMenuItem, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetSystemMenu, GetWindowLongW, HTCAPTION, HTCLIENT, HTCLOSE,
    HTMAXBUTTON, HTMINBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED,
    NCCALCSIZE_PARAMS, PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE,
    SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetMenuDefaultItem,
    SetWindowPos, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_NCCALCSIZE,
    WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
    WM_NCRBUTTONDBLCLK, WM_NCRBUTTONDOWN, WM_NCRBUTTONUP, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN,
};
use winit::event_loop::EventLoopProxy;

const SUBCLASS_ID: usize = 0x6272_7a63; // "brzc"

/// Height of the title bar, logical px.
pub const TITLEBAR_PX: f32 = 36.0;
/// Width of each caption button, logical px.
pub const BUTTON_PX: f32 = 46.0;
/// Left inset of a tab's title, logical px.
const TITLE_INSET_PX: f32 = 12.0;
/// Side of a caption button's icon, logical px.
const ICON_PX: f32 = 10.0;
/// Where the tab strip starts, logical px from the left edge.
const STRIP_X0_PX: f32 = 8.0;
/// Between two tabs, and between the last tab and the new-tab button.
const TAB_GAP_PX: f32 = 4.0;
/// Tab widths, logical px: all tabs share one width within these.
const TAB_MIN_PX: f32 = 120.0;
const TAB_MAX_PX: f32 = 240.0;
/// Space between a tab pill and the bar's top and bottom edges.
const PILL_INSET_PX: f32 = 5.0;
/// The ✕ slot of a tab: its side, and its gap to the tab's right end.
const CLOSE_SLOT_PX: f32 = 16.0;
const CLOSE_GAP_PX: f32 = 6.0;
/// Side of the ✕ itself, and of the mark of a notice in its place.
const CLOSE_ICON_PX: f32 = 8.0;
/// The mark of a tab with a maximized pane, before its title, and the gap
/// between the two, logical px.
const MAXIMIZED_ICON_PX: f32 = 10.0;
const MAXIMIZED_GAP_PX: f32 = 6.0;
/// The new-tab button, a square centered vertically.
const NEW_TAB_PX: f32 = 28.0;
/// Corner radius of the new-tab button's hover fill.
const NEW_TAB_RADIUS_PX: f32 = 6.0;
/// The drag area between the new-tab button and the caption buttons is
/// at least this wide.
const DRAG_MIN_PX: f32 = 40.0;
/// A press on a tab becomes a drag after more horizontal motion than this.
const DRAG_START_PX: f32 = 4.0;
/// While a dragged tab is this close to an end of the visible strip, the
/// strip scrolls toward that end by `SCROLL_STEP_PX` a step.
const EDGE_PX: f32 = 24.0;
const SCROLL_STEP_PX: f32 = 8.0;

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
    /// Where the strip starts, and the left edge of the first tab at scroll
    /// 0; tab `i` starts at `tab_x0 + i · tab_pitch − scroll`.
    pub tab_x0: f32,
    pub tab_w: f32,
    pub tab_pitch: f32,
    /// Every tab, also those scrolled out of the strip.
    pub tabs: usize,
    /// The visible strip's width from `tab_x0`: all the tabs, or what is
    /// left for them when they overflow.
    pub strip_w: f32,
    /// All the tabs side by side.
    pub content_w: f32,
    /// How far the strip is scrolled: whole px in `[0, content_w − strip_w]`.
    pub scroll: f32,
    /// `tab_w` was frozen (closing with the ✕) instead of fitted.
    pub frozen: bool,
    /// Left edge of the new-tab button, and its side.
    pub new_tab: f32,
    pub new_w: f32,
    /// Left edge of the drag area, which ends at the caption buttons.
    pub drag_x0: f32,
    /// Scaled constants the hit test and the drawing share.
    pub pill_inset: f32,
    pub close_slot: f32,
    pub close_gap: f32,
    pub title_inset: f32,
    /// Scaled constants of a tab drag: the motion that starts it, the zone
    /// at either end of the strip that scrolls it, and the scroll step.
    pub drag_start: f32,
    pub edge: f32,
    pub scroll_step: f32,
}

impl ChromeLayout {
    pub fn button(&self, b: Button) -> Rect {
        let i = b as usize as f32;
        Rect::new(self.buttons_x + i * self.button_w, 0.0, self.button_w, self.bar)
    }

    /// Left edge of slot `i`, with the scroll.
    pub fn slot_x(&self, i: usize) -> f32 {
        self.tab_x0 + i as f32 * self.tab_pitch - self.scroll
    }

    /// A tab's pill with its left edge at `x`.
    pub fn pill(&self, x: f32) -> Rect {
        Rect::new(x, self.pill_inset, self.tab_w, self.bar - 2.0 * self.pill_inset)
    }

    /// Tab `i`'s pill (it may be cut by the strip's ends).
    pub fn tab(&self, i: usize) -> Rect {
        self.pill(self.slot_x(i))
    }

    /// The ✕ slot of the tab whose pill is `t`.
    pub fn close_in(&self, t: Rect) -> Rect {
        let y = ((self.bar - self.close_slot) / 2.0).round();
        Rect::new(t.x + t.w - self.close_gap - self.close_slot, y, self.close_slot, self.close_slot)
    }

    /// Tab `i`'s ✕ slot.
    pub fn close(&self, i: usize) -> Rect {
        self.close_in(self.tab(i))
    }

    pub fn new_tab_rect(&self) -> Rect {
        Rect::new(self.new_tab, ((self.bar - self.new_w) / 2.0).round(), self.new_w, self.new_w)
    }

    /// The visible strip, over the bar's height: tabs are cut at its ends.
    pub fn strip(&self) -> Rect {
        Rect::new(self.tab_x0, 0.0, self.strip_w, self.bar)
    }

    pub fn strip_end(&self) -> f32 {
        self.tab_x0 + self.strip_w
    }

    pub fn in_strip(&self, x: f32, y: f32) -> bool {
        y >= 0.0 && y < self.bar && x >= self.tab_x0 && x < self.strip_end()
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_w - self.strip_w).max(0.0)
    }

    /// The same layout scrolled by `scroll` px, rounded and clamped.
    pub fn scrolled(mut self, scroll: f32) -> Self {
        self.scroll = scroll.round().clamp(0.0, self.max_scroll());
        self
    }

    /// The scroll that shows tab `i` whole with the least movement.
    pub fn ensure_visible(&self, i: usize) -> f32 {
        let left = i as f32 * self.tab_pitch;
        let right = left + self.tab_w;
        let s = if left < self.scroll {
            left
        } else if right > self.scroll + self.strip_w {
            right - self.strip_w
        } else {
            self.scroll
        };
        s.clamp(0.0, self.max_scroll())
    }

    /// The tab whose column `x` is in, if any: gaps are not tabs, and a tab
    /// cut by an end of the strip is only its visible part.
    fn tab_at(&self, x: f32) -> Option<usize> {
        if x < self.tab_x0 || x >= self.strip_end() || self.tab_pitch <= 0.0 {
            return None;
        }
        let rel = x - self.tab_x0 + self.scroll;
        let i = (rel / self.tab_pitch).floor() as usize;
        (i < self.tabs && rel - i as f32 * self.tab_pitch < self.tab_w).then_some(i)
    }

    fn on_new_tab(&self, x: f32) -> bool {
        x >= self.new_tab && x < self.new_tab + self.new_w
    }

    /// The left edge a dragged tab is drawn at: it follows the pointer, held
    /// by the point it was grabbed at, and stays within the visible strip.
    pub fn drag_x(&self, pointer_x: f32, grab_dx: f32) -> f32 {
        let max = (self.strip_end() - self.tab_w).max(self.tab_x0);
        (pointer_x - grab_dx).round().clamp(self.tab_x0, max)
    }

    /// The slot a dragged tab whose left edge is at `x` goes to: the nearest
    /// one.
    pub fn drag_slot(&self, x: f32) -> usize {
        let slot = ((x - self.tab_x0 + self.scroll) / self.tab_pitch).round();
        slot.clamp(0.0, self.tabs.saturating_sub(1) as f32) as usize
    }

    /// Which way the strip scrolls while a dragged tab's left edge is at
    /// `x`: toward the end it is near (−1 the start, 1 the end) if the strip
    /// can still scroll that way, else 0.
    pub fn drag_scroll(&self, x: f32) -> f32 {
        if x - self.tab_x0 < self.edge && self.scroll > 0.0 {
            -1.0
        } else if self.strip_end() - (x + self.tab_w) < self.edge && self.scroll < self.max_scroll() {
            1.0
        } else {
            0.0
        }
    }
}

/// The slot tab `i` is drawn in while tab `from` is dragged to slot `to`:
/// the others close the gap it left and open one at `to`.
pub fn shifted_slot(i: usize, from: usize, to: usize) -> usize {
    if from < to && i > from && i <= to {
        i - 1
    } else if to < from && i >= to && i < from {
        i + 1
    } else {
        i
    }
}

/// The bar for a client `width` px wide at `scale` with `tabs` tabs; `frame`
/// is the frame thickness (`frame_px`). Tabs share one width that fits them
/// within its bounds, or `frozen_w` while it is frozen; the result is not
/// scrolled (see `scrolled`).
pub fn layout(width: u32, scale: f64, frame: u32, tabs: usize, frozen_w: Option<f32>) -> ChromeLayout {
    let s = |v: f32| (v * scale as f32).round();
    let width = width as f32;
    let button_w = s(BUTTON_PX);
    // Too narrow for the buttons: they keep their size from the left edge
    // (the minimum window size avoids that).
    let buttons_x = (width - 3.0 * button_w).max(0.0);
    let (x0, gap, new_w) = (s(STRIP_X0_PX), s(TAB_GAP_PX), s(NEW_TAB_PX));
    // What the tabs may take: after the strip come a gap, the new-tab button
    // and the drag area.
    let avail = (buttons_x - x0 - gap - new_w - s(DRAG_MIN_PX)).max(0.0);
    let n = tabs.max(1) as f32;
    let fitted = ((avail + gap) / n - gap).floor().clamp(s(TAB_MIN_PX), s(TAB_MAX_PX));
    let tab_w = frozen_w.unwrap_or(fitted);
    let tab_pitch = tab_w + gap;
    let content_w = n * tab_pitch - gap;
    // Tabs that do not fit scroll; the new-tab button stays right after the
    // visible strip.
    let strip_w = content_w.min(avail);
    let new_tab = x0 + strip_w + gap;
    ChromeLayout {
        width,
        bar: s(TITLEBAR_PX),
        buttons_x,
        button_w,
        band: frame as f32,
        tab_x0: x0,
        tab_w,
        tab_pitch,
        tabs,
        strip_w,
        content_w,
        scroll: 0.0,
        frozen: frozen_w.is_some(),
        new_tab,
        new_w,
        drag_x0: new_tab + new_w,
        pill_inset: s(PILL_INSET_PX),
        close_slot: s(CLOSE_SLOT_PX),
        close_gap: s(CLOSE_GAP_PX),
        title_inset: s(TITLE_INSET_PX),
        drag_start: s(DRAG_START_PX),
        edge: s(EDGE_PX),
        scroll_step: s(SCROLL_STEP_PX),
    }
}

/// What a client point of the tab strip is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabHit {
    Tab(usize),
    Close(usize),
    NewTab,
}

/// The strip element at a client point (physical px), `None` on the gaps,
/// the drag area, the caption buttons and below the bar.
pub fn tab_hit(l: &ChromeLayout, x: f32, y: f32) -> Option<TabHit> {
    if y < 0.0 || y >= l.bar || x >= l.buttons_x {
        return None;
    }
    if let Some(i) = l.tab_at(x) {
        let c = l.close(i);
        let on_close = x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h;
        return Some(if on_close { TabHit::Close(i) } else { TabHit::Tab(i) });
    }
    l.on_new_tab(x).then_some(TabHit::NewTab)
}

/// The strip element under the pointer, as drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabHover {
    pub tab: Option<usize>,
    /// On the hovered tab's ✕.
    pub close: bool,
    pub new_tab: bool,
}

impl TabHover {
    pub fn from_hit(h: Option<TabHit>) -> Self {
        match h {
            Some(TabHit::Tab(i)) => Self { tab: Some(i), ..Self::default() },
            Some(TabHit::Close(i)) => Self { tab: Some(i), close: true, new_tab: false },
            Some(TabHit::NewTab) => Self { new_tab: true, ..Self::default() },
            None => Self::default(),
        }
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
    // Tabs and the new-tab button are client input (winit's pointer
    // events); the gaps and the drag area move the window.
    if l.tab_at(x).is_some() || l.on_new_tab(x) {
        return Hit::Client;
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
    /// The window, in the events it sends.
    key: WinKey,
}

impl ChromeState {
    fn set(&self, hover: Option<Button>, pressed: Option<Button>) {
        if (hover, pressed) != (self.hover.get(), self.pressed.get()) {
            self.hover.set(hover);
            self.pressed.set(pressed);
            let _ = self.proxy.send_event(UserEvent::Chrome(self.key));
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

/// Where the cursor is, in client px.
fn cursor_client(hwnd: HWND) -> Option<(f32, f32)> {
    let mut p = POINT::default();
    // SAFETY: plain queries on a live window.
    let ok = unsafe { GetCursorPos(&mut p).is_ok() && ScreenToClient(hwnd, &mut p).as_bool() };
    ok.then_some((p.x as f32, p.y as f32))
}

/// The cursor is over the visible tab strip (for a leave, which carries no
/// position).
pub fn cursor_in_strip(hwnd: HWND, l: &ChromeLayout) -> bool {
    cursor_client(hwnd).is_some_and(|(x, y)| l.in_strip(x, y))
}

/// The cursor is over the bar, left of the caption buttons.
pub fn cursor_in_bar(hwnd: HWND, l: &ChromeLayout) -> bool {
    cursor_client(hwnd).is_some_and(|(x, y)| y >= 0.0 && y < l.bar && x >= 0.0 && x < l.buttons_x)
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
        key: WinKey::of(hwnd),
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
            // Frozen tab widths last while the pointer is in the strip; its
            // gaps are `HTCAPTION`, so the app sees no motion there.
            let frozen = st.layout.get().frozen;
            if frozen {
                let mut p = POINT { x: x_of(lparam), y: y_of(lparam) };
                let _ = unsafe { ScreenToClient(hwnd, &mut p) };
                if !st.layout.get().in_strip(p.x as f32, p.y as f32) {
                    let _ = st.proxy.send_event(UserEvent::StripLeft(st.key));
                }
            }
            if (b.is_some() || frozen) && !st.tracking.get() {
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
            // Also sent when the pointer enters the client area.
            if st.layout.get().frozen && !cursor_in_strip(hwnd, &st.layout.get()) {
                let _ = st.proxy.send_event(UserEvent::StripLeft(st.key));
            }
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

/// What a tab shows in the bar.
#[derive(Clone, Copy, Debug)]
pub struct TabLabel<'a> {
    pub title: &'a str,
    /// A pane fills the tab: a mark before the title says so.
    pub maximized: bool,
    /// The notice of a pane out of view, where the ✕ goes.
    pub mark: Option<Mark>,
}

/// What the bar shows besides the layout and the tabs' labels.
pub struct Bar {
    pub focused: bool,
    pub maximized: bool,
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
    /// The active tab's index.
    pub active: usize,
    pub tab_hover: TabHover,
    /// While a tab is dragged: its index and the left edge it is drawn at
    /// (`ChromeLayout::drag_x`).
    pub drag: Option<(usize, f32)>,
    /// The tab being renamed: its title gives way to the field
    /// (`rename_field`), which the app draws over the bar.
    pub renaming: Option<usize>,
}

/// Where tab `i`'s title goes when it is in its slot: from the title inset
/// to the ✕ slot, over the pill's height.
pub fn title_area(l: &ChromeLayout, i: usize) -> Rect {
    let r = l.tab(i);
    let c = l.close_in(r);
    let tx = r.x + l.title_inset;
    Rect::new(tx, r.y, (c.x - tx).max(0.0), r.h)
}

/// How far the mark of a maximized pane moves a title to its right.
fn mark_w(maximized: bool, scale: f64) -> f32 {
    let s = |v: f32| (v * scale as f32).round();
    if maximized { s(MAXIMIZED_ICON_PX) + s(MAXIMIZED_GAP_PX) } else { 0.0 }
}

/// Tab `i`'s title does not fit its tab and is cut with an ellipsis.
pub fn title_cut(l: &ChromeLayout, um: UiMetrics, scale: f64, i: usize, tab: TabLabel) -> bool {
    let w = title_area(l, i).w - mark_w(tab.maximized, scale);
    let room = (w / um.advance.max(1) as f32).floor().max(0.0) as usize;
    brizna_render::text::fit(tab.title, room).1
}

/// The rename field of tab `i`: its box over the title area, and where
/// its text starts.
pub fn rename_field(l: &ChromeLayout, um: UiMetrics, scale: f64, i: usize) -> (Rect, f32, f32) {
    let s = |v: f32| (v * scale as f32).round();
    let a = title_area(l, i);
    let h = (um.height as f32 + s(6.0)).min(a.h);
    let r = Rect::new(a.x - s(6.0), (a.y + (a.h - h) / 2.0).round(), a.w + s(6.0), h);
    let ty = a.y + ((a.h - um.height as f32) / 2.0).round();
    (r, a.x, ty)
}

/// Delay before a tab's tooltip shows.
pub const TOOLTIP_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// Draws tab `i`'s whole title in a tooltip under it, inside the window's
/// `width`, over the panes.
pub fn tooltip(scene: &mut Scene, l: &ChromeLayout, theme: &Theme, um: UiMetrics, scale: f64, i: usize, title: &str) {
    let s = |v: f32| (v * scale as f32).round();
    let line = (scale as f32).round().max(1.0);
    let adv = um.advance.max(1) as f32;
    let (pad_x, pad_y) = (s(8.0), s(5.0));
    let max_w = (l.width - 2.0 * s(8.0)).max(0.0);
    let text_w = (title.chars().filter(|c| !c.is_control()).map(brizna_render::text::cols).sum::<usize>() as f32 * adv)
        .min((max_w - 2.0 * pad_x).max(0.0));
    let w = text_w + 2.0 * pad_x;
    let h = um.height as f32 + 2.0 * pad_y;
    let tab = l.tab(i);
    let x = tab.x.max(s(8.0)).min((l.width - s(8.0) - w).max(0.0)).round();
    let y = (l.bar + s(4.0)).round();
    let rect = Rect::new(x, y, w, h);
    scene.over.push(Prim::Rounded {
        rect,
        radius: s(6.0),
        fill: theme.block_header.0,
        border: theme.divider.0,
        border_width: line,
    });
    let p = scene.text(title, x + pad_x, y + pad_y, text_w, theme.foreground.0, false);
    scene.over.push(p);
}

/// The mark of a maximized pane: a window's outline with its title bar, on
/// whole pixels, its left edge at `x` and centered on `cy`.
fn maximized_mark(scene: &mut Scene, x: f32, cy: f32, color: u32, scale: f64) {
    let s = |v: f32| (v * scale as f32).round();
    let line = (scale as f32).round().max(1.0);
    let k = s(MAXIMIZED_ICON_PX);
    let y = (cy - k / 2.0).round();
    let rect = Rect::new(x, y, k, k);
    scene.over.push(Prim::Rounded { rect, radius: line, fill: 0, border: color, border_width: line });
    let ly = y + s(3.0) - line / 2.0;
    // Its round ends stay inside the outline.
    let e = line / 2.0;
    scene.over.push(Prim::Segment { a: [x + e, ly], b: [x + k - e, ly], width: line, color });
}

/// The mark of a notice in the middle of the ✕ slot `c`, on whole pixels: a
/// dot, or a square for a failure, so that it does not need its color.
fn notice_mark(scene: &mut Scene, c: Rect, mark: Mark, theme: &Theme, scale: f64) {
    let k = (CLOSE_ICON_PX * scale as f32).round();
    let rect = Rect::new((c.x + (c.w - k) / 2.0).round(), (c.y + (c.h - k) / 2.0).round(), k, k);
    let (fill, radius) = match mark {
        Mark::Attention => (theme.accent, k / 2.0),
        Mark::Done => (theme.success, k / 2.0),
        Mark::Failed => (theme.error, (scale as f32).round().max(1.0)),
    };
    scene.over.push(Prim::Rounded { rect, radius, fill: fill.0, border: 0, border_width: 0.0 });
}

/// One tab with its pill's left edge at `x`: its fill (`tab_active` for the
/// active one, `tab_hover` under the pointer), its title and, on the active
/// and the hovered tab, its ✕, which gives way to the mark of a notice until
/// the pointer comes. A dragged tab (`on_top`) draws its pill in
/// `over` too, so it covers the titles of the tabs it passes.
#[allow(clippy::too_many_arguments)]
fn tab(
    scene: &mut Scene,
    l: &ChromeLayout,
    theme: &Theme,
    um: UiMetrics,
    scale: f64,
    bar: &Bar,
    i: usize,
    x: f32,
    content: TabLabel,
    on_top: bool,
) {
    let r = l.pill(x);
    // Scrolled out of the strip: nothing of it would be seen.
    if r.x >= l.strip_end() || r.x + r.w <= l.tab_x0 {
        return;
    }
    let s = |v: f32| (v * scale as f32).round();
    let line = (scale as f32).round().max(1.0);
    let text = if bar.focused { theme.tab_text } else { theme.tab_text_inactive };
    let active = i == bar.active;
    let hovered = bar.tab_hover.tab == Some(i);
    let fill = if active {
        Some(theme.tab_active)
    } else if hovered {
        Some(theme.tab_hover)
    } else {
        None
    };
    if let Some(f) = fill {
        let p = Prim::Rounded { rect: r, radius: r.h / 2.0, fill: f.0, border: 0, border_width: 0.0 };
        if on_top { scene.over.push(p) } else { scene.under.push(p) }
    }
    let color = if active { text } else { theme.tab_text_inactive };
    // The title stops before the ✕ slot whether or not the ✕ shows, so it
    // does not move on hover.
    let c = l.close_in(r);
    let tx = r.x + l.title_inset;
    // A tab is never dragged while it is renamed, so it is in its slot.
    if bar.renaming == Some(i) && !on_top {
        let (field, ..) = rename_field(l, um, scale, i);
        scene.over.push(Prim::Rounded {
            rect: field,
            radius: (4.0 * scale as f32).round(),
            fill: theme.block_header.0,
            border: theme.accent.0,
            border_width: line,
        });
    } else {
        if content.maximized {
            maximized_mark(scene, tx, r.y + r.h / 2.0, color.0, scale);
        }
        let tx = tx + mark_w(content.maximized, scale);
        label(scene, um, Rect::new(tx, r.y, (c.x - tx).max(0.0), r.h), 0.0, content.title, color.0, false);
    }
    if let Some(mark) = content.mark.filter(|_| !hovered) {
        notice_mark(scene, c, mark, theme, scale);
    } else if active || hovered {
        if hovered && bar.tab_hover.close {
            scene.over.push(Prim::Rounded {
                rect: c,
                radius: c.w / 2.0,
                fill: theme.button_hover.0,
                border: 0,
                border_width: 0.0,
            });
        }
        cross(scene, c.x + c.w / 2.0, c.y + c.h / 2.0, s(CLOSE_ICON_PX), line, color.0);
    }
}

/// The tab strip, clipped to its visible part so that a tab is cut cleanly
/// at either end: the tabs in their slots (shifted around a dragged one,
/// which comes last, over its neighbours), then the new-tab button.
fn strip<'a, I>(scene: &mut Scene, l: &ChromeLayout, theme: &Theme, um: UiMetrics, scale: f64, bar: &Bar, tabs: I)
where
    I: Iterator<Item = TabLabel<'a>> + Clone,
{
    let s = |v: f32| (v * scale as f32).round();
    let line = (scale as f32).round().max(1.0);
    let text = if bar.focused { theme.tab_text } else { theme.tab_text_inactive };
    let clip = Prim::Clip(Some(l.strip()));
    scene.under.push(clip.clone());
    scene.over.push(clip);
    let drag = bar.drag.filter(|&(d, _)| d < l.tabs).map(|(d, x)| (d, x, l.drag_slot(x)));
    for (i, label) in tabs.clone().enumerate() {
        let x = match drag {
            Some((d, _, _)) if d == i => continue,
            Some((d, _, to)) => l.slot_x(shifted_slot(i, d, to)),
            None => l.slot_x(i),
        };
        tab(scene, l, theme, um, scale, bar, i, x, label, false);
    }
    if let Some((d, x, _)) = drag
        && let Some(label) = tabs.clone().nth(d)
    {
        tab(scene, l, theme, um, scale, bar, d, x, label, true);
    }
    scene.under.push(Prim::Clip(None));
    scene.over.push(Prim::Clip(None));
    let nb = l.new_tab_rect();
    if nb.x + nb.w > l.buttons_x {
        return;
    }
    if bar.tab_hover.new_tab {
        let radius = s(NEW_TAB_RADIUS_PX);
        scene.over.push(Prim::Rounded { rect: nb, radius, fill: theme.button_hover.0, border: 0, border_width: 0.0 });
    }
    // A + on whole pixels, as the caption icons.
    let k = s(ICON_PX);
    let (cx, cy) = (nb.x + nb.w / 2.0, nb.y + nb.h / 2.0);
    let (ix, iy) = ((cx - k / 2.0).round(), (cy - k / 2.0).round());
    let ly = (cy - line / 2.0).round() + line / 2.0;
    let lx = (cx - line / 2.0).round() + line / 2.0;
    scene.over.push(Prim::Segment { a: [ix, ly], b: [ix + k, ly], width: line, color: text.0 });
    scene.over.push(Prim::Segment { a: [lx, iy], b: [lx, iy + k], width: line, color: text.0 });
}

/// Draws the bar into `scene`: its background and the tab pills under the
/// panes, the titles, the icons and the caption buttons over them.
pub fn build<'a, I>(scene: &mut Scene, l: &ChromeLayout, theme: &Theme, um: UiMetrics, scale: f64, bar: &Bar, tabs: I)
where
    I: Iterator<Item = TabLabel<'a>> + Clone,
{
    let titlebar = theme.titlebar;
    scene.under.push(Prim::Rect { rect: Rect::new(0.0, 0.0, l.width, l.bar), color: titlebar.0 });
    let text = if bar.focused { theme.tab_text } else { theme.tab_text_inactive };
    strip(scene, l, theme, um, scale, bar, tabs);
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
                let l = layout(width, scale, frame, 1, None);
                for v in [l.bar, l.buttons_x, l.button_w, l.band, l.tab_x0, l.tab_w, l.new_tab, l.drag_x0] {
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
        let l = layout(100, 1.0, 8, 1, None);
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
            let l = layout(1750, scale, frame, 1, None);
            let f = frame as f32;
            // The middle of the drag area.
            let mid = (l.drag_x0 + l.buttons_x) / 2.0;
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
            assert_eq!(hit(&l, l.drag_x0, f, false), Hit::Caption);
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

    const TAB_COUNTS: [usize; 5] = [1, 4, 9, 10, 30];

    #[test]
    fn strip_layout() {
        for scale in SCALES {
            let s = |v: f32| (v * scale as f32).round();
            let frame = (8.0 * scale).round() as u32;
            for n in TAB_COUNTS {
                let l = layout(1750, scale, frame, n, None);
                let all = [l.tab_x0, l.tab_w, l.tab_pitch, l.strip_w, l.content_w, l.new_tab, l.new_w, l.drag_x0];
                for v in all.into_iter().chain([l.pill_inset]) {
                    assert!(whole(v), "{v} at {scale} with {n} tabs");
                }
                // One width for all, within the clamp.
                assert!(l.tab_w >= s(120.0) && l.tab_w <= s(240.0), "{} at {scale}", l.tab_w);
                assert_eq!(l.tab_pitch, l.tab_w + s(4.0));
                assert_eq!(l.tab_x0, s(8.0));
                assert_eq!(l.tabs, n);
                assert_eq!(l.content_w, n as f32 * l.tab_pitch - s(4.0));
                assert!(l.strip_w <= l.content_w);
                assert_eq!((l.scroll, l.frozen), (0.0, false));
                // The new-tab button one gap after the visible strip: after the
                // last tab when they all fit.
                assert_eq!(l.new_tab, l.strip_end() + s(4.0));
                if l.max_scroll() == 0.0 {
                    let last = l.tab(n - 1);
                    assert_eq!(l.new_tab, last.x + last.w + s(4.0));
                }
                // The drag area keeps at least 40 logical px.
                assert!(l.buttons_x - l.drag_x0 >= s(40.0), "drag area at {scale} with {n} tabs");
                // The caption buttons stay flush right.
                let close = l.button(Button::Close);
                assert_eq!(close.x + close.w, 1750.0);
                // The pill: 5 logical px from the bar's edges.
                let t = l.tab(0);
                assert_eq!((t.y, t.h), (s(5.0), l.bar - 2.0 * s(5.0)));
            }
        }
    }

    #[test]
    fn strip_widths_at_125() {
        // 1400 logical at 125 %: 1476 px for the tabs; from 10 tabs on they
        // keep 150 px and scroll.
        let widths: Vec<_> = TAB_COUNTS
            .iter()
            .map(|&n| layout(1750, 1.25, 10, n, None))
            .map(|l| (l.tab_w, l.strip_w, l.max_scroll()))
            .collect();
        let want = [
            (300.0, 300.0, 0.0),
            (300.0, 1215.0, 0.0),
            (159.0, 1471.0, 0.0),
            (150.0, 1476.0, 69.0),
            (150.0, 1476.0, 3169.0),
        ];
        assert_eq!(widths, want);
        // The drag area keeps its 40 logical px when the strip overflows.
        let l = layout(1750, 1.25, 10, 20, None);
        assert_eq!((l.new_tab, l.drag_x0, l.buttons_x), (1491.0, 1526.0, 1576.0));
    }

    #[test]
    fn strip_hits() {
        for scale in SCALES {
            let frame = (8.0 * scale).round() as u32;
            let l = layout(1750, scale, frame, 4, None);
            let f = frame as f32;
            let cy = l.bar / 2.0;
            for i in 0..4 {
                let t = l.tab(i);
                // A tab is client input, also on the bar rows above and below
                // its pill; the top band still wins.
                assert_eq!(hit(&l, t.x, cy, false), Hit::Client);
                assert_eq!(hit(&l, t.x + t.w - 1.0, l.bar - 1.0, false), Hit::Client);
                assert_eq!(hit(&l, t.x + 1.0, f, false), Hit::Client);
                assert_eq!(hit(&l, t.x + 1.0, f - 1.0, false), Hit::Top);
                assert_eq!(hit(&l, t.x + 1.0, f - 1.0, true), Hit::Client);
                // The gap after it moves the window.
                assert_eq!(hit(&l, t.x + t.w, cy, false), Hit::Caption);
                assert_eq!(tab_hit(&l, t.x + t.w, cy), None);
                // Its title and its ✕, edges included.
                assert_eq!(tab_hit(&l, t.x, cy), Some(TabHit::Tab(i)));
                assert_eq!(tab_hit(&l, t.x + l.title_inset, cy), Some(TabHit::Tab(i)));
                let c = l.close(i);
                assert_eq!(tab_hit(&l, c.x, c.y), Some(TabHit::Close(i)));
                assert_eq!(tab_hit(&l, c.x + c.w - 1.0, c.y + c.h - 1.0), Some(TabHit::Close(i)));
                assert_eq!(tab_hit(&l, c.x - 1.0, cy), Some(TabHit::Tab(i)));
                assert_eq!(tab_hit(&l, c.x + c.w, cy), Some(TabHit::Tab(i)));
                assert_eq!(tab_hit(&l, c.x + 1.0, c.y - 1.0), Some(TabHit::Tab(i)));
                assert_eq!(tab_hit(&l, c.x + 1.0, c.y + c.h), Some(TabHit::Tab(i)));
            }
            let nb = l.new_tab_rect();
            assert_eq!(hit(&l, nb.x, cy, false), Hit::Client);
            assert_eq!(hit(&l, nb.x + nb.w - 1.0, cy, false), Hit::Client);
            assert_eq!(tab_hit(&l, nb.x, cy), Some(TabHit::NewTab));
            assert_eq!(tab_hit(&l, nb.x - 1.0, cy), None);
            // The drag area.
            assert_eq!(hit(&l, l.drag_x0, cy, false), Hit::Caption);
            assert_eq!(tab_hit(&l, l.drag_x0, cy), None);
            assert_eq!(hit(&l, l.buttons_x - 1.0, cy, false), Hit::Caption);
            // Left of the first tab, and below the bar.
            assert_eq!(hit(&l, l.tab_x0 - 1.0, cy, false), Hit::Caption);
            assert_eq!(tab_hit(&l, l.tab_x0 - 1.0, cy), None);
            assert_eq!(tab_hit(&l, l.tab_x0 + 1.0, l.bar), None);
        }
    }

    /// 20 tabs at 1400 logical and 125 %: 150 px tabs at a 155 px pitch,
    /// the strip from 10 to 1486, 1619 px of scroll.
    fn overflowing() -> ChromeLayout {
        layout(1750, 1.25, 10, 20, None)
    }

    #[test]
    fn scroll_is_clamped_and_whole() {
        let l = overflowing();
        assert_eq!((l.strip(), l.max_scroll()), (Rect::new(10.0, 0.0, 1476.0, 45.0), 1619.0));
        assert_eq!(l.scrolled(-10.0).scroll, 0.0);
        assert_eq!(l.scrolled(100.4).scroll, 100.0);
        assert_eq!(l.scrolled(1e6).scroll, 1619.0);
        // Tabs that fit do not scroll.
        assert_eq!(layout(1750, 1.25, 10, 4, None).scrolled(50.0).scroll, 0.0);
        // Tabs move left by the scroll.
        assert_eq!(l.scrolled(100.0).tab(1).x, l.tab(1).x - 100.0);
    }

    #[test]
    fn ensure_visible_moves_the_least() {
        let l = overflowing();
        let shown = |l: ChromeLayout, i| {
            let t = l.tab(i);
            t.x >= l.tab_x0 && t.x + t.w <= l.strip_end()
        };
        // The first and the last tab.
        assert_eq!(l.scrolled(500.0).ensure_visible(0), 0.0);
        assert_eq!(l.ensure_visible(19), 1619.0);
        // A middle tab: its right edge to the strip's end from the left, its
        // left edge to the strip's start from the right.
        assert_eq!(l.ensure_visible(10), 10.0 * 155.0 + 150.0 - 1476.0);
        assert_eq!(l.scrolled(1619.0).ensure_visible(10), 1550.0);
        for start in [0.0, 224.0, 800.0, 1619.0] {
            for i in [0, 5, 10, 19] {
                let s = l.scrolled(start).ensure_visible(i);
                assert!(shown(l.scrolled(s), i), "tab {i} from {start}");
            }
        }
        // Already whole: nothing moves.
        assert_eq!(l.scrolled(224.0).ensure_visible(5), 224.0);
        // Tabs that fit.
        assert_eq!(layout(1750, 1.25, 10, 4, None).ensure_visible(3), 0.0);
    }

    #[test]
    fn hits_with_a_scroll() {
        let l = overflowing().scrolled(100.0);
        let cy = l.bar / 2.0;
        // Tab 0 is cut at the strip's start: only x = 10..60 shows.
        assert_eq!(tab_hit(&l, 10.0, cy), Some(TabHit::Tab(0)));
        assert_eq!(tab_hit(&l, 31.0, cy), Some(TabHit::Tab(0)));
        assert_eq!(tab_hit(&l, 60.0, cy), None);
        assert_eq!(hit(&l, 60.0, cy, false), Hit::Caption);
        assert_eq!(tab_hit(&l, 9.0, cy), None);
        assert_eq!(hit(&l, 9.0, cy, false), Hit::Caption);
        assert_eq!(tab_hit(&l, 65.0, cy), Some(TabHit::Tab(1)));
        // Its ✕ shows, and is hit.
        let c = l.close(0);
        assert_eq!(c.x, 32.0);
        assert_eq!(tab_hit(&l, c.x, c.y), Some(TabHit::Close(0)));
        // Tab 10 is cut at the strip's end (x = 1460..1486); its ✕ is past
        // it, beyond the drag area.
        assert_eq!(l.tab(10).x, 1460.0);
        assert_eq!(tab_hit(&l, 1485.0, cy), Some(TabHit::Tab(10)));
        assert_eq!(hit(&l, 1485.0, cy, false), Hit::Client);
        assert_eq!(tab_hit(&l, 1486.0, cy), None);
        let c = l.close(10);
        assert_eq!(tab_hit(&l, c.x, c.y), None);
        assert_ne!(hit(&l, c.x, c.y, false), Hit::Client);
        // The new-tab button stays where it is.
        assert_eq!(tab_hit(&l, l.new_tab, cy), Some(TabHit::NewTab));
        // The strip.
        assert!(l.in_strip(10.0, 0.0) && l.in_strip(1485.0, l.bar - 1.0));
        assert!(!l.in_strip(9.0, cy) && !l.in_strip(1486.0, cy) && !l.in_strip(100.0, l.bar));
    }

    #[test]
    fn drag_slots() {
        // 4 tabs of 300 px at a 305 px pitch from x = 10: slots at 10, 315,
        // 620 and 925, the last one flush with the strip's end.
        let l = layout(1750, 1.25, 10, 4, None);
        let grab = 50.0;
        // The tab follows the pointer within the strip.
        assert_eq!(l.drag_x(400.0, grab), 350.0);
        assert_eq!(l.drag_x(-300.0, grab), 10.0);
        assert_eq!(l.drag_x(5000.0, grab), 925.0);
        // Both ends, and past the strip.
        assert_eq!(l.drag_slot(l.drag_x(-300.0, grab)), 0);
        assert_eq!(l.drag_slot(l.drag_x(5000.0, grab)), 3);
        assert_eq!(l.drag_slot(5000.0), 3);
        assert_eq!(l.drag_slot(-5000.0), 0);
        // Between two slots: the nearest.
        assert_eq!(l.drag_slot(10.0 + 305.0 * 1.4), 1);
        assert_eq!(l.drag_slot(10.0 + 305.0 * 1.6), 2);
        assert_eq!(l.drag_slot(10.0 + 305.0 * 2.0), 2);
        // A scrolled strip: slots count from the first tab.
        let o = overflowing().scrolled(1619.0);
        assert_eq!(o.drag_slot(o.drag_x(5000.0, grab)), 19);
        assert_eq!(o.drag_slot(o.drag_x(-5000.0, grab)), 10);
    }

    #[test]
    fn drag_scrolls_toward_the_end_it_is_near() {
        let l = overflowing();
        let (start, end, mid) = (l.drag_x(-5000.0, 0.0), l.drag_x(5000.0, 0.0), 700.0);
        // 24 logical px are 30 px at 125 %.
        assert_eq!(l.edge, 30.0);
        assert_eq!((l.drag_scroll(start), l.drag_scroll(end), l.drag_scroll(mid)), (0.0, 1.0, 0.0));
        let m = l.scrolled(800.0);
        let near_start = (m.drag_scroll(start), m.drag_scroll(start + 29.0), m.drag_scroll(start + 30.0));
        assert_eq!(near_start, (-1.0, -1.0, 0.0));
        let near_end = (m.drag_scroll(end), m.drag_scroll(end - 29.0), m.drag_scroll(end - 30.0));
        assert_eq!(near_end, (1.0, 1.0, 0.0));
        let e = l.scrolled(1619.0);
        assert_eq!((e.drag_scroll(start), e.drag_scroll(end)), (-1.0, 0.0));
        // Tabs that fit never scroll.
        let f = layout(1750, 1.25, 10, 4, None);
        assert_eq!((f.drag_scroll(10.0), f.drag_scroll(925.0)), (0.0, 0.0));
    }

    #[test]
    fn shifted_slots_match_the_reorder() {
        let n = 5;
        for from in 0..n {
            for to in 0..n {
                let mut ids: Vec<usize> = (0..n).collect();
                crate::tabs::move_tab(&mut ids, from, to);
                for i in (0..n).filter(|&i| i != from) {
                    assert_eq!(ids[shifted_slot(i, from, to)], i, "tab {i}, {from} to {to}");
                }
                assert_eq!(ids[to], from);
            }
        }
    }

    #[test]
    fn frozen_width() {
        // 6 tabs share 241 px; closing one with the ✕ keeps 241 px, so the
        // next tab's ✕ comes to the same place.
        let six = layout(1750, 1.25, 10, 6, None);
        assert_eq!(six.tab_w, 241.0);
        let frozen = layout(1750, 1.25, 10, 5, Some(six.tab_w));
        assert!(frozen.frozen);
        assert_eq!((frozen.tab_w, frozen.strip_w), (241.0, 5.0 * 246.0 - 5.0));
        for i in 0..5 {
            assert_eq!(frozen.close(i), six.close(i));
        }
        // The new-tab button follows the narrower strip.
        assert_eq!(frozen.new_tab, frozen.strip_end() + 5.0);
        // Laid out again, they widen.
        assert_eq!(layout(1750, 1.25, 10, 5, None).tab_w, 291.0);
    }

    #[test]
    fn hover_from_hit() {
        assert_eq!(TabHover::from_hit(None), TabHover::default());
        assert_eq!(TabHover::from_hit(Some(TabHit::Tab(2))), TabHover { tab: Some(2), close: false, new_tab: false });
        assert_eq!(TabHover::from_hit(Some(TabHit::Close(1))), TabHover { tab: Some(1), close: true, new_tab: false });
        assert_eq!(TabHover::from_hit(Some(TabHit::NewTab)), TabHover { tab: None, close: false, new_tab: true });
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
