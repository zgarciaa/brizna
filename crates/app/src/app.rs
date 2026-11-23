//! Window, event loop and wiring between input, tabs, sessions and the
//! renderer.

use crate::chrome::{self, Button as ChromeButton, ChromeLayout, ChromeState, TabHit, TabHover};
use crate::clipboard;
use crate::cloak;
use crate::config_watch;
use crate::input::{Mods, encode_key, encode_paste, encode_win32, is_modifier};
use crate::keymap::{self, Action as KeyAction};
use crate::mouse::{self, Action, Button};
use crate::panes::{self, Dir, Metrics, NodeIdx};
use crate::scrollbar::{self, ScrollInfo};
use crate::session::Session;
use crate::snapshot;
use crate::system_theme;
use crate::tabs::{self, Pane, PaneId, Tab};
use crate::ui_sample;
use crate::win32key::{self, LastKeyMsg};
use brizna_config::{Config, GpuPreference as CfgGpu, ThemeChoice};
use brizna_render::{
    D3D11Gpu, D3D11Surface, Frame, GpuPreference, Presented, Prim, Rect, RenderError, Renderer, Scene,
};
use brizna_term::{MouseMode, SelectionKind, Side, Term};
use brizna_theme::{DARK, LIGHT, Theme};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{FILETIME, HWND};
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::windows::{Color, EventLoopBuilderExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{CursorIcon, Window, WindowId};

#[derive(Debug)]
pub enum UserEvent {
    /// New PTY output was parsed in this pane.
    Wakeup(PaneId),
    /// This pane's shell exited with this code.
    ChildExited(PaneId, u32),
    /// `config.toml` changed: the reparsed config, or why it is invalid.
    ConfigChanged(Result<Config, String>),
    /// The Windows app mode may have changed (`theme = "system"`).
    SystemTheme,
    /// The hovered or pressed caption button changed; redraw the bar.
    Chrome,
    /// The pointer left the tab strip over the bar's non-client part (a
    /// gap or the drag area) while the tab widths are frozen.
    StripLeft,
    /// The window was cloaked (`true`, e.g. moved to another virtual
    /// desktop) or uncloaked.
    Cloaked(bool),
}

/// `mem-bench` and `chrome-check` operations, from `bench:<op>[#<n>]`
/// titles (`BRIZNA_BENCH` only). Queued while a frame or a tick takes a
/// pane's outbox and run after it, since they change the tab list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BenchOp {
    TabNew,
    Split,
    Close,
    TabNext,
    Stats,
    Cloak,
    Uncloak,
    UiSample,
    ScrollPage,
    ScrollEnd,
}

impl BenchOp {
    /// A `#<n>` suffix is ignored: ConPTY only forwards a title that
    /// changed, so repeated operations need distinct titles.
    fn parse(title: &str) -> Option<Self> {
        let op = title.strip_prefix("bench:")?;
        let op = op.split_once('#').map_or(op, |(op, _)| op);
        Some(match op {
            "tab-new" => Self::TabNew,
            "split" => Self::Split,
            "close" => Self::Close,
            "tab-next" => Self::TabNext,
            "stats" => Self::Stats,
            "cloak" => Self::Cloak,
            "uncloak" => Self::Uncloak,
            "ui-sample" => Self::UiSample,
            "scroll-page" => Self::ScrollPage,
            "scroll-end" => Self::ScrollEnd,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::TabNew => "tab-new",
            Self::Split => "split",
            Self::Close => "close",
            Self::TabNext => "tab-next",
            Self::Stats => "stats",
            Self::Cloak => "cloak",
            Self::Uncloak => "uncloak",
            Self::UiSample => "ui-sample",
            Self::ScrollPage => "scroll-page",
            Self::ScrollEnd => "scroll-end",
        }
    }
}

/// What a bench op opened, so `bench:close` closes the newest one: the tab
/// holding this pane, or this pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opened {
    Tab(PaneId),
    Pane(PaneId),
}

struct Running {
    window: Window,
    hwnd: HWND,
    gpu: D3D11Gpu,
    surface: D3D11Surface,
    /// The window's UI primitives, refilled every frame.
    scene: Scene,
    /// The title bar's layout and pointer state, shared with its subclass.
    chrome: Rc<ChromeState>,
    /// `BRIZNA_BENCH` only: draw the UI sample (`bench:ui-sample`).
    ui_sample: bool,
    /// Never empty; only `tabs[active]` is drawn.
    tabs: Vec<Tab>,
    active: usize,
    /// The tab strip element under the pointer.
    tab_hover: TabHover,
    /// How far the strip is scrolled (physical px; fractions from
    /// touchpads), clamped to the layout's range.
    strip_scroll: f64,
    /// The tab width kept after a close with the ✕ while the pointer stays
    /// in the strip, so the next tab's ✕ comes under it.
    frozen_w: Option<f32>,
    /// The pointer's icon set last (a resize cursor over a divider).
    cursor: CursorIcon,
    /// `BRIZNA_BENCH` only: what bench ops opened, newest last.
    bench_opened: Vec<Opened>,
    /// `BRIZNA_BENCH` only: ops waiting for the frame or tick to end.
    bench_ops: Vec<BenchOp>,
    scale: f64,
    visibility: Visibility,
    /// DWM cloaks the window (another virtual desktop); the last state the
    /// hook reported.
    cloaked: bool,
    /// A layout change (DPI, font or padding) that arrived while minimized,
    /// applied on restore; `true` if the font changed too.
    pending_layout: Option<bool>,
    /// Undrawn panes: when to clear their `wakeup_pending` and tick again
    /// (see `background_tick`).
    tick_at: Option<Instant>,
    /// Occluded window: when to `probe` next.
    probe_at: Option<Instant>,
    /// `BRIZNA_BENCH` only: what happened while minimized.
    hidden: Option<HiddenStats>,
    /// `BRIZNA_BENCH` only: the restore, logged after its first frame.
    restored: Option<(Instant, HiddenStats)>,
}

impl Running {
    /// The active tab's focused pane: keys, the mouse and the clipboard go
    /// there.
    fn pane(&self) -> &Pane {
        self.tabs[self.active].focused()
    }

    /// Tab and pane index of pane `id`; `None` once it closed.
    fn find(&self, id: PaneId) -> Option<(usize, usize)> {
        self.tabs
            .iter()
            .enumerate()
            .find_map(|(t, tab)| tab.panes.iter().position(|p| p.id == id).map(|p| (t, p)))
    }

    /// Tab `t` is drawn: it is the active one in a visible window.
    fn drawn(&self, t: usize) -> bool {
        self.visibility == Visibility::Visible && t == self.active
    }

    /// Every session the process runs.
    fn pane_count(&self) -> usize {
        self.tabs.iter().map(|t| t.panes.len()).sum()
    }

    /// The layout's sizes at the current font, padding and scale.
    fn metrics(&self, cfg: &Config) -> Metrics {
        let m = self.gpu.cell_metrics();
        let pad = (cfg.window.padding as f64 * self.scale).round() as f32;
        Metrics::new(m.width as f32, m.height as f32, pad, self.scale)
    }

    /// The area below the title bar, which each tab's panes share.
    fn tab_area(&self) -> Rect {
        pane_rect(self.window.inner_size(), self.chrome.layout.get().bar)
    }

    /// Lays tab `t` out again (see `Tab::lay_out`); with `bench` a change is
    /// logged as `bench op=panes`.
    fn lay_out_tab(&mut self, t: usize, cfg: &Config, bench: bool) -> bool {
        let (area, m) = (self.tab_area(), self.metrics(cfg));
        let changed = self.tabs[t].lay_out(area, &m);
        if bench && changed {
            log_panes(t, &self.tabs[t], &m);
        }
        changed
    }

    /// The active tab's pane `id`, else its focused pane.
    fn pane_or_focused(&self, id: Option<PaneId>) -> &Pane {
        let tab = &self.tabs[self.active];
        id.and_then(|id| tab.get(id)).unwrap_or_else(|| tab.focused())
    }

    /// The active tab's pane under (`x`, `y`), physical px.
    fn pane_at(&self, x: f64, y: f64) -> Option<PaneId> {
        panes::pane_at(&self.tabs[self.active].rects, x as f32, y as f32)
    }

    fn set_cursor_icon(&mut self, icon: CursorIcon, bench: bool) {
        if icon != self.cursor {
            self.cursor = icon;
            self.window.set_cursor(icon);
            if bench {
                eprintln!("bench op=cursor icon={}", icon.name());
            }
        }
    }

    /// Lays the bar out again for the current size, scale, tab count, scroll
    /// and frozen width. With `show_active` the strip scrolls so that the
    /// active tab is whole (the least movement); else the scroll is only
    /// clamped.
    fn layout_chrome(&mut self, size: PhysicalSize<u32>, bench: bool, show_active: bool) -> ChromeLayout {
        let frame = chrome::frame_px(self.hwnd);
        let mut l = chrome::layout(size.width, self.scale, frame, self.tabs.len(), self.frozen_w)
            .scrolled(self.strip_scroll as f32);
        if show_active {
            l = l.scrolled(l.ensure_visible(self.active));
            self.strip_scroll = l.scroll as f64;
        } else {
            self.strip_scroll = self.strip_scroll.clamp(0.0, l.max_scroll() as f64);
        }
        if bench && l != self.chrome.layout.get() {
            log_layout(&l);
        }
        self.chrome.layout.set(l);
        l
    }

    fn mark_drawn_dirty(&self) {
        for p in &self.tabs[self.active].panes {
            p.session.term.lock().mark_all_dirty();
        }
    }
}

/// Only a `Visible` window draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    Visible,
    /// Resized to 0×0: frame, decode cache and GPU memory released.
    Minimized,
    /// `Present` reported `DXGI_STATUS_OCCLUDED`: drawing stops, nothing is
    /// released (the window can come back at any moment).
    Occluded,
    /// DWM cloaked the window (another virtual desktop): like `Occluded`,
    /// but uncloaking sends its own event, so there is no probe.
    Cloaked,
}

/// `mem-bench` minimized scenario: counters taken at the minimize.
#[derive(Clone, Copy)]
struct HiddenStats {
    since: Instant,
    /// `App::frames` at the minimize.
    frames: u64,
    /// UI thread CPU time at the minimize (100 ns units).
    cpu: u64,
    /// Background ticks since the minimize.
    ticks: u32,
}

/// Delay between auto-scroll steps while dragging a selection outside
/// the window.
const AUTOSCROLL_EVERY: Duration = Duration::from_millis(40);
/// An undrawn pane looks at its terminal at most this often under output.
const TICK_EVERY: Duration = Duration::from_millis(250);
/// An occluded window asks whether it is visible again this often.
const PROBE_EVERY: Duration = Duration::from_millis(500);

/// CPU time of the calling thread (kernel + user), in 100 ns units.
fn thread_cpu() -> u64 {
    let [mut c, mut e, mut k, mut u] = [FILETIME::default(); 4];
    let _ = unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
    let v = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    v(k) + v(u)
}

/// What the UI takes from a pane's terminal besides the cells: the title,
/// an OSC 52 clipboard write and, for `mem-bench`, the stats of a `bench:`
/// title. Taken on every frame of a drawn pane and by the background tick
/// of an undrawn one.
struct Outbox {
    title: Option<String>,
    stats: Option<(usize, usize, usize)>,
    clip: Option<String>,
}

impl Outbox {
    fn take(term: &mut Term, bench: bool) -> Self {
        let title = term.take_title();
        // A title arrives after all output before it has been parsed, so
        // `mem-bench` uses `bench:*` titles as sync points.
        let stats = (bench && title.as_deref().is_some_and(|t| t.starts_with("bench:")))
            .then(|| (term.cols(), term.scrollback_len(), term.scrollback_heap_bytes()));
        Self { title, stats, clip: term.take_clipboard_write() }
    }

