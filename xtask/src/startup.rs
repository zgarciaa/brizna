//! `mem-bench --scenario startup`: the first frame of one or more builds.
//!
//! Launches each exe 20 times, alternated, and closes each launch
//! once its first frame is on screen. One more launch goes first and is
//! shown apart: it pays for what the machine had not loaded yet. Per exe it
//! reports the median, the maximum and how many launches missed the budget,
//! and for those the `startup <mark>` lines of the app next to the medians
//! of the same marks, so the step that took longer stands out.
//!
//! The app counts from its `main`. What Windows does before it (creating
//! the process, loading the DLLs, the antivirus) shows only in the time
//! from the launch, reported beside it and not budgeted.
//!
//! Each launch also has how busy the whole machine was in the pause before
//! it, with no brizna running: a slow launch on a busy machine says little
//! about brizna.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::GetSystemTimes;

use crate::{
    FIRST_FRAME_BUDGET_MS, Launched, Opts, WRONG_HOST, bench_dir, conpty, idle_config, misses_first_frame, terminal_exe,
};

/// Launches of each exe, besides the round's first, unless `--launches`.
const LAUNCHES: usize = 20;
/// Between launches: the last one's processes are gone by then.
const PAUSE: Duration = Duration::from_secs(1);

/// The flags only this scenario has.
#[derive(Default)]
pub struct Options {
    /// Every `--exe`; none: the local release build.
    pub exes: Vec<PathBuf>,
    /// `--launches`, or `LAUNCHES`.
    pub launches: Option<usize>,
    /// `--pause`, or `PAUSE`.
    pub pause: Option<Duration>,
    /// `--fresh`: a new copy of the exe for each launch.
    pub fresh: bool,
}

struct Launch {
    /// From the app's `main` to its first frame.
    ms: u64,
    /// From just before the process was created to its first frame.
    from_launch: u64,
    /// CPU in use on the whole machine in the pause before it, in %.
    busy: u64,
    marks: Vec<(String, u64)>,
}

struct Summary {
    median: f64,
    max: u64,
    over: usize,
}

/// `None` with no launches.
fn summary(ms: &[u64]) -> Option<Summary> {
    Some(Summary {
        median: median(ms)?,
        max: *ms.iter().max()?,
        over: ms.iter().filter(|&&v| misses_first_frame(v)).count(),
    })
}

fn median(v: &[u64]) -> Option<f64> {
    let mut v = v.to_vec();
    v.sort_unstable();
    let mid = v.len() / 2;
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[mid] as f64),
        _ => Some((v[mid - 1] + v[mid]) as f64 / 2.0),
    }
}

/// `startup <mark>: <n> ms`.
fn parse_mark(line: &str) -> Option<(String, u64)> {
    let (what, ms) = line.strip_prefix("startup ")?.rsplit_once(": ")?;
    Some((what.to_string(), ms.trim().strip_suffix(" ms")?.parse().ok()?))
}

/// The marks as one line: `window created 31, renderer ready 95`.
fn marks_line<T: std::fmt::Display>(marks: impl IntoIterator<Item = (String, T)>) -> String {
    let v: Vec<String> = marks.into_iter().map(|(what, ms)| format!("{what} {ms}")).collect();
    if v.is_empty() { "no startup marks".into() } else { v.join(", ") }
}

/// The median of each mark, in the order the app prints them.
fn mark_medians(launches: &[Launch]) -> Vec<(String, f64)> {
    let Some(first) = launches.first() else { return Vec::new() };
    let of = |what: &str| -> Vec<u64> {
        launches.iter().flat_map(|l| &l.marks).filter(|(w, _)| w == what).map(|(_, ms)| *ms).collect()
    };
    first.marks.iter().filter_map(|(what, _)| Some((what.clone(), median(&of(what))?))).collect()
}

/// Idle and total CPU time of the machine since it started.
fn system_times() -> (u64, u64) {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // The kernel time includes the idle one.
    let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
    let t = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    (t(idle), t(kernel) + t(user))
}

/// Sleeps for `d`; returns how busy the machine was meanwhile, in %.
fn pause_busy(d: Duration) -> u64 {
    let (idle0, total0) = system_times();
    std::thread::sleep(d);
    let (idle, total) = system_times();
    let (idle, total) = (idle - idle0, total - total0);
    (total.saturating_sub(idle) * 100).checked_div(total).unwrap_or(0)
}

/// Copies the exe and the ConPTY files beside it into the new folder `to`.
fn fresh_copy(exe: &Path, to: &Path) -> Result<PathBuf, String> {
    let from = exe.parent().ok_or("the exe has no folder")?;
    let name = exe.file_name().ok_or("--exe is not a file")?;
    std::fs::create_dir_all(to).map_err(|e| format!("create {}: {e}", to.display()))?;
    for f in [name, "conpty.dll".as_ref(), "OpenConsole.exe".as_ref()] {
        let src = from.join(f);
        if src.is_file() {
            std::fs::copy(&src, to.join(f)).map_err(|e| format!("copy {}: {e}", src.display()))?;
        }
    }
    Ok(to.join(name))
}

