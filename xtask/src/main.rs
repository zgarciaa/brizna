//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! mem-bench: launches the terminal, waits for the shell to go idle and
//! reports Private Bytes / Working Set of the terminal process (checked
//! against the budget) and of its children (informational).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ, TerminateProcess,
};

/// Idle budget for 1 window / 1 tab (docs/ROADMAP.md).
const IDLE_BUDGET_MB: f64 = 35.0;
const FIRST_FRAME_BUDGET_MS: u64 = 150;

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  mem-bench [--no-build] [--settle <secs>] [--exe <path>] [--budget <MB>]
      Launch the terminal, wait for the shell to settle and check RAM.
";

struct Opts {
    build: bool,
    settle: u64,
    exe: Option<PathBuf>,
    budget: f64,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts { build: true, settle: 5, exe: None, budget: IDLE_BUDGET_MB };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-build" => o.build = false,
            "--settle" => o.settle = it.next().and_then(|v| v.parse().ok()).ok_or("--settle needs seconds")?,
            "--exe" => o.exe = Some(it.next().ok_or("--exe needs a path")?.into()),
            "--budget" => o.budget = it.next().and_then(|v| v.parse().ok()).ok_or("--budget needs MB")?,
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

fn mem_bench(o: Opts) -> Result<bool, String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let exe = match &o.exe {
        Some(p) => p.clone(),
        None => {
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
            root.join("target").join("release").join("brizna.exe")
        }
    };

    let mut child = Command::new(&exe)
        .env("BRIZNA_BENCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("launch {}: {e}", exe.display()))?;
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });

    let t0 = Instant::now();
    let mut first_frame_ms = None;
    let mut log = Vec::new();
    while first_frame_ms.is_none() && t0.elapsed() < Duration::from_secs(10) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => match line.strip_prefix("first_frame_ms=") {
                Some(v) => first_frame_ms = v.trim().parse::<u64>().ok(),
                None => log.push(line),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(Some(st)) = child.try_wait() {
                    return Err(format!("terminal exited early ({st}): {}", log.join("\n")));
                }
            }
            Err(_) => break,
        }
    }

    std::thread::sleep(Duration::from_secs(o.settle));
    let mut mem = Mem::default();
    for _ in 0..5 {
        if let Some(m) = memory_of(pid) {
            mem = m;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    let kids = descendants(pid);
    let kid_mem: Vec<_> = kids.iter().map(|(p, n)| (n.clone(), memory_of(*p).unwrap_or_default())).collect();

    let _ = child.kill();
    let _ = child.wait();
    for (p, _) in &kids {
        kill(*p);
    }
    while let Ok(line) = rx.try_recv() {
        log.push(line);
    }

    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    println!("mem-bench: 1 window, 1 tab, idle (settle {} s)", o.settle);
    println!("  {:<22} {:>12} {:>12} {:>12}", "process", "private MB", "WS MB", "peak WS MB");
    println!(
        "  {:<22} {:>12.1} {:>12.1} {:>12.1}",
        name,
        mb(mem.private),
        mb(mem.working_set),
        mb(mem.peak_working_set)
    );
    for (n, m) in &kid_mem {
        println!("  {:<22} {:>12.1} {:>12.1} {:>12.1}   (child)", n, mb(m.private), mb(m.working_set), mb(m.peak_working_set));
    }
    let kids_private: usize = kid_mem.iter().map(|(_, m)| m.private).sum();
    println!("  children total private: {:.1} MB", mb(kids_private));
    match first_frame_ms {
        Some(ms) => println!(
            "  first frame: {ms} ms (budget {FIRST_FRAME_BUDGET_MS} ms) {}",
            if ms <= FIRST_FRAME_BUDGET_MS { "OK" } else { "OVER" }
        ),
        None => println!("  first frame: not reported"),
    }
    for l in log.iter().filter(|l| !l.trim().is_empty()) {
        println!("  log: {l}");
    }
    let ok = mb(mem.private) < o.budget;
    println!("  idle private budget {:.0} MB: {}", o.budget, if ok { "PASS" } else { "FAIL" });
    Ok(ok)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("mem-bench") => parse(&args[1..]).and_then(mem_bench),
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
