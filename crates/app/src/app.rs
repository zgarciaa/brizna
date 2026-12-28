//! Windows, event loop and wiring between input, tabs, sessions and the
//! renderer.
//!
//! `App` holds what the process shares (the config, the theme, the `Gpu`,
//! pane ids) and one `WindowState` per window: its winit window, surface,
//! scene, font set, tabs, pointer and visibility. Window events find their
//! window by `WindowId`, user events by `PaneId` or HWND, all by linear
//! search.

use crate::blocks;
use crate::chrome::{self, Button as ChromeButton, ChromeLayout, ChromeState, TabHit, TabHover};
use crate::clipboard;
use crate::cloak;
use crate::config_watch;
use crate::dock;
use crate::editor::{self, Editor, Multiline};
use crate::highlight::Dialect;
use crate::history::{self, History};
use crate::input::{
    ALT_ENTER, ALT_V, Mods, Win32Key, encode_key, encode_paste, encode_win32, is_modifier, shift_enter_as_alt,
};
use crate::keymap::{Action as KeyAction, Keymap};
use crate::kitty;
use crate::links;
use crate::mouse::{self, Action, Button};
use crate::notices::{self, Mark};
use crate::palette::{self, Palette, PaletteAction};
use crate::panes::{self, Dir, Metrics, NodeIdx};
use crate::quick::{QuickSelect, Typed};
use crate::scrollbar::{self, ScrollInfo};
use crate::search::{self, SearchBar};
use crate::session::Session;
use crate::shell::{self, ShellKind, StartDir};
use crate::shells::{self, Shell};
use crate::suggest;
use crate::system_theme;
use crate::tabs::{self, Pane, PaneId, Tab};
use crate::ui_sample;
use crate::win32key::{self, LastKeyMsg};
use brizna_config::{Anchor, Config, GpuPreference as CfgGpu, NoticesConfig, ThemeChoice};
use brizna_render::{
    CellMetrics, D3D11Gpu, D3D11Surface, FontId, Frame, GpuPreference, Presented, Prim, Rect, RenderError, Renderer,
    Scene, UiMetrics,
};
use brizna_term::{BlockEvents, Cwd, CwdKind, MouseMode, Notices, SelectionKind, Side, Term};
use brizna_theme::{DARK, LIGHT, Theme};
use parking_lot::Mutex;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{FILETIME, HWND};
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, MAPVK_VK_TO_VSC, MapVirtualKeyW};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::windows::{Color, EventLoopBuilderExtWindows, IconExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{CursorIcon, Icon, Window, WindowId};

/// A window's HWND in a `UserEvent` (an `HWND` is not `Send`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinKey(pub isize);

impl WinKey {
    pub fn of(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }
}

#[derive(Debug)]
pub enum UserEvent {
    /// New PTY output was parsed in this pane.
    Wakeup(PaneId),
    /// This pane's shell exited with this code.
    ChildExited(PaneId, u32),
    /// `config.toml` changed: the reparsed config, or why it is invalid.
    ConfigChanged(Box<Result<Config, String>>),
    /// The Windows app mode may have changed (`theme = "system"`). Every
    /// window's subclass sends it; repeats cost nothing.
    SystemTheme,
    /// The hovered or pressed caption button of this window changed;
    /// redraw its bar.
    Chrome(WinKey),
    /// The pointer left this window's tab strip over the bar's non-client
    /// part (a gap or the drag area) while the tab widths are frozen.
    StripLeft(WinKey),
    /// A window of the process was cloaked (`true`, e.g. moved to another
    /// virtual desktop) or uncloaked.
    Cloaked(WinKey, bool),
}

/// `mem-bench` and `chrome-check` operations, from `bench:<op>[#<n>][ <args>]`
/// titles (`BRIZNA_BENCH` only). Queued while a frame or a tick takes a
/// pane's outbox and run after it, since they change the tab list. Ops
/// nobody answers are not parsed and get no ack; `mem-bench` reports them
/// as skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BenchOp {
    TabNew,
    Split,
    Close,
    TabNext,
    Maximize,
    TextSize,
    Stats,
    Cloak,
    Uncloak,
    UiSample,
    ScrollPage,
    ScrollEnd,
    WindowNew,
    WindowClose,
    Blocks,
    EditorType,
    EditorSubmit,
    EditorNewline,
    EditorSelect,
    EditorPreedit,
    PromptPrev,
    PromptNext,
    CopyLastCommand,
    CopyLastOutput,
    History,
    Search,
    SearchNext,
    SearchClose,
    Palette,
    PaletteClose,
    QuickSelect,
    QuickKey,
    QuickClose,
    Hover,
    Ping,
    Key,
    Atlas,
    Select,
    TabHover,
    Unfocus,
}

impl BenchOp {
    /// A `#<n>` suffix is ignored: ConPTY only forwards a title that
    /// changed, so repeated operations need distinct titles. Arguments
    /// follow a space.
    fn parse(title: &str) -> Option<Self> {
        let op = title.strip_prefix("bench:")?;
        let op = op.split(['#', ' ']).next().unwrap_or(op);
        Some(match op {
            "tab-new" => Self::TabNew,
            "split" => Self::Split,
            "close" => Self::Close,
            "tab-next" => Self::TabNext,
            "maximize" => Self::Maximize,
            "text-size" => Self::TextSize,
            "stats" => Self::Stats,
            "cloak" => Self::Cloak,
            "uncloak" => Self::Uncloak,
            "ui-sample" => Self::UiSample,
            "scroll-page" => Self::ScrollPage,
            "scroll-end" => Self::ScrollEnd,
            "window-new" => Self::WindowNew,
            "window-close" => Self::WindowClose,
            "blocks" => Self::Blocks,
            "editor-type" => Self::EditorType,
            "editor-submit" => Self::EditorSubmit,
            "editor-newline" => Self::EditorNewline,
            "editor-select" => Self::EditorSelect,
            "editor-preedit" => Self::EditorPreedit,
            "prompt-prev" => Self::PromptPrev,
            "prompt-next" => Self::PromptNext,
            "copy-last-command" => Self::CopyLastCommand,
            "copy-last-output" => Self::CopyLastOutput,
            "history" => Self::History,
            "search" => Self::Search,
            "search-next" => Self::SearchNext,
            "search-close" => Self::SearchClose,
            "palette" => Self::Palette,
            "palette-close" => Self::PaletteClose,
            "quick-select" => Self::QuickSelect,
            "quick-key" => Self::QuickKey,
            "quick-close" => Self::QuickClose,
            "hover" => Self::Hover,
            "ping" => Self::Ping,
            "key" => Self::Key,
            "atlas" => Self::Atlas,
            "select" => Self::Select,
            "tab-hover" => Self::TabHover,
            "unfocus" => Self::Unfocus,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::TabNew => "tab-new",
            Self::Split => "split",
            Self::Close => "close",
            Self::TabNext => "tab-next",
            Self::Maximize => "maximize",
            Self::TextSize => "text-size",
            Self::Stats => "stats",
            Self::Cloak => "cloak",
            Self::Uncloak => "uncloak",
            Self::UiSample => "ui-sample",
            Self::ScrollPage => "scroll-page",
            Self::ScrollEnd => "scroll-end",
            Self::WindowNew => "window-new",
            Self::WindowClose => "window-close",
            Self::Blocks => "blocks",
            Self::EditorType => "editor-type",
            Self::EditorSubmit => "editor-submit",
            Self::EditorNewline => "editor-newline",
            Self::EditorSelect => "editor-select",
            Self::EditorPreedit => "editor-preedit",
            Self::PromptPrev => "prompt-prev",
            Self::PromptNext => "prompt-next",
            Self::CopyLastCommand => "copy-last-command",
            Self::CopyLastOutput => "copy-last-output",
            Self::History => "history",
            Self::Search => "search",
            Self::SearchNext => "search-next",
            Self::SearchClose => "search-close",
            Self::Palette => "palette",
            Self::PaletteClose => "palette-close",
            Self::QuickSelect => "quick-select",
            Self::QuickKey => "quick-key",
            Self::QuickClose => "quick-close",
            Self::Hover => "hover",
            Self::Ping => "ping",
            Self::Key => "key",
            Self::Atlas => "atlas",
            Self::Select => "select",
            Self::TabHover => "tab-hover",
            Self::Unfocus => "unfocus",
        }
    }
}

/// A `bench:key` waiting for the frame that shows it.
#[derive(Clone, Copy, Debug)]
struct BenchKey {
    /// When the op typed it.
    at: Instant,
    /// The window's frame count then.
    frames: u64,
    /// Typed into the editor (shown by the next frame), or sent to the
    /// shell (shown once its echo moves the cursor).
    editor: bool,
    /// The focused pane's cursor when it was sent, and as the last frame
    /// drew it.
    cursor: Option<(usize, usize)>,
    drawn: Option<(usize, usize)>,
}

/// What a bench op opened, so `bench:close` closes the newest one: the tab
/// holding this pane, or this pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opened {
    Tab(PaneId),
    Pane(PaneId),
}

/// The bytes a key sends to the shell for `bench:key`: `c` (an ASCII
/// letter or digit) or, with `backspace`, Backspace; its press and release
/// in win32-input-mode, else what `encode_key` sends for it.
fn bench_key_bytes(c: char, backspace: bool, win32: bool, out: &mut Vec<u8>) {
    if !win32 {
        match backspace {
            true => out.push(0x7f),
            false => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
        return;
    }
    let (vk, uc) = if backspace { (0x08, 0x08) } else { (c.to_ascii_uppercase() as u16, c as u16) };
    let sc = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
    for down in [true, false] {
        encode_win32(Win32Key { vk, sc, uc: if down { uc } else { 0 }, down, cs: 0 }, out);
    }
}

/// `BRIZNA_BENCH` only: acks the pending `bench:key` once a presented
/// frame shows it: the next one for the editor; for the shell, the first
/// that drew the cursor moved by its echo. Acked with the time since the
/// key and the presents in between (0: the next frame showed it).
fn ack_bench_key(win: &mut WindowState) {
    let Some(k) = win.bench_key else { return };
    if !k.editor && k.drawn == k.cursor {
        return;
    }
    win.bench_key = None;
    eprintln!(
        "bench op=key window={} us={} presents={} editor={}",
        win.num,
        k.at.elapsed().as_micros(),
        win.frames - k.frames - 1,
        u8::from(k.editor)
    );
}

/// Everything one window owns.
struct WindowState {
    window: Window,
    id: WindowId,
    hwnd: HWND,
    /// The window's number in bench logs: 0 for the first, then in opening
    /// order.
    num: u32,
    surface: D3D11Surface,
    /// The font set for the window's scale, and its metrics.
    font: FontId,
    cell: CellMetrics,
    ui: UiMetrics,
    /// The text size of this window, logical px; `None` is the config's.
    text_size: Option<f32>,
    /// The size asked for and not applied yet, and by how many steps: the
    /// next frame applies them all at once (`apply_text_size`).
    text_next: Option<(f32, u32)>,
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
    /// `BRIZNA_BENCH` only: what bench ops opened in this window, newest
    /// last.
    bench_opened: Vec<Opened>,
    /// `BRIZNA_BENCH` only: ops waiting for the frame or tick to end, with
    /// when the reader parsed their title.
    bench_ops: Vec<(BenchOp, String, Option<Instant>)>,
    /// `BRIZNA_BENCH` only: the `bench:key` not shown yet.
    bench_key: Option<BenchKey>,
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
    modifiers: ModifiersState,
    focused: bool,
    /// Its taskbar button flashes, until it gets the focus.
    flashing: bool,
    /// The IME is allowed: the focused pane's editor is active.
    ime_allowed: bool,
    /// The editor caret the IME window was last placed at.
    ime_caret: Option<(usize, usize)>,
    mouse: Mouse,
    /// The link under the pointer while Ctrl is held (see `links.rs`).
    link: links::Hover,
    /// Shown, after its first present.
    shown: bool,
    /// Frames this window drew.
    frames: u64,
    /// The close button, Alt+F4 or its last tab closing: the window goes at
    /// the next `about_to_wait`, and handles nothing until then.
    closing: bool,
    /// The command palette, while it is open.
    palette: Option<Box<Palette>>,
    /// The palette or quick select took a press of this button: its release
    /// goes nowhere.
    palette_press: Option<MouseButton>,
    /// Quick select in the active tab's focused pane, from its key on.
    quick: Option<Box<QuickSelect>>,
    /// A tab's name being edited in place.
    rename: Option<Box<Rename>>,
    /// The tab under the pointer and when its tooltip shows.
    tip: Option<Tip>,
    /// Inner size in logical px when last not maximized: what
    /// `window.toml` keeps when the window closes.
    normal_size: LogicalSize<f64>,
    /// Inner size in physical px when last not minimized: the panes keep
    /// it while the window has none (0×0).
    last_size: PhysicalSize<u32>,
}

/// A tab's name being edited in place (a double click on it, or the
/// palette): Enter or a press elsewhere keeps it, Esc drops it.
struct Rename {
    tab: usize,
    editor: Editor,
    /// The first byte shown (`search::query_line`).
    scroll: usize,
}

/// The pointer rests on a tab: its whole title shows under it after
/// `chrome::TOOLTIP_DELAY`, if the tab cuts it.
#[derive(Clone, Copy, Debug)]
struct Tip {
    tab: usize,
    at: Instant,
    shown: bool,
}

impl WindowState {
    /// The active tab's focused pane: keys, the mouse and the clipboard go
    /// there.
    fn pane(&self) -> &Pane {
        self.tabs[self.active].focused()
    }

    /// Tab and pane index of pane `id`; `None` once it closed or if it is
    /// in another window.
    fn find(&self, id: PaneId) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find_map(|(t, tab)| tab.panes.iter().position(|p| p.id == id).map(|p| (t, p)))
    }

    /// Pane `p` of tab `t` is drawn: it has a place in the active tab of a
    /// visible window, and does not stand still under quick select.
    fn drawn(&self, t: usize, p: usize) -> bool {
        self.in_view(t, p) && !self.stands_still(self.tabs[t].panes[p].id)
    }

    /// Pane `p` of tab `t` is on screen, whether its frames follow its
    /// terminal or not.
    fn in_view(&self, t: usize, p: usize) -> bool {
        self.visible() && t == self.active && self.tabs[t].is_shown(self.tabs[t].panes[p].id)
    }

    /// Pane `id` keeps the frame quick select labelled.
    fn stands_still(&self, id: PaneId) -> bool {
        self.quick.as_ref().is_some_and(|q| q.is_open() && q.pane == id)
    }

    /// Closes quick select, if it is open or asked for: its pane follows its
    /// terminal again.
    fn close_quick(&mut self) {
        let Some(q) = self.quick.take() else { return };
        if let Some((t, p)) = self.find(q.pane) {
            self.tabs[t].panes[p].session.term.lock().mark_all_dirty();
        }
        self.redraw();
    }

    /// Pane `p` of tab `t` gave the notice `new`, or was looked at: its mark
    /// is kept while it is out of view (`in_view`, in a window with the focus),
    /// and the taskbar button flashes if the window does not have it. Returns
    /// whether the mark changed.
    fn notice(&mut self, t: usize, p: usize, new: Option<Mark>, bench: bool) -> bool {
        if new.is_some() && !self.focused && !self.flashing {
            self.flashing = true;
            notices::flash(self.hwnd);
        }
        let in_view = self.focused && self.in_view(t, p);
        let pane = &mut self.tabs[t].panes[p];
        let changed = notices::settle(&mut pane.mark, new, in_view);
        if bench && changed {
            eprintln!("bench op=mark tab={t} pane={} mark={}", pane.id.0, pane.mark.map_or("none", Mark::name));
        }
        changed
    }

    /// Some pane would not be drawn in a visible window: a hidden tab's or a
    /// covered one.
    fn has_undrawn(&self) -> bool {
        self.tabs.len() > 1 || self.tabs[self.active].covers()
    }

    fn visible(&self) -> bool {
        self.visibility == Visibility::Visible
    }

    /// The window's sessions.
    fn pane_count(&self) -> usize {
        self.tabs.iter().map(|t| t.panes.len()).sum()
    }

    /// The layout's sizes at the current font, padding and scale.
    fn metrics(&self, cfg: &Config) -> Metrics {
        let pad = (cfg.window.padding as f64 * self.scale).round() as f32;
        Metrics::new(self.cell.width as f32, self.cell.height as f32, pad, self.scale)
    }

    /// The size of the window's text, logical px.
    fn text_px(&self, cfg: &Config) -> f32 {
        self.text_size.unwrap_or(cfg.font.size)
    }

    /// Asks for text `by` steps larger, or for the configured size (`None`),
    /// at the next frame.
    fn step_text_size(&mut self, by: Option<f32>, cfg: &Config) {
        let (at, steps) = self.text_next.unwrap_or((self.text_px(cfg), 0));
        self.text_next = Some((next_text_size(at, by, cfg.font.size), steps + 1));
        self.redraw();
    }

    /// Applies the text size asked for since the last frame, if it is another
    /// one: the font set, then every tab's grids. The bar and the interface's
    /// text do not change.
    fn apply_text_size(&mut self, gpu: Option<&mut D3D11Gpu>, cfg: &Config, bench: bool) {
        let Some((size, steps)) = self.text_next.take() else { return };
        if size == self.text_px(cfg) {
            return;
        }
        let since = Instant::now();
        self.text_size = (size != cfg.font.size).then_some(size);
        self.apply_layout(gpu, cfg, true, false);
        // Hidden tabs too: their shells reflow now, not when shown.
        for t in 0..self.tabs.len() {
            self.lay_out_tab(t, cfg, bench);
        }
        self.mark_drawn_dirty();
        if bench {
            let p = self.pane();
            eprintln!(
                "bench op=text-size window={} size={size} steps={steps} cols={} rows={} cell={}x{} us={}",
                self.num,
                p.cols,
                p.rows,
                self.cell.width,
                self.cell.height,
                since.elapsed().as_micros()
            );
        }
    }

    /// The area below the title bar, which each tab's panes share. While
    /// minimized it is the one before: a pane whose shell ends then gives
    /// its space to the others, and grids of 1×1 would lose their scrollback.
    fn tab_area(&self) -> Rect {
        pane_rect(laid_out_size(self.window.inner_size(), self.last_size), self.chrome.layout.get().bar)
    }

    /// Lays tab `t` out again (see `Tab::lay_out`); with `bench` a change is
    /// logged as `bench op=panes`.
    fn lay_out_tab(&mut self, t: usize, cfg: &Config, bench: bool) -> bool {
        let (area, m) = (self.tab_area(), self.metrics(cfg));
        let changed = self.tabs[t].lay_out(area, &m, self.text_size.is_none());
        if changed && t == self.active {
            self.close_quick();
        }
        if bench && changed {
            log_panes(t, &self.tabs[t], &m);
        }
        changed
    }

    /// Gives tab `t`'s focused pane the whole tab, or every pane its place
    /// back; nothing in a tab with one pane. Returns whether it changed.
    fn set_maximized(&mut self, t: usize, on: bool, cfg: &Config, bench: bool) -> bool {
        let tab = &mut self.tabs[t];
        if tab.maximized == on || tab.panes.len() < 2 {
            return false;
        }
        tab.maximized = on;
        self.lay_out_tab(t, cfg, bench);
        for p in self.tabs[t].covered_mut() {
            p.release();
        }
        if t == self.active {
            // What the pointer held or hovered moved away.
            self.mouse.end_pane_drag();
            self.mouse.scrollbar_hover = None;
            let icon = cursor_icon(self.divider_under().map(|d| d.dir));
            self.set_cursor_icon(icon, bench);
            // A covered pane may have had a wakeup whose redraw will not
            // happen: the first tick picks it up.
            if on && self.tick_at.is_none() {
                self.tick_at = Some(Instant::now());
            }
            self.mark_drawn_dirty();
            self.redraw();
        }
        true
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

    /// The active tab's panes are drawn whole at the next frame, which ends
    /// quick select.
    fn mark_drawn_dirty(&mut self) {
        self.close_quick();
        for p in self.tabs[self.active].shown() {
            p.session.term.lock().mark_all_dirty();
        }
    }

    /// Redraws the window if it is visible.
    fn redraw(&self) {
        if self.visible() {
            self.window.request_redraw();
        }
    }

    /// Takes the font set for the window's text size and scale from `gpu`
    /// (and its metrics). The caller gives back the old one, if any.
    fn take_font(&mut self, gpu: &mut D3D11Gpu, cfg: &Config) -> Result<(), RenderError> {
        let s = self.scale as f32;
        self.font = gpu.font(self.text_px(cfg) * s, cfg.font.line_height, UI_FONT_PX * s)?;
        (self.cell, self.ui) = (gpu.cell_metrics(self.font), gpu.ui_metrics(self.font));
        Ok(())
    }

    /// Applies the configured padding to every pane and, if `font`, takes
    /// the font set for the current size and scale and gives the old one
    /// back.
    fn apply_layout(&mut self, gpu: Option<&mut D3D11Gpu>, cfg: &Config, font: bool, bench: bool) {
        let pad = (cfg.window.padding as f64 * self.scale).round() as f32;
        for p in self.tabs.iter_mut().flat_map(|t| t.panes.iter_mut()) {
            p.frame.padding = [pad, pad];
        }
        let Some(gpu) = gpu.filter(|_| font) else { return };
        // Before the new one is taken: with every set in use, the one this
        // window leaves is the one it gets.
        gpu.release_font(self.font);
        if let Err(e) = self.take_font(gpu, cfg) {
            eprintln!("font: {e}");
        }
        // The caret's cell is somewhere else now.
        self.ime_caret = None;
        if bench {
            eprintln!(
                "bench op=font window={} set={} cell={}x{} scale={}",
                self.num,
                self.font.index(),
                self.cell.width,
                self.cell.height,
                self.scale
            );
        }
    }

    /// The pointer is over the title bar (its client part: the tabs and
    /// the new-tab button).
    fn in_bar(&self) -> bool {
        self.mouse.pos.y < self.chrome.layout.get().bar as f64
    }

    fn strip_hit(&self) -> Option<TabHit> {
        chrome::tab_hit(&self.chrome.layout.get(), self.mouse.pos.x as f32, self.mouse.pos.y as f32)
    }

    /// The pane pointer input goes to: the one a held button went to, else
    /// the one under the pointer (none over the bar or a divider).
    fn pointer_pane(&self) -> Option<PaneId> {
        if self.mouse.pane.is_some() {
            return self.mouse.pane;
        }
        if self.in_bar() { None } else { self.pane_at(self.mouse.pos.x, self.mouse.pos.y) }
    }

    /// The divider whose hit zone is under the pointer, in the active tab.
    fn divider_under(&self) -> Option<panes::Divider> {
        if self.in_bar() {
            return None;
        }
        let (x, y) = (self.mouse.pos.x as f32, self.mouse.pos.y as f32);
        panes::divider_at(&self.tabs[self.active].dividers, x, y).copied()
    }

    /// The active tab's pane whose scrollbar hit zone is under the pointer;
    /// none over the bar or a divider's zone (dividers win).
    fn scrollbar_zone(&self) -> Option<PaneId> {
        if self.in_bar() || self.divider_under().is_some() {
            return None;
        }
        let (x, y) = (self.mouse.pos.x, self.mouse.pos.y);
        let pane = self.tabs[self.active].get(self.pane_at(x, y)?)?;
        scrollbar::in_zone(pane.frame.rect, self.scale, x as f32, y as f32).then_some(pane.id)
    }

    /// What a press at the pointer is on, if it is in a scrollbar's hit
    /// zone and that pane's thumb can show (hovering the zone shows it).
    fn scrollbar_hit(&self) -> Option<(PaneId, scrollbar::Hit)> {
        let id = self.scrollbar_zone()?;
        let p = self.tabs[self.active].get(id)?;
        if p.scroll.alt || p.scroll.len == 0 {
            return None;
        }
        let thumb = scrollbar::thumb(scrollbar::track(p.frame.rect, self.scale), p.rows, p.scroll, self.scale);
        Some((id, scrollbar::hit(thumb, self.mouse.pos.y as f32)))
    }
}

/// Only a `Visible` window draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    Visible,
    /// Resized to 0×0: frame, decode cache and the surface's GPU memory
    /// released.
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
    /// The window's `frames` at the minimize.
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
/// A search scans this long per tick, holding its terminal's lock.
const SEARCH_CHUNK: Duration = Duration::from_millis(2);
/// While a search scans, its progress is redrawn at most this often (each
/// present waits for the display, which would slow the scan down).
const SEARCH_REDRAW_EVERY: Duration = Duration::from_millis(100);

/// CPU time of the calling thread (kernel + user), in 100 ns units.
fn thread_cpu() -> u64 {
    let [mut c, mut e, mut k, mut u] = [FILETIME::default(); 4];
    let _ = unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
    let v = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    v(k) + v(u)
}

/// What the UI takes from a pane's terminal besides the cells: the title,
/// an OSC 52 clipboard write, what may give a notice and, for `mem-bench`,
/// the stats of a `bench:` title. Taken on every frame of a drawn pane and
/// by the background tick of an undrawn one.
struct Outbox {
    title: Option<String>,
    /// `BRIZNA_BENCH` only: when the reader parsed the title.
    title_at: Option<Instant>,
    stats: Option<(usize, usize, usize)>,
    clip: Option<String>,
    notices: Notices,
    /// The last part of a new working directory (the title until the shell
    /// sets one).
    cwd: Option<String>,
}

/// The last part of a cwd: `src` for `C:\src\` or `/home/me/src`; a root
/// stays whole.
fn cwd_name(cwd: &Cwd) -> String {
    let sep: &[char] = if cwd.kind() == CwdKind::Windows { &['\\', '/'] } else { &['/'] };
    let path = cwd.path();
    let trimmed = path.trim_end_matches(sep);
    match trimmed.rsplit(sep).next() {
        Some(last) if !last.is_empty() && !last.ends_with(':') => last.to_string(),
        _ => path.to_string(),
    }
}

impl Outbox {
    fn take(term: &mut Term, bench: bool, title_at: Option<&Mutex<Option<Instant>>>) -> Self {
        let title = term.take_title();
        let title_at = title_at.and_then(|at| at.lock().take());
        // A title arrives after all output before it has been parsed, so
        // `mem-bench` uses `bench:*` titles as sync points.
        let stats = (bench && title.as_deref().is_some_and(|t| t.starts_with("bench:")))
            .then(|| (term.cols(), term.scrollback_len(), term.scrollback_heap_bytes()));
        let cwd = term.take_block_event().contains(BlockEvents::CWD).then(|| term.cwd().map(cwd_name)).flatten();
        Self { title, title_at, stats, clip: term.take_clipboard_write(), notices: term.take_notices(), cwd }
    }

    /// Applies what came from pane `p` of tab `t` of `win`. Returns whether
    /// something the bar shows changed: a title other than a `bench:` one, or
    /// the pane's mark.
    fn apply(self, win: &mut WindowState, t: usize, p: usize, cfg: &NoticesConfig, bench: bool) -> bool {
        let marked = win.notice(t, p, notices::mark_of(self.notices, cfg), bench);
        if let Some(text) = self.clip
            && let Err(e) = clipboard::set_text(win.hwnd, &text)
        {
            eprintln!("OSC 52: {e}");
        }
        let mut changed = false;
        if let Some(name) = self.cwd {
            let tab = &mut win.tabs[t];
            let focused = tab.focus == tab.panes[p].id;
            let pane = &mut tab.panes[p];
            pane.cwd_name = name;
            // Shown only while the shell sets no title.
            if pane.title.is_empty() {
                changed = true;
                if focused && t == win.active && self.title.is_none() {
                    win.window.set_title(tab.title());
                }
            }
        }
        let Some(title) = self.title else { return changed || marked };
        if let Some((cols, lines, bytes)) = self.stats {
            eprintln!("bench title={title} cols={cols} scrollback_lines={lines} scrollback_heap_bytes={bytes}");
            if let Some(op) = BenchOp::parse(&title) {
                let args = title.split_once(' ').map_or("", |(_, a)| a);
                win.bench_ops.push((op, args.to_string(), self.title_at));
            }
        }
        let tab = &mut win.tabs[t];
        let focused = tab.focus == tab.panes[p].id;
        let pane = &mut tab.panes[p];
        pane.title.clear();
        pane.title.push_str(&title);
        // The taskbar and Alt+Tab show the active tab.
        if focused && t == win.active {
            win.window.set_title(tab.title());
        }
        self.stats.is_none() || marked
    }
}

/// Size of the UI text (tab titles), logical px.
const UI_FONT_PX: f32 = 13.0;

/// The window size to lay panes out for: `now`, or `last` while minimized.
fn laid_out_size(now: PhysicalSize<u32>, last: PhysicalSize<u32>) -> PhysicalSize<u32> {
    if now.width == 0 || now.height == 0 { last } else { now }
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
    let _ =
        write!(e, "bench op=panes tab={t} focus={} cell={}x{} pad={} panes=", tab.focus.0, m.cell_w, m.cell_h, m.pad);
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
        Some(r) => {
            eprintln!("bench op=scrollbar tab={t} pane={id} offset={o} len={l} thumb={},{},{},{}", r.x, r.y, r.w, r.h)
        }
        None => eprintln!("bench op=scrollbar tab={t} pane={id} offset={o} len={l} thumb=none"),
    }
}

