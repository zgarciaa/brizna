//! Window, event loop and wiring between input, session and renderer.

use crate::chrome::{self, Button as ChromeButton, ChromeLayout, ChromeState};
use crate::clipboard;
use crate::cloak;
use crate::config_watch;
use crate::input::{Mods, encode_key, encode_paste, encode_win32, is_modifier};
use crate::mouse::{self, Action, Button};
use crate::session::Session;
use crate::snapshot;
use crate::system_theme;
use crate::ui_sample;
use crate::win32key::{self, LastKeyMsg};
use brizna_config::{Config, GpuPreference as CfgGpu, ThemeChoice};
use brizna_render::{
    CellMetrics, D3D11Gpu, D3D11Surface, Frame, GpuPreference, Presented, Rect, RenderError, Renderer, Scene,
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
use winit::platform::windows::{Color, EventLoopBuilderExtWindows, WindowExtWindows};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

#[derive(Debug)]
pub enum UserEvent {
    /// New PTY output was parsed; redraw.
    Wakeup,
    ChildExited(u32),
    /// `config.toml` changed: the reparsed config, or why it is invalid.
    ConfigChanged(Result<Config, String>),
    /// The Windows app mode may have changed (`theme = "system"`).
    SystemTheme,
    /// The hovered or pressed caption button changed; redraw the bar.
    Chrome,
    /// The window was cloaked (`true`, e.g. moved to another virtual
    /// desktop) or uncloaked.
    Cloaked(bool),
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
    /// The terminal's title, drawn in the bar (reused across updates).
    title: String,
    /// `BRIZNA_BENCH` only: draw the UI sample (`bench:ui-sample`).
    ui_sample: bool,
    session: Session,
    /// `mem-bench` only: sessions opened by `bench:tab-new` / `bench:split`
    /// titles and never drawn, so the tabs scenario can measure the non-UI
    /// cost of a tab before tabs exist. Real tabs and panes replace them.
    extra: Vec<Session>,
    frame: Frame,
    scale: f64,
    cols: usize,
    rows: usize,
    visibility: Visibility,
    /// DWM cloaks the window (another virtual desktop); the last state the
    /// hook reported.
    cloaked: bool,
    /// A layout change (DPI, font or padding) that arrived while minimized,
    /// applied on restore; `true` if the font changed too.
    pending_layout: Option<bool>,
    /// Hidden window: when to clear `wakeup_pending` and tick again (see
    /// `background_tick`).
    tick_at: Option<Instant>,
    /// Occluded window: when to `probe` next.
    probe_at: Option<Instant>,
    /// `BRIZNA_BENCH` only: what happened while minimized.
    hidden: Option<HiddenStats>,
    /// `BRIZNA_BENCH` only: the restore, logged after its first frame.
    restored: Option<(Instant, HiddenStats)>,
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
/// A hidden window looks at its terminal at most this often under output.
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

/// What the UI takes from the terminal besides the cells: the title, an
/// OSC 52 clipboard write and, for `mem-bench`, the stats of a `bench:`
/// title. Taken on every frame and by the background tick of a hidden
/// window.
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

    fn apply(self, run: &mut Running, cfg: &Config, proxy: &EventLoopProxy<UserEvent>) {
        if let Some(text) = self.clip
            && let Err(e) = clipboard::set_text(run.hwnd, &text)
        {
            eprintln!("OSC 52: {e}");
        }
        if let Some(t) = self.title {
            if let Some((cols, lines, bytes)) = self.stats {
                eprintln!("bench title={t} cols={cols} scrollback_lines={lines} scrollback_heap_bytes={bytes}");
                bench_op(run, cfg, proxy, &t);
            }
            run.window.set_title(&t);
            run.title.clear();
            run.title.push_str(&t);
        }
    }
}

/// Size of the UI text (tab titles), logical px.
const UI_FONT_PX: f32 = 13.0;

/// Applies the configured padding (and the fonts, if `font`) at the
/// window's current scale.
fn apply_layout(run: &mut Running, cfg: &Config, font: bool) {
    let pad = (cfg.window.padding as f64 * run.scale).round() as f32;
    run.frame.padding = [pad, pad];
    let scale = run.scale as f32;
    if font && let Err(e) = run.gpu.set_font(cfg.font.size * scale, cfg.font.line_height, UI_FONT_PX * scale) {
        eprintln!("set_font: {e}");
    }
}

/// The pane's area: until splits, the client area below the title bar.
fn pane_rect(size: PhysicalSize<u32>, bar: f32) -> Rect {
    Rect::new(0.0, bar, size.width as f32, (size.height as f32 - bar).max(0.0))
}

/// The title bar for the client `size` at `scale`.
fn chrome_layout(hwnd: HWND, size: PhysicalSize<u32>, scale: f64) -> ChromeLayout {
    chrome::layout(size.width, scale, chrome::frame_px(hwnd))
}

/// `mem-bench` and `chrome-check` read the bar's geometry from this line.
fn log_layout(l: &ChromeLayout) {
    eprintln!("bench op=layout bar={} buttons={} button_w={} band={}", l.bar, l.buttons_x, l.button_w, l.band);
}

/// The window border takes the theme's `divider` (Windows 11).
fn set_border(window: &Window, t: &Theme) {
    let d = t.divider;
    window.set_border_color(Some(Color::from_rgb(d.r(), d.g(), d.b())));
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
    /// Cell of the last report, so motion is reported once per cell.
    report_cell: (usize, usize),
    /// Mouse mode seen last, so motion nothing reports skips the lock.
    mode: MouseMode,
    /// Scroll not applied yet, in lines (fractions from touchpads).
    wheel: f64,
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
    /// minimized).
    frames: u64,
    key_buf: Vec<u8>,
    /// Last key message seen by the message hook (`win32key`).
    last_key: LastKeyMsg,
    mouse: Mouse,
    double_click: Duration,
    error: Option<String>,
    /// Last config problem logged; one save brings several reloads, so the
    /// same message is not logged again.
    config_report: String,
}

/// View cell under `pos`: the row may be outside the view (negative or
/// past the last row) while dragging; the column is clamped.
fn cell_at(run: &Running, pos: PhysicalPosition<f64>) -> (isize, usize, Side) {
    let m = run.gpu.cell_metrics();
    let px = run.frame.rect.x + run.frame.padding[0];
    let py = run.frame.rect.y + run.frame.padding[1];
    let x = (pos.x - px as f64) / m.width as f64;
    let row = ((pos.y - py as f64) / m.height as f64).floor() as isize;
    let (col, side) = if x < 0.0 {
        (0, Side::Left)
    } else if x >= run.cols as f64 {
        (run.cols - 1, Side::Right)
    } else {
        let c = x.floor();
        (c as usize, if x - c < 0.5 { Side::Left } else { Side::Right })
    };
    (row, col, side)
}

fn clamp_row(run: &Running, row: isize) -> usize {
    row.clamp(0, run.rows as isize - 1) as usize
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

/// Grid size that fits in the pane `rect` (physical px) with padding `pad`
/// on each side.
fn grid_size(rect: Rect, m: CellMetrics, pad: f32) -> (usize, usize) {
    let cols = ((rect.w - 2.0 * pad) / m.width as f32).floor().max(1.0) as usize;
    let rows = ((rect.h - 2.0 * pad) / m.height as f32).floor().max(1.0) as usize;
    (cols, rows)
}

fn hwnd_of(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// `mem-bench` tabs scenario: `bench:tab-new` and `bench:split` open a
/// headless session at the window's grid size, `bench:close` drops the
/// newest one (never the driver's). Acked with `bench op=<op> panes=<n>`.
/// A `#<n>` suffix is ignored: ConPTY only forwards a title that changed,
/// so repeated operations need distinct titles. Dropping a `Session`
/// closes its pseudoconsole after unregistering the exit wait, so it never
/// sends `ChildExited`.
fn bench_op(run: &mut Running, cfg: &Config, proxy: &EventLoopProxy<UserEvent>, title: &str) {
    let op = title.strip_prefix("bench:").map(|t| t.split_once('#').map_or(t, |(op, _)| op));
    let op = match op {
        Some(op @ ("tab-new" | "split")) => {
            match Session::spawn(cfg, run.cols, run.rows, proxy.clone()) {
                Ok(s) => run.extra.push(s),
                Err(e) => eprintln!("bench {op}: start shell: {e}"),
            }
            op
        }
        Some(op @ "close") => {
            run.extra.pop();
            op
        }
        Some(op @ ("cloak" | "uncloak")) => {
            cloak::set_cloaked(run.hwnd, op == "cloak");
            op
        }
        Some(op @ "ui-sample") => {
            run.ui_sample = true;
            run.window.request_redraw();
            op
        }
        _ => return,
    };
    eprintln!("bench op={op} panes={}", 1 + run.extra.len());
}

impl App {
    fn font_px(&self, scale: f64) -> f32 {
        self.cfg.font.size * scale as f32
    }

    fn padding_px(&self, scale: f64) -> f32 {
        (self.cfg.window.padding as f64 * scale).round() as f32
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
        let layout = chrome_layout(hwnd, size, scale);
        chrome.layout.set(layout);
        let rect = pane_rect(size, layout.bar);
        let px = self.font_px(scale);
        let line_height = self.cfg.font.line_height;
        let metrics = brizna_render::text::cell_metrics(px, line_height);
        let (cols, rows) = grid_size(rect, metrics, self.padding_px(scale));

        // Device creation and the shell spawn are independent and each take
        // tens of ms: overlap them.
        let cfg = &self.cfg;
        let proxy = self.proxy.clone();
        let gpu = gpu_pref(cfg.gpu);
        let ui_px = UI_FONT_PX * scale as f32;
        let (renderer, session) = std::thread::scope(|s| {
            let shell = s.spawn(move || Session::spawn(cfg, cols, rows, proxy));
            let renderer = D3D11Gpu::new(gpu, px, line_height, ui_px)
                .and_then(|gpu| gpu.create_surface(hwnd, size.width, size.height).map(|surface| (gpu, surface)));
            mark("renderer ready");
            let session = shell.join().expect("shell spawn thread panicked");
            mark("shell spawned");
            (renderer, session)
        });
        let (gpu, surface) = renderer.map_err(|e| format!("Direct3D 11: {e}"))?;
        let session = session.map_err(|e| format!("start shell: {e}"))?;
        let pad = self.padding_px(scale);
        let frame = Frame { padding: [pad, pad], rect, ..Default::default() };
        if self.bench {
            log_layout(&layout);
        }
        self.run = Some(Running {
            window,
            hwnd,
            gpu,
            surface,
            scene: Scene::default(),
            chrome,
            title: String::from("brizna"),
            ui_sample: false,
            session,
            extra: Vec::new(),
            frame,
            scale,
            cols,
            rows,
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
        run.session.wakeup_pending.store(false, Ordering::Release);
        let outbox = {
            let mut term = run.session.term.lock();
            self.mouse.mode = term.modes().mouse;
            snapshot::update(&mut run.frame, &mut term, self.theme, self.cfg.cursor.shape, self.focused);
            term.clear_damage();
            Outbox::take(&mut term, self.bench)
        };
        outbox.apply(run, &self.cfg, &self.proxy);
        self.frames += 1;
        run.scene.reset(run.frame.default_bg, self.theme.text_contrast);
        let bar = chrome::Bar {
            title: &run.title,
            focused: self.focused,
            maximized: chrome::is_maximized(run.hwnd),
            hover: run.chrome.hover.get(),
            pressed: run.chrome.pressed.get(),
        };
        let um = run.gpu.ui_metrics();
        chrome::build(&mut run.scene, &run.chrome.layout.get(), self.theme, um, run.scale, &bar);
        if run.ui_sample {
            let (m, um) = (run.gpu.cell_metrics(), run.gpu.ui_metrics());
            ui_sample::build(&mut run.scene, &mut run.frame, self.theme, m, um, run.scale);
        }
        match run.gpu.render(&mut run.surface, &run.scene, std::iter::once(&run.frame)) {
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
                        run.session.term.lock().mark_all_dirty();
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

    /// A hidden window draws nothing, but the terminal's title (shown on the
    /// taskbar button and in Alt+Tab), OSC 52 writes and `bench:` ops must
    /// not wait for the restore. Takes them under a short lock, without a
    /// snapshot. `wakeup_pending` stays set, so the reader sends nothing
    /// more until `hidden_timers` clears it `TICK_EVERY` later: at most 4
    /// ticks a second under output, none when idle.
    fn background_tick(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        let outbox = Outbox::take(&mut run.session.term.lock(), self.bench);
        outbox.apply(run, &self.cfg, &self.proxy);
        if let Some(h) = run.hidden.as_mut() {
            h.ticks += 1;
        }
    }

    /// Ticks and probes of a hidden window that are due; returns the next
    /// deadline.
    fn hidden_timers(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let run = self.run.as_mut()?;
        if run.tick_at.is_some_and(|t| now >= t) {
            // Set: output was parsed since the flag was last cleared, maybe
            // after the last tick. Clear it first so later output wakes us.
            if run.session.wakeup_pending.swap(false, Ordering::AcqRel) {
                run.tick_at = Some(now + TICK_EVERY);
                self.background_tick();
            } else {
                run.tick_at = None;
            }
        }
        let run = self.run.as_mut()?;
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
        let run = self.run.as_ref()?;
        match (run.tick_at, run.probe_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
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
        // `Frame::resize(0, 0)` would keep the capacity. The next snapshot
        // refills every row (the restore marks everything dirty).
        run.frame.cells = Vec::new();
        (run.frame.cols, run.frame.rows) = (0, 0);
        run.session.term.lock().release_caches();
        // The pointer leave may never come for a button that minimized.
        run.chrome.clear();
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
        run.tick_at = None;
        run.probe_at = None;
        run.session.term.lock().mark_all_dirty();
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
        let layout = chrome_layout(run.hwnd, size, run.scale);
        if self.bench && layout != run.chrome.layout.get() {
            log_layout(&layout);
        }
        run.chrome.layout.set(layout);
        run.frame.rect = pane_rect(size, layout.bar);
        let pad = (self.cfg.window.padding as f64 * run.scale).round() as f32;
        let (cols, rows) = grid_size(run.frame.rect, run.gpu.cell_metrics(), pad);
        if (cols, rows) != (run.cols, run.rows) {
            run.cols = cols;
            run.rows = rows;
            run.session.resize(cols, rows);
        } else {
            run.session.term.lock().mark_all_dirty();
        }
        run.window.request_redraw();
        self.reveal();
    }

    /// Applies the font (if `font`) and padding at the current scale and
    /// fits the grid to the window again. While minimized (a 0×0 window)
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
            run.session.term.lock().set_scrollback_lines(self.cfg.scrollback.lines);
        }
        if font || padding {
            self.relayout(font);
        } else {
            // Cursor shape: the snapshot reads it from the config.
            run.session.term.lock().mark_all_dirty();
            run.window.request_redraw();
        }
    }

    /// Switches to the theme the config asks for now (for `system`, the
    /// current Windows app mode). The snapshot resolves colors per dirty
    /// row, so marking everything dirty recolors the screen; a minimized
    /// window only stores it, since the restore marks everything dirty.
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
        run.session.term.lock().mark_all_dirty();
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

    /// Copies the selection to the clipboard and clears it.
    fn copy_selection(&mut self) {
        let Some(run) = self.run.as_ref() else { return };
        let text = {
            let mut term = run.session.term.lock();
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
        let bracketed = {
            let mut term = run.session.term.lock();
            term.scroll_to_bottom();
            term.clear_selection();
            term.modes().bracketed_paste
        };
        let mut buf = Vec::with_capacity(text.len() + 12);
        encode_paste(&text, bracketed, &mut buf);
        run.session.write(buf);
        run.window.request_redraw();
    }

    fn on_key(&mut self, event: &KeyEvent) {
        let msg = self.last_key.take();
        let key = &event.logical_key;
        let pressed = event.state == ElementState::Pressed;
        let mods = Mods::from(self.modifiers);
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
                && (mods.shift || self.run.as_ref().is_some_and(|r| r.session.term.lock().has_selection()))
            {
                self.copy_selection();
                return;
            }
        }
        let Some(run) = self.run.as_mut() else { return };
        // Local scrollback navigation.
        if pressed && mods.shift && !mods.ctrl {
            let page = run.rows as isize - 1;
            let delta = match key {
                Key::Named(NamedKey::PageUp) => Some(page),
                Key::Named(NamedKey::PageDown) => Some(-page),
                _ => None,
            };
            if let Some(d) = delta {
                run.session.term.lock().scroll_display(d);
                run.window.request_redraw();
                return;
            }
        }
        self.key_buf.clear();
        {
            let mut term = run.session.term.lock();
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
            run.session.write(self.key_buf.clone());
            run.window.request_redraw();
        }
    }

    /// Sends `count` reports of `action` at the cell under the pointer if
    /// the application turned a mouse mode on. Returns false when none is
    /// on, so the event is handled locally.
    fn report_mouse(&mut self, button: Option<Button>, action: Action, count: usize) -> bool {
        let Some(run) = self.run.as_ref() else { return false };
        let (row, col, _) = cell_at(run, self.mouse.pos);
        let cell = (col, clamp_row(run, row));
        let mods = Mods::from(self.modifiers);
        let mut buf = Vec::new();
        {
            let mut term = run.session.term.lock();
            let modes = term.modes();
            let (mode, sgr) = (modes.mouse, modes.sgr_mouse);
            self.mouse.mode = mode;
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
                mouse::encode(button, action, mods, cell.0, cell.1, sgr, &mut buf);
            }
        }
        self.mouse.report_cell = cell;
        if !buf.is_empty() {
            run.session.write(buf);
        }
        true
    }

    fn on_mouse_button(&mut self, state: ElementState, button: MouseButton) {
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
                let (row, col, side) = cell_at(run, self.mouse.pos);
                let now = Instant::now();
                let m = &mut self.mouse;
                let repeat = m.last_click.is_some_and(|t| now - t <= self.double_click) && m.last_cell == (row, col);
                m.clicks = if repeat { m.clicks % 3 + 1 } else { 1 };
                m.last_click = Some(now);
                m.last_cell = (row, col);
                m.selecting = true;
                let row = clamp_row(run, row);
                let mut term = run.session.term.lock();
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
            (MouseButton::Right, ElementState::Pressed) => self.paste(),
            _ => {}
        }
    }

    fn on_cursor_moved(&mut self, pos: PhysicalPosition<f64>) {
        self.mouse.pos = pos;
        if !self.mouse.selecting {
            let m = &self.mouse;
            if m.reported != 0 || (m.mode == MouseMode::Motion && !self.modifiers.shift_key()) {
                self.report_mouse(held_button(m.reported), Action::Motion, 1);
            }
            return;
        }
        let Some(run) = self.run.as_ref() else { return };
        let (row, col, side) = cell_at(run, pos);
        if run.session.term.lock().extend_selection(clamp_row(run, row), col, side) {
            run.window.request_redraw();
        }
    }

    /// While a selection is dragged above or below the view, scrolls one
    /// step (more the farther the pointer is) every `AUTOSCROLL_EVERY` and
    /// extends the selection to the row that came in.
    /// Returns when the next step is due, if a drag is scrolling.
    fn autoscroll(&mut self) -> Option<Instant> {
        let run = self.run.as_ref().filter(|_| self.mouse.selecting)?;
        let (row, col, side) = cell_at(run, self.mouse.pos);
        let distance = if row < 0 { -row } else { (row - run.rows as isize + 1).max(0) };
        if distance == 0 {
            self.mouse.next_autoscroll = None;
            return None;
        }
        let now = Instant::now();
        let due = *self.mouse.next_autoscroll.get_or_insert(now);
        if now >= due {
            let lines = distance.min(8) * if row < 0 { 1 } else { -1 };
            let mut term = run.session.term.lock();
            if term.is_alt_screen() {
                return None;
            }
            term.scroll_display(lines);
            term.extend_selection(clamp_row(run, row), col, side);
            drop(term);
            run.window.request_redraw();
            self.mouse.next_autoscroll = Some(now + AUTOSCROLL_EVERY);
        }
        Some(self.mouse.next_autoscroll.unwrap_or(now + AUTOSCROLL_EVERY))
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let Some(run) = self.run.as_ref() else { return };
        self.mouse.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * LINES_PER_NOTCH,
            MouseScrollDelta::PixelDelta(p) => p.y / run.gpu.cell_metrics().height as f64,
        };
        // With a mouse mode on (and no Shift) each notch is a wheel button
        // press for the application.
        let report = !self.modifiers.shift_key() && run.session.term.lock().modes().mouse != MouseMode::Off;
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
        let Some(run) = self.run.as_mut() else { return };
        let mut term = run.session.term.lock();
        if term.is_alt_screen() {
            // Alternate scroll: TUIs (less, vim) get arrow keys.
            let seq: &[u8] = match (lines > 0, term.modes().app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            drop(term);
            run.session.write(seq.repeat(lines.unsigned_abs()));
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
                    self.mouse.selecting = false;
                    self.mouse.reported = 0;
                }
                if let Some(run) = self.run.as_ref() {
                    let focus_events = {
                        let mut term = run.session.term.lock();
                        term.mark_all_dirty();
                        term.modes().focus_events
                    };
                    if focus_events {
                        run.session.write(if f { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
                    }
                    run.window.request_redraw();
                }
            }
            // Synthetic events (keys held while focus changes) are not typed.
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => self.on_key(&event),
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::MouseInput { state, button, .. } => self.on_mouse_button(state, button),
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(position),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let deadline = match (self.autoscroll(), self.hidden_timers()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        el.set_control_flow(deadline.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wakeup => {
                let Some(run) = self.run.as_mut() else { return };
                if run.visibility == Visibility::Visible {
                    run.window.request_redraw();
                } else if run.tick_at.is_none() {
                    // While a tick is scheduled the flag stays set and
                    // `hidden_timers` picks this output up.
                    run.tick_at = Some(Instant::now() + TICK_EVERY);
                    self.background_tick();
                }
            }
            UserEvent::ChildExited(code) => {
                if code != 0 {
                    eprintln!("shell exited with code {code}");
                }
                el.exit();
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

/// Runs the app until the window closes or the shell exits. Returns a
/// startup error message, if any.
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
        key_buf: Vec::with_capacity(32),
        last_key,
        mouse: Mouse::default(),
        double_click: Duration::from_millis(unsafe { GetDoubleClickTime() } as u64),
        error: None,
        config_report: String::new(),
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
