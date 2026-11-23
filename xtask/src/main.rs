//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! mem-bench: launches the terminal and reports Private Bytes / Working Set
//! of the terminal process (checked against the budget) and of its children
//! (informational). Scenarios:
//! - `idle`: 1 window, 1 tab, shell idle.
//! - `scrollback`: the shell is `xtask emit-corpus`, which prints a
//!   deterministic corpus (`brizna_term::corpus`) into the scrollback, then
//!   clears it. Reports the memory added by the scrollback and whether it is
//!   returned after the clear.
//! - `tabs`: the shell is `xtask bench-shell`, driven through command files.
//!   Opens 4 tabs, then splits the newest one into 5 panes, with
//!   `bench:tab-new` / `bench:split` titles, goes once round the tabs with `bench:tab-next`, streams output
//!   in the driver's (hidden) tab, then closes them with `bench:close`.
//!   Reports the cost of each, whether closing returns it and the `pty-*`
//!   threads, and checks that the hidden tab draws no frames.
//! - `minimized`: minimizes the window, streams output and sets a title
//!   while minimized, restores it; samples Private Bytes and the GPU memory
//!   of the process at each step. Checks that nothing is drawn while
//!   minimized, the title still reaches the window, the GPU memory drops by
//!   at least the back buffers and the restore draws within 50 ms. Then the
//!   app cloaks itself (`bench:cloak`, as on another virtual desktop):
//!   nothing is drawn while cloaked under output, and the title follows.
//! - `windows`: opens 2 windows with `bench:window-new`, minimizes and
//!   restores the newest (only its surface is trimmed, the restore draws
//!   within 50 ms), then closes both with `bench:window-close`. Reports the
//!   cost of each window (Private Bytes, budgeted; GPU memory, recorded),
//!   whether closing returns it and the `pty-*` threads.
//! - `fallback`: `bench-shell` warms up with ASCII only, so nothing at idle
//!   needs the font fallback; then its `fallback` command prints chars
//!   Hack lacks and sets a CJK title. Reports the memory that first use
//!   adds and checks that DirectWrite was set up only then.

mod chrome;
mod screenshot;
mod window_check;

use brizna_term::corpus::Corpus;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, HWND, LPARAM, LocalFree, RECT};
use windows::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    GetConsoleMode, GetConsoleScreenBufferInfo, SetConsoleMode, SetConsoleOutputCP,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    PROCESS_VM_READ, THREAD_QUERY_LIMITED_INFORMATION, TerminateProcess,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SHOW_WINDOW_CMD,
    SW_MINIMIZE, SW_RESTORE, ShowWindow,
};
use windows::core::{BOOL, PCWSTR, w};

/// Budgets from docs/ROADMAP.md.
const IDLE_BUDGET_MB: f64 = 35.0;
const SCROLLBACK_BUDGET_MB: f64 = 15.0;
const TAB_BUDGET_MB: f64 = 3.0;
const PANE_BUDGET_MB: f64 = 3.0;
const WINDOW_BUDGET_MB: f64 = 8.0;
const FALLBACK_BUDGET_MB: f64 = 2.0;
/// Windows the windows scenario opens besides the first.
const WINDOWS: usize = 2;
/// Tabs and split panes the tabs scenario opens.
const TABS: usize = 4;
const PANES: usize = 4;
const FIRST_FRAME_BUDGET_MS: u64 = 150;
/// Restoring a minimized window: from the resize to the first frame.
const RESTORE_BUDGET_MS: u64 = 50;
/// Output while minimized in the minimized scenario.
const STREAM_MS: u64 = 3000;
const SCROLLBACK_LINES: usize = 100_000;
/// Memory still held after a clear below this counts as "returned".
const RETURNED_SLACK_MB: f64 = 1.0;
/// A round of `tab-next` through every tab moves Private Bytes at most this.
const ROUND_SLACK_MB: f64 = 0.2;

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  mem-bench [--scenario idle|scrollback|tabs|minimized|windows|fallback]
            [--lines <n>] [--no-build] [--settle <secs>] [--exe <path>]
            [--budget <MB>]
      Launch the terminal and check its RAM against the budget.
      idle (default): 1 window, 1 tab, shell idle (< 35 MB).
      scrollback: memory added by <n> lines of scrollback (default 100000,
      < 15 MB), and whether a clear gives it back.
      tabs: 4 extra tabs and 4 split panes (< 3 MB each), a round of
      tab switches, output in a hidden tab (no frames), and whether closing
      them gives the memory and the threads back.
      minimized: memory and GPU memory while minimized, after output while
      minimized and after restoring; no frames while minimized, restore
      < 50 ms; then no frames while cloaked.
      windows: 2 extra windows (< 8 MB each, GPU memory recorded), the
      newest minimized and restored (only its surface trimmed, < 50 ms),
      and whether closing them gives the memory and the threads back.
      fallback: memory added by the first use of the font fallback (a block
      of chars Hack lacks and a CJK title, < 2 MB), with nothing of it at
      idle.
  screenshot [--theme dark|light] [--sample themes|glyphs|ui]
             [--line-height <x>] [--fallback <family>] [--no-build]
             [--exe <path>]
      Capture a sample in each theme (default: both, switched live through
      config.toml, plus a switch while minimized) into
      target\\screenshots\\[glyphs-|ui-]<theme>[-lh<x>]-<scale>.bmp.
  chrome-check [--theme dark|light] [--no-build] [--exe <path>] [--verbose]
      Drive the title bar with three tabs (hit tests, hover with the real
      cursor, the inactive state, clicks on tabs, the new-tab button, a ✕,
      a middle click, tab drags, a 20-tab overflow, every caption button
      and the drag area) and check it;
      captures go to target\\screenshots\\chrome-<theme>-<scale>-<state>.bmp.
      Moves the mouse: leave the machine alone while it runs.
  window-check [--no-build] [--exe <path>]
      The window checklist on a second window opened with Ctrl+Shift+N:
      resize from every edge and corner, a drag of the bar, Win+Left,
      Win+Up and Win+Down, double click on the bar, maximize and restore,
      Snap Layouts, the system menu, a theme change on both windows,
      minimize, and Alt+F4, Ctrl+Shift+W and the close button closing only
      that window. Moves the mouse: leave the machine alone while it runs.
  theme-sample, glyph-sample, ui-sample
      Internal: the shells used by screenshot.
  emit-corpus <dir> <lines>
      Internal: the shell used by the scrollback scenario.
  bench-shell <dir> [ascii]
      Internal: the shell used by the tabs, minimized, windows and fallback
      scenarios.
";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Idle,
    Scrollback,
    Tabs,
    Minimized,
    Windows,
    Fallback,
}

