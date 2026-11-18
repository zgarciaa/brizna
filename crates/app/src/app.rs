//! Window, event loop and wiring between input, session and renderer.

use crate::input::{Mods, encode_key};
use crate::session::Session;
use crate::snapshot;
use brizna_config::{Config, GpuPreference as CfgGpu};
use brizna_render::{CellMetrics, D3D11Renderer, Frame, GpuPreference, RenderError, Renderer};
use brizna_theme::{PHENOMENON, Theme};
use std::sync::atomic::Ordering;
use std::time::Instant;
use windows::Win32::Foundation::HWND;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

#[derive(Debug)]
pub enum UserEvent {
    /// New PTY output was parsed; redraw.
    Wakeup,
    ChildExited(u32),
}

struct Running {
    window: Window,
    hwnd: HWND,
    renderer: D3D11Renderer,
    session: Session,
    frame: Frame,
    scale: f64,
    cols: usize,
    rows: usize,
}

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
    error: Option<String>,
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
        self.run = Some(Running { window, hwnd, renderer, session, frame, scale, cols, rows });
        self.draw(el);
        Ok(())
    }

    fn draw(&mut self, el: &ActiveEventLoop) {
        let Some(run) = self.run.as_mut() else { return };
        run.session.wakeup_pending.store(false, Ordering::Release);
        let bench = self.bench;
        let (title, stats) = {
            let mut term = run.session.term.lock();
            snapshot::update(&mut run.frame, &mut term, self.theme, self.cfg.cursor.shape, self.focused);
            term.clear_damage();
            let title = term.take_title();
            // A title arrives after all output before it has been parsed, so
            // `mem-bench` uses `bench:*` titles as sync points.
            let stats = (bench && title.as_deref().is_some_and(|t| t.starts_with("bench:")))
                .then(|| (term.cols(), term.scrollback_len(), term.scrollback_heap_bytes()));
            (title, stats)
        };
        if let Some(t) = title {
            if let Some((cols, lines, bytes)) = stats {
                eprintln!("bench title={t} cols={cols} scrollback_lines={lines} scrollback_heap_bytes={bytes}");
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

    fn on_key(&mut self, key: &Key, text: Option<&str>) {
        let Some(run) = self.run.as_mut() else { return };
        let mods = Mods::from(self.modifiers);
        // Local scrollback navigation.
        if mods.shift && !mods.ctrl {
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
        let app_cursor = {
            let mut term = run.session.term.lock();
            term.scroll_to_bottom();
            term.modes().app_cursor
        };
        self.key_buf.clear();
        encode_key(key, text, mods, app_cursor, &mut self.key_buf);
        if !self.key_buf.is_empty() {
            run.session.write(self.key_buf.clone());
            run.window.request_redraw();
        }
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let Some(run) = self.run.as_mut() else { return };
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => (y * 3.0).round() as isize,
            MouseScrollDelta::PixelDelta(p) => (p.y / run.renderer.cell_metrics().height as f64).round() as isize,
        };
        if lines == 0 {
            return;
        }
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
                let px = self.font_px(scale_factor);
                let pad = self.padding_px(scale_factor);
                let line_height = self.cfg.font.line_height;
                if let Some(run) = self.run.as_mut() {
                    run.scale = scale_factor;
                    run.frame.padding = [pad, pad];
                    if let Err(e) = run.renderer.set_font(px, line_height) {
                        eprintln!("set_font: {e}");
                    }
                    let size = run.window.inner_size();
                    self.on_resize(size);
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::Focused(f) => {
                self.focused = f;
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
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.on_key(&event.logical_key, event.text.as_deref());
            }
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            _ => {}
        }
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
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().map_err(|e| e.to_string())?;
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
        key_buf: Vec::with_capacity(16),
        error: None,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
