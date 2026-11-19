//! Window, event loop and wiring between input, session and renderer.

use crate::clipboard;
use crate::config_watch;
use crate::input::{Mods, encode_key, encode_paste, encode_win32, is_modifier};
use crate::mouse::{self, Action, Button};
use crate::session::Session;
use crate::snapshot;
use crate::win32key::{self, LastKeyMsg};
use brizna_config::{Config, GpuPreference as CfgGpu};
use brizna_render::{CellMetrics, D3D11Renderer, Frame, GpuPreference, RenderError, Renderer};
use brizna_term::{MouseMode, SelectionKind, Side};
use brizna_theme::{PHENOMENON, Theme};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::windows::EventLoopBuilderExtWindows;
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
}

struct Running {
    window: Window,
    hwnd: HWND,
    renderer: D3D11Renderer,
    session: Session,
    /// `mem-bench` only: sessions opened by `bench:tab-new` / `bench:split`
    /// titles and never drawn, so the tabs scenario can measure the non-UI
    /// cost of a tab before tabs exist. Real tabs and panes replace them.
    extra: Vec<Session>,
    frame: Frame,
    scale: f64,
    cols: usize,
    rows: usize,
}

/// Delay between auto-scroll steps while dragging a selection outside
/// the window.
const AUTOSCROLL_EVERY: Duration = Duration::from_millis(40);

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
    let m = run.renderer.cell_metrics();
    let [px, py] = run.frame.padding;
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

fn gpu_pref(g: CfgGpu) -> GpuPreference {
    match g {
        CfgGpu::LowPower => GpuPreference::LowPower,
        CfgGpu::HighPerformance => GpuPreference::HighPerformance,
        CfgGpu::System => GpuPreference::System,
    }
}