fn launch(exe: &Path, appdata: &Path, busy: u64) -> Result<Launch, String> {
    let t0 = Instant::now();
    let mut t = Launched::spawn(exe, &[("APPDATA", appdata)])?;
    let ms = t.first_frame_ms()?.ok_or_else(|| format!("{}: no first frame", exe.display()))?;
    let from_launch = t0.elapsed().as_millis() as u64;
    let (kids, log) = t.finish();
    if !kids.iter().any(|(n, _)| n.eq_ignore_ascii_case(conpty().host())) {
        println!("  conpty: FAIL, asked for {} ({})", conpty().key(), conpty().host());
        WRONG_HOST.store(true, Ordering::Relaxed);
    }
    Ok(Launch { ms, from_launch, busy, marks: log.iter().filter_map(|l| parse_mark(l)).collect() })
}

pub fn bench(o: &Opts) -> Result<bool, String> {
    let mut exes = Vec::new();
    if o.startup.exes.is_empty() {
        exes.push(terminal_exe(o)?);
    }
    for exe in &o.startup.exes {
        exes.push(terminal_exe(&Opts { exe: Some(exe.clone()), startup: Options::default(), ..*o })?);
    }
    let appdata = idle_config("startup")?;
    let copies = bench_dir("startup-copies");
    let _ = std::fs::remove_dir_all(&copies);
    let pause = o.startup.pause.unwrap_or(PAUSE);
    let count = o.startup.launches.unwrap_or(LAUNCHES);

    let mut n = 0;
    let mut run = |exe: &Path| {
        n += 1;
        if !o.startup.fresh {
            let busy = pause_busy(pause);
            return launch(exe, &appdata, busy);
        }
        let dir = copies.join(n.to_string());
        let copy = fresh_copy(exe, &dir)?;
        let busy = pause_busy(pause);
        let r = launch(&copy, &appdata, busy);
        let _ = std::fs::remove_dir_all(&dir);
        r
    };
    let first = run(&exes[0])?;
    let mut launches: Vec<Vec<Launch>> = exes.iter().map(|_| Vec::new()).collect();
    for _ in 0..count {
        for (exe, l) in exes.iter().zip(&mut launches) {
            l.push(run(exe)?);
        }
    }

    println!(
        "mem-bench: startup, {count} launches of each exe, alternated, {} s apart{}, conpty {}",
        pause.as_secs(),
        if o.startup.fresh { ", a fresh copy each" } else { "" },
        conpty().key()
    );
    println!("  the round's first launch, of [1], not counted below: {} ms", first.ms);
    println!(
        "    from the launch: {} ms; machine {} % busy; {}",
        first.from_launch,
        first.busy,
        marks_line(first.marks)
    );
    let mut ok = true;
    let mut base = None;
    for (i, (exe, l)) in exes.iter().zip(&launches).enumerate() {
        let ms: Vec<u64> = l.iter().map(|l| l.ms).collect();
        let from_launch: Vec<u64> = l.iter().map(|l| l.from_launch).collect();
        let (Some(s), Some(wall)) = (summary(&ms), summary(&from_launch)) else { continue };
        println!("  [{}] {}", i + 1, exe.display());
        println!("    first frames: {}", ms.iter().map(u64::to_string).collect::<Vec<_>>().join(" "));
        let versus = base.map(|b| format!(" ({:+} against [1])", s.median - b)).unwrap_or_default();
        println!("    median {} ms{versus}, max {} ms", s.median, s.max);
        println!("    from the launch: median {} ms, max {} ms", wall.median, wall.max);
        let busy: Vec<u64> = l.iter().map(|l| l.busy).collect();
        println!("    machine busy before each, %: {}", busy.iter().map(u64::to_string).collect::<Vec<_>>().join(" "));
        println!("    medians of the marks: {}", marks_line(mark_medians(l)));
        for (k, slow) in l.iter().enumerate().filter(|(_, l)| misses_first_frame(l.ms)) {
            println!(
                "    launch {}, {} ms, machine {} % busy: {}",
                k + 1,
                slow.ms,
                slow.busy,
                marks_line(slow.marks.iter().cloned())
            );
        }
        println!(
            "    over the budget (< {FIRST_FRAME_BUDGET_MS} ms): {} of {count}: {}",
            s.over,
            if s.over == 0 { "PASS" } else { "FAIL" }
        );
        ok &= s.over == 0;
        base = base.or(Some(s.median));
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_of_fixed_numbers() {
        let s = summary(&[110, 203, 102, 150, 149]).unwrap();
        assert_eq!((s.median, s.max, s.over), (149.0, 203, 2));
        let s = summary(&[108, 104, 111, 102]).unwrap();
        assert_eq!((s.median, s.max, s.over), (106.0, 111, 0));
        assert!(summary(&[]).is_none());
    }

    #[test]
    fn marks() {
        assert_eq!(parse_mark("startup renderer ready: 95 ms"), Some(("renderer ready".into(), 95)));
        assert_eq!(parse_mark("first_frame_ms=95"), None);
        let launch = |a, b| Launch { ms: b, from_launch: b, busy: 0, marks: vec![("a".into(), a), ("b".into(), b)] };
        let m = mark_medians(&[launch(1, 10), launch(3, 30), launch(2, 90)]);
        assert_eq!(m, [("a".to_string(), 2.0), ("b".to_string(), 30.0)]);
        assert_eq!(marks_line(m), "a 2, b 30");
    }
}
