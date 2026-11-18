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

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    GetConsoleMode, GetConsoleScreenBufferInfo, SetConsoleMode, SetConsoleOutputCP,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ, TerminateProcess,
};

/// Budgets from docs/ROADMAP.md.
const IDLE_BUDGET_MB: f64 = 35.0;
const SCROLLBACK_BUDGET_MB: f64 = 15.0;
const FIRST_FRAME_BUDGET_MS: u64 = 150;
const SCROLLBACK_LINES: usize = 100_000;
/// Memory still held after a clear below this counts as "returned".
const RETURNED_SLACK_MB: f64 = 1.0;

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  mem-bench [--scenario idle|scrollback] [--lines <n>] [--no-build]
            [--settle <secs>] [--exe <path>] [--budget <MB>]
      Launch the terminal and check its RAM against the budget.
      idle (default): 1 window, 1 tab, shell idle (< 35 MB).
      scrollback: memory added by <n> lines of scrollback (default 100000,
      < 15 MB), and whether a clear gives it back.
  emit-corpus <dir> <lines>
      Internal: the shell used by the scrollback scenario.
";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Idle,
    Scrollback,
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
                    _ => return Err("--scenario needs idle or scrollback".into()),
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
        Ok(Self { child, pid, rx, log: Vec::new() })
    }

    /// Waits for a stderr line starting with `prefix` and returns the rest.
    /// Other lines go to the log.
    fn wait_line(&mut self, prefix: &str, timeout: Duration) -> Result<Option<String>, String> {
        let t0 = Instant::now();
        while t0.elapsed() < timeout {
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => match line.strip_prefix(prefix) {
                    Some(rest) => return Ok(Some(rest.to_string())),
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

    fn first_frame_ms(&mut self) -> Result<Option<u64>, String> {
        Ok(self.wait_line("first_frame_ms=", Duration::from_secs(10))?.and_then(|v| v.trim().parse().ok()))
    }

    /// Kills the terminal and its children; returns their memory first.
    fn finish(mut self) -> (Vec<(String, Mem)>, Vec<String>) {
        let kids = descendants(self.pid);
        let kid_mem = kids.iter().map(|(p, n)| (n.clone(), memory_of(*p).unwrap_or_default())).collect();
        let _ = self.child.kill();
        let _ = self.child.wait();
        for (p, _) in &kids {
            kill(*p);
        }
        while let Ok(line) = self.rx.try_recv() {
            self.log.push(line);
        }
        (kid_mem, self.log)
    }
}

fn print_header() {
    println!("  {:<26} {:>12} {:>12} {:>12}", "process", "private MB", "WS MB", "peak WS MB");
}

fn print_mem(label: &str, m: Mem, suffix: &str) {
    println!(
        "  {:<26} {:>12.1} {:>12.1} {:>12.1}{suffix}",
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
    for l in log.iter().filter(|l| !l.trim().is_empty()) {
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

/// Writes a config that makes `xtask emit-corpus` the shell. Returns the
/// directory to use as `APPDATA`.
fn scrollback_setup(o: &Opts) -> Result<PathBuf, String> {
    let dir = workspace_root().join("target").join("mem-bench").join("scrollback");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    // TOML literal strings: no escaping needed for Windows paths.
    let config = format!(
        "[window]\nwidth = 1400\nheight = 800\n\n[scrollback]\nlines = {lines}\n\n\
         [shell]\nprogram = '{me}'\nargs = ['emit-corpus', '{dir}', '{lines}']\n",
        lines = o.lines,
        me = me.display(),
        dir = dir.display(),
    );
    std::fs::write(dir.join("brizna").join("config.toml"), config).map_err(|e| format!("write config: {e}"))?;
    Ok(dir)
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

    let mut corpus = brizna_term::corpus::Corpus::new(1);
    let mut buf = String::with_capacity(128 * 1024);

    // Warm the renderer before the idle sample: draw one screen of corpus
    // text (no scrollback) and erase it. The instance buffer and the
    // driver's upload memory then exist both at idle and after the clear, so
    // the clear compares like with like.
    let rows = {
        use std::os::windows::io::AsRawHandle;
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        let _ = unsafe { GetConsoleScreenBufferInfo(HANDLE(out.as_raw_handle()), &mut info) };
        (info.srWindow.Bottom - info.srWindow.Top + 1).max(1) as usize
    };
    for _ in 0..rows - 1 {
        corpus.line(&mut buf);
    }
    out.write_all(buf.as_bytes()).map_err(io)?;
    out.flush().map_err(io)?;
    std::thread::sleep(Duration::from_millis(500));
    out.write_all(b"\x1b[H\x1b[2J").map_err(io)?;
    out.flush().map_err(io)?;
    buf.clear();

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
        }),
        Some("emit-corpus") => emit_corpus(&args[1..]).map(|()| true),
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