/// Grid size that fits in `size` (physical px) with padding `pad` on each side.
fn grid_size(size: PhysicalSize<u32>, m: CellMetrics, pad: f32) -> (usize, usize) {
    let cols = ((size.width as f32 - 2.0 * pad) / m.width as f32).floor().max(1.0) as usize;
    let rows = ((size.height as f32 - 2.0 * pad) / m.height as f32).floor().max(1.0) as usize;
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
            .with_visible(false)
            .with_theme(Some(winit::window::Theme::Dark));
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
        let scale = window.scale_factor();
        let size = window.inner_size();
        let px = self.font_px(scale);
        let line_height = self.cfg.font.line_height;
        let metrics = brizna_render::text::cell_metrics(px, line_height);
        let (cols, rows) = grid_size(size, metrics, self.padding_px(scale));

        // Device creation and the shell spawn are independent and each take
        // tens of ms: overlap them.
        let cfg = &self.cfg;
        let proxy = self.proxy.clone();
        let gpu = gpu_pref(cfg.gpu);
        let (renderer, session) = std::thread::scope(|s| {
            let shell = s.spawn(move || Session::spawn(cfg, cols, rows, proxy));
            let renderer = D3D11Renderer::new(hwnd, size.width, size.height, px, line_height, gpu);
            mark("renderer ready");
            let session = shell.join().expect("shell spawn thread panicked");
            mark("shell spawned");
            (renderer, session)
        });
        let renderer = renderer.map_err(|e| format!("Direct3D 11: {e}"))?;
        let session = session.map_err(|e| format!("start shell: {e}"))?;
        let pad = self.padding_px(scale);
        let frame = Frame { padding: [pad, pad], ..Default::default() };
        self.run = Some(Running { window, hwnd, renderer, session, extra: Vec::new(), frame, scale, cols, rows });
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
        let bench = self.bench;
        let (title, stats, clip) = {
            let mut term = run.session.term.lock();
            self.mouse.mode = term.modes().mouse;
            snapshot::update(&mut run.frame, &mut term, self.theme, self.cfg.cursor.shape, self.focused);
            term.clear_damage();
            let title = term.take_title();
            // A title arrives after all output before it has been parsed, so
            // `mem-bench` uses `bench:*` titles as sync points.
            let stats = (bench && title.as_deref().is_some_and(|t| t.starts_with("bench:")))
                .then(|| (term.cols(), term.scrollback_len(), term.scrollback_heap_bytes()));
            (title, stats, term.take_clipboard_write())
        };
        if let Some(text) = clip
            && let Err(e) = clipboard::set_text(run.hwnd, &text)
        {
            eprintln!("OSC 52: {e}");
        }
        if let Some(t) = title {
            if let Some((cols, lines, bytes)) = stats {
                eprintln!("bench title={t} cols={cols} scrollback_lines={lines} scrollback_heap_bytes={bytes}");
                bench_op(run, &self.cfg, &self.proxy, &t);
            }
            run.window.set_title(&t);
        }
        match run.renderer.render(&run.frame) {
            Ok(()) => {}
            Err(RenderError::DeviceLost) => {
                // Recreate the device; the next frame repaints everything.
                let size = run.window.inner_size();
                match D3D11Renderer::new(
                    run.hwnd,
                    size.width,
                    size.height,
                    self.cfg.font.size * run.scale as f32,
                    self.cfg.font.line_height,
                    gpu_pref(self.cfg.gpu),
                ) {
                    Ok(r) => {
                        run.renderer = r;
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

    fn on_resize(&mut self, size: PhysicalSize<u32>) {
        let Some(run) = self.run.as_mut() else { return };
        if size.width == 0 || size.height == 0 {
            // Minimized: give transient GPU memory back.
            run.renderer.trim();
            if self.bench {
                eprintln!("bench op=minimized");
            }
            return;
        }
        if let Err(e) = run.renderer.resize(size.width, size.height) {
            eprintln!("resize: {e}");
        }
        let pad = (self.cfg.window.padding as f64 * run.scale).round() as f32;
        let (cols, rows) = grid_size(size, run.renderer.cell_metrics(), pad);
        if (cols, rows) != (run.cols, run.rows) {
            run.cols = cols;
            run.rows = rows;
            run.session.resize(cols, rows);
        } else {
            run.session.term.lock().mark_all_dirty();
        }
        run.window.request_redraw();
    }

    /// Applies the font (if `font`) and padding at the current scale and
    /// fits the grid to the window again.
    fn relayout(&mut self, font: bool) {
        let Some(run) = self.run.as_mut() else { return };
        let pad = (self.cfg.window.padding as f64 * run.scale).round() as f32;
        run.frame.padding = [pad, pad];
        if font
            && let Err(e) = run.renderer.set_font(self.cfg.font.size * run.scale as f32, self.cfg.font.line_height)
        {
            eprintln!("set_font: {e}");
        }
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
        self.cfg = new;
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
    fn autoscroll(&mut self, el: &ActiveEventLoop) {
        let Some(run) = self.run.as_ref().filter(|_| self.mouse.selecting) else {
            el.set_control_flow(ControlFlow::Wait);
            return;
        };
        let (row, col, side) = cell_at(run, self.mouse.pos);
        let distance = if row < 0 { -row } else { (row - run.rows as isize + 1).max(0) };
        if distance == 0 {
            self.mouse.next_autoscroll = None;
            el.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        let due = *self.mouse.next_autoscroll.get_or_insert(now);
        if now >= due {
            let lines = distance.min(8) * if row < 0 { 1 } else { -1 };
            let mut term = run.session.term.lock();
            if term.is_alt_screen() {
                drop(term);
                el.set_control_flow(ControlFlow::Wait);
                return;
            }
            term.scroll_display(lines);
            term.extend_selection(clamp_row(run, row), col, side);
            drop(term);
            run.window.request_redraw();
            self.mouse.next_autoscroll = Some(now + AUTOSCROLL_EVERY);
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.mouse.next_autoscroll.unwrap_or(now + AUTOSCROLL_EVERY)));
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let Some(run) = self.run.as_ref() else { return };
        self.mouse.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * LINES_PER_NOTCH,
            MouseScrollDelta::PixelDelta(p) => p.y / run.renderer.cell_metrics().height as f64,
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
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => self.draw(el),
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
        self.autoscroll(el);
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wakeup => {
                if let Some(run) = self.run.as_ref() {
                    run.window.request_redraw();
                }
            }
            UserEvent::ChildExited(code) => {
                if code != 0 {
                    eprintln!("shell exited with code {code}");
                }
                el.exit();
            }
            UserEvent::ConfigChanged(Ok(cfg)) => self.apply_config(cfg),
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
        cfg,
        theme: &PHENOMENON,
        proxy: event_loop.create_proxy(),
        run: None,
        modifiers: ModifiersState::empty(),
        focused: true,
        start,
        bench: std::env::var_os("BRIZNA_BENCH").is_some(),
        shown: false,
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