    /// Applies what came from pane `p` of tab `t`. Returns whether a title
    /// other than a `bench:` one changed (the bar shows it).
    fn apply(self, run: &mut Running, t: usize, p: usize) -> bool {
        if let Some(text) = self.clip
            && let Err(e) = clipboard::set_text(run.hwnd, &text)
        {
            eprintln!("OSC 52: {e}");
        }
        let Some(title) = self.title else { return false };
        if let Some((cols, lines, bytes)) = self.stats {
            eprintln!("bench title={title} cols={cols} scrollback_lines={lines} scrollback_heap_bytes={bytes}");
            if let Some(op) = BenchOp::parse(&title) {
                run.bench_ops.push(op);
            }
        }
        let tab = &mut run.tabs[t];
        let focused = tab.focus == tab.panes[p].id;
        let pane = &mut tab.panes[p];
        pane.title.clear();
        pane.title.push_str(&title);
        // The taskbar and Alt+Tab show the active tab.
        if focused && t == run.active {
            run.window.set_title(&title);
        }
        self.stats.is_none()
    }
}

/// Size of the UI text (tab titles), logical px.
const UI_FONT_PX: f32 = 13.0;

/// Applies the configured padding to every pane (and the fonts, if `font`)
/// at the window's current scale.
fn apply_layout(run: &mut Running, cfg: &Config, font: bool) {
    let pad = (cfg.window.padding as f64 * run.scale).round() as f32;
    for p in run.tabs.iter_mut().flat_map(|t| t.panes.iter_mut()) {
        p.frame.padding = [pad, pad];
    }
    let scale = run.scale as f32;
    if font && let Err(e) = run.gpu.set_font(cfg.font.size * scale, cfg.font.line_height, UI_FONT_PX * scale) {
        eprintln!("set_font: {e}");
    }
}

/// A tab's area: the client area below the title bar.
fn pane_rect(size: PhysicalSize<u32>, bar: f32) -> Rect {
    Rect::new(0.0, bar, size.width as f32, (size.height as f32 - bar).max(0.0))
}

/// `mem-bench` and `chrome-check` read the bar's geometry from this line.
fn log_layout(l: &ChromeLayout) {
    eprintln!(
        "bench op=layout bar={} buttons={} button_w={} band={} tab_x0={} tab_w={} tab_pitch={} tabs={} new_tab={} \
         new_w={} drag_x0={} pill={} close_dx={} close_w={} strip_w={} scroll={} max_scroll={} frozen={}",
        l.bar,
        l.buttons_x,
        l.button_w,
        l.band,
        l.tab_x0,
        l.tab_w,
        l.tab_pitch,
        l.tabs,
        l.new_tab,
        l.new_w,
        l.drag_x0,
        l.pill_inset,
        l.close_in(l.pill(l.tab_x0)).x - l.tab_x0,
        l.close_slot,
        l.strip_w,
        l.scroll,
        l.max_scroll(),
        u8::from(l.frozen),
    );
}

/// `mem-bench` and `chrome-check` read a tab's panes from this line:
/// `panes=<id>:<x>,<y>,<w>,<h>,<cols>x<rows>;…` and
/// `dividers=<x>,<y>,<w>,<h>,<r|d>;…`, physical px.
fn log_panes(t: usize, tab: &Tab, m: &Metrics) {
    use std::io::Write;
    let mut e = std::io::stderr().lock();
    let _ = write!(e, "bench op=panes tab={t} focus={} cell={}x{} pad={} panes=", tab.focus.0, m.cell_w, m.cell_h, m.pad);
    for (i, p) in tab.rects.iter().filter_map(|&(id, _)| tab.get(id)).enumerate() {
        let r = p.frame.rect;
        let sep = if i == 0 { "" } else { ";" };
        let _ = write!(e, "{sep}{}:{},{},{},{},{}x{}", p.id.0, r.x, r.y, r.w, r.h, p.cols, p.rows);
    }
    let _ = write!(e, " dividers=");
    for (i, d) in tab.dividers.iter().enumerate() {
        let r = d.rect;
        let sep = if i == 0 { "" } else { ";" };
        let dir = if d.dir == Dir::Right { 'r' } else { 'd' };
        let _ = write!(e, "{sep}{},{},{},{},{dir}", r.x, r.y, r.w, r.h);
    }
    let _ = writeln!(e);
}

/// `chrome-check` reads a pane's thumb from this line, logged when it
/// appears, moves or goes: `thumb=<x>,<y>,<w>,<h>` (physical px) or
/// `thumb=none`.
fn log_thumb(t: usize, id: PaneId, s: ScrollInfo, thumb: Option<Rect>) {
    let (id, o, l) = (id.0, s.offset, s.len);
    match thumb {
        Some(r) => eprintln!("bench op=scrollbar tab={t} pane={id} offset={o} len={l} thumb={},{},{},{}", r.x, r.y, r.w, r.h),
        None => eprintln!("bench op=scrollbar tab={t} pane={id} offset={o} len={l} thumb=none"),
    }
}

/// The window border takes the theme's `divider` (Windows 11).
fn set_border(window: &Window, t: &Theme) {
    let d = t.divider;
    window.set_border_color(Some(Color::from_rgb(d.r(), d.g(), d.b())));
}

/// Sends a focus report (DECSET 1004) if the pane asked for them.
fn report_focus(pane: &Pane, focused: bool) {
    if pane.session.term.lock().modes().focus_events {
        pane.session.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
    }
}

/// Smallest client area: the caption buttons, a drag area and a few cells.
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(360.0, 160.0);

#[derive(Default)]
struct Mouse {
    /// Last pointer position (physical px; outside the window while the
    /// button is held, winit captures the mouse).
    pos: PhysicalPosition<f64>,
    /// The left button is down and drags the selection.
    selecting: bool,
    last_click: Option<Instant>,
    /// View cell of the last click, for double/triple clicks.
    last_cell: (isize, usize),
    /// Clicks in the current series (1..=3).
    clicks: u8,
    next_autoscroll: Option<Instant>,
    /// Buttons whose press went to the application (`bit`); their drags
    /// and release go there too, whatever the modifiers are by then.
    reported: u8,
    /// Pane and cell of the last report, so motion is reported once per
    /// cell.
    report_cell: (Option<PaneId>, usize, usize),
    /// The pane a press went to: the selection drag, the reported buttons
    /// and the autoscroll stay with it until the release.
    pane: Option<PaneId>,
    /// The pane of the last click, for double and triple clicks.
    last_pane: Option<PaneId>,
    /// A left press on a divider, held: the split it resizes.
    divider: Option<NodeIdx>,
    /// A left press on a scrollbar's thumb, held: its pane and the
    /// pointer's distance to the thumb's top.
    thumb: Option<(PaneId, f32)>,
    /// The pane whose scrollbar hit zone the pointer is in.
    scrollbar_hover: Option<PaneId>,
    /// Scroll not applied yet, in lines (fractions from touchpads).
    wheel: f64,
    /// A press on the tab strip that acts on its release over the same
    /// element: a ✕ or the new-tab button (left), a tab (middle).
    bar_press: Option<(MouseButton, TabHit)>,
    /// A left press on a tab, held: a drag to reorder it once active.
    tab_drag: Option<TabDrag>,
}

/// A left press on a tab (the active one since the press). It becomes a
/// drag once the pointer moves more than `ChromeLayout::drag_start` across
/// with the button held; winit captures the pointer meanwhile, so motion
/// outside the window keeps arriving.
#[derive(Clone, Copy, Debug)]
struct TabDrag {
    index: usize,
    /// Pointer x at the press.
    press_x: f32,
    /// Pointer x minus the tab's left edge at the press: the dragged tab is
    /// drawn at `pointer_x − grab_dx`.
    grab_dx: f32,
    active: bool,
    /// The slot it goes to if released now.
    slot: usize,
}

impl Mouse {
    /// Ends what the pointer is dragging in a pane (a selection, reported
    /// buttons, a divider, a thumb), as when the pane goes away or loses
    /// the pointer. A held reported button gets no release, as on a focus
    /// loss.
    fn end_pane_drag(&mut self) {
        self.selecting = false;
        self.reported = 0;
        self.next_autoscroll = None;
        self.pane = None;
        self.divider = None;
        self.thumb = None;
    }

    /// The pointer is on pane `id`'s scrollbar: hovering its zone or
    /// holding its thumb.
    fn on_scrollbar(&self, id: PaneId) -> bool {
        self.scrollbar_hover == Some(id) || self.thumb.is_some_and(|(p, _)| p == id)
    }

    /// A drag that started in the pane keeps the pointer until its release.
    fn dragging(&self) -> bool {
        self.selecting || self.reported != 0
    }
}

fn bit(b: Button) -> u8 {
    match b {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 4,
        Button::WheelUp | Button::WheelDown => 0,
    }
}

/// The held button a drag reports: the lowest one, as xterm does.
fn held_button(reported: u8) -> Option<Button> {
    [Button::Left, Button::Middle, Button::Right].into_iter().find(|&b| reported & bit(b) != 0)
}

/// The pointer over a divider of this direction, or none.
fn cursor_icon(divider: Option<Dir>) -> CursorIcon {
    match divider {
        Some(Dir::Right) => CursorIcon::ColResize,
        Some(Dir::Down) => CursorIcon::RowResize,
        None => CursorIcon::Default,
    }
}

/// Lines one wheel notch scrolls locally; a report is one notch.
const LINES_PER_NOTCH: f64 = 3.0;

pub struct App {
    cfg: Config,
    theme: &'static Theme,
    proxy: EventLoopProxy<UserEvent>,
    run: Option<Running>,
    modifiers: ModifiersState,
    focused: bool,
    start: Instant,
    bench: bool,
    shown: bool,
    /// Frames rendered so far (`mem-bench` checks none are drawn while
    /// hidden).
    frames: u64,
    /// Background ticks so far (`bench:stats`).
    ticks: u64,
    /// The next `PaneId`.
    next_pane: u32,
    key_buf: Vec<u8>,
    /// Last key message seen by the message hook (`win32key`).
    last_key: LastKeyMsg,
    /// The physical key of the last keymap match: its release is not sent
    /// to the shell (in win32-input-mode it would reach the tab the key
    /// switched to).
    swallow: Option<PhysicalKey>,
    mouse: Mouse,
    double_click: Duration,
    /// The last tab closed: exit once the current events are handled.
    quit: bool,
    error: Option<String>,
    /// Last config problem logged; one save brings several reloads, so the
    /// same message is not logged again.
    config_report: String,
}

/// View cell of `pane` under `pos`: the row may be outside the view
/// (negative or past the last row) while dragging; the column is clamped.
fn cell_at(run: &Running, pane: &Pane, pos: PhysicalPosition<f64>) -> (isize, usize, Side) {
    let m = run.gpu.cell_metrics();
    let px = pane.frame.rect.x + pane.frame.padding[0];
    let py = pane.frame.rect.y + pane.frame.padding[1];
    let x = (pos.x - px as f64) / m.width as f64;
    let row = ((pos.y - py as f64) / m.height as f64).floor() as isize;
    let (col, side) = if x < 0.0 {
        (0, Side::Left)
    } else if x >= pane.cols as f64 {
        (pane.cols - 1, Side::Right)
    } else {
        let c = x.floor();
        (c as usize, if x - c < 0.5 { Side::Left } else { Side::Right })
    };
    (row, col, side)
}

fn clamp_row(pane: &Pane, row: isize) -> usize {
    row.clamp(0, pane.rows as isize - 1) as usize
}

fn resolve_theme(choice: ThemeChoice) -> &'static Theme {
    let light = match choice {
        ThemeChoice::Dark => false,
        ThemeChoice::Light => true,
        ThemeChoice::System => system_theme::apps_use_light(),
    };
    if light { &LIGHT } else { &DARK }
}

/// The native frame's theme. Always a forced one: see `system_theme`.
fn winit_theme(t: &Theme) -> winit::window::Theme {
    if t.dark { winit::window::Theme::Dark } else { winit::window::Theme::Light }
}

fn gpu_pref(g: CfgGpu) -> GpuPreference {
    match g {
        CfgGpu::LowPower => GpuPreference::LowPower,
        CfgGpu::HighPerformance => GpuPreference::HighPerformance,
        CfgGpu::System => GpuPreference::System,
    }
}