struct Opts {
    build: bool,
    settle: u64,
    exe: Option<PathBuf>,
    budget: Option<f64>,
    scenario: Scenario,
    lines: usize,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o =
        Opts { build: true, settle: 5, exe: None, budget: None, scenario: Scenario::Idle, lines: SCROLLBACK_LINES };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-build" => o.build = false,
            "--settle" => o.settle = it.next().and_then(|v| v.parse().ok()).ok_or("--settle needs seconds")?,
            "--exe" => o.exe = Some(it.next().ok_or("--exe needs a path")?.into()),
            "--budget" => o.budget = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--budget needs MB")?),
            "--lines" => o.lines = it.next().and_then(|v| v.parse().ok()).ok_or("--lines needs a count")?,
            "--scenario" => {
                o.scenario = match it.next().map(String::as_str) {
                    Some("idle") => Scenario::Idle,
                    Some("scrollback") => Scenario::Scrollback,
                    Some("tabs") => Scenario::Tabs,
                    Some("minimized") => Scenario::Minimized,
                    Some("windows") => Scenario::Windows,
                    Some("fallback") => Scenario::Fallback,
                    _ => return Err("--scenario needs idle, scrollback, tabs, minimized, windows or fallback".into()),
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(o)
}

#[derive(Clone, Copy, Default)]
struct Mem {
    private: usize,
    working_set: usize,
    peak_working_set: usize,
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn memory_of(pid: u32) -> Option<Mem> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
        let ok = GetProcessMemoryInfo(
            h,
            std::ptr::from_mut(&mut c).cast::<PROCESS_MEMORY_COUNTERS>(),
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(Mem { private: c.PrivateUsage, working_set: c.WorkingSetSize, peak_working_set: c.PeakWorkingSetSize })
    }
}

/// Last of 5 samples 300 ms apart.
fn sample(pid: u32) -> Mem {
    let mut mem = Mem::default();
    for _ in 0..5 {
        if let Some(m) = memory_of(pid) {
            mem = m;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    mem
}

/// Samples until Private Bytes stops moving (3 samples 500 ms apart within
/// 256 KiB) or `timeout` passes.
fn sample_stable(pid: u32, timeout: Duration) -> Mem {
    let t0 = Instant::now();
    let mut last = memory_of(pid).unwrap_or_default();
    let mut steady = 0;
    while steady < 3 && t0.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(500));
        let m = memory_of(pid).unwrap_or(last);
        steady = if m.private.abs_diff(last.private) <= 256 * 1024 { steady + 1 } else { 0 };
        last = m;
    }
    last
}

/// All descendants of `root` as (pid, exe name), parents before children.
fn descendants(root: u32) -> Vec<(u32, String)> {
    let mut all = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                all.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    let mut out = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (pid, ppid, name) in &all {
            if *ppid == p && *pid != root && !out.iter().any(|(q, _)| q == pid) {
                out.push((*pid, name.clone()));
                frontier.push(*pid);
            }
        }
    }
    out
}

/// Threads of process `pid` whose description (`std::thread::Builder::name`)
/// starts with `prefix`.
fn named_threads(pid: u32, prefix: &str) -> usize {
    let mut n = 0;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return 0 };
        let mut e = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        if Thread32First(snap, &mut e).is_ok() {
            loop {
                if e.th32OwnerProcessID == pid
                    && let Ok(h) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, e.th32ThreadID)
                {
                    if let Ok(name) = GetThreadDescription(h) {
                        if name.to_string().is_ok_and(|s| s.starts_with(prefix)) {
                            n += 1;
                        }
                        let _ = LocalFree(Some(HLOCAL(name.0.cast())));
                    }
                    let _ = CloseHandle(h);
                }
                if Thread32Next(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    n
}

/// Polls `named_threads` until it is `want` or `timeout` passes; returns the
/// last count (threads exit on their own after a close).
fn named_threads_settle(pid: u32, prefix: &str, want: usize, timeout: Duration) -> usize {
    let t0 = Instant::now();
    loop {
        let n = named_threads(pid, prefix);
        if n == want || t0.elapsed() > timeout {
            return n;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn kill(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(HANDLE(h.0));
        }
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn terminal_exe(o: &Opts) -> Result<PathBuf, String> {
    if let Some(p) = &o.exe {
        return Ok(p.clone());
    }
    let root = workspace_root();
    if o.build {
        let st = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .args(["build", "--release", "-p", "brizna-app"])
            .current_dir(&root)
            .status()
            .map_err(|e| format!("cargo build: {e}"))?;
        if !st.success() {
            return Err("release build failed".into());
        }
    }
    Ok(root.join("target").join("release").join("brizna.exe"))
}

/// A launched terminal with its stderr lines forwarded to a channel.
struct Launched {
    child: Child,
    pid: u32,
    rx: Receiver<String>,
    log: Vec<String>,
    /// Also log the lines `wait_line` returns, marked `=> ` (`chrome-check
    /// --verbose`).
    log_matched: bool,
}

impl Launched {
    fn spawn(exe: &Path, envs: &[(&str, &Path)]) -> Result<Self, String> {
        let mut cmd = Command::new(exe);
        cmd.env("BRIZNA_BENCH", "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| format!("launch {}: {e}", exe.display()))?;
        let pid = child.id();
        let (tx, rx) = mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        Ok(Self { child, pid, rx, log: Vec::new(), log_matched: false })
    }

    /// Waits for a stderr line starting with `prefix` and returns the rest.
    /// Other lines go to the log.
    fn wait_line(&mut self, prefix: &str, timeout: Duration) -> Result<Option<String>, String> {
        let t0 = Instant::now();
        while t0.elapsed() < timeout {
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => match line.strip_prefix(prefix) {
                    Some(rest) => {
                        let rest = rest.to_string();
                        if self.log_matched {
                            self.log.push(format!("=> {line}"));
                        }
                        return Ok(Some(rest));
                    }
                    None => self.log.push(line),
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(Some(st)) = self.child.try_wait() {
                        return Err(format!("terminal exited early ({st}): {}", self.log.join("\n")));
                    }
                }
                Err(_) => break,
            }
        }
        Ok(None)
    }

    /// Moves the lines received so far into the log.
    fn drain(&mut self) {
        while let Ok(line) = self.rx.try_recv() {
            self.log.push(line);
        }
    }

    fn first_frame_ms(&mut self) -> Result<Option<u64>, String> {
        Ok(self.wait_line("first_frame_ms=", Duration::from_secs(10))?.and_then(|v| v.trim().parse().ok()))
    }

    /// Kills the terminal and its children; returns their memory first.
    fn finish(mut self) -> (Vec<(String, Mem)>, Vec<String>) {
        let kids = descendants(self.pid);
        let kid_mem = kids.iter().map(|(p, n)| (n.clone(), memory_of(*p).unwrap_or_default())).collect();
        self.kill_all(&kids);
        while let Ok(line) = self.rx.try_recv() {
            self.log.push(line);
        }
        (kid_mem, std::mem::take(&mut self.log))
    }

    fn kill_all(&mut self, kids: &[(u32, String)]) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for (p, _) in kids {
            kill(*p);
        }
    }
}

/// A scenario that fails midway still kills the terminal: left running it
/// would hold the inherited output pipe of `cargo xtask` open.
impl Drop for Launched {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let kids = descendants(self.pid);
            self.kill_all(&kids);
        }
    }
}

fn print_header() {
    println!("  {:<30} {:>12} {:>12} {:>12}", "process", "private MB", "WS MB", "peak WS MB");
}

fn print_mem(label: &str, m: Mem, suffix: &str) {
    println!(
        "  {:<30} {:>12.1} {:>12.1} {:>12.1}{suffix}",
        label,
        mb(m.private),
        mb(m.working_set),
        mb(m.peak_working_set)
    );
}

fn print_children(kids: &[(String, Mem)]) {
    for (n, m) in kids {
        print_mem(n, *m, "   (child)");
    }
    let total: usize = kids.iter().map(|(_, m)| m.private).sum();
    println!("  children total private: {:.1} MB", mb(total));
}

fn print_first_frame(ms: Option<u64>) {
    match ms {
        Some(ms) => println!(
            "  first frame: {ms} ms (budget {FIRST_FRAME_BUDGET_MS} ms) {}",
            if ms <= FIRST_FRAME_BUDGET_MS { "OK" } else { "OVER" }
        ),
        None => println!("  first frame: not reported"),
    }
}

fn print_log(log: &[String]) {
    // `bench ` lines are sync points, already acted on.
    for l in log.iter().filter(|l| !l.trim().is_empty() && !l.starts_with("bench ")) {
        println!("  log: {l}");
    }
}

fn exe_name(exe: &Path) -> String {
    exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn bench_idle(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let mut t = Launched::spawn(&exe, &[])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let mem = sample(t.pid);
    let (kids, log) = t.finish();

    let budget = o.budget.unwrap_or(IDLE_BUDGET_MB);
    println!("mem-bench: 1 window, 1 tab, idle (settle {} s)", o.settle);
    print_header();
    print_mem(&exe_name(&exe), mem, "");
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);
    let ok = mb(mem.private) < budget;
    println!("  idle private budget {budget:.0} MB: {}", if ok { "PASS" } else { "FAIL" });
    Ok(ok)
}

/// Parsed `bench title=... cols=.. scrollback_lines=.. scrollback_heap_bytes=..`.
#[derive(Default)]
struct TermStats {
    cols: usize,
    lines: usize,
    heap_bytes: usize,
}

fn parse_stats(s: &str) -> TermStats {
    let mut st = TermStats::default();
    for kv in s.split_whitespace() {
        let Some((k, v)) = kv.split_once('=') else { continue };
        let v = v.parse().unwrap_or(0);
        match k {
            "cols" => st.cols = v,
            "scrollback_lines" => st.lines = v,
            "scrollback_heap_bytes" => st.heap_bytes = v,
            _ => {}
        }
    }
    st
}

/// Creates an empty `target\mem-bench\<name>` and writes a config there
/// that makes `xtask <task> <dir> <args...>` the shell, plus `extra` TOML.
/// Returns the directory to use as `APPDATA`.
fn bench_setup(name: &str, task: &str, args: &[String], extra: &str) -> Result<PathBuf, String> {
    let dir = workspace_root().join("target").join("mem-bench").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    // TOML literal strings: no escaping needed for Windows paths.
    let mut shell_args = format!("'{task}', '{}'", dir.display());
    for a in args {
        shell_args.push_str(&format!(", '{a}'"));
    }
    let config = format!(
        "[window]\nwidth = 1400\nheight = 800\n\n{extra}[shell]\nprogram = '{me}'\nargs = [{shell_args}]\n",
        me = me.display(),
    );
    std::fs::write(dir.join("brizna").join("config.toml"), config).map_err(|e| format!("write config: {e}"))?;
    Ok(dir)
}

fn scrollback_setup(o: &Opts) -> Result<PathBuf, String> {
    let lines = o.lines;
    bench_setup("scrollback", "emit-corpus", &[lines.to_string()], &format!("[scrollback]\nlines = {lines}\n\n"))
}

fn bench_scrollback(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let dir = scrollback_setup(o)?;
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);

    let signal = |name: &str| std::fs::write(dir.join(name), b"").map_err(|e| format!("signal {name}: {e}"));
    signal("start")?;
    let t0 = Instant::now();
    let done = t.wait_line("bench title=bench:done", Duration::from_secs(600))?;
    let ingest = t0.elapsed();
    let full = sample_stable(t.pid, Duration::from_secs(30));
    signal("clear")?;
    let cleared_line = t.wait_line("bench title=bench:cleared", Duration::from_secs(60))?;
    let cleared = sample_stable(t.pid, Duration::from_secs(30));
    let (kids, log) = t.finish();

    let Some(done) = done else {
        print_log(&log);
        return Err("the corpus never finished (no bench:done title)".into());
    };
    let stats = parse_stats(&done);
    let budget = o.budget.unwrap_or(SCROLLBACK_BUDGET_MB);
    let name = exe_name(&exe);
    println!("mem-bench: scrollback, {} corpus lines (settle {} s)", o.lines, o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    print_mem(&format!("{name} full scrollback"), full, "");
    print_mem(&format!("{name} after clear"), cleared, "");
    print_children(&kids);
    print_first_frame(first_frame);
    println!(
        "  terminal: {} cols, {} scrollback lines, {:.2} MB heap by Term accounting ({:.1} B/line)",
        stats.cols,
        stats.lines,
        mb(stats.heap_bytes),
        stats.heap_bytes as f64 / stats.lines.max(1) as f64
    );
    println!("  ingest: {:.1} s", ingest.as_secs_f64());
    if stats.lines + 64 < o.lines {
        println!("  WARNING: expected ~{} scrollback lines, got {}", o.lines, stats.lines);
    }
    print_log(&log);

    let added = mb(full.private.saturating_sub(idle.private));
    let ok = added < budget;
    println!("  scrollback private delta {added:.1} MB, budget {budget:.0} MB: {}", if ok { "PASS" } else { "FAIL" });
    match cleared_line {
        Some(_) => {
            let left = mb(cleared.private.saturating_sub(idle.private));
            let returned = left < RETURNED_SLACK_MB;
            println!(
                "  after clear: {left:.1} MB above idle, memory returned: {}",
                if returned { "yes" } else { "NO" }
            );
        }
        None => println!("  after clear: not observed (no bench:cleared title)"),
    }
    Ok(ok)
}

/// Opens the console output of the pseudo console we run in. The std handles
/// cannot be trusted: brizna starts shells with invalid std handles.
fn open_console() -> std::io::Result<std::fs::File> {
    use std::os::windows::io::AsRawHandle;
    let f = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$")?;
    unsafe {
        let h = HANDLE(f.as_raw_handle());
        let _ = SetConsoleOutputCP(65001);
        let mut mode = CONSOLE_MODE::default();
        let _ = GetConsoleMode(h, &mut mode);
        let _ = SetConsoleMode(h, mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
    }
    Ok(f)
}

fn wait_for_file(path: &Path) {
    while !path.exists() {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Visible rows of the pseudo console behind `out`.
fn console_rows(out: &std::fs::File) -> usize {
    use std::os::windows::io::AsRawHandle;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    let _ = unsafe { GetConsoleScreenBufferInfo(HANDLE(out.as_raw_handle()), &mut info) };
    (info.srWindow.Bottom - info.srWindow.Top + 1).max(1) as usize
}

/// Prints one screen of corpus text (no scrollback).
fn fill_screen(out: &mut std::fs::File, corpus: &mut Corpus, buf: &mut String) -> std::io::Result<()> {
    buf.clear();
    for _ in 0..console_rows(out) - 1 {
        corpus.line(buf);
    }
    out.write_all(buf.as_bytes())?;
    out.flush()?;
    buf.clear();
    Ok(())
}

/// Constant output for `ms` milliseconds without growing the scrollback:
/// one screen of corpus text after another, each from the top-left corner.
fn stream(out: &mut std::fs::File, corpus: &mut Corpus, buf: &mut String, ms: u64) -> std::io::Result<()> {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(ms) {
        out.write_all(b"\x1b[H")?;
        fill_screen(out, corpus, buf)?;
    }
    Ok(())
}

/// Warms the renderer before the idle sample: draws one screen of corpus
/// text and erases it. The instance buffer and the driver's upload memory
/// then exist both at idle and after the measured step, so the steps
/// compare like with like.
///
/// With `ascii` the corpus text loses its non-ASCII chars: its CJK words
/// would set up the font fallback before the idle sample.
fn warm_up(out: &mut std::fs::File, corpus: &mut Corpus, buf: &mut String, ascii: bool) -> std::io::Result<()> {
    if ascii {
        buf.clear();
        for _ in 0..console_rows(out) - 1 {
            corpus.line(buf);
        }
        buf.retain(|c| c.is_ascii());
        out.write_all(buf.as_bytes())?;
        buf.clear();
    } else {
        fill_screen(out, corpus, buf)?;
    }
    std::thread::sleep(Duration::from_millis(500));
    out.write_all(b"\x1b[H\x1b[2J")?;
    out.flush()
}

/// Sends commands to the `bench-shell` driver: `<dir>/cmd.<i>`, written
/// under a temporary name and renamed so the driver never reads half a file.
struct Commands {
    dir: PathBuf,
    next: usize,
}

impl Commands {
    fn send(&mut self, cmd: &str) -> Result<(), String> {
        let tmp = self.dir.join("cmd.tmp");
        std::fs::write(&tmp, cmd).map_err(|e| format!("write command: {e}"))?;
        std::fs::rename(&tmp, self.dir.join(format!("cmd.{}", self.next)))
            .map_err(|e| format!("send command: {e}"))?;
        self.next += 1;
        Ok(())
    }
}

/// The shell of the tabs, minimized, windows and fallback scenarios. Every
/// tab and pane runs it, so the first instance to create `<dir>/driver` is
/// the driver; the others print one line and stay idle. The driver warms
/// the renderer (with ASCII only after `ascii`), then runs `<dir>/cmd.0`,
/// `cmd.1`, ... in order: `title <name>` sets the title `bench:<name>`,
/// `fill` prints one screen of corpus text, `stream <ms>` keeps printing
/// screens of it for that long, `fallback` prints the fallback block and
/// sets the title `bench:fallback <CJK>`.
fn bench_shell(args: &[String]) -> Result<(), String> {
    let (dir, ascii) = match args {
        [dir] => (dir, false),
        [dir, a] if a == "ascii" => (dir, true),
        _ => return Err("bench-shell needs <dir> [ascii]".into()),
    };
    let dir = PathBuf::from(dir);
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let io = |e: std::io::Error| format!("write: {e}");
    let driver = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join("driver")).is_ok();
    if !driver {
        out.write_all(b"bench pane\r\n").map_err(io)?;
        out.flush().map_err(io)?;
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    let mut corpus = Corpus::new(1);
    let mut buf = String::with_capacity(16 * 1024);
    warm_up(&mut out, &mut corpus, &mut buf, ascii).map_err(io)?;
    for i in 0.. {
        let path = dir.join(format!("cmd.{i}"));
        wait_for_file(&path);
        let cmd = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        match cmd.split_once(' ') {
            Some(("title", name)) => {
                out.write_all(format!("\x1b]0;bench:{name}\x07").as_bytes()).map_err(io)?;
                out.flush().map_err(io)?;
            }
            Some(("stream", ms)) => {
                let ms = ms.parse().map_err(|_| format!("bench-shell: bad stream time {ms:?}"))?;
                stream(&mut out, &mut corpus, &mut buf, ms).map_err(io)?;
            }
            _ if cmd == "fill" => fill_screen(&mut out, &mut corpus, &mut buf).map_err(io)?,
            _ if cmd == "fallback" => {
                let [a, b, c] = screenshot::FALLBACK;
                let title = screenshot::FALLBACK_TITLE;
                out.write_all(format!("\r\n{a}\r\n{b}\r\n{c}\r\n\x1b]0;bench:fallback {title}\x07").as_bytes())
                    .map_err(io)?;
                out.flush().map_err(io)?;
            }
            // Ten reverse-video cells (filled with the foreground) at row 2,
            // column 3: `chrome-check` reads their color.
            _ if cmd == "block" => {
                out.write_all(b"\x1b[2;3H\x1b[7m          \x1b[0m").map_err(io)?;
                out.flush().map_err(io)?;
            }
            _ => return Err(format!("bench-shell: unknown command {cmd:?}")),
        }
    }
    Ok(())
}

/// Sends `title <op>#<n>` and waits for the app's `bench op=<op>` ack;
/// returns the rest of the ack line. ConPTY only forwards a title that
/// changed, hence the unique suffix.
fn bench_step(t: &mut Launched, cmds: &mut Commands, op: &str) -> Result<String, String> {
    cmds.send(&format!("title {op}#{}", cmds.next))?;
    match t.wait_line(&format!("bench op={op} "), Duration::from_secs(30))? {
        Some(rest) => Ok(rest),
        None => Err(format!("no ack for bench:{op} (no `bench op={op}` line)")),
    }
}

/// `ui_cpu_ms` and the other counters of a `bench:stats` ack.
struct Stats {
    at: Instant,
    frames: u64,
    ticks: u64,
    cpu_ms: u64,
}

fn bench_stats(t: &mut Launched, cmds: &mut Commands) -> Result<Stats, String> {
    let line = bench_step(t, cmds, "stats")?;
    let get = |k| field(&line, k).ok_or_else(|| format!("bad stats ack: {line}"));
    Ok(Stats { at: Instant::now(), frames: get("frames")?, ticks: get("ticks")?, cpu_ms: get("ui_cpu_ms")? })
}

fn bench_tabs(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let dir = bench_setup("tabs", "bench-shell", &[], "")?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    let threads_idle = named_threads(t.pid, "pty-");

    let mut steps = Vec::new();
    let mut spawn_ms = Vec::new();
    for (op, n) in [("tab-new", TABS), ("split", PANES)] {
        for i in 1..=n {
            let ack = bench_step(&mut t, &mut cmds, op)?;
            spawn_ms.extend(field(&ack, "spawn_ms"));
            steps.push((format!("{op} {i}"), sample_stable(t.pid, Duration::from_secs(30))));
        }
    }
    let peak_kids: Vec<Mem> = descendants(t.pid).iter().map(|(p, _)| memory_of(*p).unwrap_or_default()).collect();
    let threads_peak = named_threads(t.pid, "pty-");

    // A round of Ctrl+Tab through every tab, back to the newest: each tab's
    // frame is released as it is left.
    let before_round = steps[TABS + PANES - 1].1;
    for _ in 0..=TABS {
        bench_step(&mut t, &mut cmds, "tab-next")?;
    }
    let after_round = sample_stable(t.pid, Duration::from_secs(30));

    // Output in the driver's tab, which is hidden: no frames, a few ticks,
    // and its title reaches its tab only.
    let s0 = bench_stats(&mut t, &mut cmds)?;
    cmds.send(&format!("stream {STREAM_MS}"))?;
    let hidden_title = format!("hidden-tab#{}", cmds.next + 1);
    cmds.send(&format!("title {hidden_title}"))?;
    let seen = t.wait_line(&format!("bench title=bench:{hidden_title} "), Duration::from_secs(30))?.is_some();
    let s1 = bench_stats(&mut t, &mut cmds)?;
    let window = window_of(t.pid).map(window_title).unwrap_or_default();

    let mut close_ms = Vec::new();
    for _ in 0..TABS + PANES {
        let ack = bench_step(&mut t, &mut cmds, "close")?;
        close_ms.extend(field(&ack, "ms"));
    }
    let closed = sample_stable(t.pid, Duration::from_secs(30));
    let threads_closed = named_threads_settle(t.pid, "pty-", threads_idle, Duration::from_secs(10));
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: tabs, {TABS} tabs + {PANES} panes, then closed (settle {} s)", o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    let mut prev = idle;
    for (label, m) in &steps {
        let delta = mb(m.private) - mb(prev.private);
        print_mem(&format!("{name} {label}"), *m, &format!("   {delta:+.2} MB"));
        prev = *m;
    }
    print_mem(&format!("{name} after a tab-next round"), after_round, "");
    print_mem(&format!("{name} all closed"), closed, "");
    println!(
        "  children at the peak: {} processes, {:.1} MB private",
        peak_kids.len(),
        mb(peak_kids.iter().map(|m| m.private).sum())
    );
    println!("  children after closing:");
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);

    let after_tabs = steps[TABS - 1].1;
    let after_panes = steps[TABS + PANES - 1].1;
    let per_tab = mb(after_tabs.private.saturating_sub(idle.private)) / TABS as f64;
    let per_pane = mb(after_panes.private.saturating_sub(after_tabs.private)) / PANES as f64;
    let left = mb(closed.private.saturating_sub(idle.private));
    let tab_ok = per_tab < TAB_BUDGET_MB;
    let pane_ok = per_pane < PANE_BUDGET_MB;
    let returned = left < RETURNED_SLACK_MB;
    let verdict = |ok: bool| if ok { "PASS" } else { "FAIL" };
    println!("  per tab {per_tab:.2} MB, budget {TAB_BUDGET_MB:.0} MB: {}", verdict(tab_ok));
    println!("  per pane {per_pane:.2} MB, budget {PANE_BUDGET_MB:.0} MB: {}", verdict(pane_ok));
    println!("  after closing: {left:.1} MB above idle, memory returned: {}", if returned { "yes" } else { "NO" });

    let round = (mb(after_round.private) - mb(before_round.private)).abs();
    let round_ok = round <= ROUND_SLACK_MB;
    println!("  tab-next round: {round:.2} MB from before it (within {ROUND_SLACK_MB} MB): {}", verdict(round_ok));

    let hidden_ms = s1.at.duration_since(s0.at).as_millis() as u64;
    let (frames, ticks, cpu_ms) = (s1.frames - s0.frames, s1.ticks - s0.ticks, s1.cpu_ms - s0.cpu_ms);
    let frames_ok = frames == 0;
    // At most one tick per `TICK_EVERY` (250 ms) per pane with output (the
    // driver's), plus the first.
    let ticks_ok = ticks <= hidden_ms / 250 + 1;
    // GetThreadTimes counts in scheduler ticks (~15.6 ms).
    let cpu_ok = cpu_ms.saturating_mul(100) < hidden_ms;
    let title_ok = seen && !window.starts_with("bench:");
    println!("  hidden tab under output: {frames} frames over {hidden_ms} ms: {}", verdict(frames_ok));
    println!("  background ticks: {ticks} (at most 4 a second): {}", verdict(ticks_ok));
    println!("  UI thread CPU: {cpu_ms} ms (< 1 %): {}", verdict(cpu_ok));
    println!(
        "  hidden tab title seen: {}; window title {window:?} (the active tab's): {}",
        if seen { "yes" } else { "no" },
        verdict(title_ok)
    );

    let threads_ok = threads_idle == 2 && threads_peak == 2 + 2 * (TABS + PANES) && threads_closed == threads_idle;
    println!(
        "  pty-* threads: {threads_idle} idle, {threads_peak} at the peak, {threads_closed} after closing: {}",
        verdict(threads_ok)
    );
    println!("  spawn ms (tab-new, split): {spawn_ms:?}; close ms: {close_ms:?}");
    Ok(tab_ok && pane_ok && returned && round_ok && frames_ok && ticks_ok && cpu_ok && title_ok && threads_ok)
}

/// The visible top-level window of process `pid`.
fn window_of(pid: u32) -> Option<HWND> {
    struct Find {
        pid: u32,
        hwnd: Option<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let find = unsafe { &mut *(lp.0 as *mut Find) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == find.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            find.hwnd = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut find = Find { pid, hwnd: None };
    // Stopping early reports an error; the result is in `find`.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(std::ptr::from_mut(&mut find) as isize)) };
    find.hwnd
}

fn show(hwnd: HWND, cmd: SHOW_WINDOW_CMD) {
    let _ = unsafe { ShowWindow(hwnd, cmd) };
}

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Client size in physical px. xtask is not DPI aware, so without the
/// per-monitor context Windows would report it scaled to 96 DPI.
fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe {
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = GetClientRect(hwnd, &mut r);
        SetThreadDpiAwarenessContext(old);
    }
    ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
}

/// GPU memory of a process in bytes, summed over adapters.
#[derive(Clone, Copy, Default)]
struct Gpu {
    dedicated: u64,
    shared: u64,
}

impl Gpu {
    fn total(self) -> u64 {
        self.dedicated + self.shared
    }
}

/// Reads the `GPU Process Memory` counters of `pid` (instances are
/// `pid_<pid>_luid_<adapter>_phys_<n>`, one per adapter it uses). The
/// swapchain and the atlas live there, not in Private Bytes.
fn gpu_memory(pid: u32) -> Option<Gpu> {
    unsafe {
        let mut q = PDH_HQUERY::default();
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut q) != 0 {
            return None;
        }
        let (mut ded, mut shared) = (PDH_HCOUNTER::default(), PDH_HCOUNTER::default());
        let prefix = format!("pid_{pid}_");
        let gpu = (PdhAddEnglishCounterW(q, w!("\\GPU Process Memory(*)\\Dedicated Usage"), 0, &mut ded) == 0
            && PdhAddEnglishCounterW(q, w!("\\GPU Process Memory(*)\\Shared Usage"), 0, &mut shared) == 0
            && PdhCollectQueryData(q) == 0)
            .then(|| Some(Gpu { dedicated: counter_sum(ded, &prefix)?, shared: counter_sum(shared, &prefix)? }))
            .flatten();
        PdhCloseQuery(q);
        gpu
    }
}

/// Sum of the instances of a wildcard counter whose name starts with `prefix`.
unsafe fn counter_sum(c: PDH_HCOUNTER, prefix: &str) -> Option<u64> {
    // The instances can change between the size query and the read.
    for _ in 0..4 {
        let (mut size, mut count) = (0u32, 0u32);
        if unsafe { PdhGetFormattedCounterArrayW(c, PDH_FMT_LARGE, &mut size, &mut count, None) } != PDH_MORE_DATA {
            return None;
        }
        // Items first, then their names, in one buffer of `size` bytes.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        match unsafe { PdhGetFormattedCounterArrayW(c, PDH_FMT_LARGE, &mut size, &mut count, Some(items)) } {
            0 => {}
            PDH_MORE_DATA => continue,
            _ => return None,
        }
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        let sum = items
            .iter()
            .filter(|i| i.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA)
            .filter(|i| unsafe { i.szName.to_string() }.is_ok_and(|n| n.starts_with(prefix)))
            .map(|i| unsafe { i.FmtValue.Anonymous.largeValue }.max(0) as u64)
            .sum();
        return Some(sum);
    }
    None
}

/// Fields of a `key=value ...` line.
fn field(line: &str, key: &str) -> Option<u64> {
    line.split_whitespace().find_map(|kv| kv.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
}

fn print_gpu(label: &str, g: Option<Gpu>) {
    match g {
        Some(g) => println!(
            "  {:<30} {:>9.1} MB dedicated {:>9.1} MB shared {:>9.1} MB total",
            label,
            mb(g.dedicated as usize),
            mb(g.shared as usize),
            mb(g.total() as usize)
        ),
        None => println!("  {label:<30} GPU counters not available"),
    }
}

fn bench_minimized(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let dir = bench_setup("minimized", "bench-shell", &[], "")?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let visible = sample(t.pid);
    let visible_gpu = gpu_memory(t.pid);
    let Some(hwnd) = window_of(t.pid) else {
        let (_, log) = t.finish();
        print_log(&log);
        return Err("no visible window found for the terminal".into());
    };
    let (w, h) = client_size(hwnd);

    show(hwnd, SW_MINIMIZE);
    if !unsafe { IsIconic(hwnd) }.as_bool() {
        return Err("the window did not minimize".into());
    }
    if t.wait_line("bench op=minimized", Duration::from_secs(10))?.is_none() {
        return Err("the terminal did not see the minimize (no `bench op=minimized` line)".into());
    }
    let minimized = sample_stable(t.pid, Duration::from_secs(30));
    let minimized_gpu = gpu_memory(t.pid);
    // Constant output, then a title: a minimized window draws nothing, but
    // its background tick must still take the title.
    cmds.send(&format!("stream {STREAM_MS}"))?;
    let title = format!("hidden#{}", cmds.next + 1);
    cmds.send(&format!("title {title}"))?;
    let seen = t.wait_line(&format!("bench title=bench:{title} "), Duration::from_secs(30))?.is_some();
    let taskbar = window_title(hwnd);
    let after_output = sample_stable(t.pid, Duration::from_secs(30));
    let after_output_gpu = gpu_memory(t.pid);
    // Something else (a click on the taskbar button, focus moving to it)
    // restoring the window would make the steps above meaningless.
    if !unsafe { IsIconic(hwnd) }.as_bool() {
        return Err("the window was restored before the scenario restored it; run it again without touching the window".into());
    }
    show(hwnd, SW_RESTORE);
    let restore = t.wait_line("bench op=restored ", Duration::from_secs(10))?;
    let restored = sample_stable(t.pid, Duration::from_secs(30));
    let restored_gpu = gpu_memory(t.pid);

    // Cloaked (as on another virtual desktop): the app cloaks itself, since
    // another process cannot. Output and a title while cloaked, as above.
    bench_step(&mut t, &mut cmds, "cloak")?;
    let hooked = t.wait_line("bench op=cloaked", Duration::from_secs(10))?.is_some();
    let (mut cloaked, mut cloaked_gpu, mut cloak_title, mut uncloak) = (None, None, String::new(), None);
    if hooked {
        cmds.send(&format!("stream {STREAM_MS}"))?;
        let title = format!("cloaked#{}", cmds.next + 1);
        cmds.send(&format!("title {title}"))?;
        if t.wait_line(&format!("bench title=bench:{title} "), Duration::from_secs(30))?.is_some() {
            cloak_title = window_title(hwnd);
        }
        cloaked = Some(sample_stable(t.pid, Duration::from_secs(30)));
        cloaked_gpu = gpu_memory(t.pid);
        bench_step(&mut t, &mut cmds, "uncloak")?;
        uncloak = t.wait_line("bench op=uncloaked ", Duration::from_secs(10))?;
    }
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: minimized, {STREAM_MS} ms of output while minimized (settle {} s)", o.settle);
    print_header();
    print_mem(&format!("{name} visible"), visible, "");
    print_mem(&format!("{name} minimized"), minimized, "");
    print_mem(&format!("{name} minimized + output"), after_output, "");
    print_mem(&format!("{name} restored"), restored, "");
    if let Some(c) = cloaked {
        print_mem(&format!("{name} cloaked + output"), c, "");
    }
    print_children(&kids);
    print_gpu("GPU visible", visible_gpu);
    print_gpu("GPU minimized", minimized_gpu);
    print_gpu("GPU minimized + output", after_output_gpu);
    print_gpu("GPU restored", restored_gpu);
    if cloaked.is_some() {
        print_gpu("GPU cloaked + output", cloaked_gpu);
    }
    print_first_frame(first_frame);
    print_log(&log);
    let drop = |m: Mem| mb(visible.private) - mb(m.private);
    let drop_ws = |m: Mem| mb(visible.working_set) - mb(m.working_set);
    println!(
        "  drop when minimized: {:.2} MB private, {:.1} MB WS; after output: {:.2} MB private, {:.1} MB WS",
        drop(minimized),
        drop_ws(minimized),
        drop(after_output),
        drop_ws(after_output)
    );
    let verdict = |ok: bool| if ok { "PASS" } else { "FAIL" };

    // Two BGRA back buffers at the client size.
    let back_buffers = 2 * 4 * u64::from(w) * u64::from(h);
    let gpu_ok = match (visible_gpu, minimized_gpu) {
        (Some(v), Some(m)) => {
            let freed = v.total().saturating_sub(m.total());
            let ok = freed >= back_buffers;
            println!(
                "  GPU freed when minimized: {:.1} MB, back buffers {w}x{h}: {:.1} MB: {}",
                mb(freed as usize),
                mb(back_buffers as usize),
                verdict(ok)
            );
            ok
        }
        _ => {
            println!("  GPU freed when minimized: not measured");
            false
        }
    };
    let private_ok = minimized.private <= visible.private && after_output.private <= visible.private;
    println!("  private while minimized not above visible: {}", verdict(private_ok));
    let title_ok = seen && taskbar == format!("bench:{title}");
    println!("  title while minimized: window title {taskbar:?}: {}", verdict(title_ok));
    let restore_ok = match &restore {
        Some(line) => {
            let get = |k| field(line, k).unwrap_or(u64::MAX);
            let (frame_ms, hidden_ms, frames, ticks, cpu_ms) =
                (get("frame_ms"), get("hidden_ms"), get("frames_hidden"), get("ticks"), get("ui_cpu_ms"));
            let frames_ok = frames == 0;
            // GetThreadTimes counts in scheduler ticks (~15.6 ms).
            let cpu_ok = cpu_ms.saturating_mul(100) < hidden_ms;
            let fast = frame_ms < RESTORE_BUDGET_MS;
            println!("  frames while minimized: {frames} ({ticks} background ticks): {}", verdict(frames_ok));
            println!("  UI thread CPU while minimized: {cpu_ms} ms over {hidden_ms} ms (< 1 %): {}", verdict(cpu_ok));
            println!("  restore to first frame: {frame_ms} ms (budget {RESTORE_BUDGET_MS} ms): {}", verdict(fast));
            frames_ok && cpu_ok && fast
        }
        None => {
            println!("  restore: no `bench op=restored` line: FAIL");
            false
        }
    };
    let cloak_ok = match (&uncloak, cloaked) {
        (Some(line), Some(c)) => {
            let get = |k| field(line, k).unwrap_or(u64::MAX);
            let (hidden_ms, frames) = (get("hidden_ms"), get("frames_hidden"));
            let (ticks, cpu_ms) = (get("ticks"), get("ui_cpu_ms"));
            let frames_ok = frames == 0;
            // At most one tick per `TICK_EVERY` (250 ms), plus the first.
            let ticks_ok = ticks <= hidden_ms / 250 + 1;
            let cpu_ok = cpu_ms.saturating_mul(100) < hidden_ms;
            let title_ok = cloak_title.starts_with("bench:cloaked#");
            let private_ok = c.private <= restored.private.max(visible.private);
            println!("  frames while cloaked: {frames} over {hidden_ms} ms: {}", verdict(frames_ok));
            println!("  background ticks while cloaked: {ticks} (at most 4 a second): {}", verdict(ticks_ok));
            println!("  UI thread CPU while cloaked: {cpu_ms} ms (< 1 %): {}", verdict(cpu_ok));
            println!("  title while cloaked: window title {cloak_title:?}: {}", verdict(title_ok));
            println!("  private while cloaked not above visible: {}", verdict(private_ok));
            frames_ok && ticks_ok && cpu_ok && title_ok && private_ok
        }
        _ => {
            println!(
                "  cloaked: {}: FAIL",
                if hooked { "no `bench op=uncloaked` line" } else { "the hook did not report the cloak" }
            );
            false
        }
    };
    Ok(gpu_ok && private_ok && title_ok && restore_ok && cloak_ok)
}

/// GPU memory difference `b − a` in MB, if both were read.
fn gpu_delta(a: Option<Gpu>, b: Option<Gpu>) -> Option<f64> {
    Some((b?.total() as f64 - a?.total() as f64) / (1024.0 * 1024.0))
}

fn bench_windows(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let dir = bench_setup("windows", "bench-shell", &[], "")?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    let idle_gpu = gpu_memory(t.pid);
    let threads_idle = named_threads(t.pid, "pty-");

    let mut steps = Vec::new();
    let mut open_ms = Vec::new();
    let mut newest = None;
    for _ in 0..WINDOWS {
        let ack = bench_step(&mut t, &mut cmds, "window-new")?;
        if ack.contains("failed") {
            return Err(format!("bench:window-new failed: {ack}"));
        }
        open_ms.extend(field(&ack, "ms"));
        newest = field(&ack, "hwnd");
        steps.push((sample_stable(t.pid, Duration::from_secs(30)), gpu_memory(t.pid)));
    }
    let threads_peak = named_threads(t.pid, "pty-");
    let newest = HWND(newest.ok_or("no hwnd in the window-new ack")? as isize as *mut _);
    let (w, h) = client_size(newest);

    // Minimizing the newest window trims its surface only: the first one
    // is still visible, so the shared GPU state stays.
    show(newest, SW_MINIMIZE);
    let minimized = t.wait_line("bench op=minimized ", Duration::from_secs(10))?;
    let minimized_mem = sample_stable(t.pid, Duration::from_secs(30));
    let minimized_gpu = gpu_memory(t.pid);
    show(newest, SW_RESTORE);
    let restore = t.wait_line("bench op=restored ", Duration::from_secs(10))?;
    let restored = sample_stable(t.pid, Duration::from_secs(30));
    let restored_gpu = gpu_memory(t.pid);

    let mut close_ms = Vec::new();
    for _ in 0..WINDOWS {
        let ack = bench_step(&mut t, &mut cmds, "window-close")?;
        close_ms.extend(field(&ack, "ms"));
    }
    let closed = sample_stable(t.pid, Duration::from_secs(30));
    let closed_gpu = gpu_memory(t.pid);
    let threads_closed = named_threads_settle(t.pid, "pty-", threads_idle, Duration::from_secs(10));
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: windows, {WINDOWS} extra windows, the newest minimized, then closed (settle {} s)", o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    let mut prev = idle;
    for (i, (m, _)) in steps.iter().enumerate() {
        let delta = mb(m.private) - mb(prev.private);
        print_mem(&format!("{name} window-new {}", i + 1), *m, &format!("   {delta:+.2} MB"));
        prev = *m;
    }
    print_mem(&format!("{name} newest minimized"), minimized_mem, "");
    print_mem(&format!("{name} restored"), restored, "");
    print_mem(&format!("{name} all closed"), closed, "");
    print_children(&kids);
    print_gpu("GPU idle", idle_gpu);
    for (i, (_, g)) in steps.iter().enumerate() {
        print_gpu(&format!("GPU window-new {}", i + 1), *g);
    }
    print_gpu("GPU newest minimized", minimized_gpu);
    print_gpu("GPU restored", restored_gpu);
    print_gpu("GPU all closed", closed_gpu);
    print_first_frame(first_frame);
    print_log(&log);
    let verdict = |ok: bool| if ok { "PASS" } else { "FAIL" };

    let after = steps[WINDOWS - 1];
    let per_window = mb(after.0.private.saturating_sub(idle.private)) / WINDOWS as f64;
    let window_ok = per_window < WINDOW_BUDGET_MB;
    println!("  per window {per_window:.2} MB, budget {WINDOW_BUDGET_MB:.0} MB: {}", verdict(window_ok));
    match gpu_delta(idle_gpu, after.1) {
        Some(d) => println!("  GPU memory per window: {:.1} MB (recorded, not budgeted)", d / WINDOWS as f64),
        None => println!("  GPU memory per window: not measured"),
    }
    let left = mb(closed.private.saturating_sub(idle.private));
    let returned = left < RETURNED_SLACK_MB;
    println!("  after closing: {left:.2} MB above idle, memory returned: {}", if returned { "yes" } else { "NO" });
    if let Some(d) = gpu_delta(idle_gpu, closed_gpu) {
        println!("  GPU after closing: {d:+.1} MB from idle");
    }

    let minimize_ok = match &minimized {
        Some(line) => {
            let ok = field(line, "gpu_trim") == Some(0);
            println!("  newest minimized, the shared GPU state kept: {line}: {}", verdict(ok));
            ok
        }
        None => {
            println!("  minimize: no `bench op=minimized` line: FAIL");
            false
        }
    };
    let back_buffers = 2 * 4 * u64::from(w) * u64::from(h);
    match gpu_delta(minimized_gpu, after.1) {
        Some(d) => println!(
            "  GPU freed by the minimize: {d:.1} MB (its back buffers {w}x{h}: {:.1} MB)",
            mb(back_buffers as usize)
        ),
        None => println!("  GPU freed by the minimize: not measured"),
    }
    let restore_ok = match &restore {
        Some(line) => {
            let get = |k| field(line, k).unwrap_or(u64::MAX);
            let (frame_ms, frames) = (get("frame_ms"), get("frames_hidden"));
            let ok = frame_ms < RESTORE_BUDGET_MS && frames == 0;
            println!(
                "  restore to first frame: {frame_ms} ms (budget {RESTORE_BUDGET_MS} ms), {frames} frames while minimized: {}",
                verdict(ok)
            );
            ok
        }
        None => {
            println!("  restore: no `bench op=restored` line: FAIL");
            false
        }
    };

    let threads_ok = threads_idle == 2 && threads_peak == 2 + 2 * WINDOWS && threads_closed == threads_idle;
    println!(
        "  pty-* threads: {threads_idle} idle, {threads_peak} at the peak, {threads_closed} after closing: {}",
        verdict(threads_ok)
    );
    println!("  window-new ms: {open_ms:?}; window-close ms: {close_ms:?}");
    Ok(window_ok && returned && minimize_ok && restore_ok && threads_ok)
}

fn bench_fallback(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let extra = format!("[font]\nfallback = ['{}']\n\n", screenshot::NERD_FONT);
    let dir = bench_setup("fallback", "bench-shell", &["ascii".into()], &extra)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    t.drain();
    const READY: &str = "font: fallback ready in ";
    let early = t.log.iter().any(|l| l.starts_with(READY));

    cmds.send("fallback")?;
    let seen = t.wait_line("bench title=bench:fallback ", Duration::from_secs(30))?;
    // Set up when the first frame with the block draws.
    let ready = if early { None } else { t.wait_line(READY, Duration::from_secs(10))? };
    let used = sample_stable(t.pid, Duration::from_secs(30));
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: fallback, first use (settle {} s)", o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    print_mem(&format!("{name} after the fallback block"), used, "");
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);
    let verdict = |ok: bool| if ok { "PASS" } else { "FAIL" };
    let title_ok = seen.as_deref().is_some_and(|rest| rest.starts_with(screenshot::FALLBACK_TITLE));
    println!("  CJK title {:?} reached the tab: {}", seen.unwrap_or_default(), verdict(title_ok));
    let ready_ok = !early && ready.is_some();
    match (&ready, early) {
        (_, true) => println!("  DirectWrite was set up before the idle sample: FAIL"),
        (Some(ms), _) => println!("  DirectWrite set up on first use, in {}: PASS", ms.trim()),
        (None, _) => println!("  DirectWrite set-up not logged: FAIL"),
    }
    let budget = o.budget.unwrap_or(FALLBACK_BUDGET_MB);
    let added = mb(used.private) - mb(idle.private);
    let ok = added < budget;
    println!("  first use private delta {added:+.2} MB, budget {budget:.0} MB: {}", verdict(ok));
    Ok(ok && ready_ok && title_ok)
}

/// The shell of the scrollback scenario: draws and erases one screen of
/// corpus text (warming the renderer for the idle sample), waits for
/// `<dir>/start`, prints
/// `lines` corpus lines, sets the title `bench:done`, waits for
/// `<dir>/clear`, clears screen and scrollback, sets `bench:cleared` and
/// then stays alive until killed.
fn emit_corpus(args: &[String]) -> Result<(), String> {
    let [dir, lines] = args else { return Err("emit-corpus needs <dir> <lines>".into()) };
    let dir = PathBuf::from(dir);
    let lines: usize = lines.parse().map_err(|_| "emit-corpus: bad line count")?;
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let io = |e: std::io::Error| format!("write: {e}");

    let mut corpus = Corpus::new(1);
    let mut buf = String::with_capacity(128 * 1024);
    warm_up(&mut out, &mut corpus, &mut buf, false).map_err(io)?;

    wait_for_file(&dir.join("start"));
    for i in 0..lines {
        corpus.line(&mut buf);
        if i % 1024 == 1023 {
            out.write_all(buf.as_bytes()).map_err(io)?;
            buf.clear();
        }
    }
    buf.push_str("\x1b]0;bench:done\x07");
    out.write_all(buf.as_bytes()).map_err(io)?;
    out.flush().map_err(io)?;

    wait_for_file(&dir.join("clear"));
    out.write_all(b"\x1b[H\x1b[2J\x1b[3J\x1b]0;bench:cleared\x07").map_err(io)?;
    out.flush().map_err(io)?;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("mem-bench") => parse(&args[1..]).and_then(|o| match o.scenario {
            Scenario::Idle => bench_idle(&o),
            Scenario::Scrollback => bench_scrollback(&o),
            Scenario::Tabs => bench_tabs(&o),
            Scenario::Minimized => bench_minimized(&o),
            Scenario::Windows => bench_windows(&o),
            Scenario::Fallback => bench_fallback(&o),
        }),
        Some("emit-corpus") => emit_corpus(&args[1..]).map(|()| true),
        Some("bench-shell") => bench_shell(&args[1..]).map(|()| true),
        Some("screenshot") => screenshot::screenshot(&args[1..]),
        Some("chrome-check") => chrome::chrome_check(&args[1..]),
        Some("window-check") => window_check::window_check(&args[1..]),
        Some("theme-sample") => screenshot::theme_sample().map(|()| true),
        Some("glyph-sample") => screenshot::glyph_sample().map(|()| true),
        Some("ui-sample") => screenshot::ui_sample().map(|()| true),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::from(2)
        }
    }
}