/// The window border takes the theme's `divider` (Windows 11).
fn set_border(window: &Window, t: &Theme) {
    let d = t.divider;
    window.set_border_color(Some(Color::from_rgb(d.r(), d.g(), d.b())));
}

/// The exe's icon (resource 1, embedded by `build.rs`) at the small and
/// large sizes for `scale`: Windows then picks the hand-drawn image for
/// the taskbar and Alt+Tab instead of scaling another one.
fn set_icons(window: &Window, scale: f64) {
    let at = |px: f64| {
        let s = (px * scale).round() as u32;
        Icon::from_resource(1, Some(PhysicalSize::new(s, s))).ok()
    };
    window.set_window_icon(at(16.0));
    window.set_taskbar_icon(at(32.0));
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
    /// The same with Ctrl, in notches: the text size's.
    size_wheel: f64,
    /// A press on the tab strip that acts on its release over the same
    /// element: a ✕ or the new-tab button (left), a tab (middle).
    bar_press: Option<(MouseButton, TabHit)>,
    /// A left press on a tab, held: a drag to reorder it once active.
    tab_drag: Option<TabDrag>,
    /// The last left press on a tab, for a double click (a rename).
    last_tab_press: Option<(usize, Instant)>,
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

/// The text size after a step of `by` px from `at`, within the config's
/// limits; `None` is the configured one.
fn next_text_size(at: f32, by: Option<f32>, configured: f32) -> f32 {
    by.map_or(configured, |by| (at + by).clamp(brizna_config::FONT_SIZE.0, brizna_config::FONT_SIZE.1))
}

/// Lines one wheel notch scrolls locally; a report is one notch.
const LINES_PER_NOTCH: f64 = 3.0;

/// Adds a wheel event's `notches` to `left` and takes the whole ones out. A
/// turn the other way starts from zero.
fn take_notches(left: &mut f64, notches: f64) -> f64 {
    if *left * notches < 0.0 {
        *left = 0.0;
    }
    *left += notches;
    let whole = left.trunc();
    *left -= whole;
    whole
}

pub struct App {
    cfg: Config,
    /// The app's keys: the defaults with the config's `[keys]` over them,
    /// built when the config loads.
    keymap: Keymap,
    /// The size new windows open with: the last closed window's, kept in
    /// `window.toml` (`None`: the config's, and always under `BRIZNA_BENCH`).
    window_state: Option<brizna_config::WindowState>,
    theme: &'static Theme,
    proxy: EventLoopProxy<UserEvent>,
    /// Shared by every window; created with the first one.
    gpu: Option<D3D11Gpu>,
    /// The device being created for the first window, until it opens.
    gpu_init: Option<GpuInit>,
    /// In opening order.
    windows: Vec<WindowState>,
    start: Instant,
    bench: bool,
    /// Frames rendered so far, all windows (`mem-bench` checks none are
    /// drawn while hidden).
    frames: u64,
    /// Background ticks so far (`bench:stats`).
    ticks: u64,
    /// `BRIZNA_BENCH` only: the longest frame since the last `bench:stats`,
    /// in µs: the panes' rows, the scene and the draw calls, up to the
    /// present (which waits for vsync).
    frame_max_us: u64,
    /// The next `PaneId`.
    next_pane: u32,
    /// The next `WindowState::num`.
    next_window: u32,
    key_buf: Vec<u8>,
    /// Last key message seen by the message hook (`win32key`).
    last_key: LastKeyMsg,
    /// The physical key of the last keymap match: its release is not sent
    /// to the shell (in win32-input-mode it would reach the tab or window
    /// the key switched to).
    swallow: Option<PhysicalKey>,
    /// The key that chose in quick select or closed it, until its release: its
    /// repeats go nowhere either.
    quick_held: Option<PhysicalKey>,
    double_click: Duration,
    /// Windows to open at the next `about_to_wait`, which has the event
    /// loop: `true` for `bench:window-new`.
    open_requests: Vec<(bool, Option<StartDir>)>,
    /// Where the first window starts, from `--cwd`.
    first_dir: Option<StartDir>,
    /// `BRIZNA_BENCH` only: the windows `bench:window-new` opened, newest
    /// last.
    bench_windows: Vec<WindowId>,
    /// The device is gone and could not be recreated: exit.
    quit: bool,
    error: Option<String>,
    /// Last config problem logged; one save brings several reloads, so the
    /// same message is not logged again.
    config_report: String,
    /// Commands submitted in the editors, shared by every pane; loaded on
    /// the first Up.
    history: History,
    /// The palette's theme for this run, over the config's until the
    /// config's theme changes.
    theme_override: Option<ThemeChoice>,
}

/// How a multi-line buffer reaches the shell of `kind` in its current modes.
fn multiline(term: &Term, kind: ShellKind) -> Multiline {
    let m = term.modes();
    if m.bracketed_paste {
        Multiline::Bracketed
    } else if kind == ShellKind::PowerShell && m.win32_input {
        Multiline::ShiftEnter
    } else {
        Multiline::Joined
    }
}

/// Hands `pane`'s line over to the shell if the shell's own already has text
/// (`dock::shell_has_line`): the buffer, typed after it, goes after it.
fn yield_line(pane: &mut Pane, enabled: bool) {
    if !pane.dock.ahead {
        return;
    }
    let (mode, prompt) = {
        let term = pane.session.term.lock();
        if !dock::shell_has_line(&pane.dock, &term, enabled) {
            return;
        }
        (multiline(&term, pane.session.kind), term.prompt_count())
    };
    hand_over(pane, mode, prompt);
}

/// The editor's buffer goes to the shell without Enter, and the editor steps
/// aside until the next prompt.
fn hand_over(pane: &mut Pane, mode: Multiline, prompt: u64) {
    let mut buf = Vec::new();
    editor::handover_bytes(pane.editor.text(), mode, &mut buf);
    pane.editor.reset();
    pane.walk = None;
    pane.dock.preedit.clear();
    pane.dock.parked = Some(prompt);
    pane.dock.handover = true;
    pane.dock.ahead = false;
    if !buf.is_empty() {
        pane.session.write(buf);
    }
}

/// The focused pane of window `w`, if its editor is active: how a
/// multi-line buffer reaches its shell, the prompt it is at, and whether
/// the grid has a selection. A free function so the caller can borrow the
/// app's other fields (the history) at the same time.
fn editor_target(windows: &mut [WindowState], enabled: bool, w: usize) -> Option<(&mut Pane, Multiline, u64)> {
    let win = &mut windows[w];
    let t = win.active;
    let pane = win.tabs[t].focused_mut();
    let enabled = enabled != pane.editor_flip;
    yield_line(pane, enabled);
    let (mode, prompt) = {
        let term = pane.session.term.lock();
        dock::active_prompt(&term, enabled, pane.dock.parked)?;
        (multiline(&term, pane.session.kind), term.prompt_count())
    };
    Some((pane, mode, prompt))
}

/// View cell of `pane` under `pos`: the row may be outside the view
/// (negative or past the last row) while dragging; the column is clamped.
fn cell_at(win: &WindowState, pane: &Pane, pos: PhysicalPosition<f64>) -> (isize, usize, Side) {
    let m = win.cell;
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

/// The grid row of `pane` at view row `row`, if it is one (not past the
/// grid nor in the editor dock).
fn grid_row(pane: &Pane, row: isize) -> Option<usize> {
    usize::try_from(row).ok().filter(|&r| r < pane.rows && pane.dock.top().is_none_or(|d| r < d))
}

/// The pane and view cell whose link to look up: the cell under the
/// pointer while Ctrl is held over a pane's grid (no button dragging, no
/// palette), or the bench's forced cell in the focused pane.
fn link_target(win: &WindowState) -> Option<(PaneId, usize, usize)> {
    if let Some((row, col)) = win.link.forced {
        return Some((win.pane().id, row, col));
    }
    if !win.modifiers.control_key() || win.mouse.dragging() || win.palette.is_some() || win.in_bar() {
        return None;
    }
    let pane = win.tabs[win.active].get(win.pointer_pane()?)?;
    let (row, col, _) = cell_at(win, pane, win.mouse.pos);
    Some((pane.id, grid_row(pane, row)?, col))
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

/// The first window's device, created on a thread started with the
/// process: device creation takes most of the startup and needs no
/// window, so it overlaps the event loop, the window and its chrome.
struct GpuInit(std::thread::JoinHandle<CreatedGpu>);

/// A device created on the `gpu-init` thread.
struct CreatedGpu(Result<D3D11Gpu, RenderError>);

// SAFETY: the device is created with `D3D11_CREATE_DEVICE_SINGLETHREADED`,
// which only requires that no two threads use it at once. The `gpu-init`
// thread hands it over as it ends and keeps nothing of it; the rest
// (glyph cache, fonts, a fallback with no DirectWrite yet) is plain data.
unsafe impl Send for CreatedGpu {}

impl GpuInit {
    fn spawn(pref: GpuPreference) -> Option<Self> {
        std::thread::Builder::new()
            .name("gpu-init".into())
            .spawn(move || CreatedGpu(D3D11Gpu::new(pref)))
            .ok()
            .map(Self)
    }

    /// The device from `init`, or one created here if its thread did not
    /// start.
    fn join(init: Option<Self>, pref: GpuPreference) -> Result<D3D11Gpu, RenderError> {
        match init.map(|i| i.0.join()) {
            Some(Ok(created)) => created.0,
            _ => D3D11Gpu::new(pref),
        }
    }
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

    /// Where a new tab, split or window opened from window `w` with `shell`
    /// (`None`: the config's) starts: its focused pane's cwd, if the shell
    /// there reported one (a Windows path that still exists, or a WSL path
    /// that `shell` has too).
    fn start_dir(&self, w: usize, shell: Option<&Shell>) -> Option<StartDir> {
        let pane = self.windows.get(w)?.pane();
        let (kind, path) = {
            let term = pane.session.term.lock();
            let cwd = term.cwd()?;
            (cwd.kind(), cwd.path().to_string())
        };
        match kind {
            CwdKind::Windows => {
                let p = std::path::PathBuf::from(path);
                p.is_dir().then_some(StartDir::Windows(p))
            }
            CwdKind::Posix => {
                shells::shares_folder(&self.cfg, pane.shell.as_deref(), shell, &path).then_some(StartDir::Posix(path))
            }
        }
    }

    /// Every session the process runs.
    fn pane_count(&self) -> usize {
        self.windows.iter().map(WindowState::pane_count).sum()
    }

    fn window_index(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.id == id)
    }

    fn window_of_hwnd(&self, key: WinKey) -> Option<usize> {
        self.windows.iter().position(|w| WinKey::of(w.hwnd) == key && !w.closing)
    }

    /// Window, tab and pane index of pane `id`.
    fn find_pane(&self, id: PaneId) -> Option<(usize, usize, usize)> {
        self.windows.iter().enumerate().find_map(|(w, win)| win.find(id).map(|(t, p)| (w, t, p)))
    }

    /// Opens a window of the configured size at the system's default
    /// position (`CW_USEDEFAULT`, which cascades) with one tab, draws its
    /// first frame and shows it. The first window also takes the `Gpu`
    /// started in `run`, overlapped with its shell's spawn. Returns its
    /// index.
    fn open_window(&mut self, el: &ActiveEventLoop, start: Option<StartDir>) -> Result<usize, String> {
        let first = self.windows.is_empty();
        let (bench, t0) = (self.bench && first, self.start);
        let mark = |what: &str| {
            if bench {
                eprintln!("startup {what}: {} ms", t0.elapsed().as_millis());
            }
        };
        let (open_size, maximized) = self.initial_size(el);
        let attrs = Window::default_attributes()
            .with_title("brizna")
            .with_inner_size(open_size)
            .with_min_inner_size(MIN_SIZE)
            .with_visible(false)
            .with_theme(Some(winit_theme(self.theme)));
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
        // Maximized only now: maximizing before the subclass would leave a
        // restore size a caption taller than the one saved.
        if maximized {
            window.set_maximized(true);
        }
        // Once per process, for every window.
        cloak::watch(self.proxy.clone());
        let cloaked = cloak::is_cloaked(hwnd);
        mark("chrome installed");
        let scale = window.scale_factor();
        set_icons(&window, scale);
        let size = window.inner_size();
        let layout = chrome::layout(size.width, scale, chrome::frame_px(hwnd), 1, None);
        chrome.layout.set(layout);
        let rect = pane_rect(size, layout.bar);
        let px = self.font_px(scale);
        let line_height = self.cfg.font.line_height;
        let ui_px = UI_FONT_PX * scale as f32;
        let metrics = brizna_render::text::cell_metrics(px, line_height);
        let pad = self.padding_px(scale);
        let m = Metrics::new(metrics.width as f32, metrics.height as f32, pad, scale);
        let (cols, rows) = panes::grid(rect, &m);

        let id = self.new_pane_id();
        let cfg = &self.cfg;
        let proxy = self.proxy.clone();
        let (surface, session) = if let Some(gpu) = self.gpu.as_ref() {
            (
                gpu.create_surface(hwnd, size.width, size.height),
                Session::spawn(cfg, None, cols, rows, id, proxy, start.as_ref()),
            )
        } else {
            // The device has been under way since `run`; the shell spawn
            // also takes tens of ms: overlap them.
            let pref = gpu_pref(cfg.gpu);
            let init = self.gpu_init.take();
            let (renderer, session) = std::thread::scope(|s| {
                let shell = s.spawn(move || Session::spawn(cfg, None, cols, rows, id, proxy, start.as_ref()));
                let renderer = GpuInit::join(init, pref)
                    .and_then(|gpu| gpu.create_surface(hwnd, size.width, size.height).map(|surface| (gpu, surface)));
                mark("renderer ready");
                let session = shell.join().expect("shell spawn thread panicked");
                mark("shell spawned");
                (renderer, session)
            });
            match renderer {
                Ok((mut gpu, surface)) => {
                    gpu.set_fallback(&cfg.font.fallback);
                    gpu.set_color_emoji(cfg.font.color_emoji);
                    self.gpu = Some(gpu);
                    (Ok(surface), session)
                }
                Err(e) => (Err(e), session),
            }
        };
        let surface = surface.map_err(|e| format!("Direct3D 11: {e}"))?;
        let (session, program) = session.map_err(|e| format!("start shell: {e}"))?;
        let gpu = self.gpu.as_mut().ok_or("no GPU")?;
        let font = gpu.font(px, line_height, ui_px).map_err(|e| format!("font: {e}"))?;
        let (cell, ui) = (gpu.cell_metrics(font), gpu.ui_metrics(font));
        if self.bench {
            log_layout(&layout);
        }
        window.set_title(&program);
        let frame = Frame { padding: [pad, pad], rect, ..Default::default() };
        let pane = Pane::new(id, session, None, frame, (cols, rows), &m, program);
        let num = self.next_window;
        self.next_window += 1;
        self.windows.push(WindowState {
            id: window.id(),
            window,
            hwnd,
            num,
            surface,
            font,
            cell,
            ui,
            text_size: None,
            text_next: None,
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
            bench_key: None,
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
            modifiers: ModifiersState::empty(),
            focused: true,
            flashing: false,
            ime_allowed: false,
            ime_caret: None,
            mouse: Mouse::default(),
            link: links::Hover::default(),
            shown: false,
            frames: 0,
            closing: false,
            palette: None,
            palette_press: None,
            quick: None,
            rename: None,
            tip: None,
            normal_size: open_size,
            last_size: size,
        });
        let w = self.windows.len() - 1;
        self.draw(w);
        Ok(w)
    }

    /// The inner size (logical px) and maximized state a new window opens
    /// with: the saved state (`window_state`), kept within the primary
    /// monitor, else the config's size.
    fn initial_size(&self, el: &ActiveEventLoop) -> (LogicalSize<f64>, bool) {
        let Some(s) = self.window_state else {
            return (LogicalSize::new(self.cfg.window.width as f64, self.cfg.window.height as f64), false);
        };
        let max = el
            .primary_monitor()
            .map(|m| m.size().to_logical::<f64>(m.scale_factor()))
            .unwrap_or(LogicalSize::new(f64::MAX, f64::MAX));
        let w = (s.width as f64).min(max.width).max(MIN_SIZE.width);
        let h = (s.height as f64).min(max.height).max(MIN_SIZE.height);
        (LogicalSize::new(w, h), s.maximized)
    }

    /// Window `w`'s state for `window.toml`, saved as it closes.
    fn save_window_state(&mut self, w: usize) {
        if self.bench {
            return;
        }
        let win = &self.windows[w];
        let s = brizna_config::WindowState {
            width: win.normal_size.width as f32,
            height: win.normal_size.height as f32,
            maximized: chrome::is_maximized(win.hwnd),
        };
        self.window_state = Some(s);
        if let Err(e) = brizna_config::save_window_state(s) {
            eprintln!("window state: {e}");
        }
    }

    /// Opens the windows asked for since the last call (Ctrl+Shift+N,
    /// `bench:window-new`). A failure is logged and leaves the others.
    fn open_requested(&mut self, el: &ActiveEventLoop) {
        if self.open_requests.is_empty() {
            return;
        }
        for (bench, start) in std::mem::take(&mut self.open_requests) {
            let t0 = Instant::now();
            match self.open_window(el, start) {
                Ok(w) => {
                    let win = &self.windows[w];
                    if bench {
                        self.bench_windows.push(win.id);
                    }
                    if self.bench {
                        eprintln!(
                            "bench op=window-new window={} windows={} panes={} ms={} hwnd={}",
                            win.num,
                            self.windows.len(),
                            self.pane_count(),
                            t0.elapsed().as_millis(),
                            WinKey::of(win.hwnd).0
                        );
                    }
                }
                Err(e) => {
                    eprintln!("new window: {e}");
                    if self.bench {
                        eprintln!(
                            "bench op=window-new windows={} panes={} failed",
                            self.windows.len(),
                            self.pane_count()
                        );
                    }
                }
            }
        }
    }

    /// Drops window `w`: its sessions, surface, font set and window. The
    /// last one ends the process; with no window visible left, the shared
    /// GPU state goes too.
    fn remove_window(&mut self, w: usize) {
        self.save_window_state(w);
        let t0 = Instant::now();
        let win = self.windows.remove(w);
        self.bench_windows.retain(|&id| id != win.id);
        let num = win.num;
        let WindowState { window, surface, font, tabs, .. } = win;
        // Closes the pseudoconsoles; the panes' threads exit on their own.
        drop(tabs);
        // The swapchain before its window.
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.drop_surface(surface);
        }
        drop(window);
        let ms = t0.elapsed().as_millis();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.release_font(font);
            if !self.windows.is_empty() && !self.windows.iter().any(WindowState::visible) {
                gpu.trim();
            }
        }
        if self.bench {
            eprintln!(
                "bench op=window-close window={num} windows={} panes={} ms={ms}",
                self.windows.len(),
                self.pane_count()
            );
        }
    }

    /// A frame of window `w`: its work (the panes' rows, the scene, the
    /// draw calls), then the present, which waits for the display and so
    /// stays out of the frame's span.
    fn draw(&mut self, w: usize) {
        #[cfg(feature = "alloc-count")]
        let start = crate::alloc_count::frame_start();
        let since = self.bench.then(Instant::now);
        let drawn = {
            brizna_trace::span!("frame");
            self.windows[w].apply_text_size(self.gpu.as_mut(), &self.cfg, self.bench);
            self.build_frame(w);
            self.draw_scene(w)
        };
        if let Some(since) = since {
            self.frame_max_us = self.frame_max_us.max(since.elapsed().as_micros() as u64);
        }
        if let Some(drawn) = drawn {
            self.present_frame(w, drawn);
        }
        brizna_trace::frame_mark!();
        #[cfg(feature = "alloc-count")]
        crate::alloc_count::frame_end(start);
    }

    /// Copies window `w`'s panes out of their terminals and builds its
    /// scene.
    fn build_frame(&mut self, w: usize) {
        if self.gpu.is_none() {
            return;
        }
        let win = &mut self.windows[w];
        let t = win.active;
        let now = Instant::now();
        // The focused pane's editor caret, for the IME.
        let mut ime_caret = None;
        // The link under the pointer, looked up under each pane's lock.
        let link_at = link_target(win);
        let mut link_pane = None;
        for p in 0..win.tabs[t].panes.len() {
            if !win.tabs[t].is_shown(win.tabs[t].panes[p].id) || win.stands_still(win.tabs[t].panes[p].id) {
                continue;
            }
            let tab = &mut win.tabs[t];
            let focused = tab.focus == tab.panes[p].id;
            let pane = &mut tab.panes[p];
            pane.session.wakeup_pending.store(false, Ordering::Release);
            // Before the suggestion and the dock: both follow the editor.
            yield_line(pane, self.cfg.editor.enabled != pane.editor_flip);
            // The suggestion is looked up again only after an edit (the
            // first one loads the history), before the terminal's lock.
            let ecfg = &self.cfg.editor;
            let suggestion = ecfg.suggestions.then(|| {
                pane.suggest.refresh(&pane.editor, &mut self.history);
                let walking = history::walk_showing(&pane.walk, &pane.editor);
                pane.suggest.tail(&pane.editor, !pane.dock.preedit.is_empty(), walking, &self.history)
            });
            let extras = dock::Extras {
                highlight: ecfg.highlight.then(|| Dialect::of(pane.session.kind)),
                suggestion: suggestion.flatten(),
            };
            let outbox = {
                let mut term = {
                    brizna_trace::span!("term lock wait");
                    pane.session.term.lock()
                };
                // Under the lock only, so it never overlaps the reader's
                // parse.
                brizna_trace::span!("pane rows");
                pane.mouse_mode = term.modes().mouse;
                let scroll =
                    ScrollInfo { offset: term.display_offset(), len: term.scroll_range(), alt: term.is_alt_screen() };
                // Whatever moved the view, the thumb shows for a while.
                if scroll.offset != pane.scroll.offset {
                    pane.scroll_until = Some(now + scrollbar::SHOW_FOR);
                }
                pane.scroll = scroll;
                let cursor = self.cfg.cursor.shape;
                let enabled = self.cfg.editor.enabled != pane.editor_flip;
                let bottom = self.cfg.editor.anchor == Anchor::Bottom;
                let padding = self.cfg.blocks.padding.min(1);
                dock::anchor(&pane.dock, &pane.editor, extras, enabled, bottom, padding, &mut term, self.theme);
                // The visible block cards; a pinned header that comes, goes
                // or changes gives the top row back to the terminal first.
                pane.view = blocks::collect(&term, pane.block_sel, &mut pane.cards);
                let sticky = pane.view.sticky.then(|| pane.cards[0]);
                if sticky.map(|c| c.first) != pane.sticky {
                    pane.sticky = sticky.map(|c| c.first);
                    term.mark_all_dirty();
                }
                let (dock, editor, frame) = (&mut pane.dock, &pane.editor, &mut pane.frame);
                let shown = dock::update(
                    dock,
                    editor,
                    extras,
                    enabled,
                    frame,
                    &mut term,
                    self.theme,
                    cursor,
                    win.focused && focused,
                );
                if let Some(card) = sticky.filter(|_| pane.dock.top().is_none_or(|d| d > 0)) {
                    blocks::write_sticky(&mut pane.frame, &mut term, &card, self.theme);
                    // The cursor never shows over the pinned header.
                    if !shown && pane.frame.cursor.is_some_and(|c| c.row == 0) {
                        pane.frame.cursor = None;
                    }
                }
                if focused && shown {
                    ime_caret = pane.dock.caret;
                }
                if let Some(bar) = pane.search.as_deref_mut() {
                    bar.status = term.search_status().unwrap_or_default();
                    bar.busy = term.search_pending();
                }
                if let Some((_, row, col)) = link_at.filter(|&(id, ..)| id == pane.id)
                    && term.link_at(row, col, &mut win.link.hit)
                {
                    link_pane = Some(pane.id);
                }
                if let Some(q) = win.quick.as_deref_mut().filter(|q| q.pane == pane.id) {
                    let since = self.bench.then(Instant::now);
                    let open = q.freeze(&mut term, &mut pane.frame, &pane.dock, pane.sticky, self.theme);
                    if let Some(since) = since {
                        eprintln!(
                            "bench op=quick-select pane={} labels={} heap={} scan_us={} open_us={}",
                            pane.id.0,
                            q.len(),
                            q.heap_bytes(),
                            since.elapsed().as_micros(),
                            q.since.elapsed().as_micros()
                        );
                    }
                    if !open {
                        win.quick = None;
                    }
                }
                term.clear_damage();
                if focused && let Some(k) = win.bench_key.as_mut() {
                    k.drawn = term.cursor();
                }
                Outbox::take(&mut term, self.bench, pane.session.title_at.as_deref())
            };
            outbox.apply(win, t, p, &self.cfg.notices, self.bench);
        }
        // Quick select's letters are keys, not text to compose.
        if win.quick.is_some() {
            ime_caret = None;
        }
        // The IME composes only into the editor; the window it opens
        // follows the caret.
        if win.ime_allowed != ime_caret.is_some() {
            win.ime_allowed = ime_caret.is_some();
            win.window.set_ime_allowed(win.ime_allowed);
        }
        if ime_caret.is_some() && ime_caret != win.ime_caret {
            let pane = win.pane();
            if let Some((row, col)) = ime_caret {
                let (cw, ch) = (win.cell.width as f64, win.cell.height as f64);
                let x = (pane.frame.rect.x + pane.frame.padding[0]) as f64 + col as f64 * cw;
                let y = (pane.frame.rect.y + pane.frame.padding[1]) as f64 + row as f64 * ch;
                win.window.set_ime_cursor_area(PhysicalPosition::new(x, y), PhysicalSize::new(cw, ch));
            }
        }
        win.ime_caret = ime_caret;
        win.link.pane = link_pane;
        if link_pane.is_none() {
            win.link.hit.clear();
        }
        // A hand over a link; back from it once it is gone.
        let icon = if win.link.active() {
            CursorIcon::Pointer
        } else if win.cursor == CursorIcon::Pointer {
            cursor_icon(win.divider_under().map(|d| d.dir))
        } else {
            win.cursor
        };
        win.set_cursor_icon(icon, self.bench);
        self.frames += 1;
        win.frames += 1;
        brizna_trace::span!("scene");
        let theme = self.theme;
        win.scene.reset(win.pane().frame.default_bg, theme.text_contrast, win.font);
        let layout = win.chrome.layout.get();
        let pointer_x = win.mouse.pos.x as f32;
        let bar = chrome::Bar {
            focused: win.focused,
            maximized: chrome::is_maximized(win.hwnd),
            hover: win.chrome.hover.get(),
            pressed: win.chrome.pressed.get(),
            active: win.active,
            tab_hover: win.tab_hover,
            drag: win.mouse.tab_drag.filter(|d| d.active).map(|d| (d.index, layout.drag_x(pointer_x, d.grab_dx))),
            renaming: win.rename.as_ref().map(|r| r.tab),
        };
        chrome::build(&mut win.scene, &layout, theme, win.ui, win.scale, &bar, win.tabs.iter().map(Tab::label));
        if let Some(r) = win.rename.as_deref_mut() {
            let (field, x, y) = chrome::rename_field(&layout, win.ui, win.scale, r.tab);
            let room = ((field.x + field.w - x) / win.ui.advance.max(1) as f32).floor().max(1.0) as usize;
            let f = search::Field {
                x,
                y,
                room: room.saturating_sub(1).max(1),
                bg: theme.block_header,
                placeholder: "Tab name",
                placeholder_color: theme.block_meta,
                focused: win.focused,
            };
            win.scene.over.push(Prim::Clip(Some(layout.strip())));
            search::query_line(&mut win.scene, &r.editor, &mut r.scroll, &f, theme, win.ui, win.scale);
            win.scene.over.push(Prim::Clip(None));
        }
        // Block cards, under the panes (which draw nothing over their
        // default background) and under the dock bands.
        let tab = &win.tabs[t];
        for p in tab.shown() {
            blocks::build(&mut win.scene, &p.cards, p.view, &p.frame, p.dock.top(), theme, win.cell, win.ui, win.scale);
        }
        // Each editor dock's band reaches its pane's edges (under the pane,
        // which draws nothing over its default background), with a line on
        // top.
        for p in tab.shown() {
            if let Some(top) = p.dock.top() {
                let f = &p.frame;
                let y = (f.rect.y + f.padding[1] + top as f32 * win.cell.height as f32).round();
                let h = win.scale.round().max(1.0) as f32;
                let band = Rect::new(f.rect.x, y, f.rect.w, (f.rect.y + f.rect.h - y).max(0.0));
                win.scene.under.push(Prim::Rect { rect: band, color: theme.block_header.0 });
                win.scene
                    .over
                    .push(Prim::Rect { rect: Rect::new(f.rect.x, y - h, f.rect.w, h), color: theme.divider.0 });
            }
        }
        // The hovered link's underline, under the dims.
        if let Some(p) = win.link.pane.and_then(|id| tab.get(id)) {
            links::underline(&mut win.scene, &win.link.hit.spans, &p.frame, win.cell, theme.accent.0);
        }
        if let Some(q) = win.quick.as_deref()
            && let Some(p) = tab.get(q.pane)
        {
            q.underline(&mut win.scene, p, win.cell, theme);
        }
        // The splits: dividers (the dragged one in the accent) and a dim
        // over every pane but the focused one; with the palette open, over
        // every pane (once).
        for d in &tab.dividers {
            let color = if win.mouse.divider == Some(d.node) { theme.accent } else { theme.divider };
            win.scene.over.push(Prim::Rect { rect: d.rect, color: color.0 });
        }
        let palette_open = win.palette.is_some();
        for p in tab.shown().filter(|p| palette_open || p.id != tab.focus) {
            win.scene.over.push(Prim::Rect { rect: p.frame.rect, color: theme.pane_dim.0 });
        }
        // Scrollbar thumbs, over the dims.
        let radius = scrollbar::radius(win.scale);
        for p in win.tabs[t].shown_mut() {
            let shown = scrollbar::shown(p.scroll, p.scroll_until, now, win.mouse.on_scrollbar(p.id));
            let thumb =
                shown.then(|| scrollbar::thumb(scrollbar::track(p.frame.rect, win.scale), p.rows, p.scroll, win.scale));
            if let Some(rect) = thumb {
                let fill = theme.scrollbar.0;
                win.scene.over.push(Prim::Rounded { rect, radius, fill, border: 0, border_width: 0.0 });
            }
            if self.bench && thumb != p.thumb {
                log_thumb(t, p.id, p.scroll, thumb);
            }
            p.thumb = thumb;
        }
        // Search bars, over everything in their panes.
        let focus = win.tabs[t].focus;
        for p in win.tabs[t].shown_mut() {
            if let Some(bar) = p.search.as_deref_mut() {
                let focused = win.focused && p.id == focus && !palette_open;
                search::build(&mut win.scene, bar, p.frame.rect, theme, win.ui, win.scale, focused);
            }
        }
        // A tab's tooltip, over the panes.
        if let Some(tip) = win.tip.filter(|t| t.shown && win.rename.is_none() && !palette_open)
            && let Some(tab) = win.tabs.get(tip.tab)
            && chrome::title_cut(&layout, win.ui, win.scale, tip.tab, tab.label())
        {
            chrome::tooltip(&mut win.scene, &layout, theme, win.ui, win.scale, tip.tab, tab.title());
        }
        // The palette, over everything.
        if let Some(p) = win.palette.as_deref_mut() {
            let size = win.window.inner_size();
            let area = Rect::new(0.0, 0.0, size.width as f32, size.height as f32);
            palette::build(&mut win.scene, p, area, theme, win.ui, win.scale, win.focused, &self.keymap);
        }
        if win.ui_sample {
            let (m, um) = (win.cell, win.ui);
            let frame = &mut win.tabs[t].focused_mut().frame;
            ui_sample::build(&mut win.scene, frame, theme, m, um, win.scale);
        }
    }

    /// Draws window `w`'s scene into its back buffer; `None` without a GPU.
    fn draw_scene(&mut self, w: usize) -> Option<Result<(), RenderError>> {
        let gpu = self.gpu.as_mut()?;
        let win = &mut self.windows[w];
        let frames = win.tabs[win.active].shown().map(|p| &p.frame);
        Some(gpu.draw(&mut win.surface, &win.scene, frames))
    }

    /// Presents what `draw_scene` drew in window `w`, or handles its error.
    fn present_frame(&mut self, w: usize, drawn: Result<(), RenderError>) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let win = &mut self.windows[w];
        let mut lost = false;
        match drawn.and_then(|()| gpu.present(&mut win.surface)) {
            Ok(Presented::Shown) => {
                ack_bench_key(win);
                if let Some((at, h)) = win.restored.take() {
                    eprintln!(
                        "bench op=restored window={} frame_ms={} hidden_ms={} frames_hidden={} ticks={} ui_cpu_ms={}",
                        win.num,
                        at.elapsed().as_millis(),
                        at.duration_since(h.since).as_millis(),
                        win.frames - 1 - h.frames,
                        h.ticks,
                        (thread_cpu() - h.cpu) / 10_000,
                    );
                }
            }
            // The window is still hidden before its first frame; that is
            // not occlusion.
            Ok(Presented::Occluded) if win.shown => {
                win.visibility = Visibility::Occluded;
                // Wakeups that came before this frame cleared the flag are
                // picked up by the first tick.
                win.tick_at = Some(Instant::now());
                win.probe_at = Some(Instant::now() + PROBE_EVERY);
                if self.bench {
                    eprintln!("bench op=occluded window={}", win.num);
                }
            }
            Ok(Presented::Occluded) => {}
            Err(RenderError::DeviceLost) => lost = true,
            Err(e) => eprintln!("render error: {e}"),
        }
        if !win.shown {
            win.shown = true;
            win.window.set_visible(true);
            if self.bench && win.num == 0 {
                eprintln!("first_frame_ms={}", self.start.elapsed().as_millis());
            }
        }
        if lost {
            self.recover_device();
        }
    }

    /// The device was lost: a new `Gpu`, then each window's swapchain on it
    /// (each drops its old one first) and its font set again. The next
    /// frames repaint everything.
    fn recover_device(&mut self) {
        let recreated = D3D11Gpu::new(gpu_pref(self.cfg.gpu)).and_then(|mut gpu| {
            gpu.set_fallback(&self.cfg.font.fallback);
            gpu.set_color_emoji(self.cfg.font.color_emoji);
            for win in &mut self.windows {
                gpu.recreate_surface(&mut win.surface)?;
                win.take_font(&mut gpu, &self.cfg)?;
            }
            Ok(gpu)
        });
        match recreated {
            Ok(gpu) => {
                self.gpu = Some(gpu);
                for win in &mut self.windows {
                    win.mark_drawn_dirty();
                    win.redraw();
                }
                if self.bench {
                    eprintln!("bench op=device-lost windows={}", self.windows.len());
                }
            }
            Err(e) => {
                self.error = Some(format!("Direct3D 11 device lost: {e}"));
                self.quit = true;
            }
        }
    }

    /// An undrawn pane (hidden tab, hidden window or covered) draws nothing,
    /// but its title (the tab's title, and the taskbar's for the active
    /// tab), OSC 52 writes and `bench:` ops must not wait until it is
    /// shown. Takes them under a short lock, without a snapshot.
    /// `wakeup_pending` stays set, so the reader sends nothing more until
    /// `hidden_timers` clears it `TICK_EVERY` later: at most 4 ticks a
    /// second per pane under output, none when idle.
    fn background_tick(&mut self, w: usize, t: usize, p: usize) {
        let win = &mut self.windows[w];
        let session = &win.tabs[t].panes[p].session;
        let outbox = Outbox::take(&mut session.term.lock(), self.bench, session.title_at.as_deref());
        // A hidden tab's new title or mark shows in the bar.
        if outbox.apply(win, t, p, &self.cfg.notices, self.bench) {
            win.redraw();
        }
        if let Some(h) = win.hidden.as_mut() {
            h.ticks += 1;
        }
        self.ticks += 1;
    }

    /// Ticks and probes of undrawn panes and hidden windows that are due.
    fn hidden_timers(&mut self) {
        let now = Instant::now();
        for w in 0..self.windows.len() {
            if self.windows[w].tick_at.is_some_and(|t| now >= t) {
                // Set: output was parsed since the flag was last cleared,
                // maybe after the last tick. Clear it first so later output
                // wakes us.
                let mut any = false;
                for t in 0..self.windows[w].tabs.len() {
                    for p in 0..self.windows[w].tabs[t].panes.len() {
                        if self.windows[w].drawn(t, p) {
                            continue;
                        }
                        if self.windows[w].tabs[t].panes[p].session.wakeup_pending.swap(false, Ordering::AcqRel) {
                            any = true;
                            // Ticks change no tabs (bench ops wait), so the
                            // indices stay valid.
                            self.background_tick(w, t, p);
                        }
                    }
                }
                self.windows[w].tick_at = any.then(|| now + TICK_EVERY);
            }
            let Some(gpu) = self.gpu.as_mut() else { return };
            let win = &mut self.windows[w];
            if win.probe_at.is_some_and(|t| now >= t) {
                match gpu.probe(&mut win.surface) {
                    Ok(Presented::Occluded) => win.probe_at = Some(now + PROBE_EVERY),
                    Ok(Presented::Shown) => self.reveal(w),
                    // The redraw handles a lost device.
                    Err(e) => {
                        eprintln!("probe: {e}");
                        self.reveal(w);
                    }
                }
            }
        }
    }

    fn hidden_deadline(&self) -> Option<Instant> {
        self.windows.iter().flat_map(|w| [w.tick_at, w.probe_at]).flatten().min()
    }

    /// The thumbs' timeouts in each window's drawn tab: one that passed is
    /// cleared, and the frame that removes its thumb requested (unless
    /// something else keeps it). Returns the next one. A hidden window drops
    /// them: it repaints everything when shown.
    fn scrollbar_deadline(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let mut next = None::<Instant>;
        for win in &mut self.windows {
            let visible = win.visible();
            let mut redraw = false;
            let t = win.active;
            for p in win.tabs[t].shown_mut() {
                let Some(until) = p.scroll_until else { continue };
                if visible && now < until {
                    next = Some(next.map_or(until, |n| n.min(until)));
                    continue;
                }
                p.scroll_until = None;
                redraw |= visible
                    && p.thumb.is_some()
                    && !scrollbar::shown(p.scroll, None, now, win.mouse.on_scrollbar(p.id));
            }
            if redraw {
                win.window.request_redraw();
            }
        }
        next
    }

    /// Minimized: frees the window's frames, decode caches and surface. The
    /// shared GPU state goes only when no window is visible. Nothing draws
    /// until the next non-zero resize.
    fn minimize(&mut self, w: usize) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let win = &mut self.windows[w];
        if win.visibility == Visibility::Minimized {
            return;
        }
        win.close_quick();
        win.visibility = Visibility::Minimized;
        win.probe_at = None;
        // A wakeup whose redraw will not happen left the flag set: the
        // first tick clears it.
        win.tick_at = Some(Instant::now());
        // Hidden tabs and covered panes are released already.
        let t = win.active;
        for p in win.tabs[t].shown_mut() {
            p.release();
        }
        // The pointer leave may never come for a button that minimized.
        win.chrome.clear();
        win.tab_hover = TabHover::default();
        gpu.trim_surface(&mut win.surface);
        let (frames, num) = (win.frames, win.num);
        if self.bench {
            win.hidden = Some(HiddenStats { since: Instant::now(), frames, cpu: thread_cpu(), ticks: 0 });
        }
        let trim = !self.windows.iter().any(WindowState::visible);
        if trim {
            gpu.trim();
            // Loaded again on the next Up.
            self.history.unload();
        }
        if self.bench {
            eprintln!("bench op=minimized window={num} gpu_trim={}", u8::from(trim));
        }
    }

    /// Cloaked: stop drawing like `Occluded`, release nothing.
    fn enter_cloaked(&mut self, w: usize) {
        let win = &mut self.windows[w];
        win.visibility = Visibility::Cloaked;
        win.probe_at = None;
        // A wakeup whose redraw will not happen left the flag set.
        win.tick_at = Some(Instant::now());
        if self.bench {
            win.hidden = Some(HiddenStats { since: Instant::now(), frames: win.frames, cpu: thread_cpu(), ticks: 0 });
            eprintln!("bench op=cloaked window={}", win.num);
        }
    }

    /// The hook reported a cloaking change of window `w`.
    fn set_cloaked(&mut self, w: usize, cloaked: bool) {
        let win = &mut self.windows[w];
        win.cloaked = cloaked;
        match win.visibility {
            Visibility::Visible | Visibility::Occluded if cloaked => self.enter_cloaked(w),
            Visibility::Cloaked if !cloaked => {
                if self.bench
                    && let Some(h) = win.hidden.take()
                {
                    eprintln!(
                        "bench op=uncloaked window={} hidden_ms={} frames_hidden={} ticks={} ui_cpu_ms={}",
                        win.num,
                        h.since.elapsed().as_millis(),
                        win.frames - h.frames,
                        h.ticks,
                        (thread_cpu() - h.cpu) / 10_000,
                    );
                }
                self.reveal(w);
            }
            // A minimized window stays minimized; the restore looks at
            // `cloaked`.
            _ => {}
        }
    }

    /// Back to `Visible` from any hidden state: repaint everything. A
    /// cloaked window goes to `Cloaked` instead.
    fn reveal(&mut self, w: usize) {
        let win = &mut self.windows[w];
        if win.visibility == Visibility::Visible {
            return;
        }
        if win.cloaked {
            if win.visibility != Visibility::Cloaked {
                self.enter_cloaked(w);
            }
            return;
        }
        if self.bench && win.visibility == Visibility::Occluded {
            eprintln!("bench op=visible window={}", win.num);
        }
        win.visibility = Visibility::Visible;
        // Hidden tabs and covered panes keep their ticks.
        win.tick_at = win.has_undrawn().then(Instant::now);
        win.probe_at = None;
        win.mark_drawn_dirty();
        win.window.request_redraw();
    }

    fn on_resize(&mut self, w: usize, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            self.minimize(w);
            return;
        }
        let win = &mut self.windows[w];
        win.last_size = size;
        if !chrome::is_maximized(win.hwnd) {
            win.normal_size = size.to_logical(win.scale);
        }
        if win.visibility == Visibility::Minimized {
            if let Some(font) = win.pending_layout.take() {
                win.apply_layout(self.gpu.as_mut(), &self.cfg, font, self.bench);
            }
            if let Some(h) = win.hidden.take() {
                win.restored = Some((Instant::now(), h));
            }
        }
        if let Some(gpu) = self.gpu.as_mut()
            && let Err(e) = gpu.resize(&mut win.surface, size.width, size.height)
        {
            eprintln!("resize: {e}");
        }
        // Widths frozen by a ✕ do not outlive a resize.
        win.frozen_w = None;
        win.layout_chrome(size, self.bench, true);
        // Hidden tabs too: their shells reflow now, not when shown.
        for t in 0..win.tabs.len() {
            win.lay_out_tab(t, &self.cfg, self.bench);
        }
        win.mark_drawn_dirty();
        win.window.request_redraw();
        self.reveal(w);
    }

    /// Applies the font (if `font`) and padding at window `w`'s current
    /// scale and fits its grids to it again. While minimized (a 0×0 window)
    /// it only records the change for the restore.
    fn relayout(&mut self, w: usize, font: bool) {
        let win = &mut self.windows[w];
        if win.visibility == Visibility::Minimized {
            win.pending_layout = Some(win.pending_layout.unwrap_or(false) || font);
            return;
        }
        win.apply_layout(self.gpu.as_mut(), &self.cfg, font, self.bench);
        let size = win.window.inner_size();
        self.on_resize(w, size);
    }

    /// Applies a reloaded config to every window. Font, padding, cursor
    /// shape and scrollback size change live; the shell integration and the
    /// ConPTY apply to new panes; the GPU, the rest of the shell and the
    /// window size only apply on the next start, so they keep their running
    /// values (new windows and tabs take those too).
    fn apply_config(&mut self, mut new: Config) {
        brizna_trace::span!("config reload");
        let old = &self.cfg;
        let mut restart = Vec::new();
        if new.gpu != old.gpu {
            restart.push("gpu");
        }
        // `integration` and `conpty` apply to the panes opened from now on.
        let live = |s: &brizna_config::ShellConfig, from: &brizna_config::ShellConfig| brizna_config::ShellConfig {
            integration: from.integration,
            conpty: from.conpty,
            ..s.clone()
        };
        let shell_differs = live(&new.shell, &old.shell) != old.shell;
        if shell_differs {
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
        new.shell = live(&old.shell, &new.shell);
        (new.window.width, new.window.height) = (old.window.width, old.window.height);
        if new == *old {
            return;
        }
        let font = new.font != old.font;
        let size = new.font.size != old.font.size;
        let padding = new.window.padding != old.window.padding;
        let scrollback = new.scrollback.lines != old.scrollback.lines;
        let theme = new.theme != old.theme;
        if new.keys != old.keys {
            let (keymap, errors) = Keymap::new(&new.keys.0);
            for e in errors {
                eprintln!("{e}");
            }
            self.keymap = keymap;
            for win in &self.windows {
                if win.palette.is_some() {
                    win.window.request_redraw();
                }
            }
        }
        self.cfg = new;
        if size {
            // A size saved in the config wins over the windows' own.
            for win in &mut self.windows {
                (win.text_size, win.text_next) = (None, None);
            }
        }
        if theme {
            // A theme saved in the config wins over the palette's.
            self.theme_override = None;
            self.apply_theme();
        }
        if scrollback {
            for p in self.windows.iter().flat_map(|w| &w.tabs).flat_map(|t| &t.panes) {
                p.session.term.lock().set_scrollback_lines(self.cfg.scrollback.lines);
            }
        }
        if font && let Some(gpu) = self.gpu.as_mut() {
            // A new fallback list drops every cached glyph (the same list
            // is a no-op).
            gpu.set_fallback(&self.cfg.font.fallback);
            gpu.set_color_emoji(self.cfg.font.color_emoji);
            // Every set is replaced: all are given back before any new one
            // is taken, so the sets in use never pass the limit.
            for win in &self.windows {
                gpu.release_font(win.font);
            }
            for win in &mut self.windows {
                if let Err(e) = win.take_font(gpu, &self.cfg) {
                    eprintln!("font: {e}");
                }
            }
        }
        for w in 0..self.windows.len() {
            if font || padding {
                // The font sets are in place; the padding and the grids follow.
                self.relayout(w, false);
            } else {
                // Cursor shape: the snapshot reads it from the config.
                self.windows[w].mark_drawn_dirty();
                self.windows[w].redraw();
            }
        }
    }

    /// Switches every window to the theme the config asks for now (for
    /// `system`, the current Windows app mode). The snapshot resolves colors
    /// per dirty row, so marking the drawn panes dirty recolors the screen;
    /// hidden tabs and minimized windows are marked when shown. A no-op when
    /// the theme did not change.
    fn apply_theme(&mut self) {
        let theme = resolve_theme(self.theme_choice());
        // Compared by name: each use of a `const` may be a different address.
        if theme.name == self.theme.name {
            return;
        }
        self.theme = theme;
        if self.bench {
            eprintln!("bench op=theme name={}", theme.name);
        }
        for win in &mut self.windows {
            win.window.set_theme(Some(winit_theme(theme)));
            set_border(&win.window, theme);
            win.mark_drawn_dirty();
            win.window.request_redraw();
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

    /// Opens a tab in window `w` with a new `shell` (`None`: the config's)
    /// filling the tab area and makes it active. It starts in the shell's own
    /// folder if it has one, else in the focused pane's.
    fn open_tab(&mut self, w: usize, shell: Option<Rc<Shell>>) -> Option<PaneId> {
        let id = self.new_pane_id();
        let own = shell.as_ref().and_then(|s| s.cwd.clone()).map(StartDir::Windows);
        let start = own.or_else(|| self.start_dir(w, shell.as_deref()));
        let win = &self.windows[w];
        let (rect, m) = (win.tab_area(), win.metrics(&self.cfg));
        let (cols, rows) = panes::grid(rect, &m);
        let t0 = Instant::now();
        let spawned = Session::spawn(&self.cfg, shell.as_deref(), cols, rows, id, self.proxy.clone(), start.as_ref());
        let spawn_ms = t0.elapsed().as_millis();
        let (session, program) = match spawned {
            Ok(s) => s,
            Err(e) => {
                let name = shell.as_ref().map_or("shell", |s| &s.name);
                eprintln!("new tab: start {name}: {e}");
                if self.bench {
                    eprintln!("bench op=tab-new panes={} spawn_ms={spawn_ms} failed", self.pane_count());
                }
                return None;
            }
        };
        let frame = Frame { padding: [m.pad, m.pad], rect, ..Default::default() };
        let win = &mut self.windows[w];
        win.tabs.push(Tab::new(Pane::new(id, session, shell, frame, (cols, rows), &m, program)));
        if self.bench {
            log_panes(win.tabs.len() - 1, &win.tabs[win.tabs.len() - 1], &m);
        }
        // A new tab lays the strip out again (`activate` scrolls to it).
        win.frozen_w = None;
        let size = win.window.inner_size();
        win.layout_chrome(size, self.bench, false);
        let last = win.tabs.len() - 1;
        if self.bench {
            eprintln!("bench op=tab-new panes={} spawn_ms={spawn_ms}", self.pane_count());
        }
        self.activate(w, last);
        Some(id)
    }

    /// Splits the active tab's focused pane of window `w`: another shell like
    /// its own to its right or below it, which takes the focus. A maximized
    /// pane goes back to its place first. Refused (logged) when the pane
    /// cannot give both sides their minimum.
    fn split(&mut self, w: usize, dir: Dir) -> Option<PaneId> {
        let id = self.new_pane_id();
        let shell = self.windows[w].pane().shell.clone();
        let start = self.start_dir(w, shell.as_deref());
        let bench = self.bench;
        let total = self.pane_count();
        let win = &mut self.windows[w];
        let t = win.active;
        win.set_maximized(t, false, &self.cfg, bench);
        let m = win.metrics(&self.cfg);
        let old = win.tabs[t].focus;
        let dir_name = if dir == Dir::Right { "right" } else { "down" };
        let fits = panes::rect_of(&win.tabs[t].rects, old).is_some_and(|r| panes::fits_split(r, dir, &m));
        if !fits {
            eprintln!("split {dir_name}: no room for two panes");
            if bench {
                eprintln!("bench op=split panes={total} dir={dir_name} refused");
            }
            return None;
        }
        // The tree's node indices may change under a held divider.
        win.mouse.divider = None;
        win.tabs[t].tree.split(old, dir, id);
        // The old pane shrinks now; the new one gets the rest.
        win.lay_out_tab(t, &self.cfg, false);
        let rect = panes::rect_of(&win.tabs[t].rects, id).unwrap_or_default();
        let (cols, rows) = panes::grid(rect, &m);
        let t0 = Instant::now();
        let spawned = Session::spawn(&self.cfg, shell.as_deref(), cols, rows, id, self.proxy.clone(), start.as_ref());
        let spawn_ms = t0.elapsed().as_millis();
        let (session, program) = match spawned {
            Ok(s) => s,
            Err(e) => {
                eprintln!("split: start shell: {e}");
                win.tabs[t].tree.remove(id);
                win.lay_out_tab(t, &self.cfg, false);
                if bench {
                    eprintln!("bench op=split panes={total} spawn_ms={spawn_ms} dir={dir_name} failed");
                }
                return None;
            }
        };
        let frame = Frame { padding: [m.pad, m.pad], rect, ..Default::default() };
        win.tabs[t].panes.push(Pane::new(id, session, shell, frame, (cols, rows), &m, program));
        if bench {
            log_panes(t, &win.tabs[t], &m);
            eprintln!("bench op=split panes={} spawn_ms={spawn_ms} dir={dir_name}", total + 1);
        }
        self.focus_pane(w, id);
        Some(id)
    }

    /// Gives pane `id` of window `w` its tab's focus: the pane left gets a
    /// focus-out report and the new one a focus-in (in the active tab of a
    /// focused window); the tab's title follows.
    fn focus_pane(&mut self, w: usize, id: PaneId) {
        let win = &mut self.windows[w];
        let Some((t, _)) = win.find(id) else { return };
        if win.tabs[t].focus == id {
            return;
        }
        win.close_quick();
        let tab = &mut win.tabs[t];
        let old = std::mem::replace(&mut tab.focus, id);
        if t == win.active {
            let tab = &win.tabs[t];
            for p in [old, id].into_iter().filter_map(|i| tab.get(i)) {
                if win.focused {
                    report_focus(p, p.id == id);
                }
                // The cursor turns hollow or solid.
                p.session.term.lock().mark_all_dirty();
            }
            win.window.set_title(tab.title());
            win.window.request_redraw();
        }
        if self.bench {
            eprintln!("bench op=pane-focus tab={t} pane={}", id.0);
        }
    }

    /// Switches window `w` to tab `i`: the tab left releases its frames and
    /// gets a focus-out report, the one shown repaints.
    fn activate(&mut self, w: usize, i: usize) {
        let win = &mut self.windows[w];
        if i >= win.tabs.len() || i == win.active {
            return;
        }
        let old = win.active;
        if win.focused {
            report_focus(win.tabs[old].focused(), false);
        }
        for p in win.tabs[old].shown_mut() {
            p.release();
        }
        win.active = i;
        // The tab left may have had a wakeup whose redraw will not happen:
        // the first tick picks it up.
        if win.tick_at.is_none() {
            win.tick_at = Some(Instant::now());
        }
        self.show_active(w);
    }

    /// The active tab of window `w` changed (a switch or a close): repaint
    /// it, report the focus to it and show its title on the taskbar.
    fn show_active(&mut self, w: usize) {
        let win = &mut self.windows[w];
        // A tab drag never continues past a switch (its index may change).
        win.mouse.tab_drag = None;
        // A drag never continues in another pane, nor a hover.
        win.mouse.end_pane_drag();
        win.mouse.scrollbar_hover = None;
        let size = win.window.inner_size();
        win.layout_chrome(size, self.bench, true);
        win.mark_drawn_dirty();
        let tab = &win.tabs[win.active];
        if win.focused {
            report_focus(tab.focused(), true);
        }
        win.window.set_title(tab.title());
        if self.bench {
            eprintln!("bench op=tab-active active={} tabs={}", win.active, win.tabs.len());
        }
        win.window.request_redraw();
    }

    /// Closes pane `id`, in whatever window it is: the sibling subtree takes
    /// its space, and the focus, if it had it, goes to the nearest pane of
    /// that subtree. A maximized pane that closes gives the others their
    /// places back. A tab's last pane closes the tab.
    fn close_pane(&mut self, id: PaneId) {
        let Some((w, t, p)) = self.find_pane(id) else { return };
        let win = &mut self.windows[w];
        if win.tabs[t].panes.len() == 1 {
            self.remove_tab(w, t);
            return;
        }
        if t == win.active {
            win.close_quick();
        }
        win.bench_opened.retain(|&o| o != Opened::Pane(id));
        let (area, metrics) = (win.tab_area(), win.metrics(&self.cfg));
        let tab = &mut win.tabs[t];
        let restored = tab.maximized && (tab.focus == id || tab.panes.len() == 2);
        if restored {
            tab.maximized = false;
            // The places the panes had, for the one nearest; nothing is
            // resized yet.
            tab.tree.layout(area, &metrics, &mut tab.rects, &mut tab.dividers);
        }
        let c = panes::rect_of(&tab.rects, id).unwrap_or_default();
        let holder = tab.tree.remove(id);
        let pane = tab.panes.remove(p);
        // A bench tab opened with this pane is still the tab.
        let other = tab.panes[0].id;
        for o in &mut win.bench_opened {
            if *o == Opened::Tab(id) {
                *o = Opened::Tab(other);
            }
        }
        if t == win.active {
            // Node indices moved, and the pane dragging may be gone.
            let m = &mut win.mouse;
            m.divider = None;
            if m.pane == Some(id) || m.thumb.is_some_and(|(p, _)| p == id) {
                m.end_pane_drag();
            }
            if m.scrollbar_hover == Some(id) {
                m.scrollbar_hover = None;
            }
        }
        win.lay_out_tab(t, &self.cfg, self.bench);
        let tab = &mut win.tabs[t];
        if tab.focus == id {
            let mut leaves = Vec::new();
            if let Some(h) = holder {
                tab.tree.leaves_of(h, &mut leaves);
            }
            let next = panes::nearest(&tab.rects, &leaves, c.x + c.w / 2.0, c.y + c.h / 2.0).unwrap_or(other);
            tab.focus = next;
            if t == win.active {
                let tab = &win.tabs[t];
                if let Some(np) = tab.get(next) {
                    if win.focused {
                        report_focus(np, true);
                    }
                    np.session.term.lock().mark_all_dirty();
                }
                win.window.set_title(tab.title());
            }
            if self.bench {
                eprintln!("bench op=pane-focus tab={t} pane={}", next.0);
            }
        }
        if restored && t == win.active {
            win.mark_drawn_dirty();
        }
        // Closes the pseudoconsole; the pane's threads exit on their own.
        let t0 = Instant::now();
        drop(pane);
        let ms = t0.elapsed().as_millis();
        let win = &self.windows[w];
        if t == win.active {
            win.redraw();
        }
        if self.bench {
            eprintln!("bench op=close panes={} ms={ms} tab={t} pane={}", self.pane_count(), id.0);
        }
    }

    /// Closes tab `t` of window `w` and every pane in it. The last one
    /// closes the window.
    fn remove_tab(&mut self, w: usize, t: usize) {
        let win = &mut self.windows[w];
        if t >= win.tabs.len() {
            return;
        }
        if win.tabs.len() == 1 {
            win.closing = true;
            return;
        }
        let tab = &win.tabs[t];
        win.bench_opened.retain(|&(Opened::Tab(id) | Opened::Pane(id))| tab.get(id).is_none());
        let was_active = t == win.active;
        win.active = tabs::next_active(win.active, t, win.tabs.len());
        let tab = win.tabs.remove(t);
        // Indices moved.
        win.tab_hover = TabHover::default();
        win.mouse.bar_press = None;
        win.mouse.tab_drag = None;
        win.mouse.last_tab_press = None;
        (win.rename, win.tip) = (None, None);
        // With frozen widths (a close with the ✕) the strip only keeps its
        // scroll in range, so the next tab's ✕ stays under the pointer.
        let size = win.window.inner_size();
        let show = win.frozen_w.is_none();
        win.layout_chrome(size, self.bench, show);
        // Closes the pseudoconsoles; the panes' threads exit on their own.
        let t0 = Instant::now();
        drop(tab);
        let ms = t0.elapsed().as_millis();
        if self.bench {
            eprintln!("bench op=close panes={} ms={ms} tab={t}", self.pane_count());
        }
        if was_active {
            self.show_active(w);
        } else {
            self.windows[w].window.request_redraw();
        }
        // What is under the pointer now: the next tab slid under it.
        self.hover_at_pointer(w);
    }

    fn key_action(&mut self, w: usize, a: KeyAction) {
        let win = &self.windows[w];
        let (n, active) = (win.tabs.len(), win.active);
        match a {
            KeyAction::NewTab => {
                self.open_tab(w, None);
            }
            KeyAction::ClosePane => {
                let id = win.pane().id;
                self.close_pane(id);
            }
            KeyAction::NextTab => self.activate(w, (active + 1) % n),
            KeyAction::PrevTab => self.activate(w, (active + n - 1) % n),
            KeyAction::GoToTab(i) => self.activate(w, i),
            KeyAction::LastTab => self.activate(w, n - 1),
            KeyAction::CancelDrag => self.end_tab_drag(w, false),
            KeyAction::SplitRight => {
                self.split(w, Dir::Right);
            }
            KeyAction::SplitDown => {
                self.split(w, Dir::Down);
            }
            KeyAction::ToggleMaximizePane => {
                let on = !win.tabs[active].maximized;
                self.windows[w].set_maximized(active, on, &self.cfg, self.bench);
            }
            KeyAction::LargerText => self.windows[w].step_text_size(Some(1.0), &self.cfg),
            KeyAction::SmallerText => self.windows[w].step_text_size(Some(-1.0), &self.cfg),
            KeyAction::ResetTextSize => self.windows[w].step_text_size(None, &self.cfg),
            // A direction needs every pane's place: a maximized one goes back
            // to its own first.
            KeyAction::FocusPane(toward) => {
                self.windows[w].set_maximized(active, false, &self.cfg, self.bench);
                let tab = &self.windows[w].tabs[active];
                if let Some(id) = panes::neighbor(&tab.rects, tab.focus, toward) {
                    self.focus_pane(w, id);
                }
            }
            KeyAction::NewWindow => {
                let start = self.start_dir(w, None);
                self.open_requests.push((false, start));
            }
            KeyAction::PrevPrompt | KeyAction::NextPrompt => {
                self.prompt_jump(w, a == KeyAction::PrevPrompt);
            }
            KeyAction::Search => {
                self.open_search(w);
            }
            KeyAction::QuickSelect => self.open_quick(w),
            KeyAction::Palette => {
                if self.windows[w].palette.is_some() {
                    self.close_palette(w);
                } else {
                    self.open_palette(w);
                }
            }
            KeyAction::Copy => {
                self.copy_key(w, true);
            }
            KeyAction::Paste => self.paste_key(w),
        }
    }

    /// The copy action in window `w`: the search bar's query selection
    /// while the bar is open (else the grid's, never ^C), the grid's
    /// selection, else the editor's. With nothing to copy it is taken only
    /// with `shift`, so Ctrl+C goes on to the shell as ^C.
    fn copy_key(&mut self, w: usize, shift: bool) -> bool {
        let hwnd = self.windows[w].hwnd;
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        if let Some(bar) = pane.search.as_deref() {
            match bar.editor.selected_text() {
                Some(text) => {
                    if let Err(err) = clipboard::set_text(hwnd, text) {
                        eprintln!("copy: {err}");
                    }
                }
                None => self.copy_selection(w),
            }
            return true;
        }
        // The grid's selection is the newer one: a key in the editor
        // clears it.
        if pane.session.term.lock().has_selection() {
            self.copy_selection(w);
            return true;
        }
        if let Some((pane, ..)) = self.editor_target(w)
            && let Some(text) = pane.editor.selected_text()
        {
            if let Err(err) = clipboard::set_text(hwnd, text) {
                eprintln!("copy: {err}");
            }
            return true;
        }
        shift
    }

    /// The paste action in window `w`: into the search bar (one line)
    /// while it is open, else into the editor or to the shell (`paste`).
    fn paste_key(&mut self, w: usize) {
        let hwnd = self.windows[w].hwnd;
        if self.windows[w].pane().search.is_some() {
            if let Some(text) = clipboard::get_text(hwnd) {
                self.paste_search(w, &text);
            }
            return;
        }
        self.paste(w);
    }

    /// Pastes `text` into the focused pane's search bar, in one line; `false`
    /// if it is not open.
    fn paste_search(&mut self, w: usize, text: &str) -> bool {
        let win = &mut self.windows[w];
        let Some(bar) = win.tabs[win.active].focused_mut().search.as_deref_mut() else { return false };
        bar.editor.insert(&search::one_line(text));
        self.refresh_search(w);
        true
    }

    /// The theme the app shows: the palette's for this run, else the
    /// config's.
    fn theme_choice(&self) -> ThemeChoice {
        self.theme_override.unwrap_or(self.cfg.theme)
    }

    /// Ctrl+Shift+P in window `w`: the palette opens with an empty query and
    /// the shells there are now.
    fn open_palette(&mut self, w: usize) {
        let win = &mut self.windows[w];
        win.close_quick();
        if win.palette.is_none() {
            let p = Palette::new(shells::list(&self.cfg));
            palette::reserve(&mut win.scene, &p);
            win.palette = Some(p);
        }
        win.window.request_redraw();
    }

    /// Esc, a click outside or a run: the palette closes and, unless the
    /// caller wants something of it, its state is freed.
    fn close_palette(&mut self, w: usize) -> Option<Box<Palette>> {
        let win = &mut self.windows[w];
        let p = win.palette.take();
        if p.is_some() {
            win.window.request_redraw();
        }
        p
    }

    /// Runs the palette's selected item in window `w` after closing it.
    fn run_palette(&mut self, w: usize) {
        let Some(action) = self.windows[w].palette.as_ref().and_then(|p| p.chosen()) else { return };
        let Some(p) = self.close_palette(w) else { return };
        self.palette_action(w, action, &p);
    }

    /// What an item of `palette` does, in window `w`.
    fn palette_action(&mut self, w: usize, action: PaletteAction, palette: &Palette) {
        match action {
            PaletteAction::Shell(i) => {
                if let Some(s) = palette.shell(i) {
                    self.open_tab(w, Some(Rc::clone(s)));
                }
            }
            PaletteAction::Key(a) => self.key_action(w, a),
            PaletteAction::Theme(choice) => {
                self.theme_override = Some(choice);
                self.apply_theme();
            }
            PaletteAction::ToggleEditor => {
                let win = &mut self.windows[w];
                let pane = win.tabs[win.active].focused_mut();
                pane.editor_flip = !pane.editor_flip;
                pane.session.term.lock().mark_all_dirty();
                win.window.request_redraw();
            }
            PaletteAction::RenameTab => {
                let active = self.windows[w].active;
                self.start_rename(w, active);
            }
            PaletteAction::CopyLastCommand | PaletteAction::CopyLastOutput => {
                self.copy_last(w, action == PaletteAction::CopyLastOutput);
            }
            PaletteAction::OpenConfig | PaletteAction::OpenConfigFolder => {
                if let Err(e) = palette::open_config(action == PaletteAction::OpenConfigFolder) {
                    eprintln!("config: {e}");
                }
            }
        }
    }

    /// A key for window `w`'s palette, if it is open: it takes every key,
    /// releases too, so nothing reaches the shell under it.
    fn palette_key(&mut self, w: usize, event: &KeyEvent, mods: Mods) -> bool {
        let hwnd = self.windows[w].hwnd;
        let key = &event.logical_key;
        // The palette's own keys close it.
        let toggle = self.keymap.action(key, event.physical_key, mods, false) == Some(KeyAction::Palette);
        let win = &mut self.windows[w];
        let Some(p) = win.palette.as_deref_mut() else { return false };
        if event.state != ElementState::Pressed || is_modifier(key) {
            return true;
        }
        let (shift, ctrl, alt) = (mods.shift, mods.ctrl, mods.alt);
        let ch = |c: &str| matches!(key, Key::Character(s) if s.eq_ignore_ascii_case(c));
        match key {
            Key::Named(NamedKey::Escape) => {
                self.close_palette(w);
                self.swallow = Some(event.physical_key);
                return true;
            }
            _ if toggle => {
                self.close_palette(w);
                self.swallow = Some(event.physical_key);
                return true;
            }
            Key::Named(NamedKey::Enter) if !alt => {
                self.swallow = Some(event.physical_key);
                self.run_palette(w);
                return true;
            }
            Key::Named(NamedKey::ArrowUp) if !alt => p.move_by(-1, false),
            Key::Named(NamedKey::ArrowDown) if !alt => p.move_by(1, false),
            _ if ctrl && !shift && !alt && ch("p") => p.move_by(-1, false),
            _ if ctrl && !shift && !alt && ch("n") => p.move_by(1, false),
            Key::Named(NamedKey::PageUp) if !alt => p.move_by(-1, true),
            Key::Named(NamedKey::PageDown) if !alt => p.move_by(1, true),
            Key::Named(NamedKey::ArrowLeft) if !alt => p.editor.left(ctrl, shift),
            Key::Named(NamedKey::ArrowRight) if !alt => p.editor.right(ctrl, shift),
            Key::Named(NamedKey::Home) if !alt => p.editor.home(true, shift),
            Key::Named(NamedKey::End) if !alt => p.editor.end(true, shift),
            Key::Named(NamedKey::Backspace) if !alt => p.editor.backspace(ctrl),
            Key::Named(NamedKey::Delete) if !alt => p.editor.delete(ctrl),
            _ if ctrl && !alt && ch("a") => p.editor.select_all(),
            _ if ctrl && !alt && ch("z") => {
                if shift {
                    p.editor.redo();
                } else {
                    p.editor.undo();
                }
            }
            _ if ctrl && !alt && ch("y") => {
                p.editor.redo();
            }
            _ if ctrl && !alt && ch("v") => {
                if let Some(text) = clipboard::get_text(hwnd) {
                    p.editor.insert(&search::one_line(&text));
                }
            }
            _ if ctrl && !alt && ch("c") => {
                if let Some(text) = p.editor.selected_text()
                    && let Err(err) = clipboard::set_text(hwnd, text)
                {
                    eprintln!("copy: {err}");
                }
            }
            // Other Ctrl and Alt keys do nothing here (AltGr types).
            Key::Named(_) | Key::Character(_) if (ctrl || alt) && !(ctrl && alt) => {}
            _ => {
                if let Some(t) = event.text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
                    p.editor.type_text(t);
                }
            }
        }
        p.refilter();
        win.window.request_redraw();
        true
    }

    /// A button in window `w` while its palette or quick select is open: a
    /// left press on a row of the palette runs it, any other press outside its
    /// panel closes what is open, and the press and its release go nowhere
    /// else. `false` without either.
    fn palette_button(&mut self, w: usize, state: ElementState, button: MouseButton) -> bool {
        let win = &mut self.windows[w];
        if state == ElementState::Released {
            if win.palette_press == Some(button) {
                win.palette_press = None;
                return true;
            }
            return false;
        }
        // A press anywhere closes quick select, and does nothing else.
        if win.quick.is_some() {
            win.palette_press = Some(button);
            win.close_quick();
            return true;
        }
        let Some(p) = win.palette.as_deref_mut() else { return false };
        let (x, y) = (win.mouse.pos.x as f32, win.mouse.pos.y as f32);
        win.palette_press = Some(button);
        if !p.contains(x, y) {
            self.close_palette(w);
        } else if button == MouseButton::Left
            && let Some(i) = p.row_at(x, y)
        {
            p.select(i);
            self.run_palette(w);
        }
        true
    }

    /// Ctrl+Shift+Space in window `w`: the next frame puts the labels on its
    /// focused pane, or drops it with nothing to label.
    fn open_quick(&mut self, w: usize) {
        let win = &mut self.windows[w];
        if win.quick.is_none() {
            win.quick = Some(Box::new(QuickSelect::new(win.pane().id)));
            win.redraw();
        }
    }

    /// A key for window `w`'s quick select, once its labels show: it takes
    /// every key, and the ones that are not a label close it.
    fn quick_key(&mut self, w: usize, event: &KeyEvent, mods: Mods) -> bool {
        let win = &mut self.windows[w];
        let Some(q) = win.quick.as_deref() else { return false };
        let key = &event.logical_key;
        // The repeats are those of the keys that opened it.
        if event.state != ElementState::Pressed || event.repeat || is_modifier(key) {
            return q.is_open();
        }
        if !q.is_open() {
            // Typed before there was anything to see: not for the labels.
            win.quick = None;
            return false;
        }
        let letter = match key {
            Key::Character(s) if !mods.ctrl && !mods.alt && s.len() == 1 => {
                Some(s.as_bytes()[0]).filter(u8::is_ascii_alphabetic)
            }
            _ => None,
        };
        // Held, it must not go on into the shell once this closes.
        self.quick_held = Some(event.physical_key);
        match letter {
            Some(c) => {
                self.quick_letter(w, c, mods.shift);
            }
            None => self.windows[w].close_quick(),
        }
        true
    }

    /// The letter `c` in window `w`'s quick select: at the end of a label,
    /// its text is copied, and with `paste` goes where Ctrl+V would. Returns
    /// the bytes copied.
    fn quick_letter(&mut self, w: usize, c: u8, paste: bool) -> usize {
        let theme = self.theme;
        let win = &mut self.windows[w];
        let Some(q) = win.quick.as_deref_mut().filter(|q| q.is_open()) else { return 0 };
        let pane = win.tabs[win.active].focused_mut();
        let text = match q.letter(c, &mut pane.frame, theme) {
            Typed::Chosen(text) => text,
            Typed::Started => {
                win.redraw();
                return 0;
            }
            Typed::Nothing => {
                win.close_quick();
                return 0;
            }
        };
        win.close_quick();
        if let Err(e) = clipboard::set_text(win.hwnd, &text) {
            eprintln!("copy: {e}");
        }
        if paste && !self.paste_search(w, &text) {
            self.paste_text(w, &text);
        }
        text.len()
    }

    /// Ctrl+Shift+F in window `w`: opens the focused pane's search bar
    /// (a one-line selection becomes its query), or selects its query when
    /// it is open. `false` on the alternate screen, where the key goes to
    /// the app.
    fn open_search(&mut self, w: usize) -> bool {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        match pane.search.as_deref_mut() {
            Some(bar) => bar.editor.select_all(),
            None => {
                let mut term = pane.session.term.lock();
                if term.is_alt_screen() {
                    return false;
                }
                let mut bar = Box::<SearchBar>::default();
                if let Some(text) =
                    term.selection_text().filter(|t| !t.is_empty() && !t.contains('\n') && t.len() <= 256)
                {
                    bar.editor.insert(&text);
                    bar.editor.select_all();
                }
                drop(term);
                pane.search = Some(bar);
            }
        }
        self.refresh_search(w);
        true
    }

    /// Starts the focused pane's search again if its query or its case
    /// changed, and redraws the bar.
    fn refresh_search(&mut self, w: usize) {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        let Some(bar) = pane.search.as_deref_mut() else { return };
        if let Some((text, case)) = bar.changed() {
            pane.session.term.lock().search_start(text, case);
            bar.busy = true;
        }
        win.window.request_redraw();
    }

    /// Esc in the focused pane's search bar: it closes, and the terminal
    /// and the snapshot free what the search held.
    fn close_search(&mut self, w: usize) {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        if pane.search.take().is_some() {
            pane.session.term.lock().search_close();
            pane.dock.hits = Vec::new();
            win.window.request_redraw();
        }
    }

    /// Enter / F3 (`older`) or Shift+Enter / Shift+F3 in the focused pane's
    /// search bar: the next match, and the view to it.
    fn search_move(&mut self, w: usize, older: bool) {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        let Some(bar) = pane.search.as_deref_mut() else { return };
        pane.session.term.lock().search_move(older);
        // Past the stored matches the next one is found by the ticks.
        bar.busy = true;
        win.window.request_redraw();
    }

    /// A key for the focused pane's search bar, if it is open. It takes
    /// every key that is not the app's own (typing never reaches the
    /// shell) except Shift+PageUp / PageDown (`false`).
    fn search_key(&mut self, w: usize, event: &KeyEvent, mods: Mods) -> bool {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        let Some(bar) = pane.search.as_deref_mut() else { return false };
        let key = &event.logical_key;
        if event.state != ElementState::Pressed || is_modifier(key) {
            return true;
        }
        let (shift, ctrl, alt) = (mods.shift, mods.ctrl, mods.alt);
        let ch = |c: &str| matches!(key, Key::Character(s) if s.eq_ignore_ascii_case(c));
        let e = &mut bar.editor;
        match key {
            Key::Named(NamedKey::Escape) if !ctrl && !alt => {
                self.close_search(w);
                return true;
            }
            Key::Named(NamedKey::Enter | NamedKey::F3) if !ctrl && !alt => {
                self.search_move(w, !shift);
                return true;
            }
            Key::Named(NamedKey::PageUp | NamedKey::PageDown) if shift && !ctrl => return false,
            _ if alt && !ctrl && ch("c") => bar.case_sensitive = !bar.case_sensitive,
            Key::Named(NamedKey::ArrowLeft) if !alt => e.left(ctrl, shift),
            Key::Named(NamedKey::ArrowRight) if !alt => e.right(ctrl, shift),
            Key::Named(NamedKey::Home) if !alt => e.home(true, shift),
            Key::Named(NamedKey::End) if !alt => e.end(true, shift),
            Key::Named(NamedKey::Backspace) if !alt => e.backspace(ctrl),
            Key::Named(NamedKey::Delete) if !alt => e.delete(ctrl),
            _ if ctrl && !alt && ch("a") => e.select_all(),
            _ if ctrl && !alt && ch("z") => {
                if shift {
                    e.redo();
                } else {
                    e.undo();
                }
            }
            _ if ctrl && !alt && ch("y") => {
                e.redo();
            }
            // Copy and paste are the keymap's (`copy_key`, `paste_key`).
            // Other Ctrl and Alt keys do nothing here (AltGr types).
            Key::Named(_) | Key::Character(_) if (ctrl || alt) && !(ctrl && alt) => {}
            _ => {
                if let Some(t) = event.text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
                    e.type_text(t);
                }
            }
        }
        self.refresh_search(w);
        true
    }

    /// A left press on a search bar in window `w`: the case toggle flips
    /// (focusing the pane); anywhere else on the bar does nothing. Returns
    /// whether the press was on a bar.
    fn search_click(&mut self, w: usize) -> bool {
        let win = &mut self.windows[w];
        let (x, y) = (win.mouse.pos.x as f32, win.mouse.pos.y as f32);
        let inside = |r: Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        let t = win.active;
        let hit = win.tabs[t].shown().find_map(|p| p.search.as_ref().filter(|b| inside(b.rect)).map(|b| (p.id, b)));
        let Some((id, bar)) = hit else { return false };
        let on_toggle = inside(bar.toggle);
        if win.tabs[t].focus != id {
            self.focus_pane(w, id);
        }
        if on_toggle {
            let win = &mut self.windows[w];
            if let Some(bar) = win.tabs[t].focused_mut().search.as_deref_mut() {
                bar.case_sensitive = !bar.case_sensitive;
            }
            self.refresh_search(w);
        }
        true
    }

    /// Runs a chunk of every visible pane's search that has work, and
    /// redraws what it found (the progress at most every
    /// `SEARCH_REDRAW_EVERY`). Returns whether any has work left.
    fn search_ticks(&mut self) -> bool {
        let mut running = false;
        let now = Instant::now();
        for win in &mut self.windows {
            if !win.visible() {
                continue;
            }
            let t = win.active;
            let mut redraw = false;
            for pane in win.tabs[t].shown_mut() {
                let Some(bar) = pane.search.as_deref_mut().filter(|b| b.busy) else { continue };
                brizna_trace::span!("search tick");
                let mut term = pane.session.term.lock();
                let step = term.search_step(SEARCH_CHUNK);
                let total = term.search_status().map_or(0, |s| s.total);
                drop(term);
                bar.busy = step.running;
                running |= step.running;
                let due = bar.redraw_at.is_none_or(|at| now >= at + SEARCH_REDRAW_EVERY);
                if step.moved || !step.running || (step.changed && due) {
                    bar.redraw_at = Some(now);
                    redraw = true;
                }
                if !step.running
                    && let Some(since) = bar.bench_since.take()
                {
                    eprintln!("bench op=search pane={} matches={total} ms={}", pane.id.0, since.elapsed().as_millis());
                }
            }
            if redraw {
                win.window.request_redraw();
            }
        }
        running
    }

    /// Ctrl+Shift+Up / Down in window `w`'s focused pane: the previous or
    /// next prompt at its top row (`blocks::jump`). `None` on the alternate
    /// screen, where the key goes to the app; else whether the view moved
    /// (the scrollbar shows for a while when it did).
    fn prompt_jump(&mut self, w: usize, up: bool) -> Option<bool> {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        let mut term = pane.session.term.lock();
        if term.is_alt_screen() {
            return None;
        }
        let (sel, moved) = blocks::jump(&mut term, pane.block_sel, up);
        drop(term);
        pane.block_sel = sel;
        win.window.request_redraw();
        Some(moved)
    }

    /// "Copy last command" or "Copy last output" (`output`) of window `w`'s
    /// focused pane, through the clipboard path a selection takes. Returns
    /// the bytes copied.
    fn copy_last(&mut self, w: usize, output: bool) -> usize {
        let win = &self.windows[w];
        let text = {
            let mut term = win.pane().session.term.lock();
            if output { blocks::last_output(&mut term) } else { blocks::last_command(&mut term) }
        };
        let Some(text) = text else { return 0 };
        if let Err(e) = clipboard::set_text(win.hwnd, &text) {
            eprintln!("copy: {e}");
            return 0;
        }
        text.len()
    }

    /// Runs the bench ops queued by frames and ticks, window by window.
    fn run_bench_ops(&mut self) {
        let mut i = 0;
        while i < self.windows.len() {
            if self.windows[i].bench_ops.is_empty() {
                i += 1;
                continue;
            }
            let id = self.windows[i].id;
            // Taken and put back, so the buffer is reused.
            let mut ops = std::mem::take(&mut self.windows[i].bench_ops);
            for (op, args, at) in ops.drain(..) {
                // An op may close a window and move the others.
                let Some(w) = self.window_index(id) else { break };
                self.bench_op(w, op, &args, at);
            }
            if let Some(w) = self.window_index(id) {
                self.windows[w].bench_ops = ops;
            }
            i += 1;
        }
    }

    /// `mem-bench` and `chrome-check`, in the window of the pane that set
    /// the title: `tab-new` opens a real tab, `split` splits the active
    /// tab's focused pane (right when the tab has an odd number of panes,
    /// else down), `close` closes the newest of either (never the driver's
    /// tab), `tab-next` is Ctrl+Tab, `stats` logs counters since startup,
    /// `window-new` is Ctrl+Shift+N and `window-close` closes the newest
    /// window it opened (never the driver's). Acked with `bench op=<op>
    /// panes=<n>` (`tab-new`, `split`, `close` and the window ops by the
    /// code that does them). Dropping a `Session` closes its pseudoconsole
    /// after unregistering the exit wait, so it never sends `ChildExited`.
    fn bench_op(&mut self, w: usize, op: BenchOp, args: &str, title_at: Option<Instant>) {
        match op {
            // Run after the frame (or tick) that took the title: acked with
            // the time since the reader parsed it.
            BenchOp::Ping => {
                let us = title_at.map_or(0, |at| at.elapsed().as_micros());
                eprintln!("bench op=ping window={} us={us}", self.windows[w].num);
                return;
            }
            BenchOp::Key => {
                self.bench_key(w, args.trim());
                return;
            }
            BenchOp::Atlas => {
                let a = self.gpu.as_ref().map(Renderer::atlas_bytes).unwrap_or_default();
                eprintln!("bench op=atlas r8={} rgba={}", a.r8, a.rgba);
                return;
            }
            // `select <row> <first col> <last col>`: selects those cells of
            // the focused pane's view as a drag would; acked with the text.
            BenchOp::Select => {
                let mut n = args.split_whitespace().map(|a| a.parse::<usize>().ok());
                let (Some(row), Some(c0), Some(c1)) = (n.next().flatten(), n.next().flatten(), n.next().flatten())
                else {
                    eprintln!("bench op=select chars=0");
                    return;
                };
                let win = &mut self.windows[w];
                let pane = win.pane();
                let mut term = pane.session.term.lock();
                term.start_selection(row, c0, Side::Left, SelectionKind::Simple);
                term.extend_selection(row, c1, Side::Right);
                let chars = term.selection_text().map_or(0, |t| t.chars().count());
                drop(term);
                eprintln!("bench op=select chars={chars}");
                win.mark_drawn_dirty();
                win.redraw();
                return;
            }
            // `<i>`: that tab is hovered as by the pointer.
            BenchOp::TabHover => {
                let hover = TabHover { tab: args.trim().parse().ok(), ..TabHover::default() };
                self.set_tab_hover(w, hover);
                return;
            }
            // The window draws and gives notices as without the focus, until
            // it really gets it.
            BenchOp::Unfocus => {
                let win = &mut self.windows[w];
                win.focused = false;
                win.redraw();
            }
            BenchOp::TabNew => {
                if let Some(id) = self.open_tab(w, None) {
                    self.windows[w].bench_opened.push(Opened::Tab(id));
                }
                return;
            }
            BenchOp::Split => {
                let win = &self.windows[w];
                let dir = if win.tabs[win.active].panes.len() % 2 == 1 { Dir::Right } else { Dir::Down };
                if let Some(id) = self.split(w, dir) {
                    self.windows[w].bench_opened.push(Opened::Pane(id));
                }
                return;
            }
            BenchOp::Close => {
                let win = &mut self.windows[w];
                match win.bench_opened.pop() {
                    Some(Opened::Tab(id)) => {
                        if let Some((t, _)) = win.find(id) {
                            self.remove_tab(w, t);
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
            BenchOp::TabNext => self.key_action(w, KeyAction::NextTab),
            // Ctrl+Shift+Z; acked with whether a pane is maximized now.
            BenchOp::Maximize => {
                self.key_action(w, KeyAction::ToggleMaximizePane);
                let win = &self.windows[w];
                let tab = &win.tabs[win.active];
                eprintln!("bench op=maximize on={} shown={}", u8::from(tab.maximized), tab.shown().count());
                return;
            }
            // `<n>...`: that many wheel notches each, one after another before
            // any frame; `reset` is Ctrl+0. Logged by the frame that applies
            // them; acked here with the size when there is nothing to apply.
            BenchOp::TextSize => {
                let win = &mut self.windows[w];
                for a in args.split_whitespace() {
                    win.step_text_size(a.parse::<f32>().ok(), &self.cfg);
                }
                let at = win.text_px(&self.cfg);
                if win.text_next.is_none_or(|(size, _)| size == at) {
                    let (n, p) = (win.num, win.pane());
                    eprintln!("bench op=text-size window={n} size={at} steps=0 cols={} rows={}", p.cols, p.rows);
                }
                return;
            }
            BenchOp::Stats => {
                eprintln!(
                    "bench op=stats frames={} ticks={} ui_cpu_ms={} windows={} frame_max_us={}",
                    self.frames,
                    self.ticks,
                    thread_cpu() / 10_000,
                    self.windows.len(),
                    std::mem::take(&mut self.frame_max_us)
                );
                return;
            }
            BenchOp::Cloak | BenchOp::Uncloak => cloak::set_cloaked(self.windows[w].hwnd, op == BenchOp::Cloak),
            BenchOp::UiSample => {
                let win = &mut self.windows[w];
                win.ui_sample = true;
                win.window.request_redraw();
            }
            // The focused pane one page back (Shift+PageUp), or to the
            // bottom; acked with the offset.
            BenchOp::ScrollPage | BenchOp::ScrollEnd => {
                let win = &self.windows[w];
                let pane = win.pane();
                let mut term = pane.session.term.lock();
                if op == BenchOp::ScrollPage {
                    term.scroll_display(pane.rows as isize - 1);
                } else {
                    term.scroll_to_bottom();
                }
                let (offset, len) = (term.display_offset(), term.scrollback_len());
                drop(term);
                win.window.request_redraw();
                eprintln!("bench op={} pane={} offset={offset} len={len} rows={}", op.name(), pane.id.0, pane.rows);
                return;
            }
            // The focused pane's command blocks: how many, and the heap
            // bytes they hold (`--scenario blocks`).
            BenchOp::Blocks => {
                let pane = self.windows[w].pane();
                let term = pane.session.term.lock();
                let (n, bytes) = (term.blocks().len(), term.blocks().heap_bytes());
                drop(term);
                eprintln!("bench op=blocks pane={} blocks={n} bytes={bytes}", pane.id.0);
                return;
            }
            // `<row> <col>`: that view cell of the focused pane is hovered as
            // if Ctrl were held over it, until `bench:hover` without one;
            // acked with the link found there.
            BenchOp::Hover => {
                let mut cell = args.split_whitespace().map(|a| a.parse::<usize>().ok());
                let forced = match (cell.next().flatten(), cell.next().flatten()) {
                    (Some(row), Some(col)) => Some((row, col)),
                    _ => None,
                };
                let win = &mut self.windows[w];
                win.link.forced = forced;
                let term = Arc::clone(&win.pane().session.term);
                let found = forced.is_some_and(|(row, col)| term.lock().link_at(row, col, &mut win.link.hit));
                let hit = &win.link.hit;
                eprintln!(
                    "bench op=hover found={} explicit={} spans={} uri={}",
                    u8::from(found),
                    u8::from(hit.explicit),
                    hit.spans.len(),
                    hit.uri
                );
                win.window.request_redraw();
                return;
            }
            // Typed into the focused pane's editor as from the keyboard;
            // acked with whether it was active and the buffer's length.
            BenchOp::EditorType => {
                let typed = self.editor_target(w).map(|(pane, ..)| {
                    pane.editor.type_text(args);
                    (pane.id.0, pane.editor.text().len())
                });
                self.windows[w].window.request_redraw();
                let id = self.windows[w].pane().id.0;
                let (active, len) = typed.map_or((0, 0), |(_, len)| (1, len));
                eprintln!("bench op=editor-type pane={id} active={active} len={len}");
                return;
            }
            // Shift+Enter, Shift+Left `<n>` times (1 by default), or an IME
            // pre-edit of `<args>` in the focused pane's editor; acked with
            // whether it was active, the buffer's length and the selection.
            BenchOp::EditorNewline | BenchOp::EditorSelect | BenchOp::EditorPreedit => {
                let done = self.editor_target(w).map(|(pane, ..)| {
                    match op {
                        BenchOp::EditorNewline => pane.editor.newline(),
                        BenchOp::EditorSelect => {
                            for _ in 0..args.trim().parse::<usize>().unwrap_or(1) {
                                pane.editor.left(false, true);
                            }
                        }
                        _ => {
                            pane.dock.preedit.clear();
                            pane.dock.preedit.push_str(args);
                        }
                    }
                    (pane.editor.text().len(), pane.editor.selection().map_or(0, |r| r.len()))
                });
                self.windows[w].window.request_redraw();
                let id = self.windows[w].pane().id.0;
                let (active, (len, sel)) = (u8::from(done.is_some()), done.unwrap_or((0, 0)));
                eprintln!("bench op={} pane={id} active={active} len={len} selected={sel}", op.name());
                return;
            }
            // Enter in the editor: acked with the bytes written to the shell.
            BenchOp::EditorSubmit => {
                let written = self.editor_submit(w);
                let id = self.windows[w].pane().id.0;
                eprintln!(
                    "bench op=editor-submit pane={id} active={} bytes={}",
                    u8::from(written.is_some()),
                    written.unwrap_or(0)
                );
                return;
            }
            // Ctrl+Shift+Up / Down `<n>` times (1 by default) in the focused
            // pane, stopping when the view no longer moves; acked with the
            // jumps that moved it, those that left a block's first row at
            // the top (or the view at the bottom), and where it ended.
            BenchOp::PromptPrev | BenchOp::PromptNext => {
                let n = args.trim().parse::<usize>().unwrap_or(1);
                let up = op == BenchOp::PromptPrev;
                let win = &mut self.windows[w];
                let pane = win.tabs[win.active].focused_mut();
                let mut term = pane.session.term.lock();
                let (mut moved, mut landed) = (0, 0);
                for _ in 0..n {
                    let (sel, m) = blocks::jump(&mut term, pane.block_sel, up);
                    pane.block_sel = sel;
                    if !m {
                        break;
                    }
                    moved += 1;
                    let top = term.view_top_line();
                    if term.display_offset() == 0 || blocks::prompt_from(term.blocks(), top + 1, true) == Some(top) {
                        landed += 1;
                    }
                }
                let (offset, top) = (term.display_offset(), term.view_top_line());
                drop(term);
                let id = pane.id.0;
                win.window.request_redraw();
                eprintln!("bench op={} pane={id} moved={moved} landed={landed} offset={offset} top={top}", op.name());
                return;
            }
            // The palette's "Copy last command" / "Copy last output"
            // (milestone 10), acked with the bytes copied.
            BenchOp::CopyLastCommand | BenchOp::CopyLastOutput => {
                let bytes = self.copy_last(w, op == BenchOp::CopyLastOutput);
                let id = self.windows[w].pane().id.0;
                eprintln!("bench op={} pane={id} bytes={bytes}", op.name());
                return;
            }
            // The history: `load` loads it as the first Up would; acked with
            // whether it is loaded, its entries and heap bytes, and how long
            // the last load took (`--scenario history`). `suggest <text>`
            // looks up the suggestion for that buffer as a keystroke does
            // (loading the history first if needed), and adds whether it
            // found one and how long the lookup took.
            BenchOp::History => {
                let args = args.trim();
                if args == "load" {
                    self.history.load();
                }
                let mut found = String::new();
                if let Some(text) = args.strip_prefix("suggest ") {
                    let entries = self.history.load();
                    let t0 = Instant::now();
                    let hit = suggest::find(entries, text);
                    let ns = t0.elapsed().as_nanos();
                    found = format!(" found={} suggest_ns={ns}", u8::from(hit.is_some()));
                }
                let h = &self.history;
                let (entries, bytes) = h.loaded().map_or((0, 0), |e| (e.len(), e.heap_bytes()));
                eprintln!(
                    "bench op=history loaded={} entries={entries} bytes={bytes} load_us={}{found}",
                    u8::from(h.loaded().is_some()),
                    h.last_load.as_micros()
                );
                return;
            }
            // Opened at the end of the iteration (it needs the event loop),
            // acked there.
            // The focused pane's search bar with this query; acked with the
            // matches and the time once the scan ends (`search_ticks`).
            BenchOp::Search => {
                let win = &mut self.windows[w];
                let bar = win.tabs[win.active].focused_mut().search.get_or_insert_with(Box::default);
                bar.editor.reset();
                bar.editor.type_text(args);
                bar.case_sensitive = false;
                bar.bench_since = Some(Instant::now());
                self.refresh_search(w);
                return;
            }
            // Enter in the bar: acked with where the current match is.
            BenchOp::SearchNext => {
                self.search_move(w, true);
                let pane = self.windows[w].pane();
                let term = pane.session.term.lock();
                let st = term.search_status().unwrap_or_default();
                let (offset, line) = (term.display_offset(), term.search_current().map_or(0, |m| m.line));
                drop(term);
                let current = st.current.unwrap_or(0);
                eprintln!(
                    "bench op=search-next pane={} current={current} total={} line={line} offset={offset}",
                    pane.id.0, st.total
                );
                return;
            }
            // Esc in the bar: acked with what the search still holds.
            BenchOp::SearchClose => {
                self.close_search(w);
                let pane = self.windows[w].pane();
                let heap = pane.session.term.lock().search_heap_bytes();
                eprintln!("bench op=search-close pane={} heap={heap}", pane.id.0);
                return;
            }
            // The palette with this filter; acked with the matches and the
            // heap it holds.
            BenchOp::Palette => {
                let t0 = Instant::now();
                self.open_palette(w);
                let us = t0.elapsed().as_micros();
                let win = &mut self.windows[w];
                let (matches, heap) = win.palette.as_deref_mut().map_or((0, 0), |p| {
                    p.editor.reset();
                    p.editor.type_text(args);
                    p.refilter();
                    (p.len(), p.heap_bytes())
                });
                eprintln!("bench op=palette window={} matches={matches} heap={heap} open_us={us}", win.num);
                return;
            }
            BenchOp::PaletteClose => {
                self.close_palette(w);
                let win = &self.windows[w];
                eprintln!("bench op=palette-close window={} open={}", win.num, u8::from(win.palette.is_some()));
                return;
            }
            // Quick select in the focused pane, acked by the frame that opens
            // it; nothing if it is open.
            BenchOp::QuickSelect => {
                self.open_quick(w);
                return;
            }
            // `<letter> [paste]`: that letter in it, acked with the bytes
            // copied.
            BenchOp::QuickKey => {
                let mut args = args.split_whitespace();
                let c = args.next().map_or(b' ', |a| a.as_bytes()[0]);
                let bytes = self.quick_letter(w, c, args.next().is_some());
                let open = self.windows[w].quick.is_some();
                eprintln!("bench op=quick-key bytes={bytes} open={}", u8::from(open));
                return;
            }
            // Esc in it.
            BenchOp::QuickClose => {
                self.windows[w].close_quick();
                eprintln!("bench op=quick-close window={}", self.windows[w].num);
                return;
            }
            BenchOp::WindowNew => {
                self.open_requests.push((true, None));
                return;
            }
            // Acked by `remove_window`.
            BenchOp::WindowClose => {
                if let Some(i) = self.bench_windows.pop().and_then(|id| self.window_index(id)) {
                    self.remove_window(i);
                    return;
                }
            }
        }
        let active = self.windows.get(w).map_or(0, |win| win.active);
        eprintln!("bench op={} panes={} active={active}", op.name(), self.pane_count());
    }

    /// `bench:key <c>` (`BS` for Backspace): typed into the focused pane's
    /// editor as `bench:editor-type` does or, with no editor active, sent
    /// to the shell as the key would be. Acked by the frame that shows it
    /// (`ack_bench_key`); a key not shown yet is forgotten.
    fn bench_key(&mut self, w: usize, arg: &str) {
        let backspace = arg == "BS";
        let c = arg.chars().next().unwrap_or('a');
        let editor = self
            .editor_target(w)
            .map(|(pane, ..)| match backspace {
                true => pane.editor.backspace(false),
                false => pane.editor.type_text(arg),
            })
            .is_some();
        let win = &mut self.windows[w];
        let mut cursor = None;
        if !editor {
            let pane = win.pane();
            let term = pane.session.term.lock();
            cursor = term.cursor();
            let win32 = term.modes().win32_input;
            drop(term);
            let mut buf = Vec::new();
            bench_key_bytes(c, backspace, win32, &mut buf);
            pane.session.write(buf);
        }
        win.bench_key = Some(BenchKey { at: Instant::now(), frames: win.frames, editor, cursor, drawn: cursor });
        win.window.request_redraw();
    }

    /// `editor_target` on this app's windows.
    fn editor_target(&mut self, w: usize) -> Option<(&mut Pane, Multiline, u64)> {
        editor_target(&mut self.windows, self.cfg.editor.enabled, w)
    }

    /// Enter in the editor of window `w`'s focused pane: the buffer goes to
    /// the shell as one write and into the history, and the editor steps
    /// aside until the next prompt (the shell echoes the command into the
    /// grid). Returns the bytes written, `None` if the editor is not active.
    fn editor_submit(&mut self, w: usize) -> Option<usize> {
        let (pane, mode, prompt) = editor_target(&mut self.windows, self.cfg.editor.enabled, w)?;
        let mut buf = Vec::with_capacity(pane.editor.text().len() + 2);
        editor::submit_bytes(pane.editor.text(), mode, &mut buf);
        self.history.record(pane.editor.text());
        pane.editor.reset();
        pane.walk = None;
        pane.dock.preedit.clear();
        pane.dock.parked = Some(prompt);
        pane.dock.handover = false;
        pane.dock.ahead = false;
        pane.session.term.lock().scroll_to_bottom();
        let n = buf.len();
        pane.session.write(buf);
        self.windows[w].window.request_redraw();
        Some(n)
    }

    /// A key for the focused pane's editor of window `w`, if the editor is
    /// active. Returns `true` when the editor took it; `false` lets the key
    /// go on to the shell as usual, after whatever the editor wrote (a
    /// handover's buffer, Ctrl+C's emptied line).
    fn editor_key(&mut self, w: usize, event: &KeyEvent, mods: Mods) -> bool {
        let suggestions = self.cfg.editor.suggestions;
        // The free function, so the history can be borrowed alongside.
        let Some((pane, mode, prompt)) = editor_target(&mut self.windows, self.cfg.editor.enabled, w) else {
            return false;
        };
        // The release of a key the editor took (or of one pressed before
        // the prompt) goes nowhere.
        if event.state != ElementState::Pressed {
            return true;
        }
        let key = &event.logical_key;
        if is_modifier(key) {
            return true;
        }
        let (shift, ctrl, alt) = (mods.shift, mods.ctrl, mods.alt);
        let altgr = ctrl && alt;
        let e = &mut pane.editor;
        let ch = |c: &str| matches!(key, Key::Character(s) if s.eq_ignore_ascii_case(c));
        // Up (`true`) or Down past the buffer's first or last line.
        let mut walk = None;
        // Right or End (all of it), Ctrl+Right (its next word): the
        // suggestion, if one shows at the end of the buffer.
        let composing = !pane.dock.preedit.is_empty();
        let walking = history::walk_showing(&pane.walk, e);
        let history = &mut self.history;
        let mut accept = |e: &mut Editor, word: bool| {
            suggestions && suggest::accept(&mut pane.suggest, e, composing, walking, history, word)
        };
        match key {
            Key::Named(NamedKey::Enter) if !ctrl && !alt => {
                if shift {
                    e.newline();
                } else {
                    self.swallow = Some(event.physical_key);
                    self.editor_submit(w);
                    return true;
                }
            }
            // Handover: the line goes to the shell's own editor, which
            // completes (Tab) or searches (Ctrl+R) in it until the next
            // prompt.
            Key::Named(NamedKey::Tab) if !ctrl && !alt => return self.editor_handover(w, mode, prompt),
            _ if ctrl && !alt && !shift && ch("r") => return self.editor_handover(w, mode, prompt),
            Key::Named(NamedKey::ArrowLeft) if !alt => e.left(ctrl, shift),
            Key::Named(NamedKey::ArrowRight) if !alt => {
                if shift || !accept(e, ctrl) {
                    e.right(ctrl, shift);
                }
            }
            // At the first or last line: the history.
            Key::Named(NamedKey::ArrowUp) if !ctrl && !alt => {
                if !e.up(shift) && !shift {
                    walk = Some(true);
                }
            }
            Key::Named(NamedKey::ArrowDown) if !ctrl && !alt => {
                if !e.down(shift) && !shift {
                    walk = Some(false);
                }
            }
            Key::Named(NamedKey::Home) if !alt => e.home(ctrl, shift),
            Key::Named(NamedKey::End) if !alt => {
                if shift || ctrl || !accept(e, false) {
                    e.end(ctrl, shift);
                }
            }
            Key::Named(NamedKey::Backspace) if !alt => e.backspace(ctrl),
            Key::Named(NamedKey::Delete) if !alt => e.delete(ctrl),
            // In a history walk Esc gives the typed text back.
            Key::Named(NamedKey::Escape) if !ctrl && !alt => {
                if !history::walk_escape(&mut pane.walk, e) {
                    e.escape();
                }
            }
            // Local scrollback navigation stays.
            Key::Named(NamedKey::PageUp | NamedKey::PageDown) if shift => return false,
            _ if ctrl && !alt && !shift && ch("a") => e.select_all(),
            _ if ctrl && !alt && ch("z") => {
                if shift {
                    e.redo();
                } else {
                    e.undo();
                }
            }
            _ if ctrl && !alt && !shift && ch("y") => {
                e.redo();
            }
            // Copy and paste are the keymap's (`copy_key`, `paste_key`). A
            // Ctrl+C they leave (nothing selected) drops the line and goes
            // to the shell as ^C, which draws a new prompt.
            _ if ctrl && !alt && !shift && ch("c") => {
                e.reset();
                pane.dock.preedit.clear();
                return false;
            }
            // Ctrl+L clears the screen; other Ctrl and Alt combinations and
            // keys the editor has no use for reach the shell while the line
            // is empty (they would act on the shell's own, empty line).
            _ if ctrl && !alt && !shift && ch("l") => return false,
            Key::Named(_) | Key::Character(_) if (ctrl || alt) && !altgr => return !e.is_empty(),
            _ => match event.text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
                Some(t) => e.type_text(t),
                None => return !e.is_empty(),
            },
        }
        let mut term = pane.session.term.lock();
        term.scroll_to_bottom();
        term.clear_selection();
        drop(term);
        if let Some(up) = walk {
            self.history_step(w, up);
        }
        self.windows[w].window.request_redraw();
        true
    }

    /// Up (`up`) at the first line or Down at the last of window `w`'s
    /// focused editor: a step of its history walk (`history::walk_step`).
    fn history_step(&mut self, w: usize, up: bool) {
        let win = &mut self.windows[w];
        let t = win.active;
        let pane = win.tabs[t].focused_mut();
        history::walk_step(&mut pane.walk, &mut pane.editor, &mut self.history, up);
    }

    /// Tab or Ctrl+R in the editor: its buffer goes to the shell without
    /// Enter, and the editor steps aside until the next prompt; the key
    /// itself follows as usual (returns `false`).
    fn editor_handover(&mut self, w: usize, mode: Multiline, prompt: u64) -> bool {
        let win = &mut self.windows[w];
        let pane = win.tabs[win.active].focused_mut();
        hand_over(pane, mode, prompt);
        false
    }

    /// IME input for window `w`: the composition shows in the editor, a
    /// commit is typed into it (or sent to the shell when the editor is not
    /// active, as typed text would be).
    fn on_ime(&mut self, w: usize, ime: Ime) {
        match ime {
            Ime::Preedit(text, _) => {
                let win = &mut self.windows[w];
                let t = win.active;
                let pane = win.tabs[t].focused_mut();
                pane.dock.preedit.clear();
                pane.dock.preedit.push_str(&text);
                win.window.request_redraw();
            }
            Ime::Commit(text) => {
                let win = &mut self.windows[w];
                if let Some(r) = win.rename.as_deref_mut() {
                    r.editor.type_text(&text);
                    win.window.request_redraw();
                    return;
                }
                if let Some(p) = win.palette.as_deref_mut() {
                    p.editor.type_text(&text);
                    p.refilter();
                    win.window.request_redraw();
                    return;
                }
                let t = win.active;
                if let Some(bar) = win.tabs[t].focused_mut().search.as_deref_mut() {
                    bar.editor.type_text(&text);
                    self.refresh_search(w);
                    return;
                }
                if let Some((pane, ..)) = self.editor_target(w) {
                    pane.dock.preedit.clear();
                    pane.editor.type_text(&text);
                } else {
                    let win = &mut self.windows[w];
                    let t = win.active;
                    let pane = win.tabs[t].focused_mut();
                    pane.dock.preedit.clear();
                    pane.dock.ahead = true;
                    pane.session.write(text.into_bytes());
                }
                self.windows[w].window.request_redraw();
            }
            Ime::Enabled | Ime::Disabled => {}
        }
    }

    /// Copies window `w`'s selection to the clipboard and clears it.
    fn copy_selection(&mut self, w: usize) {
        let win = &self.windows[w];
        let text = {
            let mut term = win.pane().session.term.lock();
            let text = term.selection_text();
            term.clear_selection();
            text
        };
        if let Some(text) = text.filter(|t| !t.is_empty())
            && let Err(e) = clipboard::set_text(win.hwnd, &text)
        {
            eprintln!("copy: {e}");
        }
        win.window.request_redraw();
    }

    fn paste(&mut self, w: usize) {
        let hwnd = self.windows[w].hwnd;
        match clipboard::get_text(hwnd).filter(|t| !t.is_empty()) {
            Some(text) => self.paste_text(w, &text),
            None if clipboard::has_image() => self.paste_image(w),
            None => {}
        }
    }

    /// Paste with only an image on the clipboard (a screenshot): a running
    /// app (Claude Code) gets Alt+V, its key to paste an image, and reads
    /// the clipboard itself. There is no text to give the shell's prompt.
    fn paste_image(&mut self, w: usize) {
        if self.editor_target(w).is_some() {
            return;
        }
        let win = &self.windows[w];
        let session = &win.pane().session;
        let app = {
            let mut term = session.term.lock();
            let running = term.blocks().open().is_some_and(|b| b.is_running());
            let app = running || term.is_alt_screen();
            if app {
                term.scroll_to_bottom();
                term.clear_selection();
            }
            app
        };
        if app {
            session.write(ALT_V.to_vec());
            win.window.request_redraw();
        }
    }

    /// A file dropped on window `w`: its path is pasted into the focused
    /// pane (`shell::dropped_path`).
    fn drop_file(&mut self, w: usize, path: &std::path::Path) {
        if self.windows[w].palette.is_some() {
            return;
        }
        self.windows[w].close_quick();
        let text = shell::dropped_path(path, self.windows[w].pane().session.kind);
        self.paste_text(w, &text);
        self.windows[w].window.focus_window();
    }

    /// Pastes `text` into window `w`'s focused pane: into its editor while
    /// that is active, else to the PTY (bracketed when the app asked).
    fn paste_text(&mut self, w: usize, text: &str) {
        // Into the editor, kept multi-line, while it is active.
        if let Some((pane, ..)) = self.editor_target(w) {
            pane.editor.insert(text);
            let mut term = pane.session.term.lock();
            term.scroll_to_bottom();
            term.clear_selection();
            drop(term);
            self.windows[w].window.request_redraw();
            return;
        }
        let win = &self.windows[w];
        let session = &win.pane().session;
        let bracketed = {
            let mut term = session.term.lock();
            term.scroll_to_bottom();
            term.clear_selection();
            term.modes().bracketed_paste
        };
        let mut buf = Vec::with_capacity(text.len() + 12);
        encode_paste(text, bracketed, &mut buf);
        session.write(buf);
        let win = &mut self.windows[w];
        win.tabs[win.active].focused_mut().dock.ahead = true;
        win.window.request_redraw();
    }

    /// Starts editing tab `i`'s name in window `w`, its title selected.
    fn start_rename(&mut self, w: usize, i: usize) {
        self.close_palette(w);
        let win = &mut self.windows[w];
        if i >= win.tabs.len() {
            return;
        }
        win.mouse.tab_drag = None;
        win.tip = None;
        // The tab whole in the strip, so its field is.
        let l = win.chrome.layout.get();
        win.strip_scroll = l.ensure_visible(i) as f64;
        let size = win.window.inner_size();
        win.layout_chrome(size, self.bench, false);
        let mut editor = Editor::default();
        editor.insert(win.tabs[i].title());
        editor.select_all();
        win.rename = Some(Box::new(Rename { tab: i, editor, scroll: 0 }));
        win.window.request_redraw();
    }

    /// Ends window `w`'s rename: `keep` gives the tab the typed name (an
    /// empty one gives it its own title back), else nothing changes.
    fn end_rename(&mut self, w: usize, keep: bool) {
        let win = &mut self.windows[w];
        let Some(r) = win.rename.take() else { return };
        if keep && let Some(tab) = win.tabs.get_mut(r.tab) {
            tab.name = tabs::tab_name(r.editor.text());
            if r.tab == win.active {
                win.window.set_title(tab.title());
            }
        }
        win.window.request_redraw();
    }

    /// The pointer is on window `w`'s rename field.
    fn in_rename_field(&self, w: usize) -> bool {
        let win = &self.windows[w];
        let Some(r) = win.rename.as_deref() else { return false };
        let (f, ..) = chrome::rename_field(&win.chrome.layout.get(), win.ui, win.scale, r.tab);
        let (x, y) = (win.mouse.pos.x as f32, win.mouse.pos.y as f32);
        x >= f.x && x < f.x + f.w && y >= f.y && y < f.y + f.h
    }

    /// A key for window `w`'s rename, if one is going on: it takes every
    /// key, releases too.
    fn rename_key(&mut self, w: usize, event: &KeyEvent, mods: Mods) -> bool {
        let hwnd = self.windows[w].hwnd;
        let win = &mut self.windows[w];
        let Some(r) = win.rename.as_deref_mut() else { return false };
        let key = &event.logical_key;
        if event.state != ElementState::Pressed || is_modifier(key) {
            return true;
        }
        let (shift, ctrl, alt) = (mods.shift, mods.ctrl, mods.alt);
        let ch = |c: &str| matches!(key, Key::Character(s) if s.eq_ignore_ascii_case(c));
        let e = &mut r.editor;
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Escape) => {
                let keep = matches!(key, Key::Named(NamedKey::Enter));
                self.swallow = Some(event.physical_key);
                self.end_rename(w, keep);
                return true;
            }
            Key::Named(NamedKey::ArrowLeft) if !alt => e.left(ctrl, shift),
            Key::Named(NamedKey::ArrowRight) if !alt => e.right(ctrl, shift),
            Key::Named(NamedKey::Home) if !alt => e.home(true, shift),
            Key::Named(NamedKey::End) if !alt => e.end(true, shift),
            Key::Named(NamedKey::Backspace) if !alt => e.backspace(ctrl),
            Key::Named(NamedKey::Delete) if !alt => e.delete(ctrl),
            _ if ctrl && !alt && ch("a") => e.select_all(),
            _ if ctrl && !alt && ch("z") => {
                if shift {
                    e.redo();
                } else {
                    e.undo();
                }
            }
            _ if ctrl && !alt && ch("y") => {
                e.redo();
            }
            _ if ctrl && !alt && ch("v") => {
                if let Some(text) = clipboard::get_text(hwnd) {
                    e.insert(&search::one_line(&text));
                }
            }
            _ if ctrl && !alt && ch("c") => {
                if let Some(text) = e.selected_text()
                    && let Err(err) = clipboard::set_text(hwnd, text)
                {
                    eprintln!("copy: {err}");
                }
            }
            // Other Ctrl and Alt keys do nothing here (AltGr types).
            Key::Named(_) | Key::Character(_) if (ctrl || alt) && !(ctrl && alt) => {}
            _ => {
                if let Some(t) = event.text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
                    e.type_text(t);
                }
            }
        }
        win.window.request_redraw();
        true
    }

    /// Hides window `w`'s tooltip until the pointer moves to another tab.
    fn hide_tip(&mut self, w: usize) {
        let win = &mut self.windows[w];
        if let Some(t) = win.tip.as_mut() {
            if t.shown {
                win.window.request_redraw();
            }
            // Not again over this tab: far in the future.
            t.shown = false;
            t.at = Instant::now() + Duration::from_secs(3600 * 24);
        }
    }

    /// The tooltips' delays: one that passed shows its tooltip. Returns
    /// the next one.
    fn tip_deadline(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let mut next = None::<Instant>;
        for win in &mut self.windows {
            let Some(t) = win.tip.as_mut().filter(|t| !t.shown) else { continue };
            if now >= t.at {
                t.shown = true;
                win.window.request_redraw();
            } else if t.at - now < Duration::from_secs(60) {
                next = Some(next.map_or(t.at, |n| n.min(t.at)));
            }
        }
        next
    }

    fn on_key(&mut self, w: usize, event: &KeyEvent) {
        let msg = self.last_key.take();
        let key = &event.logical_key;
        let pressed = event.state == ElementState::Pressed;
        let mods = Mods::from(self.windows[w].modifiers);
        // The key that ended quick select, still held.
        if self.quick_held == Some(event.physical_key) {
            if event.repeat {
                return;
            }
            self.quick_held = None;
            if !pressed {
                return;
            }
        }
        // The app's own keys, before any encoding (win32-input-mode too).
        if !pressed && self.swallow == Some(event.physical_key) {
            self.swallow = None;
            return;
        }
        // A tab's rename, while it lasts, takes every key.
        if self.rename_key(w, event, mods) {
            return;
        }
        // The palette, while it is open, takes every key.
        if self.palette_key(w, event, mods) {
            return;
        }
        // Quick select too.
        if self.quick_key(w, event, mods) {
            return;
        }
        let dragging = self.windows[w].mouse.tab_drag.is_some_and(|d| d.active);
        if pressed && let Some(a) = self.keymap.action(key, event.physical_key, mods, dragging) {
            // The prompt jumps leave the alternate screen's keys to the app.
            let taken = match a {
                KeyAction::PrevPrompt | KeyAction::NextPrompt => {
                    self.prompt_jump(w, a == KeyAction::PrevPrompt).is_some()
                }
                KeyAction::Search => self.open_search(w),
                KeyAction::Copy => self.copy_key(w, mods.shift),
                _ => {
                    self.key_action(w, a);
                    true
                }
            };
            if taken {
                self.swallow = Some(event.physical_key);
                return;
            }
        }
        // The search bar, while it is open.
        if self.search_key(w, event, mods) {
            return;
        }
        // brizna's line editor, while the shell is at its prompt.
        if self.editor_key(w, event, mods) {
            return;
        }
        let win = &self.windows[w];
        let session = &win.pane().session;
        // Local scrollback navigation.
        if pressed && mods.shift && !mods.ctrl {
            let page = win.pane().rows as isize - 1;
            let delta = match key {
                Key::Named(NamedKey::PageUp) => Some(page),
                Key::Named(NamedKey::PageDown) => Some(-page),
                _ => None,
            };
            if let Some(d) = delta {
                session.term.lock().scroll_display(d);
                win.window.request_redraw();
                return;
            }
        }
        self.key_buf.clear();
        {
            let mut term = session.term.lock();
            let running = term.blocks().open().is_some_and(|b| b.is_running());
            // An app that asked for the kitty keyboard protocol; the keys it
            // leaves legacy go on as below.
            let flags = term.keyboard_flags();
            let kitty = flags != 0
                && kitty::key_in(event, win.modifiers).is_some_and(|k| kitty::encode(&k, flags, &mut self.key_buf));
            if kitty {
            } else if pressed && shift_enter_as_alt(key, mods, running, term.is_alt_screen()) {
                // Its release goes nowhere either.
                self.key_buf.extend_from_slice(ALT_ENTER);
                self.swallow = Some(event.physical_key);
            } else if term.modes().win32_input {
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
            let win = &mut self.windows[w];
            if pressed && !is_modifier(key) {
                win.tabs[win.active].focused_mut().dock.ahead = true;
            }
            win.window.request_redraw();
        }
    }

    /// The pointer moved while a divider is held: the split takes the ratio
    /// under it (snapped and clamped by the layout), and keeps the snapped
    /// one, so a later resize leaves the divider where it was dropped.
    fn divider_moved(&mut self, w: usize) {
        let win = &mut self.windows[w];
        let Some(node) = win.mouse.divider else { return };
        let (x, y) = (win.mouse.pos.x as f32, win.mouse.pos.y as f32);
        let t = win.active;
        let tab = &mut win.tabs[t];
        let Some(d) = tab.dividers.iter().find(|d| d.node == node).copied() else { return };
        tab.tree.set_ratio(node, d.ratio_at(x, y));
        let changed = win.lay_out_tab(t, &self.cfg, self.bench);
        let tab = &mut win.tabs[t];
        if let Some(d) = tab.dividers.iter().find(|d| d.node == node).copied() {
            tab.tree.set_ratio(node, d.ratio);
        }
        if changed {
            win.redraw();
        }
    }

    /// The pointer entered or left a scrollbar's hit zone: a thumb shows or
    /// goes, if its pane has one to show.
    fn set_scrollbar_hover(&mut self, w: usize, h: Option<PaneId>) {
        let win = &mut self.windows[w];
        if win.mouse.scrollbar_hover == h {
            return;
        }
        let old = std::mem::replace(&mut win.mouse.scrollbar_hover, h);
        if self.bench {
            match h {
                Some(id) => eprintln!("bench op=scrollbar-hover pane={}", id.0),
                None => eprintln!("bench op=scrollbar-hover pane=none"),
            }
        }
        let tab = &win.tabs[win.active];
        let can_show =
            [old, h].into_iter().flatten().filter_map(|id| tab.get(id)).any(|p| !p.scroll.alt && p.scroll.len > 0);
        if can_show {
            win.redraw();
        }
    }

    /// A left press in pane `id`'s scrollbar: the thumb is held, or the view
    /// moves one page (`rows − 1`, as Shift+PageUp and PageDown) toward the
    /// press.
    fn scrollbar_press(&mut self, w: usize, id: PaneId, hit: scrollbar::Hit) {
        let win = &mut self.windows[w];
        let Some(p) = win.tabs[win.active].get(id) else { return };
        let page = p.rows as isize - 1;
        match hit {
            scrollbar::Hit::Thumb { grab } => {
                win.mouse.thumb = Some((id, grab));
                if self.bench {
                    eprintln!("bench op=thumb state=press pane={}", id.0);
                }
            }
            scrollbar::Hit::Above => p.session.term.lock().scroll_display(page),
            scrollbar::Hit::Below => p.session.term.lock().scroll_display(-page),
        }
        win.window.request_redraw();
    }

    /// The pointer moved while a thumb is held: the thumb's top follows it
    /// (the grab kept), converted back into an offset that the view scrolls
    /// to. `Term` does not change otherwise.
    fn thumb_moved(&mut self, w: usize) {
        let win = &mut self.windows[w];
        let Some((id, grab)) = win.mouse.thumb else { return };
        let Some(p) = win.tabs[win.active].get(id) else {
            win.mouse.thumb = None;
            return;
        };
        let track = scrollbar::track(p.frame.rect, win.scale);
        let mut term = p.session.term.lock();
        let len = term.scroll_range();
        let h = scrollbar::thumb_h(track, p.rows, len, win.scale);
        let Some(to) = scrollbar::offset_at(track, h, win.mouse.pos.y as f32 - grab, len) else { return };
        let from = term.display_offset();
        if to != from {
            term.scroll_display(to as isize - from as isize);
            drop(term);
            win.redraw();
        }
    }

    /// The left button released over a held thumb.
    fn end_thumb_drag(&mut self, w: usize) {
        self.windows[w].mouse.thumb = None;
        if self.bench {
            eprintln!("bench op=thumb state=release");
        }
        // The pointer may have left the zone while held.
        let zone = self.windows[w].scrollbar_zone();
        self.set_scrollbar_hover(w, zone);
        self.windows[w].redraw();
    }

    /// Sends `count` reports of `action` to the pane the pointer is on (the
    /// one a held button went to) if its application turned a mouse mode
    /// on. Returns false when none is on, so the event is handled locally.
    fn report_mouse(&mut self, w: usize, button: Option<Button>, action: Action, count: usize) -> bool {
        let win = &mut self.windows[w];
        let Some(id) = win.pointer_pane() else { return false };
        let pane = win.pane_or_focused(Some(id));
        let (row, col, _) = cell_at(win, pane, win.mouse.pos);
        let cell = (Some(pane.id), col, clamp_row(pane, row));
        let mods = Mods::from(win.modifiers);
        let mut buf = Vec::new();
        let session = &pane.session;
        {
            let mut term = session.term.lock();
            let modes = term.modes();
            let (mode, sgr) = (modes.mouse, modes.sgr_mouse);
            if mode == MouseMode::Off {
                return false;
            }
            if !mouse::wants(mode, action, win.mouse.reported != 0)
                || (action == Action::Motion && cell == win.mouse.report_cell)
            {
                return true;
            }
            if action == Action::Press && term.has_selection() {
                term.clear_selection();
                win.window.request_redraw();
            }
            for _ in 0..count {
                mouse::encode(button, action, mods, cell.1, cell.2, sgr, &mut buf);
            }
        }
        if !buf.is_empty() {
            session.write(buf);
        }
        win.mouse.report_cell = cell;
        true
    }

    /// The hover for the last pointer position, after the strip moved under
    /// it (a close, a scroll, the end of a drag).
    fn hover_at_pointer(&mut self, w: usize) {
        let win = &self.windows[w];
        // The last client position is stale once the cursor left (a shell
        // that exits while the pointer is elsewhere closes its tab).
        let over = chrome::cursor_in_bar(win.hwnd, &win.chrome.layout.get());
        let hover = if over && win.in_bar() { TabHover::from_hit(win.strip_hit()) } else { TabHover::default() };
        self.set_tab_hover(w, hover);
    }

    /// Keeps the tab width while the strip closes a tab with the ✕ (or a
    /// middle click), until the pointer leaves the strip.
    fn freeze_tabs(&mut self, w: usize) {
        let win = &mut self.windows[w];
        win.frozen_w = Some(win.chrome.layout.get().tab_w);
    }

    /// The pointer left the strip: frozen tabs are laid out again.
    fn unfreeze_tabs(&mut self, w: usize) {
        let win = &mut self.windows[w];
        if win.frozen_w.take().is_none() {
            return;
        }
        let size = win.window.inner_size();
        win.layout_chrome(size, self.bench, false);
        win.redraw();
    }

    /// The pointer moved, or the strip scrolled under it, during a press on
    /// a tab: past `drag_start` the drag becomes active; while active the
    /// tab follows the pointer and its slot is tracked.
    fn tab_drag_moved(&mut self, w: usize) {
        let win = &mut self.windows[w];
        let l = win.chrome.layout.get();
        let x = win.mouse.pos.x as f32;
        let Some(d) = win.mouse.tab_drag.as_mut() else { return };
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
        win.redraw();
        // The dragged tab is drawn as the active one; no other is hovered.
        if started {
            self.set_tab_hover(w, TabHover::default());
        }
    }

    /// Ends a press on a tab: an active drag moves the tab to its slot
    /// (`commit`) or puts it back (Esc, a right press, a focus loss).
    fn end_tab_drag(&mut self, w: usize, commit: bool) {
        let win = &mut self.windows[w];
        let Some(d) = win.mouse.tab_drag.take() else { return };
        win.mouse.next_autoscroll = None;
        if !d.active {
            return;
        }
        if commit {
            let l = win.chrome.layout.get();
            let to = l.drag_slot(l.drag_x(win.mouse.pos.x as f32, d.grab_dx));
            tabs::move_tab(&mut win.tabs, d.index, to);
            win.active = if win.active == d.index { to } else { chrome::shifted_slot(win.active, d.index, to) };
            let size = win.window.inner_size();
            win.layout_chrome(size, self.bench, true);
            if self.bench {
                use std::io::Write;
                let mut e = std::io::stderr().lock();
                let _ = write!(e, "bench op=tabs order=");
                for (i, t) in win.tabs.iter().enumerate() {
                    let _ = write!(e, "{}{}", if i == 0 { "" } else { "," }, t.focused().id.0);
                }
                let _ = writeln!(e, " active={}", win.active);
            }
        } else if self.bench {
            eprintln!("bench op=tab-drag state=cancel tab={}", d.index);
        }
        win.redraw();
        self.hover_at_pointer(w);
    }

    /// While a dragged tab is near an end of the visible strip, scrolls the
    /// strip one step toward it every `AUTOSCROLL_EVERY`. Returns when the
    /// next step is due, if it is scrolling.
    fn strip_autoscroll(&mut self, w: usize) -> Option<Instant> {
        let win = &mut self.windows[w];
        let d = win.mouse.tab_drag.filter(|d| d.active)?;
        let l = win.chrome.layout.get();
        let dir = l.drag_scroll(l.drag_x(win.mouse.pos.x as f32, d.grab_dx));
        if dir == 0.0 {
            win.mouse.next_autoscroll = None;
            return None;
        }
        let now = Instant::now();
        let due = *win.mouse.next_autoscroll.get_or_insert(now);
        if now >= due {
            win.strip_scroll = l.scroll as f64 + (dir * l.scroll_step) as f64;
            let size = win.window.inner_size();
            win.layout_chrome(size, self.bench, false);
            win.mouse.next_autoscroll = Some(now + AUTOSCROLL_EVERY);
            self.tab_drag_moved(w);
        }
        self.windows[w].mouse.next_autoscroll
    }

    /// The wheel over the strip scrolls it: a notch by one tab pitch (winit
    /// gives both wheels, and touchpads, in notches), pixel deltas by their
    /// px. Down and right show the tabs to the right.
    fn scroll_strip(&mut self, w: usize, delta: MouseScrollDelta) {
        let win = &mut self.windows[w];
        let l = win.chrome.layout.get();
        let px = match delta {
            MouseScrollDelta::LineDelta(x, y) => -f64::from(x + y) * f64::from(l.tab_pitch),
            MouseScrollDelta::PixelDelta(p) => -(p.x + p.y),
        };
        win.strip_scroll = (win.strip_scroll + px).clamp(0.0, l.max_scroll() as f64);
        let size = win.window.inner_size();
        if win.layout_chrome(size, self.bench, false).scroll == l.scroll {
            return;
        }
        win.redraw();
        if win.mouse.tab_drag.is_some() {
            self.tab_drag_moved(w);
        } else {
            self.hover_at_pointer(w);
        }
    }

    fn set_tab_hover(&mut self, w: usize, h: TabHover) {
        let win = &mut self.windows[w];
        if win.tab_hover == h {
            return;
        }
        let tab = h.tab.filter(|_| !h.close && win.mouse.tab_drag.is_none_or(|d| !d.active));
        if win.tip.map(|t| t.tab) != tab {
            win.tip = tab.map(|tab| Tip { tab, at: Instant::now() + chrome::TOOLTIP_DELAY, shown: false });
        }
        win.tab_hover = h;
        if self.bench {
            let tab = h.tab.map_or_else(|| "none".to_string(), |i| i.to_string());
            eprintln!("bench op=tab-hover tab={tab} close={} new={}", h.close, h.new_tab);
        }
        win.redraw();
    }

    /// A press or release on the tab strip. A press never reaches the pane
    /// (no report, no selection, no paste); a ✕, the new-tab button and a
    /// middle click act on the release over the element pressed.
    fn on_strip_button(&mut self, w: usize, state: ElementState, button: MouseButton) {
        let hit = self.windows[w].strip_hit();
        match state {
            ElementState::Pressed => match (button, hit) {
                (MouseButton::Left, Some(TabHit::Tab(i))) => {
                    let now = Instant::now();
                    let last = self.windows[w].mouse.last_tab_press.replace((i, now));
                    if last.is_some_and(|(j, t)| j == i && now - t <= self.double_click) {
                        self.windows[w].mouse.last_tab_press = None;
                        self.start_rename(w, i);
                        return;
                    }
                    self.activate(w, i);
                    let win = &mut self.windows[w];
                    // After `activate`, which may have scrolled the tab whole.
                    let x = win.mouse.pos.x as f32;
                    let grab_dx = x - win.chrome.layout.get().tab(i).x;
                    win.mouse.tab_drag = Some(TabDrag { index: i, press_x: x, grab_dx, active: false, slot: i });
                }
                (MouseButton::Left, Some(h @ (TabHit::Close(_) | TabHit::NewTab))) => {
                    self.windows[w].mouse.bar_press = Some((button, h));
                }
                (MouseButton::Middle, Some(TabHit::Tab(i) | TabHit::Close(i))) => {
                    self.windows[w].mouse.bar_press = Some((button, TabHit::Tab(i)));
                }
                _ => {}
            },
            ElementState::Released => {
                let win = &mut self.windows[w];
                let Some((b, pressed)) = win.mouse.bar_press.take_if(|(b, _)| *b == button) else { return };
                let over = if win.in_bar() { hit } else { None };
                match (b, pressed, over) {
                    (MouseButton::Left, TabHit::Close(i), Some(TabHit::Close(j))) if i == j => {
                        self.freeze_tabs(w);
                        self.remove_tab(w, i);
                    }
                    (MouseButton::Left, TabHit::NewTab, Some(TabHit::NewTab)) => {
                        self.open_tab(w, None);
                    }
                    (MouseButton::Middle, TabHit::Tab(i), Some(TabHit::Tab(j) | TabHit::Close(j))) if i == j => {
                        self.freeze_tabs(w);
                        self.remove_tab(w, i);
                    }
                    _ => {}
                }
            }
        }
    }

    fn on_mouse_button(&mut self, w: usize, state: ElementState, button: MouseButton) {
        if state == ElementState::Pressed {
            self.hide_tip(w);
            if self.windows[w].rename.is_some() {
                if self.in_rename_field(w) {
                    return;
                }
                self.end_rename(w, true);
            }
        }
        let m = &self.windows[w].mouse;
        // A press on a tab holds every button until the left one is released.
        if m.tab_drag.is_some() {
            match (state, button) {
                (ElementState::Released, MouseButton::Left) => self.end_tab_drag(w, true),
                (ElementState::Pressed, MouseButton::Right) => self.end_tab_drag(w, false),
                _ => {}
            }
            return;
        }
        // So does a held divider; its ratio is applied as it moves, so there
        // is nothing to cancel. And a held thumb, for the same reason.
        if m.divider.is_some() {
            if (state, button) == (ElementState::Released, MouseButton::Left) {
                self.end_divider_drag(w);
            }
            return;
        }
        if m.thumb.is_some() {
            if (state, button) == (ElementState::Released, MouseButton::Left) {
                self.end_thumb_drag(w);
            }
            return;
        }
        if !m.dragging() && self.palette_button(w, state, button) {
            return;
        }
        let m = &self.windows[w].mouse;
        if (state, button) == (ElementState::Pressed, MouseButton::Left) && !m.dragging() && self.search_click(w) {
            return;
        }
        let m = &self.windows[w].mouse;
        let in_bar = self.windows[w].in_bar();
        if !m.dragging()
            && ((state == ElementState::Pressed && in_bar)
                || (state == ElementState::Released && m.bar_press.is_some()))
        {
            self.on_strip_button(w, state, button);
            return;
        }
        if state == ElementState::Pressed && !m.dragging() {
            let win = &mut self.windows[w];
            // Dividers take a left press before the panes do.
            if button == MouseButton::Left
                && let Some(d) = win.divider_under()
            {
                win.mouse.divider = Some(d.node);
                if self.bench {
                    eprintln!("bench op=divider state=press dir={}", if d.dir == Dir::Right { 'r' } else { 'd' });
                }
                win.window.request_redraw();
                return;
            }
            // Then a scrollbar's hit zone, before the selection and the
            // mouse reports; only the left button acts there, and the focus
            // stays (as with the wheel).
            if let Some((id, hit)) = win.scrollbar_hit() {
                if button == MouseButton::Left {
                    self.scrollbar_press(w, id, hit);
                }
                return;
            }
            // A press focuses the pane under the pointer, which keeps the
            // pointer until the release.
            let Some(id) = win.pointer_pane() else { return };
            self.focus_pane(w, id);
            self.windows[w].mouse.pane = Some(id);
        }
        self.pane_button(w, state, button);
        // A close of the last pane may have closed the window; it is still
        // there until `about_to_wait`.
        let m = &mut self.windows[w].mouse;
        if !m.dragging() {
            m.pane = None;
        }
    }

    /// The left button released over a held divider.
    fn end_divider_drag(&mut self, w: usize) {
        let win = &mut self.windows[w];
        win.mouse.divider = None;
        if self.bench {
            eprintln!("bench op=divider state=release");
        }
        win.redraw();
        // The pointer may have left the hit zone while held.
        let icon = cursor_icon(win.divider_under().map(|d| d.dir));
        win.set_cursor_icon(icon, self.bench);
    }

    /// A button in pane `mouse.pane` (the one the press went to).
    fn pane_button(&mut self, w: usize, state: ElementState, button: MouseButton) {
        let b = match button {
            MouseButton::Left => Some(Button::Left),
            MouseButton::Middle => Some(Button::Middle),
            MouseButton::Right => Some(Button::Right),
            _ => None,
        };
        // Ctrl+click on a link opens it, also with a mouse mode on.
        if (button, state) == (MouseButton::Left, ElementState::Pressed)
            && self.windows[w].modifiers.control_key()
            && self.open_link(w)
        {
            return;
        }
        // With a mouse mode on, buttons go to the application; Shift keeps
        // them local (selection, paste).
        if let Some(b) = b {
            let win = &self.windows[w];
            match state {
                ElementState::Pressed if !win.modifiers.shift_key() => {
                    if self.report_mouse(w, Some(b), Action::Press, 1) {
                        self.windows[w].mouse.reported |= bit(b);
                        return;
                    }
                }
                ElementState::Released if win.mouse.reported & bit(b) != 0 => {
                    self.windows[w].mouse.reported &= !bit(b);
                    self.report_mouse(w, Some(b), Action::Release, 1);
                    return;
                }
                _ => {}
            }
        }
        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => {
                let win = &mut self.windows[w];
                let now = Instant::now();
                let (row, col, side, id) = {
                    let pane = win.pane_or_focused(win.mouse.pane);
                    let (row, col, side) = cell_at(win, pane, win.mouse.pos);
                    (row, col, side, pane.id)
                };
                let m = &mut win.mouse;
                let repeat = m.last_click.is_some_and(|t| now - t <= self.double_click)
                    && m.last_cell == (row, col)
                    && m.last_pane == Some(id);
                m.clicks = if repeat { m.clicks % 3 + 1 } else { 1 };
                m.last_click = Some(now);
                m.last_cell = (row, col);
                m.last_pane = Some(id);
                m.selecting = true;
                let clicks = m.clicks;
                let pane = win.pane_or_focused(win.mouse.pane);
                // A plain click on a card's header (its prompt rows or the
                // pinned one) selects the block's output.
                let plain = !win.modifiers.shift_key() && !win.modifiers.alt_key();
                let grid_row =
                    usize::try_from(row).ok().filter(|&r| r < pane.rows && pane.dock.top().is_none_or(|d| r < d));
                if let Some(r) = grid_row.filter(|_| plain) {
                    let id = pane.id;
                    let mut term = pane.session.term.lock();
                    if let Some((_, card)) = blocks::header_at(&term, r) {
                        let sel = blocks::select(&mut term, &card);
                        drop(term);
                        win.mouse.selecting = false;
                        if let Some((t, p)) = win.find(id) {
                            win.tabs[t].panes[p].block_sel = sel;
                        }
                        win.window.request_redraw();
                        return;
                    }
                }
                let row = clamp_row(pane, row);
                let mut term = pane.session.term.lock();
                if clicks == 1 && win.modifiers.shift_key() && term.has_selection() {
                    term.extend_selection(row, col, side);
                } else {
                    let kind = match clicks {
                        2 => SelectionKind::Word,
                        3 => SelectionKind::Line,
                        _ if win.modifiers.alt_key() => SelectionKind::Block,
                        _ => SelectionKind::Simple,
                    };
                    term.start_selection(row, col, side, kind);
                }
                drop(term);
                win.window.request_redraw();
            }
            (MouseButton::Left, ElementState::Released) => {
                let m = &mut self.windows[w].mouse;
                m.selecting = false;
                m.next_autoscroll = None;
            }
            // The press focused the pane under the pointer.
            (MouseButton::Right, ElementState::Pressed) => self.paste(w),
            _ => {}
        }
    }

    /// The link under the pointer in pane `mouse.pane`, opened; `false`
    /// with none there.
    fn open_link(&mut self, w: usize) -> bool {
        let win = &mut self.windows[w];
        let pane = win.pane_or_focused(win.mouse.pane);
        let (row, col, _) = cell_at(win, pane, win.mouse.pos);
        let Some(row) = grid_row(pane, row) else { return false };
        let term = Arc::clone(&pane.session.term);
        if !term.lock().link_at(row, col, &mut win.link.hit) {
            return false;
        }
        if let Err(e) = links::open(&win.link.hit.uri) {
            eprintln!("link: {e}");
        }
        true
    }

    fn on_cursor_moved(&mut self, w: usize, pos: PhysicalPosition<f64>) {
        let win = &mut self.windows[w];
        win.mouse.pos = pos;
        // The hovered link follows the pointer at the next frame.
        if win.modifiers.control_key() || win.link.active() {
            win.window.request_redraw();
        }
        if win.mouse.tab_drag.is_some() {
            self.tab_drag_moved(w);
            return;
        }
        if win.mouse.divider.is_some() {
            self.divider_moved(w);
            return;
        }
        if win.mouse.thumb.is_some() {
            self.thumb_moved(w);
            return;
        }
        if !win.mouse.dragging() {
            if !win.chrome.layout.get().in_strip(pos.x as f32, pos.y as f32) {
                self.unfreeze_tabs(w);
            }
            // The bar's hover; the pane sees nothing of the pointer there.
            let win = &self.windows[w];
            let in_bar = win.in_bar();
            let hover = if in_bar { TabHover::from_hit(win.strip_hit()) } else { TabHover::default() };
            self.set_tab_hover(w, hover);
            // A resize cursor over a divider's hit zone; the hand stays
            // over a link until the next frame looks again.
            let win = &mut self.windows[w];
            let icon = match win.divider_under() {
                Some(d) => cursor_icon(Some(d.dir)),
                None if win.link.active() && win.modifiers.control_key() => CursorIcon::Pointer,
                None => CursorIcon::Default,
            };
            win.set_cursor_icon(icon, self.bench);
            let zone = win.scrollbar_zone();
            self.set_scrollbar_hover(w, zone);
            if in_bar {
                return;
            }
        }
        let win = &self.windows[w];
        if !win.mouse.selecting {
            // Motion with no button goes to the pane under the pointer, if
            // it reports it (mode 1003, checked without the lock).
            let motion = win
                .pointer_pane()
                .and_then(|id| win.tabs[win.active].get(id))
                .is_some_and(|p| p.mouse_mode == MouseMode::Motion);
            let reported = win.mouse.reported;
            if reported != 0 || (motion && !win.modifiers.shift_key()) {
                self.report_mouse(w, held_button(reported), Action::Motion, 1);
            }
            return;
        }
        let pane = win.pane_or_focused(win.mouse.pane);
        let (row, col, side) = cell_at(win, pane, pos);
        if pane.session.term.lock().extend_selection(clamp_row(pane, row), col, side) {
            win.window.request_redraw();
        }
    }

    /// While a selection is dragged above or below the view of its pane,
    /// scrolls one step (more the farther the pointer is) every
    /// `AUTOSCROLL_EVERY` and extends the selection to the row that came in.
    /// Returns when the next step is due, if a drag is scrolling.
    fn autoscroll(&mut self, w: usize) -> Option<Instant> {
        let win = &mut self.windows[w];
        if !win.mouse.selecting {
            return None;
        }
        let pane = win.pane_or_focused(win.mouse.pane);
        let (row, col, side) = cell_at(win, pane, win.mouse.pos);
        let rows = pane.rows as isize;
        let distance = if row < 0 { -row } else { (row - rows + 1).max(0) };
        if distance == 0 {
            win.mouse.next_autoscroll = None;
            return None;
        }
        let now = Instant::now();
        let due = *win.mouse.next_autoscroll.get_or_insert(now);
        if now >= due {
            let lines = distance.min(8) * if row < 0 { 1 } else { -1 };
            let pane = win.pane_or_focused(win.mouse.pane);
            let mut term = pane.session.term.lock();
            if term.is_alt_screen() {
                return None;
            }
            term.scroll_display(lines);
            term.extend_selection(clamp_row(pane, row), col, side);
            drop(term);
            win.window.request_redraw();
            win.mouse.next_autoscroll = Some(now + AUTOSCROLL_EVERY);
        }
        Some(win.mouse.next_autoscroll.unwrap_or(now + AUTOSCROLL_EVERY))
    }

    fn on_wheel(&mut self, w: usize, delta: MouseScrollDelta) {
        let win = &mut self.windows[w];
        // The palette's list scrolls; nothing under it does.
        if let Some(p) = win.palette.as_deref_mut() {
            win.mouse.wheel += match delta {
                MouseScrollDelta::LineDelta(_, y) => y as f64,
                MouseScrollDelta::PixelDelta(d) => d.y / win.cell.height as f64,
            };
            let rows = win.mouse.wheel.trunc();
            win.mouse.wheel -= rows;
            if rows != 0.0 {
                p.scroll_by(rows as isize);
                win.window.request_redraw();
            }
            return;
        }
        win.close_quick();
        // Over the bar the wheel scrolls the strip (nothing when it fits).
        // Its gaps and drag area are non-client, so the last client position
        // may be stale: ask where the cursor is.
        let over_bar = chrome::cursor_in_bar(win.hwnd, &win.chrome.layout.get());
        if win.mouse.tab_drag.is_some() || (!win.mouse.dragging() && over_bar) {
            self.scroll_strip(w, delta);
            return;
        }
        // The pane under the pointer, focused or not; none over a divider.
        let Some(id) = win.pointer_pane() else { return };
        // With Ctrl the wheel changes the text size, whatever runs in the
        // pane; with Shift too it scrolls.
        if win.modifiers.control_key() && !win.modifiers.shift_key() && !win.modifiers.alt_key() {
            let notches = match delta {
                MouseScrollDelta::LineDelta(_, y) => y as f64,
                MouseScrollDelta::PixelDelta(p) => p.y / (win.cell.height as f64 * LINES_PER_NOTCH),
            };
            let steps = take_notches(&mut win.mouse.size_wheel, notches);
            if steps != 0.0 {
                win.step_text_size(Some(steps as f32), &self.cfg);
            }
            return;
        }
        win.mouse.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * LINES_PER_NOTCH,
            MouseScrollDelta::PixelDelta(p) => p.y / win.cell.height as f64,
        };
        let pane = win.pane_or_focused(Some(id));
        // With a mouse mode on (and no Shift) each notch is a wheel button
        // press for the application.
        let report = !win.modifiers.shift_key() && pane.session.term.lock().modes().mouse != MouseMode::Off;
        if report {
            let notches = (win.mouse.wheel / LINES_PER_NOTCH).trunc();
            win.mouse.wheel -= notches * LINES_PER_NOTCH;
            let button = if notches > 0.0 { Button::WheelUp } else { Button::WheelDown };
            if notches == 0.0 || self.report_mouse(w, Some(button), Action::Press, notches.abs() as usize) {
                return;
            }
            // The mode went off meanwhile: scroll locally.
            self.windows[w].mouse.wheel += notches * LINES_PER_NOTCH;
        }
        let win = &mut self.windows[w];
        let lines = win.mouse.wheel.trunc();
        win.mouse.wheel -= lines;
        let lines = lines as isize;
        if lines == 0 {
            return;
        }
        let session = &win.pane_or_focused(Some(id)).session;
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
            win.window.request_redraw();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.windows.is_empty() {
            return;
        }
        let start = self.first_dir.take();
        if let Err(e) = self.open_window(el, start) {
            self.error = Some(e);
            el.exit();
        }
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        // Another window's, or one closing.
        let Some(w) = self.window_index(id).filter(|&w| !self.windows[w].closing) else { return };
        let occluded = self.windows[w].visibility == Visibility::Occluded;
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
            self.reveal(w);
        }
        match event {
            // The close button or Alt+F4: its tabs close with it.
            WindowEvent::CloseRequested => self.windows[w].closing = true,
            // Whatever asked for it (a wakeup, a focus change, a config
            // reload, the OS's `WM_PAINT`), a hidden window draws nothing.
            WindowEvent::RedrawRequested => {
                if self.windows[w].visible() {
                    self.draw(w);
                }
            }
            WindowEvent::Resized(size) => self.on_resize(w, size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.windows[w].scale = scale_factor;
                set_icons(&self.windows[w].window, scale_factor);
                self.relayout(w, true);
            }
            WindowEvent::ModifiersChanged(m) => {
                let win = &mut self.windows[w];
                let ctrl = win.modifiers.control_key();
                win.modifiers = m.state();
                // Ctrl shows or hides the link under the pointer.
                if ctrl != win.modifiers.control_key() {
                    win.window.request_redraw();
                }
            }
            WindowEvent::Focused(f) => {
                let win = &mut self.windows[w];
                win.focused = f;
                win.flashing = false;
                if self.bench {
                    eprintln!("bench op=focus focused={f} window={}", win.num);
                }
                if !f {
                    win.tip = None;
                    if win.rename.is_some() {
                        self.end_rename(w, true);
                    }
                    let win = &mut self.windows[w];
                    // The button release may never arrive.
                    win.mouse.end_pane_drag();
                    win.mouse.bar_press = None;
                    self.end_tab_drag(w, false);
                }
                let win = &self.windows[w];
                // The window's focus is the active tab's focused pane's.
                let pane = win.pane();
                pane.session.term.lock().mark_all_dirty();
                report_focus(pane, f);
                win.window.request_redraw();
            }
            // Synthetic events (keys held while focus changes) are not typed.
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => self.on_key(w, &event),
            WindowEvent::Ime(ime) => self.on_ime(w, ime),
            WindowEvent::DroppedFile(path) => self.drop_file(w, &path),
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(w, delta),
            WindowEvent::MouseInput { state, button, .. } => self.on_mouse_button(w, state, button),
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(w, position),
            // Also when the pointer moves from a tab onto the drag area
            // (`HTCAPTION` is outside the client area for `TrackMouseEvent`).
            WindowEvent::CursorLeft { .. } => {
                self.set_tab_hover(w, TabHover::default());
                self.set_scrollbar_hover(w, None);
                let win = &mut self.windows[w];
                // Not a resize cursor when it comes back over a pane.
                if win.mouse.divider.is_none() {
                    win.set_cursor_icon(CursorIcon::Default, self.bench);
                }
                if win.link.active() {
                    win.link.clear();
                    win.window.request_redraw();
                }
                // Onto a gap of the strip keeps frozen widths (the subclass
                // sees the pointer leave from there).
                if !chrome::cursor_in_strip(win.hwnd, &win.chrome.layout.get()) {
                    self.unfreeze_tabs(w);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.hidden_timers();
        self.run_bench_ops();
        self.open_requested(el);
        // Windows whose close button, Alt+F4 or last tab closed them.
        while let Some(w) = self.windows.iter().position(|w| w.closing) {
            self.remove_window(w);
        }
        if self.quit || self.windows.is_empty() {
            el.exit();
            return;
        }
        // A search with work left polls until it is done.
        if self.search_ticks() {
            el.set_control_flow(ControlFlow::Poll);
            return;
        }
        let mut deadline =
            [self.hidden_deadline(), self.scrollbar_deadline(), self.tip_deadline()].into_iter().flatten().min();
        for w in 0..self.windows.len() {
            let drag = self.autoscroll(w).or_else(|| self.strip_autoscroll(w));
            deadline = deadline.into_iter().chain(drag).min();
        }
        el.set_control_flow(deadline.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wakeup(id) => {
                // A closed pane's last wakeup, or a headless session's.
                let Some((w, t, p)) = self.find_pane(id) else { return };
                let win = &mut self.windows[w];
                if win.drawn(t, p) {
                    win.window.request_redraw();
                } else if win.tick_at.is_none() {
                    // While a tick is scheduled the flag stays set and
                    // `hidden_timers` picks this output up.
                    win.tick_at = Some(Instant::now() + TICK_EVERY);
                    self.background_tick(w, t, p);
                }
            }
            UserEvent::ChildExited(id, code) => {
                if code != 0 {
                    eprintln!("shell exited with code {code}");
                }
                self.close_pane(id);
            }
            UserEvent::ConfigChanged(new) => match *new {
                Ok(cfg) => self.apply_config(cfg),
                // Keep the running config until the file is valid again.
                Err(e) => self.report_config(format!("config error (keeping the previous config): {e}")),
            },
            UserEvent::SystemTheme => {
                if self.bench {
                    eprintln!("bench op=system-theme light={}", system_theme::apps_use_light());
                }
                if self.theme_choice() == ThemeChoice::System {
                    self.apply_theme();
                }
            }
            UserEvent::Cloaked(key, c) => {
                if let Some(w) = self.window_of_hwnd(key) {
                    self.set_cloaked(w, c);
                }
            }
            UserEvent::StripLeft(key) => {
                if let Some(w) = self.window_of_hwnd(key) {
                    self.unfreeze_tabs(w);
                }
            }
            UserEvent::Chrome(key) => {
                let Some(w) = self.window_of_hwnd(key) else { return };
                let win = &self.windows[w];
                if self.bench {
                    let (h, p) = (win.chrome.hover.get(), win.chrome.pressed.get());
                    eprintln!("bench op=chrome hover={} pressed={}", ChromeButton::name(h), ChromeButton::name(p));
                }
                win.redraw();
            }
        }
    }
}

/// Runs the app until its last window closes, the first one in `cwd` if
/// given. Returns a startup error message, if any.
pub fn run(start: Instant, cwd: Option<std::path::PathBuf>) -> Result<(), String> {
    // Explorer can start brizna inside the folder: out of it, or nobody could
    // delete or rename it while brizna is open. Where the shortcuts start it.
    if cwd.is_some()
        && let Some(home) = std::env::var_os("USERPROFILE")
        && let Err(e) = std::env::set_current_dir(&home)
    {
        eprintln!("current folder: {}: {e}", home.display());
    }
    let (cfg, cfg_err) = brizna_config::load();
    if let Some(e) = cfg_err {
        eprintln!("config error (using defaults): {e}");
    }
    let (keymap, key_errors) = Keymap::new(&cfg.keys.0);
    for e in key_errors {
        eprintln!("{e}");
    }
    let gpu_init = GpuInit::spawn(gpu_pref(cfg.gpu));
    let last_key = LastKeyMsg::default();
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .with_msg_hook(win32key::hook(last_key.clone()))
        .build()
        .map_err(|e| e.to_string())?;
    config_watch::spawn(event_loop.create_proxy());
    let mut app = App {
        theme: resolve_theme(cfg.theme),
        window_state: if std::env::var_os("BRIZNA_BENCH").is_some() {
            None
        } else {
            brizna_config::load_window_state()
        },
        cfg,
        keymap,
        proxy: event_loop.create_proxy(),
        gpu: None,
        gpu_init,
        windows: Vec::new(),
        start,
        bench: std::env::var_os("BRIZNA_BENCH").is_some(),
        frames: 0,
        ticks: 0,
        frame_max_us: 0,
        next_pane: 0,
        next_window: 0,
        key_buf: Vec::with_capacity(32),
        last_key,
        swallow: None,
        quick_held: None,
        double_click: Duration::from_millis(unsafe { GetDoubleClickTime() } as u64),
        open_requests: Vec::new(),
        first_dir: cwd.map(StartDir::Chosen),
        bench_windows: Vec::new(),
        quit: false,
        error: None,
        config_report: String::new(),
        history: History::new(History::default_path(), Default::default()),
        theme_override: None,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_size_steps_within_the_limits() {
        assert_eq!(next_text_size(17.0, Some(1.0), 17.0), 18.0);
        assert_eq!(next_text_size(17.5, Some(-2.0), 17.5), 15.5);
        assert_eq!(next_text_size(71.5, Some(1.0), 17.0), 72.0);
        assert_eq!(next_text_size(72.0, Some(5.0), 17.0), 72.0);
        assert_eq!(next_text_size(6.0, Some(-1.0), 17.0), 6.0);
        assert_eq!(next_text_size(40.0, None, 17.5), 17.5);
    }

    #[test]
    fn a_minimized_window_lays_out_at_its_last_size() {
        let last = PhysicalSize::new(1750, 1000);
        assert_eq!(laid_out_size(PhysicalSize::new(0, 0), last), last);
        let now = PhysicalSize::new(800, 600);
        assert_eq!(laid_out_size(now, last), now);
    }

    #[test]
    fn wheel_notches_add_up() {
        let mut left = 0.0;
        // A touchpad: fractions of a notch.
        let took: Vec<f64> = [0.25; 9].iter().map(|&n| take_notches(&mut left, n)).collect();
        assert_eq!(took, [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        // The other way: what was left does not count against it.
        assert_eq!(take_notches(&mut left, -1.0), -1.0);
        assert_eq!(left, 0.0);
        assert_eq!(take_notches(&mut left, 3.0), 3.0);
    }

    #[test]
    fn bench_key_bytes_encode_a_press_and_release() {
        let mut out = Vec::new();
        bench_key_bytes('a', false, false, &mut out);
        bench_key_bytes('a', true, false, &mut out);
        assert_eq!(out, b"a\x7f");
        // The scan code depends on the layout.
        out.clear();
        bench_key_bytes('a', false, true, &mut out);
        let s = String::from_utf8(out.clone()).unwrap();
        let events: Vec<&str> = s.split_inclusive('_').collect();
        assert_eq!(events.len(), 2, "{s:?}");
        assert!(events[0].starts_with("\x1b[65;") && events[0].ends_with(";97;1;0;1_"), "{s:?}");
        assert!(events[1].starts_with("\x1b[65;") && events[1].ends_with(";0;0;0;1_"), "{s:?}");
        out.clear();
        bench_key_bytes('a', true, true, &mut out);
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("\x1b[8;") && s.contains(";8;1;0;1_"), "{s:?}");
    }
}