fn hwnd_of(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

impl App {
    fn font_px(&self, scale: f64) -> f32 {
        self.cfg.font.size * scale as f32
    }

    fn padding_px(&self, scale: f64) -> f32 {
        (self.cfg.window.padding as f64 * scale).round() as f32
    }

    fn new_pane_id(&mut self) -> PaneId {
        let id = PaneId(self.next_pane);
        self.next_pane += 1;
        id
    }

    fn start(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let attrs = Window::default_attributes()
            .with_title("brizna")
            .with_inner_size(LogicalSize::new(self.cfg.window.width, self.cfg.window.height))
            .with_min_inner_size(MIN_SIZE)
            .with_visible(false)
            .with_theme(Some(winit_theme(self.theme)));
        let bench = self.bench;
        let t0 = self.start;
        let mark = |what: &str| {
            if bench {
                eprintln!("startup {what}: {} ms", t0.elapsed().as_millis());
            }
        };
        mark("event loop ready");
        let window = el.create_window(attrs).map_err(|e| format!("create window: {e}"))?;
        mark("window created");
        let hwnd = hwnd_of(&window).ok_or("no Win32 window handle")?;
        system_theme::watch(hwnd, self.proxy.clone());
        // winit sized the client area for a native caption; the subclass
        // removes it and keeps that size, now with the bar in it.
        let size = window.inner_size();
        let chrome = chrome::install(hwnd, self.proxy.clone(), size.width, size.height);
        set_border(&window, self.theme);
        cloak::watch(hwnd, self.proxy.clone());
        let cloaked = cloak::is_cloaked(hwnd);
        mark("chrome installed");
        let scale = window.scale_factor();
        let size = window.inner_size();
        let layout = chrome::layout(size.width, scale, chrome::frame_px(hwnd), 1, None);
        chrome.layout.set(layout);
        let rect = pane_rect(size, layout.bar);
        let px = self.font_px(scale);
        let line_height = self.cfg.font.line_height;
        let metrics = brizna_render::text::cell_metrics(px, line_height);
        let m = Metrics::new(metrics.width as f32, metrics.height as f32, self.padding_px(scale), scale);
        let (cols, rows) = panes::grid(rect, &m);

        // Device creation and the shell spawn are independent and each take
        // tens of ms: overlap them.
        let id = self.new_pane_id();
        let cfg = &self.cfg;
        let proxy = self.proxy.clone();
        let gpu = gpu_pref(cfg.gpu);
        let ui_px = UI_FONT_PX * scale as f32;
        let (renderer, session) = std::thread::scope(|s| {
            let shell = s.spawn(move || Session::spawn(cfg, cols, rows, id, proxy));
            let renderer = D3D11Gpu::new(gpu, px, line_height, ui_px)
                .and_then(|gpu| gpu.create_surface(hwnd, size.width, size.height).map(|surface| (gpu, surface)));
            mark("renderer ready");
            let session = shell.join().expect("shell spawn thread panicked");
            mark("shell spawned");
            (renderer, session)
        });
        let (gpu, surface) = renderer.map_err(|e| format!("Direct3D 11: {e}"))?;
        let (session, program) = session.map_err(|e| format!("start shell: {e}"))?;
        let pad = self.padding_px(scale);
        let frame = Frame { padding: [pad, pad], rect, ..Default::default() };
        if self.bench {
            log_layout(&layout);
        }
        window.set_title(&program);
        let pane = Pane::new(id, session, frame, (cols, rows), program);
        self.run = Some(Running {
            window,
            hwnd,
            gpu,
            surface,
            scene: Scene::default(),
            chrome,
            ui_sample: false,
            tabs: vec![Tab::new(pane)],
            active: 0,
            tab_hover: TabHover::default(),
            strip_scroll: 0.0,
            frozen_w: None,
            cursor: CursorIcon::Default,
            bench_opened: Vec::new(),
            bench_ops: Vec::new(),
            scale,
            // The first frame is drawn below either way, so the window
            // shows.
            visibility: if cloaked { Visibility::Cloaked } else { Visibility::Visible },
            cloaked,
            pending_layout: None,
            tick_at: cloaked.then(Instant::now),
            probe_at: None,
            hidden: None,
            restored: None,
        });
        self.draw(el);
        Ok(())
    }

    fn draw(&mut self, el: &ActiveEventLoop) {
        #[cfg(feature = "alloc-count")]
        let start = crate::alloc_count::frame_start();
        self.draw_frame(el);
        #[cfg(feature = "alloc-count")]
        crate::alloc_count::frame_end(start);
    }

    fn draw_frame(&mut self, el: &ActiveEventLoop) {
        let Some(run) = self.run.as_mut() else { return };
        let t = run.active;
        let now = Instant::now();
        for p in 0..run.tabs[t].panes.len() {
            let tab = &mut run.tabs[t];
            let focused = tab.focus == tab.panes[p].id;
            let pane = &mut tab.panes[p];
            pane.session.wakeup_pending.store(false, Ordering::Release);
            let outbox = {
                let mut term = pane.session.term.lock();
                pane.mouse_mode = term.modes().mouse;
                let scroll =
                    ScrollInfo { offset: term.display_offset(), len: term.scrollback_len(), alt: term.is_alt_screen() };
                // Whatever moved the view, the thumb shows for a while.
                if scroll.offset != pane.scroll.offset {
                    pane.scroll_until = Some(now + scrollbar::SHOW_FOR);
                }
                pane.scroll = scroll;
                let cursor = self.cfg.cursor.shape;
                snapshot::update(&mut pane.frame, &mut term, self.theme, cursor, self.focused && focused);
                term.clear_damage();
                Outbox::take(&mut term, self.bench)
            };
            outbox.apply(run, t, p);
        }
        self.frames += 1;
        run.scene.reset(run.pane().frame.default_bg, self.theme.text_contrast);
        let layout = run.chrome.layout.get();
        let pointer_x = self.mouse.pos.x as f32;
        let bar = chrome::Bar {
            focused: self.focused,
            maximized: chrome::is_maximized(run.hwnd),
            hover: run.chrome.hover.get(),
            pressed: run.chrome.pressed.get(),
            active: run.active,
            tab_hover: run.tab_hover,
            drag: self.mouse.tab_drag.filter(|d| d.active).map(|d| (d.index, layout.drag_x(pointer_x, d.grab_dx))),
        };
        let um = run.gpu.ui_metrics();
        chrome::build(&mut run.scene, &layout, self.theme, um, run.scale, &bar, run.tabs.iter().map(Tab::title));
        // The splits: dividers (the dragged one in the accent) and a dim
        // over every pane but the focused one.
        let tab = &run.tabs[t];
        for d in &tab.dividers {
            let color = if self.mouse.divider == Some(d.node) { self.theme.accent } else { self.theme.divider };
            run.scene.over.push(Prim::Rect { rect: d.rect, color: color.0 });
        }
        if tab.panes.len() > 1 {
            for p in tab.panes.iter().filter(|p| p.id != tab.focus) {
                run.scene.over.push(Prim::Rect { rect: p.frame.rect, color: self.theme.pane_dim.0 });
            }
        }
        // Scrollbar thumbs, over the dims.
        let radius = scrollbar::radius(run.scale);
        for p in &mut run.tabs[t].panes {
            let shown = scrollbar::shown(p.scroll, p.scroll_until, now, self.mouse.on_scrollbar(p.id));
            let thumb = shown.then(|| scrollbar::thumb(scrollbar::track(p.frame.rect, run.scale), p.rows, p.scroll, run.scale));
            if let Some(rect) = thumb {
                let fill = self.theme.scrollbar.0;
                run.scene.over.push(Prim::Rounded { rect, radius, fill, border: 0, border_width: 0.0 });
            }
            if self.bench && thumb != p.thumb {
                log_thumb(t, p.id, p.scroll, thumb);
            }
            p.thumb = thumb;
        }
        if run.ui_sample {
            let (m, um) = (run.gpu.cell_metrics(), run.gpu.ui_metrics());
            let frame = &mut run.tabs[t].focused_mut().frame;
            ui_sample::build(&mut run.scene, frame, self.theme, m, um, run.scale);
        }
        let frames = run.tabs[t].panes.iter().map(|p| &p.frame);
        match run.gpu.render(&mut run.surface, &run.scene, frames) {
            Ok(Presented::Shown) => {
                if let Some((at, h)) = run.restored.take() {
                    eprintln!(
                        "bench op=restored frame_ms={} hidden_ms={} frames_hidden={} ticks={} ui_cpu_ms={}",
                        at.elapsed().as_millis(),
                        at.duration_since(h.since).as_millis(),
                        self.frames - 1 - h.frames,
                        h.ticks,
                        (thread_cpu() - h.cpu) / 10_000,
                    );
                }
            }
            // The window is still hidden before its first frame; that is
            // not occlusion.
            Ok(Presented::Occluded) if self.shown => {
                run.visibility = Visibility::Occluded;
                // Wakeups that came before this frame cleared the flag are
                // picked up by the first tick.
                run.tick_at = Some(Instant::now());
                run.probe_at = Some(Instant::now() + PROBE_EVERY);
                if self.bench {
                    eprintln!("bench op=occluded");
                }
            }
            Ok(Presented::Occluded) => {}
            Err(RenderError::DeviceLost) => {
                // Recreate the device and the window's swapchain on it; the
                // next frame repaints everything.
                let scale = run.scale as f32;
                let recreated = D3D11Gpu::new(
                    gpu_pref(self.cfg.gpu),
                    self.cfg.font.size * scale,
                    self.cfg.font.line_height,
                    UI_FONT_PX * scale,
                )
                .and_then(|gpu| gpu.recreate_surface(&mut run.surface).map(|()| gpu));
                match recreated {
                    Ok(gpu) => {
                        run.gpu = gpu;
                        run.mark_drawn_dirty();
                        run.window.request_redraw();
                    }
                    Err(e) => {
                        self.error = Some(format!("Direct3D 11 device lost: {e}"));
                        el.exit();
                        return;
                    }
                }
            }
            Err(e) => eprintln!("render error: {e}"),
        }
        if !self.shown {
            self.shown = true;
            run.window.set_visible(true);
            if self.bench {
                eprintln!("first_frame_ms={}", self.start.elapsed().as_millis());
            }
        }
    }

    /// An undrawn pane (in a hidden tab or a hidden window) draws nothing,
    /// but its title (the tab's title, and the taskbar's for the active
    /// tab), OSC 52 writes and `bench:` ops must not wait until it is
    /// shown. Takes them under a short lock, without a snapshot.
    /// `wakeup_pending` stays set, so the reader sends nothing more until
    /// `hidden_timers` clears it `TICK_EVERY` later: at most 4 ticks a
    /// second per pane under output, none when idle.
    fn background_tick(&mut self, t: usize, p: usize) {
        let Some(run) = self.run.as_mut() else { return };
        let outbox = Outbox::take(&mut run.tabs[t].panes[p].session.term.lock(), self.bench);
        // A hidden tab's new title shows in the bar.
        if outbox.apply(run, t, p) && run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
        if let Some(h) = run.hidden.as_mut() {
            h.ticks += 1;
        }
        self.ticks += 1;
    }

    /// Ticks and probes of undrawn panes and a hidden window that are due.
    fn hidden_timers(&mut self) {
        let now = Instant::now();
        let Some(run) = self.run.as_ref() else { return };
        if run.tick_at.is_some_and(|t| now >= t) {
            // Set: output was parsed since the flag was last cleared, maybe
            // after the last tick. Clear it first so later output wakes us.
            let mut any = false;
            for t in 0..run.tabs.len() {
                let Some(run) = self.run.as_ref() else { return };
                if run.drawn(t) {
                    continue;
                }
                for p in 0..run.tabs[t].panes.len() {
                    let run = self.run.as_ref().expect("running");
                    if run.tabs[t].panes[p].session.wakeup_pending.swap(false, Ordering::AcqRel) {
                        any = true;
                        // Ticks change no tabs (bench ops wait), so the
                        // indices stay valid.
                        self.background_tick(t, p);
                    }
                }
            }
            let Some(run) = self.run.as_mut() else { return };
            run.tick_at = any.then(|| now + TICK_EVERY);
        }
        let Some(run) = self.run.as_mut() else { return };
        if run.probe_at.is_some_and(|t| now >= t) {
            match run.gpu.probe(&mut run.surface) {
                Ok(Presented::Occluded) => run.probe_at = Some(now + PROBE_EVERY),
                Ok(Presented::Shown) => self.reveal(),
                // The redraw handles a lost device.
                Err(e) => {
                    eprintln!("probe: {e}");
                    self.reveal();
                }
            }
        }
    }

    fn hidden_deadline(&self) -> Option<Instant> {
        let run = self.run.as_ref()?;
        match (run.tick_at, run.probe_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The thumbs' timeouts in the drawn tab: one that passed is cleared, and
    /// the frame that removes its thumb requested (unless something else
    /// keeps it). Returns the next one. A hidden window drops them: it
    /// repaints everything when shown.
    fn scrollbar_deadline(&mut self) -> Option<Instant> {
        let run = self.run.as_mut()?;
        let visible = run.visibility == Visibility::Visible;
        let now = Instant::now();
        let (mut next, mut redraw) = (None::<Instant>, false);
        let t = run.active;
        for p in &mut run.tabs[t].panes {
            let Some(until) = p.scroll_until else { continue };
            if visible && now < until {
                next = Some(next.map_or(until, |n| n.min(until)));
                continue;
            }
            p.scroll_until = None;
            redraw |= visible && p.thumb.is_some() && !scrollbar::shown(p.scroll, None, now, self.mouse.on_scrollbar(p.id));
        }
        if redraw {
            run.window.request_redraw();
        }
        next
    }

    /// Minimized: frees the frame, the decode cache and the renderer's
    /// window-sized memory. Nothing draws until the next non-zero resize.
    fn minimize(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        if run.visibility == Visibility::Minimized {
            return;
        }
        run.visibility = Visibility::Minimized;
        run.probe_at = None;
        // A wakeup whose redraw will not happen left the flag set: the
        // first tick clears it.
        run.tick_at = Some(Instant::now());
        // Hidden tabs are released already.
        let t = run.active;
        for p in &mut run.tabs[t].panes {
            p.release();
        }
        // The pointer leave may never come for a button that minimized.
        run.chrome.clear();
        run.tab_hover = TabHover::default();
        // The only window: nothing is visible, so the shared GPU state goes
        // too.
        run.gpu.trim_surface(&mut run.surface);
        run.gpu.trim();
        if self.bench {
            run.hidden = Some(HiddenStats { since: Instant::now(), frames: self.frames, cpu: thread_cpu(), ticks: 0 });
            eprintln!("bench op=minimized");
        }
    }

    /// Cloaked: stop drawing like `Occluded`, release nothing.
    fn enter_cloaked(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        run.visibility = Visibility::Cloaked;
        run.probe_at = None;
        // A wakeup whose redraw will not happen left the flag set.
        run.tick_at = Some(Instant::now());
        if self.bench {
            run.hidden = Some(HiddenStats { since: Instant::now(), frames: self.frames, cpu: thread_cpu(), ticks: 0 });
            eprintln!("bench op=cloaked");
        }
    }

    /// The hook reported a cloaking change.
    fn set_cloaked(&mut self, cloaked: bool) {
        let Some(run) = self.run.as_mut() else { return };
        run.cloaked = cloaked;
        match run.visibility {
            Visibility::Visible | Visibility::Occluded if cloaked => self.enter_cloaked(),
            Visibility::Cloaked if !cloaked => {
                if self.bench
                    && let Some(h) = run.hidden.take()
                {
                    eprintln!(
                        "bench op=uncloaked hidden_ms={} frames_hidden={} ticks={} ui_cpu_ms={}",
                        h.since.elapsed().as_millis(),
                        self.frames - h.frames,
                        h.ticks,
                        (thread_cpu() - h.cpu) / 10_000,
                    );
                }
                self.reveal();
            }
            // A minimized window stays minimized; the restore looks at
            // `cloaked`.
            _ => {}
        }
    }

    /// Back to `Visible` from any hidden state: repaint everything. A
    /// cloaked window goes to `Cloaked` instead.
    fn reveal(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        if run.visibility == Visibility::Visible {
            return;
        }
        if run.cloaked {
            if run.visibility != Visibility::Cloaked {
                self.enter_cloaked();
            }
            return;
        }
        if self.bench && run.visibility == Visibility::Occluded {
            eprintln!("bench op=visible");
        }
        run.visibility = Visibility::Visible;
        // Hidden tabs keep their ticks.
        run.tick_at = (run.tabs.len() > 1).then(Instant::now);
        run.probe_at = None;
        run.mark_drawn_dirty();
        run.window.request_redraw();
    }

    fn on_resize(&mut self, size: PhysicalSize<u32>) {
        let Some(run) = self.run.as_mut() else { return };
        if size.width == 0 || size.height == 0 {
            self.minimize();
            return;
        }
        if run.visibility == Visibility::Minimized {
            if let Some(font) = run.pending_layout.take() {
                apply_layout(run, &self.cfg, font);
            }
            if let Some(h) = run.hidden.take() {
                run.restored = Some((Instant::now(), h));
            }
        }
        if let Err(e) = run.gpu.resize(&mut run.surface, size.width, size.height) {
            eprintln!("resize: {e}");
        }
        // Widths frozen by a ✕ do not outlive a resize.
        run.frozen_w = None;
        run.layout_chrome(size, self.bench, true);
        // Hidden tabs too: their shells reflow now, not when shown.
        for t in 0..run.tabs.len() {
            run.lay_out_tab(t, &self.cfg, self.bench);
        }
        run.mark_drawn_dirty();
        run.window.request_redraw();
        self.reveal();
    }

    /// Applies the font (if `font`) and padding at the current scale and
    /// fits the grids to the window again. While minimized (a 0×0 window)
    /// it only records the change for the restore.
    fn relayout(&mut self, font: bool) {
        let Some(run) = self.run.as_mut() else { return };
        if run.visibility == Visibility::Minimized {
            run.pending_layout = Some(run.pending_layout.unwrap_or(false) || font);
            return;
        }
        apply_layout(run, &self.cfg, font);
        let size = run.window.inner_size();
        self.on_resize(size);
    }

    /// Applies a reloaded config. Font, padding, cursor shape and scrollback
    /// size change live; the GPU, the shell and the window size only apply
    /// on the next start, so they keep their running values.
    fn apply_config(&mut self, mut new: Config) {
        let old = &self.cfg;
        let mut restart = Vec::new();
        if new.gpu != old.gpu {
            restart.push("gpu");
        }
        if new.shell != old.shell {
            restart.push("shell");
        }
        if (new.window.width, new.window.height) != (old.window.width, old.window.height) {
            restart.push("window size");
        }
        self.report_config(if restart.is_empty() {
            String::new()
        } else {
            format!("config: restart brizna to apply {}", restart.join(", "))
        });
        let old = &self.cfg;
        new.gpu = old.gpu;
        new.shell = old.shell.clone();
        (new.window.width, new.window.height) = (old.window.width, old.window.height);
        if new == *old {
            return;
        }
        let font = new.font != old.font;
        let padding = new.window.padding != old.window.padding;
        let scrollback = new.scrollback.lines != old.scrollback.lines;
        let theme = new.theme != old.theme;
        self.cfg = new;
        if theme {
            self.apply_theme();
        }
        let Some(run) = self.run.as_ref() else { return };
        if scrollback {
            for p in run.tabs.iter().flat_map(|t| t.panes.iter()) {
                p.session.term.lock().set_scrollback_lines(self.cfg.scrollback.lines);
            }
        }
        if font || padding {
            self.relayout(font);
        } else {
            // Cursor shape: the snapshot reads it from the config.
            run.mark_drawn_dirty();
            run.window.request_redraw();
        }
    }

    /// Switches to the theme the config asks for now (for `system`, the
    /// current Windows app mode). The snapshot resolves colors per dirty
    /// row, so marking the drawn panes dirty recolors the screen; hidden
    /// tabs and a minimized window are marked when shown.
    fn apply_theme(&mut self) {
        let theme = resolve_theme(self.cfg.theme);
        // Compared by name: each use of a `const` may be a different address.
        if theme.name == self.theme.name {
            return;
        }
        self.theme = theme;
        if self.bench {
            eprintln!("bench op=theme name={}", theme.name);
        }
        let Some(run) = self.run.as_ref() else { return };
        run.window.set_theme(Some(winit_theme(theme)));
        set_border(&run.window, theme);
        run.mark_drawn_dirty();
        run.window.request_redraw();
    }

    /// Logs a config message unless it is the one logged last (empty: no
    /// problem now, so the next one is logged again).
    fn report_config(&mut self, msg: String) {
        if msg != self.config_report {
            if !msg.is_empty() {
                eprintln!("{msg}");
            }
            self.config_report = msg;
        }
    }

    /// Opens a tab with a new shell filling the tab area and makes it
    /// active.
    fn open_tab(&mut self) -> Option<PaneId> {
        let id = self.new_pane_id();
        let run = self.run.as_mut()?;
        let (rect, m) = (run.tab_area(), run.metrics(&self.cfg));
        let (cols, rows) = panes::grid(rect, &m);
        let t0 = Instant::now();
        let spawned = Session::spawn(&self.cfg, cols, rows, id, self.proxy.clone());
        let spawn_ms = t0.elapsed().as_millis();
        let (session, program) = match spawned {
            Ok(s) => s,
            Err(e) => {
                eprintln!("new tab: start shell: {e}");
                if self.bench {
                    eprintln!("bench op=tab-new panes={} spawn_ms={spawn_ms} failed", run.pane_count());
                }
                return None;
            }
        };
        let frame = Frame { padding: [m.pad, m.pad], rect, ..Default::default() };
        run.tabs.push(Tab::new(Pane::new(id, session, frame, (cols, rows), program)));
        if self.bench {
            log_panes(run.tabs.len() - 1, &run.tabs[run.tabs.len() - 1], &m);
        }
        // A new tab lays the strip out again (`activate` scrolls to it).
        run.frozen_w = None;
        let size = run.window.inner_size();
        run.layout_chrome(size, self.bench, false);
        if self.bench {
            eprintln!("bench op=tab-new panes={} spawn_ms={spawn_ms}", run.pane_count());
        }
        let last = run.tabs.len() - 1;
        self.activate(last);
        Some(id)
    }

    /// Splits the active tab's focused pane: a new shell to its right or
    /// below it, which takes the focus. Refused (logged) when the pane
    /// cannot give both sides their minimum.
    fn split(&mut self, dir: Dir) -> Option<PaneId> {
        let id = self.new_pane_id();
        let bench = self.bench;
        let run = self.run.as_mut()?;
        let t = run.active;
        let m = run.metrics(&self.cfg);
        let old = run.tabs[t].focus;
        let dir_name = if dir == Dir::Right { "right" } else { "down" };
        let fits = panes::rect_of(&run.tabs[t].rects, old).is_some_and(|r| panes::fits_split(r, dir, &m));
        if !fits {
            eprintln!("split {dir_name}: no room for two panes");
            if bench {
                eprintln!("bench op=split panes={} dir={dir_name} refused", run.pane_count());
            }
            return None;
        }
        // The tree's node indices may change under a held divider.
        self.mouse.divider = None;
        run.tabs[t].tree.split(old, dir, id);
        // The old pane shrinks now; the new one gets the rest.
        run.lay_out_tab(t, &self.cfg, false);
        let rect = panes::rect_of(&run.tabs[t].rects, id).unwrap_or_default();
        let (cols, rows) = panes::grid(rect, &m);
        let t0 = Instant::now();
        let spawned = Session::spawn(&self.cfg, cols, rows, id, self.proxy.clone());
        let spawn_ms = t0.elapsed().as_millis();
        let (session, program) = match spawned {
            Ok(s) => s,
            Err(e) => {
                eprintln!("split: start shell: {e}");
                run.tabs[t].tree.remove(id);
                run.lay_out_tab(t, &self.cfg, false);
                if bench {
                    eprintln!("bench op=split panes={} spawn_ms={spawn_ms} dir={dir_name} failed", run.pane_count());
                }
                return None;
            }
        };
        let frame = Frame { padding: [m.pad, m.pad], rect, ..Default::default() };
        run.tabs[t].panes.push(Pane::new(id, session, frame, (cols, rows), program));
        if bench {
            log_panes(t, &run.tabs[t], &m);
            eprintln!("bench op=split panes={} spawn_ms={spawn_ms} dir={dir_name}", run.pane_count());
        }
        self.focus_pane(id);
        Some(id)
    }

    /// Gives pane `id` its tab's focus: the pane left gets a focus-out
    /// report and the new one a focus-in (in the active tab of a focused
    /// window); the tab's title follows.
    fn focus_pane(&mut self, id: PaneId) {
        let Some(run) = self.run.as_mut() else { return };
        let Some((t, _)) = run.find(id) else { return };
        let tab = &mut run.tabs[t];
        if tab.focus == id {
            return;
        }
        let old = std::mem::replace(&mut tab.focus, id);
        if t == run.active {
            let tab = &run.tabs[t];
            for p in [old, id].into_iter().filter_map(|i| tab.get(i)) {
                if self.focused {
                    report_focus(p, p.id == id);
                }
                // The cursor turns hollow or solid.
                p.session.term.lock().mark_all_dirty();
            }
            run.window.set_title(tab.title());
            run.window.request_redraw();
        }
        if self.bench {
            eprintln!("bench op=pane-focus tab={t} pane={}", id.0);
        }
    }

    /// Switches to tab `i`: the tab left releases its frames and gets a
    /// focus-out report, the one shown repaints.
    fn activate(&mut self, i: usize) {
        let Some(run) = self.run.as_mut() else { return };
        if i >= run.tabs.len() || i == run.active {
            return;
        }
        let old = run.active;
        if self.focused {
            report_focus(run.tabs[old].focused(), false);
        }
        for p in &mut run.tabs[old].panes {
            p.release();
        }
        run.active = i;
        // The tab left may have had a wakeup whose redraw will not happen:
        // the first tick picks it up.
        if run.tick_at.is_none() {
            run.tick_at = Some(Instant::now());
        }
        self.show_active();
    }

    /// The active tab changed (a switch or a close): repaint it, report the
    /// focus to it and show its title on the taskbar.
    fn show_active(&mut self) {
        // A tab drag never continues past a switch (its index may change).
        self.mouse.tab_drag = None;
        // A drag never continues in another pane, nor a hover.
        self.mouse.end_pane_drag();
        self.mouse.scrollbar_hover = None;
        let Some(run) = self.run.as_mut() else { return };
        let size = run.window.inner_size();
        run.layout_chrome(size, self.bench, true);
        run.mark_drawn_dirty();
        let tab = &run.tabs[run.active];
        if self.focused {
            report_focus(tab.focused(), true);
        }
        run.window.set_title(tab.title());
        if self.bench {
            eprintln!("bench op=tab-active active={} tabs={}", run.active, run.tabs.len());
        }
        run.window.request_redraw();
    }

    /// Closes pane `id`: the sibling subtree takes its space, and the focus,
    /// if it had it, goes to the nearest pane of that subtree. A tab's last
    /// pane closes the tab.
    fn close_pane(&mut self, id: PaneId) {
        let Some(run) = self.run.as_mut() else { return };
        let Some((t, p)) = run.find(id) else { return };
        if run.tabs[t].panes.len() == 1 {
            self.remove_tab(t);
            return;
        }
        run.bench_opened.retain(|&o| o != Opened::Pane(id));
        let tab = &mut run.tabs[t];
        let c = panes::rect_of(&tab.rects, id).unwrap_or_default();
        let holder = tab.tree.remove(id);
        let pane = tab.panes.remove(p);
        // A bench tab opened with this pane is still the tab.
        let other = tab.panes[0].id;
        for o in &mut run.bench_opened {
            if *o == Opened::Tab(id) {
                *o = Opened::Tab(other);
            }
        }
        if t == run.active {
            // Node indices moved, and the pane dragging may be gone.
            self.mouse.divider = None;
            if self.mouse.pane == Some(id) || self.mouse.thumb.is_some_and(|(p, _)| p == id) {
                self.mouse.end_pane_drag();
            }
            if self.mouse.scrollbar_hover == Some(id) {
                self.mouse.scrollbar_hover = None;
            }
        }
        run.lay_out_tab(t, &self.cfg, self.bench);
        let tab = &mut run.tabs[t];
        if tab.focus == id {
            let mut leaves = Vec::new();
            if let Some(h) = holder {
                tab.tree.leaves_of(h, &mut leaves);
            }
            let next = panes::nearest(&tab.rects, &leaves, c.x + c.w / 2.0, c.y + c.h / 2.0).unwrap_or(other);
            tab.focus = next;
            if t == run.active {
                let tab = &run.tabs[t];
                if let Some(np) = tab.get(next) {
                    if self.focused {
                        report_focus(np, true);
                    }
                    np.session.term.lock().mark_all_dirty();
                }
                run.window.set_title(tab.title());
            }
            if self.bench {
                eprintln!("bench op=pane-focus tab={t} pane={}", next.0);
            }
        }
        // Closes the pseudoconsole; the pane's threads exit on their own.
        let t0 = Instant::now();
        drop(pane);
        let ms = t0.elapsed().as_millis();
        if self.bench {
            eprintln!("bench op=close panes={} ms={ms} tab={t} pane={}", run.pane_count(), id.0);
        }
        if run.drawn(t) {
            run.window.request_redraw();
        }
    }

    /// Closes tab `t` and every pane in it. The last one closes the window,
    /// which ends the process.
    fn remove_tab(&mut self, t: usize) {
        let Some(run) = self.run.as_mut() else { return };
        if t >= run.tabs.len() {
            return;
        }
        if run.tabs.len() == 1 {
            self.quit = true;
            return;
        }
        let tab = &run.tabs[t];
        run.bench_opened.retain(|&(Opened::Tab(id) | Opened::Pane(id))| tab.get(id).is_none());
        let was_active = t == run.active;
        run.active = tabs::next_active(run.active, t, run.tabs.len());
        let tab = run.tabs.remove(t);
        // Indices moved.
        run.tab_hover = TabHover::default();
        self.mouse.bar_press = None;
        self.mouse.tab_drag = None;
        // With frozen widths (a close with the ✕) the strip only keeps its
        // scroll in range, so the next tab's ✕ stays under the pointer.
        let size = run.window.inner_size();
        let show = run.frozen_w.is_none();
        run.layout_chrome(size, self.bench, show);
        // Closes the pseudoconsoles; the panes' threads exit on their own.
        let t0 = Instant::now();
        drop(tab);
        let ms = t0.elapsed().as_millis();
        if self.bench {
            eprintln!("bench op=close panes={} ms={ms} tab={t}", run.pane_count());
        }
        if was_active {
            self.show_active();
        } else {
            run.window.request_redraw();
        }
        // What is under the pointer now: the next tab slid under it.
        self.hover_at_pointer();
    }

    /// Closes tab `i` (its every pane).
    fn close_tab(&mut self, i: usize) {
        self.remove_tab(i);
    }

    fn key_action(&mut self, a: KeyAction) {
        let Some(run) = self.run.as_ref() else { return };
        let (n, active) = (run.tabs.len(), run.active);
        match a {
            KeyAction::NewTab => {
                self.open_tab();
            }
            KeyAction::ClosePane => {
                let id = run.pane().id;
                self.close_pane(id);
            }
            KeyAction::NextTab => self.activate((active + 1) % n),
            KeyAction::PrevTab => self.activate((active + n - 1) % n),
            KeyAction::GoToTab(i) => self.activate(i),
            KeyAction::LastTab => self.activate(n - 1),
            KeyAction::CancelDrag => self.end_tab_drag(false),
            KeyAction::SplitRight => {
                self.split(Dir::Right);
            }
            KeyAction::SplitDown => {
                self.split(Dir::Down);
            }
            KeyAction::FocusPane(toward) => {
                let tab = &run.tabs[active];
                if let Some(id) = panes::neighbor(&tab.rects, tab.focus, toward) {
                    self.focus_pane(id);
                }
            }
        }
    }

    /// Runs the bench ops queued by frames and ticks.
    fn run_bench_ops(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        if run.bench_ops.is_empty() {
            return;
        }
        // Taken and put back, so the buffer is reused.
        let mut ops = std::mem::take(&mut run.bench_ops);
        for op in ops.drain(..) {
            self.bench_op(op);
        }
        if let Some(run) = self.run.as_mut() {
            run.bench_ops = ops;
        }
    }

    /// `mem-bench` and `chrome-check`: `tab-new` opens a real tab, `split`
    /// splits the active tab's focused pane (right when the tab has an odd
    /// number of panes, else down), `close` closes the newest of either
    /// (never the driver's tab), `tab-next` is Ctrl+Tab, `stats` logs
    /// counters since startup. Acked with `bench op=<op> panes=<n>`
    /// (`tab-new`, `split` and `close` by `open_tab`, `split` and
    /// `close_pane` / `remove_tab`). Dropping a `Session` closes its
    /// pseudoconsole after unregistering the exit wait, so it never sends
    /// `ChildExited`.
    fn bench_op(&mut self, op: BenchOp) {
        match op {
            BenchOp::TabNew => {
                if let Some(id) = self.open_tab()
                    && let Some(run) = self.run.as_mut()
                {
                    run.bench_opened.push(Opened::Tab(id));
                }
                return;
            }
            BenchOp::Split => {
                let Some(run) = self.run.as_ref() else { return };
                let dir = if run.tabs[run.active].panes.len() % 2 == 1 { Dir::Right } else { Dir::Down };
                if let Some(id) = self.split(dir)
                    && let Some(run) = self.run.as_mut()
                {
                    run.bench_opened.push(Opened::Pane(id));
                }
                return;
            }
            BenchOp::Close => {
                let Some(run) = self.run.as_mut() else { return };
                match run.bench_opened.pop() {
                    Some(Opened::Tab(id)) => {
                        if let Some((t, _)) = run.find(id) {
                            self.remove_tab(t);
                        }
                        return;
                    }
                    Some(Opened::Pane(id)) => {
                        self.close_pane(id);
                        return;
                    }
                    None => {}
                }
            }
            BenchOp::TabNext => self.key_action(KeyAction::NextTab),
            BenchOp::Stats => {
                eprintln!(
                    "bench op=stats frames={} ticks={} ui_cpu_ms={}",
                    self.frames,
                    self.ticks,
                    thread_cpu() / 10_000
                );
                return;
            }
            BenchOp::Cloak | BenchOp::Uncloak => {
                let Some(run) = self.run.as_ref() else { return };
                cloak::set_cloaked(run.hwnd, op == BenchOp::Cloak);
            }
            BenchOp::UiSample => {
                let Some(run) = self.run.as_mut() else { return };
                run.ui_sample = true;
                run.window.request_redraw();
            }
            // The focused pane one page back (Shift+PageUp), or to the
            // bottom; acked with the offset.
            BenchOp::ScrollPage | BenchOp::ScrollEnd => {
                let Some(run) = self.run.as_ref() else { return };
                let pane = run.pane();
                let mut term = pane.session.term.lock();
                if op == BenchOp::ScrollPage {
                    term.scroll_display(pane.rows as isize - 1);
                } else {
                    term.scroll_to_bottom();
                }
                let (offset, len) = (term.display_offset(), term.scrollback_len());
                drop(term);
                run.window.request_redraw();
                eprintln!("bench op={} pane={} offset={offset} len={len} rows={}", op.name(), pane.id.0, pane.rows);
                return;
            }
        }
        let Some(run) = self.run.as_ref() else { return };
        eprintln!("bench op={} panes={} active={}", op.name(), run.pane_count(), run.active);
    }

    /// Copies the selection to the clipboard and clears it.
    fn copy_selection(&mut self) {
        let Some(run) = self.run.as_ref() else { return };
        let text = {
            let mut term = run.pane().session.term.lock();
            let text = term.selection_text();
            term.clear_selection();
            text
        };
        if let Some(text) = text.filter(|t| !t.is_empty())
            && let Err(e) = clipboard::set_text(run.hwnd, &text)
        {
            eprintln!("copy: {e}");
        }
        run.window.request_redraw();
    }

    fn paste(&mut self) {
        let Some(run) = self.run.as_ref() else { return };
        let Some(text) = clipboard::get_text(run.hwnd).filter(|t| !t.is_empty()) else { return };
        let session = &run.pane().session;
        let bracketed = {
            let mut term = session.term.lock();
            term.scroll_to_bottom();
            term.clear_selection();
            term.modes().bracketed_paste
        };
        let mut buf = Vec::with_capacity(text.len() + 12);
        encode_paste(&text, bracketed, &mut buf);
        session.write(buf);
        run.window.request_redraw();
    }

    fn on_key(&mut self, event: &KeyEvent) {
        let msg = self.last_key.take();
        let key = &event.logical_key;
        let pressed = event.state == ElementState::Pressed;
        let mods = Mods::from(self.modifiers);
        // The app's own keys, before any encoding (win32-input-mode too).
        if !pressed && self.swallow == Some(event.physical_key) {
            self.swallow = None;
            return;
        }
        let dragging = self.mouse.tab_drag.is_some_and(|d| d.active);
        if pressed && let Some(a) = keymap::action(key, event.physical_key, mods, dragging) {
            self.swallow = Some(event.physical_key);
            self.key_action(a);
            return;
        }
        // Clipboard keys (Windows Terminal style): Ctrl+Shift+C/V always,
        // Ctrl+V, and Ctrl+C while something is selected (else it is ^C).
        if pressed
            && mods.ctrl
            && !mods.alt
            && let Key::Character(s) = key
        {
            if s.eq_ignore_ascii_case("v") {
                self.paste();
                return;
            }
            if s.eq_ignore_ascii_case("c")
                && (mods.shift || self.run.as_ref().is_some_and(|r| r.pane().session.term.lock().has_selection()))
            {
                self.copy_selection();
                return;
            }
        }
        let Some(run) = self.run.as_ref() else { return };
        let session = &run.pane().session;
        // Local scrollback navigation.
        if pressed && mods.shift && !mods.ctrl {
            let page = run.pane().rows as isize - 1;
            let delta = match key {
                Key::Named(NamedKey::PageUp) => Some(page),
                Key::Named(NamedKey::PageDown) => Some(-page),
                _ => None,
            };
            if let Some(d) = delta {
                session.term.lock().scroll_display(d);
                run.window.request_redraw();
                return;
            }
        }
        self.key_buf.clear();
        {
            let mut term = session.term.lock();
            if term.modes().win32_input {
                // Presses and releases, modifiers included.
                match win32key::key_event(event, msg) {
                    Some(k) => encode_win32(k, &mut self.key_buf),
                    None if pressed => {
                        if let Some(t) = event.text.as_deref() {
                            self.key_buf.extend_from_slice(t.as_bytes());
                        }
                    }
                    None => {}
                }
            } else if pressed {
                encode_key(key, event.text.as_deref(), mods, term.modes().app_cursor, &mut self.key_buf);
            }
            // Typing (not a release or a bare modifier) goes back to the
            // prompt.
            if pressed && !self.key_buf.is_empty() && !is_modifier(key) {
                term.scroll_to_bottom();
                term.clear_selection();
            }
        }
        if !self.key_buf.is_empty() {
            session.write(self.key_buf.clone());
            run.window.request_redraw();
        }
    }

    /// The pane pointer input goes to: the one a held button went to, else
    /// the one under the pointer (none over the bar or a divider).
    fn pointer_pane(&self) -> Option<PaneId> {
        let run = self.run.as_ref()?;
        if self.mouse.pane.is_some() {
            return self.mouse.pane;
        }
        if self.in_bar() { None } else { run.pane_at(self.mouse.pos.x, self.mouse.pos.y) }
    }

    /// The divider whose hit zone is under the pointer, in the active tab.
    fn divider_under(&self) -> Option<panes::Divider> {
        let run = self.run.as_ref()?;
        if self.in_bar() {
            return None;
        }
        let (x, y) = (self.mouse.pos.x as f32, self.mouse.pos.y as f32);
        panes::divider_at(&run.tabs[run.active].dividers, x, y).copied()
    }

    /// The pointer moved while a divider is held: the split takes the ratio
    /// under it (snapped and clamped by the layout), and keeps the snapped
    /// one, so a later resize leaves the divider where it was dropped.
    fn divider_moved(&mut self) {
        let Some(node) = self.mouse.divider else { return };
        let (x, y) = (self.mouse.pos.x as f32, self.mouse.pos.y as f32);
        let Some(run) = self.run.as_mut() else { return };
        let t = run.active;
        let tab = &mut run.tabs[t];
        let Some(d) = tab.dividers.iter().find(|d| d.node == node).copied() else { return };
        tab.tree.set_ratio(node, d.ratio_at(x, y));
        let changed = run.lay_out_tab(t, &self.cfg, self.bench);
        let tab = &mut run.tabs[t];
        if let Some(d) = tab.dividers.iter().find(|d| d.node == node).copied() {
            tab.tree.set_ratio(node, d.ratio);
        }
        if changed && run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
    }

    /// The active tab's pane whose scrollbar hit zone is under the pointer;
    /// none over the bar or a divider's zone (dividers win).
    fn scrollbar_zone(&self) -> Option<PaneId> {
        let run = self.run.as_ref()?;
        if self.in_bar() || self.divider_under().is_some() {
            return None;
        }
        let (x, y) = (self.mouse.pos.x, self.mouse.pos.y);
        let pane = run.tabs[run.active].get(run.pane_at(x, y)?)?;
        scrollbar::in_zone(pane.frame.rect, run.scale, x as f32, y as f32).then_some(pane.id)
    }

    /// The pointer entered or left a scrollbar's hit zone: a thumb shows or
    /// goes, if its pane has one to show.
    fn set_scrollbar_hover(&mut self, h: Option<PaneId>) {
        if self.mouse.scrollbar_hover == h {
            return;
        }
        let old = std::mem::replace(&mut self.mouse.scrollbar_hover, h);
        if self.bench {
            match h {
                Some(id) => eprintln!("bench op=scrollbar-hover pane={}", id.0),
                None => eprintln!("bench op=scrollbar-hover pane=none"),
            }
        }
        let Some(run) = self.run.as_ref() else { return };
        let tab = &run.tabs[run.active];
        let can_show = [old, h].into_iter().flatten().filter_map(|id| tab.get(id)).any(|p| !p.scroll.alt && p.scroll.len > 0);
        if can_show && run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
    }

    /// What a press at the pointer is on, if it is in a scrollbar's hit
    /// zone and that pane's thumb can show (hovering the zone shows it).
    fn scrollbar_hit(&self) -> Option<(PaneId, scrollbar::Hit)> {
        let id = self.scrollbar_zone()?;
        let run = self.run.as_ref()?;
        let p = run.tabs[run.active].get(id)?;
        if p.scroll.alt || p.scroll.len == 0 {
            return None;
        }
        let thumb = scrollbar::thumb(scrollbar::track(p.frame.rect, run.scale), p.rows, p.scroll, run.scale);
        Some((id, scrollbar::hit(thumb, self.mouse.pos.y as f32)))
    }

    /// A left press in pane `id`'s scrollbar: the thumb is held, or the view
    /// moves one page (`rows − 1`, as Shift+PageUp and PageDown) toward the
    /// press.
    fn scrollbar_press(&mut self, id: PaneId, hit: scrollbar::Hit) {
        let Some(run) = self.run.as_ref() else { return };
        let Some(p) = run.tabs[run.active].get(id) else { return };
        let page = p.rows as isize - 1;
        match hit {
            scrollbar::Hit::Thumb { grab } => {
                self.mouse.thumb = Some((id, grab));
                if self.bench {
                    eprintln!("bench op=thumb state=press pane={}", id.0);
                }
            }
            scrollbar::Hit::Above => p.session.term.lock().scroll_display(page),
            scrollbar::Hit::Below => p.session.term.lock().scroll_display(-page),
        }
        run.window.request_redraw();
    }

    /// The pointer moved while a thumb is held: the thumb's top follows it
    /// (the grab kept), converted back into an offset that the view scrolls
    /// to. `Term` does not change otherwise.
    fn thumb_moved(&mut self) {
        let Some((id, grab)) = self.mouse.thumb else { return };
        let Some(run) = self.run.as_ref() else { return };
        let Some(p) = run.tabs[run.active].get(id) else {
            self.mouse.thumb = None;
            return;
        };
        let track = scrollbar::track(p.frame.rect, run.scale);
        let mut term = p.session.term.lock();
        let len = term.scrollback_len();
        let h = scrollbar::thumb_h(track, p.rows, len, run.scale);
        let Some(to) = scrollbar::offset_at(track, h, self.mouse.pos.y as f32 - grab, len) else { return };
        let from = term.display_offset();
        if to != from {
            term.scroll_display(to as isize - from as isize);
            drop(term);
            if run.visibility == Visibility::Visible {
                run.window.request_redraw();
            }
        }
    }

    /// The left button released over a held thumb.
    fn end_thumb_drag(&mut self) {
        self.mouse.thumb = None;
        if self.bench {
            eprintln!("bench op=thumb state=release");
        }
        // The pointer may have left the zone while held.
        let zone = self.scrollbar_zone();
        self.set_scrollbar_hover(zone);
        if let Some(run) = self.run.as_ref()
            && run.visibility == Visibility::Visible
        {
            run.window.request_redraw();
        }
    }

    /// Sends `count` reports of `action` to the pane the pointer is on (the
    /// one a held button went to) if its application turned a mouse mode
    /// on. Returns false when none is on, so the event is handled locally.
    fn report_mouse(&mut self, button: Option<Button>, action: Action, count: usize) -> bool {
        let Some(id) = self.pointer_pane() else { return false };
        let Some(run) = self.run.as_ref() else { return false };
        let pane = run.pane_or_focused(Some(id));
        let (row, col, _) = cell_at(run, pane, self.mouse.pos);
        let cell = (Some(pane.id), col, clamp_row(pane, row));
        let mods = Mods::from(self.modifiers);
        let mut buf = Vec::new();
        let session = &pane.session;
        {
            let mut term = session.term.lock();
            let modes = term.modes();
            let (mode, sgr) = (modes.mouse, modes.sgr_mouse);
            if mode == MouseMode::Off {
                return false;
            }
            if !mouse::wants(mode, action, self.mouse.reported != 0)
                || (action == Action::Motion && cell == self.mouse.report_cell)
            {
                return true;
            }
            if action == Action::Press && term.has_selection() {
                term.clear_selection();
                run.window.request_redraw();
            }
            for _ in 0..count {
                mouse::encode(button, action, mods, cell.1, cell.2, sgr, &mut buf);
            }
        }
        self.mouse.report_cell = cell;
        if !buf.is_empty() {
            session.write(buf);
        }
        true
    }

    /// The pointer is over the title bar (its client part: the tabs and
    /// the new-tab button).
    fn in_bar(&self) -> bool {
        self.run.as_ref().is_some_and(|r| self.mouse.pos.y < r.chrome.layout.get().bar as f64)
    }

    fn strip_hit(&self) -> Option<TabHit> {
        let run = self.run.as_ref()?;
        chrome::tab_hit(&run.chrome.layout.get(), self.mouse.pos.x as f32, self.mouse.pos.y as f32)
    }

    /// The hover for the last pointer position, after the strip moved under
    /// it (a close, a scroll, the end of a drag).
    fn hover_at_pointer(&mut self) {
        // The last client position is stale once the cursor left (a shell
        // that exits while the pointer is elsewhere closes its tab).
        let over = self.run.as_ref().is_some_and(|r| chrome::cursor_in_bar(r.hwnd, &r.chrome.layout.get()));
        let hover = if over && self.in_bar() { TabHover::from_hit(self.strip_hit()) } else { TabHover::default() };
        self.set_tab_hover(hover);
    }

    /// Keeps the tab width while the strip closes a tab with the ✕ (or a
    /// middle click), until the pointer leaves the strip.
    fn freeze_tabs(&mut self) {
        if let Some(run) = self.run.as_mut() {
            run.frozen_w = Some(run.chrome.layout.get().tab_w);
        }
    }

    /// The pointer left the strip: frozen tabs are laid out again.
    fn unfreeze_tabs(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        if run.frozen_w.take().is_none() {
            return;
        }
        let size = run.window.inner_size();
        run.layout_chrome(size, self.bench, false);
        if run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
    }

    /// The pointer moved, or the strip scrolled under it, during a press on
    /// a tab: past `drag_start` the drag becomes active; while active the
    /// tab follows the pointer and its slot is tracked.
    fn tab_drag_moved(&mut self) {
        let Some(run) = self.run.as_ref() else { return };
        let Some(d) = self.mouse.tab_drag.as_mut() else { return };
        let l = run.chrome.layout.get();
        let x = self.mouse.pos.x as f32;
        let started = !d.active && (x - d.press_x).abs() > l.drag_start;
        if !d.active && !started {
            return;
        }
        d.active = true;
        let slot = l.drag_slot(l.drag_x(x, d.grab_dx));
        let moved = started || slot != d.slot;
        d.slot = slot;
        if self.bench && moved {
            let state = if started { "active" } else { "move" };
            eprintln!("bench op=tab-drag state={state} tab={} slot={slot}", d.index);
        }
        if run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
        // The dragged tab is drawn as the active one; no other is hovered.
        if started {
            self.set_tab_hover(TabHover::default());
        }
    }

    /// Ends a press on a tab: an active drag moves the tab to its slot
    /// (`commit`) or puts it back (Esc, a right press, a focus loss).
    fn end_tab_drag(&mut self, commit: bool) {
        let Some(d) = self.mouse.tab_drag.take() else { return };
        self.mouse.next_autoscroll = None;
        let Some(run) = self.run.as_mut() else { return };
        if !d.active {
            return;
        }
        if commit {
            let l = run.chrome.layout.get();
            let to = l.drag_slot(l.drag_x(self.mouse.pos.x as f32, d.grab_dx));
            tabs::move_tab(&mut run.tabs, d.index, to);
            run.active = if run.active == d.index { to } else { chrome::shifted_slot(run.active, d.index, to) };
            let size = run.window.inner_size();
            run.layout_chrome(size, self.bench, true);
            if self.bench {
                use std::io::Write;
                let mut e = std::io::stderr().lock();
                let _ = write!(e, "bench op=tabs order=");
                for (i, t) in run.tabs.iter().enumerate() {
                    let _ = write!(e, "{}{}", if i == 0 { "" } else { "," }, t.focused().id.0);
                }
                let _ = writeln!(e, " active={}", run.active);
            }
        } else if self.bench {
            eprintln!("bench op=tab-drag state=cancel tab={}", d.index);
        }
        if run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
        self.hover_at_pointer();
    }

    /// While a dragged tab is near an end of the visible strip, scrolls the
    /// strip one step toward it every `AUTOSCROLL_EVERY`. Returns when the
    /// next step is due, if it is scrolling.
    fn strip_autoscroll(&mut self) -> Option<Instant> {
        let d = self.mouse.tab_drag.filter(|d| d.active)?;
        let run = self.run.as_mut()?;
        let l = run.chrome.layout.get();
        let dir = l.drag_scroll(l.drag_x(self.mouse.pos.x as f32, d.grab_dx));
        if dir == 0.0 {
            self.mouse.next_autoscroll = None;
            return None;
        }
        let now = Instant::now();
        let due = *self.mouse.next_autoscroll.get_or_insert(now);
        if now >= due {
            run.strip_scroll = l.scroll as f64 + (dir * l.scroll_step) as f64;
            let size = run.window.inner_size();
            run.layout_chrome(size, self.bench, false);
            self.mouse.next_autoscroll = Some(now + AUTOSCROLL_EVERY);
            self.tab_drag_moved();
        }
        self.mouse.next_autoscroll
    }

    /// The wheel over the strip scrolls it: a notch by one tab pitch (winit
    /// gives both wheels, and touchpads, in notches), pixel deltas by their
    /// px. Down and right show the tabs to the right.
    fn scroll_strip(&mut self, delta: MouseScrollDelta) {
        let Some(run) = self.run.as_mut() else { return };
        let l = run.chrome.layout.get();
        let px = match delta {
            MouseScrollDelta::LineDelta(x, y) => -f64::from(x + y) * f64::from(l.tab_pitch),
            MouseScrollDelta::PixelDelta(p) => -(p.x + p.y),
        };
        run.strip_scroll = (run.strip_scroll + px).clamp(0.0, l.max_scroll() as f64);
        let size = run.window.inner_size();
        if run.layout_chrome(size, self.bench, false).scroll == l.scroll {
            return;
        }
        if run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
        if self.mouse.tab_drag.is_some() {
            self.tab_drag_moved();
        } else {
            self.hover_at_pointer();
        }
    }

    fn set_tab_hover(&mut self, h: TabHover) {
        let Some(run) = self.run.as_mut() else { return };
        if run.tab_hover == h {
            return;
        }
        run.tab_hover = h;
        if self.bench {
            let tab = h.tab.map_or_else(|| "none".to_string(), |i| i.to_string());
            eprintln!("bench op=tab-hover tab={tab} close={} new={}", h.close, h.new_tab);
        }
        if run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
    }

    /// A press or release on the tab strip. A press never reaches the pane
    /// (no report, no selection, no paste); a ✕, the new-tab button and a
    /// middle click act on the release over the element pressed.
    fn on_strip_button(&mut self, state: ElementState, button: MouseButton) {
        let hit = self.strip_hit();
        match state {
            ElementState::Pressed => match (button, hit) {
                (MouseButton::Left, Some(TabHit::Tab(i))) => {
                    self.activate(i);
                    let Some(run) = self.run.as_ref() else { return };
                    // After `activate`, which may have scrolled the tab whole.
                    let x = self.mouse.pos.x as f32;
                    let grab_dx = x - run.chrome.layout.get().tab(i).x;
                    self.mouse.tab_drag = Some(TabDrag { index: i, press_x: x, grab_dx, active: false, slot: i });
                }
                (MouseButton::Left, Some(h @ (TabHit::Close(_) | TabHit::NewTab))) => {
                    self.mouse.bar_press = Some((button, h));
                }
                (MouseButton::Middle, Some(TabHit::Tab(i) | TabHit::Close(i))) => {
                    self.mouse.bar_press = Some((button, TabHit::Tab(i)));
                }
                _ => {}
            },
            ElementState::Released => {
                let Some((b, pressed)) = self.mouse.bar_press.take_if(|(b, _)| *b == button) else { return };
                let over = if self.in_bar() { hit } else { None };
                match (b, pressed, over) {
                    (MouseButton::Left, TabHit::Close(i), Some(TabHit::Close(j))) if i == j => {
                        self.freeze_tabs();
                        self.close_tab(i);
                    }
                    (MouseButton::Left, TabHit::NewTab, Some(TabHit::NewTab)) => {
                        self.open_tab();
                    }
                    (MouseButton::Middle, TabHit::Tab(i), Some(TabHit::Tab(j) | TabHit::Close(j))) if i == j => {
                        self.freeze_tabs();
                        self.close_tab(i);
                    }
                    _ => {}
                }
            }
        }
    }

    fn on_mouse_button(&mut self, state: ElementState, button: MouseButton) {
        // A press on a tab holds every button until the left one is released.
        if self.mouse.tab_drag.is_some() {
            match (state, button) {
                (ElementState::Released, MouseButton::Left) => self.end_tab_drag(true),
                (ElementState::Pressed, MouseButton::Right) => self.end_tab_drag(false),
                _ => {}
            }
            return;
        }
        // So does a held divider; its ratio is applied as it moves, so there
        // is nothing to cancel. And a held thumb, for the same reason.
        if self.mouse.divider.is_some() {
            if (state, button) == (ElementState::Released, MouseButton::Left) {
                self.end_divider_drag();
            }
            return;
        }
        if self.mouse.thumb.is_some() {
            if (state, button) == (ElementState::Released, MouseButton::Left) {
                self.end_thumb_drag();
            }
            return;
        }
        if !self.mouse.dragging()
            && ((state == ElementState::Pressed && self.in_bar())
                || (state == ElementState::Released && self.mouse.bar_press.is_some()))
        {
            self.on_strip_button(state, button);
            return;
        }
        if state == ElementState::Pressed && !self.mouse.dragging() {
            // Dividers take a left press before the panes do.
            if button == MouseButton::Left
                && let Some(d) = self.divider_under()
            {
                self.mouse.divider = Some(d.node);
                if self.bench {
                    eprintln!("bench op=divider state=press dir={}", if d.dir == Dir::Right { 'r' } else { 'd' });
                }
                if let Some(run) = self.run.as_ref() {
                    run.window.request_redraw();
                }
                return;
            }
            // Then a scrollbar's hit zone, before the selection and the
            // mouse reports; only the left button acts there, and the focus
            // stays (as with the wheel).
            if let Some((id, hit)) = self.scrollbar_hit() {
                if button == MouseButton::Left {
                    self.scrollbar_press(id, hit);
                }
                return;
            }
            // A press focuses the pane under the pointer, which keeps the
            // pointer until the release.
            let Some(id) = self.pointer_pane() else { return };
            self.focus_pane(id);
            self.mouse.pane = Some(id);
        }
        self.pane_button(state, button);
        if !self.mouse.dragging() {
            self.mouse.pane = None;
        }
    }

    /// The left button released over a held divider.
    fn end_divider_drag(&mut self) {
        self.mouse.divider = None;
        if self.bench {
            eprintln!("bench op=divider state=release");
        }
        let Some(run) = self.run.as_mut() else { return };
        if run.visibility == Visibility::Visible {
            run.window.request_redraw();
        }
        // The pointer may have left the hit zone while held.
        let icon = cursor_icon(self.divider_under().map(|d| d.dir));
        if let Some(run) = self.run.as_mut() {
            run.set_cursor_icon(icon, self.bench);
        }
    }

    /// A button in pane `mouse.pane` (the one the press went to).
    fn pane_button(&mut self, state: ElementState, button: MouseButton) {
        let b = match button {
            MouseButton::Left => Some(Button::Left),
            MouseButton::Middle => Some(Button::Middle),
            MouseButton::Right => Some(Button::Right),
            _ => None,
        };
        // With a mouse mode on, buttons go to the application; Shift keeps
        // them local (selection, paste).
        if let Some(b) = b {
            match state {
                ElementState::Pressed if !self.modifiers.shift_key() => {
                    if self.report_mouse(Some(b), Action::Press, 1) {
                        self.mouse.reported |= bit(b);
                        return;
                    }
                }
                ElementState::Released if self.mouse.reported & bit(b) != 0 => {
                    self.mouse.reported &= !bit(b);
                    self.report_mouse(Some(b), Action::Release, 1);
                    return;
                }
                _ => {}
            }
        }
        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => {
                let Some(run) = self.run.as_ref() else { return };
                let pane = run.pane_or_focused(self.mouse.pane);
                let (row, col, side) = cell_at(run, pane, self.mouse.pos);
                let now = Instant::now();
                let m = &mut self.mouse;
                let repeat = m.last_click.is_some_and(|t| now - t <= self.double_click)
                    && m.last_cell == (row, col)
                    && m.last_pane == Some(pane.id);
                m.clicks = if repeat { m.clicks % 3 + 1 } else { 1 };
                m.last_click = Some(now);
                m.last_cell = (row, col);
                m.last_pane = Some(pane.id);
                m.selecting = true;
                let row = clamp_row(pane, row);
                let mut term = pane.session.term.lock();
                if m.clicks == 1 && self.modifiers.shift_key() && term.has_selection() {
                    term.extend_selection(row, col, side);
                } else {
                    let kind = match m.clicks {
                        2 => SelectionKind::Word,
                        3 => SelectionKind::Line,
                        _ if self.modifiers.alt_key() => SelectionKind::Block,
                        _ => SelectionKind::Simple,
                    };
                    term.start_selection(row, col, side, kind);
                }
                drop(term);
                run.window.request_redraw();
            }
            (MouseButton::Left, ElementState::Released) => {
                self.mouse.selecting = false;
                self.mouse.next_autoscroll = None;
            }
            // The press focused the pane under the pointer.
            (MouseButton::Right, ElementState::Pressed) => self.paste(),
            _ => {}
        }
    }

    fn on_cursor_moved(&mut self, pos: PhysicalPosition<f64>) {
        self.mouse.pos = pos;
        if self.mouse.tab_drag.is_some() {
            self.tab_drag_moved();
            return;
        }
        if self.mouse.divider.is_some() {
            self.divider_moved();
            return;
        }
        if self.mouse.thumb.is_some() {
            self.thumb_moved();
            return;
        }
        if !self.mouse.dragging() {
            if self.run.as_ref().is_some_and(|r| !r.chrome.layout.get().in_strip(pos.x as f32, pos.y as f32)) {
                self.unfreeze_tabs();
            }
            // The bar's hover; the pane sees nothing of the pointer there.
            let in_bar = self.in_bar();
            let hover = if in_bar { TabHover::from_hit(self.strip_hit()) } else { TabHover::default() };
            self.set_tab_hover(hover);
            // A resize cursor over a divider's hit zone.
            let icon = cursor_icon(self.divider_under().map(|d| d.dir));
            if let Some(run) = self.run.as_mut() {
                run.set_cursor_icon(icon, self.bench);
            }
            let zone = self.scrollbar_zone();
            self.set_scrollbar_hover(zone);
            if in_bar {
                return;
            }
        }
        if !self.mouse.selecting {
            // Motion with no button goes to the pane under the pointer, if
            // it reports it (mode 1003, checked without the lock).
            let motion = self
                .pointer_pane()
                .and_then(|id| self.run.as_ref()?.tabs[self.run.as_ref()?.active].get(id))
                .is_some_and(|p| p.mouse_mode == MouseMode::Motion);
            let m = &self.mouse;
            if m.reported != 0 || (motion && !self.modifiers.shift_key()) {
                self.report_mouse(held_button(m.reported), Action::Motion, 1);
            }
            return;
        }
        let Some(run) = self.run.as_ref() else { return };
        let pane = run.pane_or_focused(self.mouse.pane);
        let (row, col, side) = cell_at(run, pane, pos);
        if pane.session.term.lock().extend_selection(clamp_row(pane, row), col, side) {
            run.window.request_redraw();
        }
    }

    /// While a selection is dragged above or below the view of its pane,
    /// scrolls one step (more the farther the pointer is) every
    /// `AUTOSCROLL_EVERY` and extends the selection to the row that came in.
    /// Returns when the next step is due, if a drag is scrolling.
    fn autoscroll(&mut self) -> Option<Instant> {
        let run = self.run.as_ref().filter(|_| self.mouse.selecting)?;
        let pane = run.pane_or_focused(self.mouse.pane);
        let (row, col, side) = cell_at(run, pane, self.mouse.pos);
        let rows = pane.rows as isize;
        let distance = if row < 0 { -row } else { (row - rows + 1).max(0) };
        if distance == 0 {
            self.mouse.next_autoscroll = None;
            return None;
        }
        let now = Instant::now();
        let due = *self.mouse.next_autoscroll.get_or_insert(now);
        if now >= due {
            let lines = distance.min(8) * if row < 0 { 1 } else { -1 };
            let mut term = pane.session.term.lock();
            if term.is_alt_screen() {
                return None;
            }
            term.scroll_display(lines);
            term.extend_selection(clamp_row(pane, row), col, side);
            drop(term);
            run.window.request_redraw();
            self.mouse.next_autoscroll = Some(now + AUTOSCROLL_EVERY);
        }
        Some(self.mouse.next_autoscroll.unwrap_or(now + AUTOSCROLL_EVERY))
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        // Over the bar the wheel scrolls the strip (nothing when it fits).
        // Its gaps and drag area are non-client, so the last client position
        // may be stale: ask where the cursor is.
        let over_bar = self.run.as_ref().is_some_and(|r| chrome::cursor_in_bar(r.hwnd, &r.chrome.layout.get()));
        if self.mouse.tab_drag.is_some() || (!self.mouse.dragging() && over_bar) {
            self.scroll_strip(delta);
            return;
        }
        // The pane under the pointer, focused or not; none over a divider.
        let Some(id) = self.pointer_pane() else { return };
        let Some(run) = self.run.as_ref() else { return };
        let pane = run.pane_or_focused(Some(id));
        self.mouse.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * LINES_PER_NOTCH,
            MouseScrollDelta::PixelDelta(p) => p.y / run.gpu.cell_metrics().height as f64,
        };
        // With a mouse mode on (and no Shift) each notch is a wheel button
        // press for the application.
        let report = !self.modifiers.shift_key() && pane.session.term.lock().modes().mouse != MouseMode::Off;
        if report {
            let notches = (self.mouse.wheel / LINES_PER_NOTCH).trunc();
            self.mouse.wheel -= notches * LINES_PER_NOTCH;
            let button = if notches > 0.0 { Button::WheelUp } else { Button::WheelDown };
            if notches == 0.0 || self.report_mouse(Some(button), Action::Press, notches.abs() as usize) {
                return;
            }
            // The mode went off meanwhile: scroll locally.
            self.mouse.wheel += notches * LINES_PER_NOTCH;
        }
        let lines = self.mouse.wheel.trunc();
        self.mouse.wheel -= lines;
        let lines = lines as isize;
        if lines == 0 {
            return;
        }
        let Some(run) = self.run.as_ref() else { return };
        let session = &run.pane_or_focused(Some(id)).session;
        let mut term = session.term.lock();
        if term.is_alt_screen() {
            // Alternate scroll: TUIs (less, vim) get arrow keys.
            let seq: &[u8] = match (lines > 0, term.modes().app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            drop(term);
            session.write(seq.repeat(lines.unsigned_abs()));
        } else {
            term.scroll_display(lines);
            drop(term);
            run.window.request_redraw();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.run.is_some() {
            return;
        }
        if let Err(e) = self.start(el) {
            self.error = Some(e);
            el.exit();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let occluded = self.run.as_ref().is_some_and(|r| r.visibility == Visibility::Occluded);
        if occluded
            && matches!(
                event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::CursorMoved { .. }
                    | WindowEvent::Focused(true)
            )
        {
            // Input means the user can see the window.
            self.reveal();
        }
        match event {
            // Every tab closes with the window.
            WindowEvent::CloseRequested => el.exit(),
            // Whatever asked for it (a wakeup, a focus change, a config
            // reload, the OS's `WM_PAINT`), a hidden window draws nothing.
            WindowEvent::RedrawRequested => {
                if self.run.as_ref().is_some_and(|r| r.visibility == Visibility::Visible) {
                    self.draw(el);
                }
            }
            WindowEvent::Resized(size) => self.on_resize(size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(run) = self.run.as_mut() {
                    run.scale = scale_factor;
                    self.relayout(true);
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::Focused(f) => {
                self.focused = f;
                if self.bench {
                    eprintln!("bench op=focus focused={f}");
                }
                if !f {
                    // The button release may never arrive.
                    self.mouse.end_pane_drag();
                    self.mouse.bar_press = None;
                    self.end_tab_drag(false);
                }
                if let Some(run) = self.run.as_ref() {
                    // The window's focus is the active tab's focused pane's.
                    let pane = run.pane();
                    pane.session.term.lock().mark_all_dirty();
                    report_focus(pane, f);
                    run.window.request_redraw();
                }
            }
            // Synthetic events (keys held while focus changes) are not typed.
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => self.on_key(&event),
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::MouseInput { state, button, .. } => self.on_mouse_button(state, button),
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(position),
            // Also when the pointer moves from a tab onto the drag area
            // (`HTCAPTION` is outside the client area for `TrackMouseEvent`).
            WindowEvent::CursorLeft { .. } => {
                self.set_tab_hover(TabHover::default());
                self.set_scrollbar_hover(None);
                // Not a resize cursor when it comes back over a pane.
                if self.mouse.divider.is_none()
                    && let Some(run) = self.run.as_mut()
                {
                    run.set_cursor_icon(CursorIcon::Default, self.bench);
                }
                // Onto a gap of the strip keeps frozen widths (the subclass
                // sees the pointer leave from there).
                if self.run.as_ref().is_some_and(|r| !chrome::cursor_in_strip(r.hwnd, &r.chrome.layout.get())) {
                    self.unfreeze_tabs();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.hidden_timers();
        self.run_bench_ops();
        if self.quit {
            el.exit();
            return;
        }
        let drag = self.autoscroll().or_else(|| self.strip_autoscroll());
        let deadline = [drag, self.hidden_deadline(), self.scrollbar_deadline()].into_iter().flatten().min();
        el.set_control_flow(deadline.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wakeup(id) => {
                let Some(run) = self.run.as_mut() else { return };
                // A closed pane's last wakeup, or a headless session's.
                let Some((t, p)) = run.find(id) else { return };
                if run.drawn(t) {
                    run.window.request_redraw();
                } else if run.tick_at.is_none() {
                    // While a tick is scheduled the flag stays set and
                    // `hidden_timers` picks this output up.
                    run.tick_at = Some(Instant::now() + TICK_EVERY);
                    self.background_tick(t, p);
                }
            }
            UserEvent::ChildExited(id, code) => {
                if code != 0 {
                    eprintln!("shell exited with code {code}");
                }
                self.close_pane(id);
            }
            UserEvent::ConfigChanged(Ok(cfg)) => self.apply_config(cfg),
            UserEvent::SystemTheme => {
                if self.bench {
                    eprintln!("bench op=system-theme light={}", system_theme::apps_use_light());
                }
                if self.cfg.theme == ThemeChoice::System {
                    self.apply_theme();
                }
            }
            UserEvent::Cloaked(c) => self.set_cloaked(c),
            UserEvent::StripLeft => self.unfreeze_tabs(),
            UserEvent::Chrome => {
                let Some(run) = self.run.as_ref() else { return };
                if self.bench {
                    let (h, p) = (run.chrome.hover.get(), run.chrome.pressed.get());
                    eprintln!("bench op=chrome hover={} pressed={}", ChromeButton::name(h), ChromeButton::name(p));
                }
                if run.visibility == Visibility::Visible {
                    run.window.request_redraw();
                }
            }
            // Keep the running config until the file is valid again.
            UserEvent::ConfigChanged(Err(e)) => {
                self.report_config(format!("config error (keeping the previous config): {e}"));
            }
        }
    }
}

/// Runs the app until the window or its last tab closes. Returns a startup
/// error message, if any.
pub fn run(start: Instant) -> Result<(), String> {
    let (cfg, cfg_err) = brizna_config::load();
    if let Some(e) = cfg_err {
        eprintln!("config error (using defaults): {e}");
    }
    let last_key = LastKeyMsg::default();
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .with_msg_hook(win32key::hook(last_key.clone()))
        .build()
        .map_err(|e| e.to_string())?;
    config_watch::spawn(event_loop.create_proxy());
    let mut app = App {
        theme: resolve_theme(cfg.theme),
        cfg,
        proxy: event_loop.create_proxy(),
        run: None,
        modifiers: ModifiersState::empty(),
        focused: true,
        start,
        bench: std::env::var_os("BRIZNA_BENCH").is_some(),
        shown: false,
        frames: 0,
        ticks: 0,
        next_pane: 0,
        key_buf: Vec::with_capacity(32),
        last_key,
        swallow: None,
        mouse: Mouse::default(),
        double_click: Duration::from_millis(unsafe { GetDoubleClickTime() } as u64),
        quit: false,
        error: None,
        config_report: String::new(),
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
