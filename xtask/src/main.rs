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
//! - `blocks`: `bench-shell` prints 10k command blocks with OSC 133 marks
//!   and the same output without them; the per-block cost is the
//!   difference. `bench:blocks` reads the `BlockList` (Phase 3), and
//!   `bench:prompt-prev` / `prompt-next` walk every prompt with the
//!   Ctrl+Shift+Up / Down jumps.
//! - `search`: 100k lines, then `bench:search`, `bench:search-next` and
//!   `bench:search-close`, then `bench:palette` (its filter typed a char
//!   at a time) and `bench:palette-close`.
//!   Esc leaves the view on the last match, in cold pages:
//!   `bench:scroll-end` takes it back to the bottom, which frees their
//!   decode cache, before the closed sample. The search runs twice: the
//!   first may keep up to the search's budget (paid once), the second
//!   nothing more.
//! - `links`: 100k lines with an OSC 8 link each, like `scrollback`.
//! - `quick-select`: a full screen of paths, then `bench:quick-select` and
//!   `bench:quick-close` a few times: the time to the labels and the memory,
//!   open and closed. Then output while it is open, which draws no frames,
//!   and after it closes, which does.
//! - `throughput`: `bench-shell` floods 100 MiB of corpus text with a
//!   `bench:ping` title in the stream every 250 ms. Reports MB/s, the
//!   longest frame, the slowest ping and the memory after a clear.
//! - `latency`: the shell is a real pwsh with the shell integration, driven
//!   by `bench-attach` (attached to pwsh's console); 200 chars, each
//!   followed by a Backspace, through `bench:key`: typed into the editor,
//!   then, in a second launch with the editor off, echoed by the shell.
//!   Reports p50, p99 and max from the key to the present that shows it.
//! - `emoji`: 200 lines of emoji after an ASCII-only warm-up, the glyph
//!   atlases (`bench:atlas`) at idle, with them drawn and minimized.
//! - `startup`: the first frames of one or more exes, launched in turns
//!   (`startup.rs`).
//!
//! The Phase 3 and 4 scenarios run on any build: an op nobody answers yet
//! is reported as skipped, not as a failure.

mod chrome;
mod conpty;
mod dist;
mod icon;
mod inno;
mod installer_check;
mod profile;
mod screenshot;
mod startup;
mod window_check;

use brizna_term::corpus::Corpus;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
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
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD,
    THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    PROCESS_VM_READ, THREAD_QUERY_LIMITED_INFORMATION, TerminateProcess,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SHOW_WINDOW_CMD, SW_MINIMIZE, SW_RESTORE, ShowWindow,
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
/// How long a mark stays on a hidden tab in the tabs scenario.
const MARK_MS: u64 = 3000;
/// Lines beside the pane it closes while minimized: far under the default
/// scrollback, also in half the columns.
const MINIMIZED_LINES: usize = 3000;
const SCROLLBACK_LINES: usize = 100_000;
/// Memory still held after a clear below this counts as "returned".
const RETURNED_SLACK_MB: f64 = 1.0;
/// A round of `tab-next` through every tab moves Private Bytes at most this.
const ROUND_SLACK_MB: f64 = 0.2;

/// Budgets proposed for Phase 3 (docs/phase-3/README.md).
const BLOCK_BUDGET_B: f64 = 64.0;
const SEARCH_OPEN_BUDGET_MB: f64 = 1.0;
const SEARCH_BUDGET_MS: u64 = 250;
const PALETTE_BUDGET_MB: f64 = 0.5;
const QUICK_BUDGET_MB: f64 = 0.5;
/// Times quick select opens and closes in each of two batches: the first
/// takes the heap to its size (one step of 0.3 MB in as many rounds, flat
/// after it), the second shows whether anything leaks.
const QUICK_ROUNDS: usize = 16;
/// The history (milestone 8): 10k entries loaded take less than this, in
/// less than `HISTORY_LOAD_BUDGET_MS`.
const HISTORY_BUDGET_MB: f64 = 1.0;
const HISTORY_LOAD_BUDGET_MS: u64 = 20;
const HISTORY_ENTRIES: usize = 10_000;
/// The editor's suggestion (Phase 3, milestone 12): one lookup over the
/// 10k entries, with a match and with none, takes less than this.
const SUGGEST_BUDGET_US: u64 = 1000;
/// Search and palette memory back within this of before they opened.
const CLOSED_SLACK_MB: f64 = 0.2;
/// No frame while searching longer than this (up to the present).
const FRAME_BUDGET_US: u64 = 16_000;
/// The blocks scenario: blocks of this many output lines, plus a prompt
/// line each (90k lines, inside its 100k-line scrollback).
const BLOCKS: usize = 10_000;
const BLOCK_LINES: usize = 8;
const BLOCKS_SCROLLBACK: usize = 100_000;
/// Prompts per `bench:prompt-prev` / `prompt-next` in the stepped walk.
const BLOCKS_STEP: usize = 450;
/// `bench:search-next` steps through cold pages.
const SEARCH_NEXT: usize = 50;
/// Found in ~1 % of the corpus lines (a minute in the timestamps); never
/// found, so the whole scrollback is scanned. Checked by the tests below.
const SEARCH_WORD: &str = ":59:";
const SEARCH_NONE: &str = "zqxjv";
const PALETTE_FILTER: &str = "tab";
/// `[[shells]]` in its config, besides the ones of the machine.
const PALETTE_SHELLS: usize = 20;
/// Seed of the corpus the `lines` and `links` commands print (the
/// scrollback scenario's), and of the blocks' output, so xtask can tell
/// what they printed.
const LINES_SEED: u64 = 1;
const BLOCKS_SEED: u64 = 3;
/// Distinct URIs the `links` command cycles through.
const LINK_URIS: usize = 1000;
/// An op nobody answers yet (a later milestone's) is skipped after this.
const SKIP_AFTER: Duration = Duration::from_secs(2);
/// A search that takes this long fails instead of being skipped.
const SEARCH_WAIT: Duration = Duration::from_secs(10);
/// The blocks scenario's private delta, a leak check: rounds of a plain
/// and a marked run (alternating which goes first), and the per-block
/// median above which it fails (twice `BLOCK_BUDGET_B`, past any heap
/// noise seen).
const BLOCK_ROUNDS: usize = 3;
const BLOCK_LEAK_B: f64 = 128.0;

/// Budgets proposed for Phase 4 (docs/phase-4/README.md).
const EMOJI_BUDGET_MB: f64 = 2.0;
/// No UI frame longer than this while flooding (up to the present).
const FLOOD_FRAME_BUDGET_US: u64 = 50_000;
/// One frame at 60 Hz: a ping is answered, and a key shown, within it.
const ONE_FRAME_US: u64 = 17_000;
/// The throughput scenario's flood, and its pings.
const FLOOD_MB: usize = 100;
const PING_EVERY: Duration = Duration::from_millis(250);
/// The flood's last bytes carry no ping: several frames' worth even at
/// conhost's pace.
const PING_TAIL: usize = 256 * 1024;
/// The latency scenario: chars typed (each followed by a Backspace), and
/// the pause after each key.
const KEYS: usize = 200;
const KEY_EVERY: Duration = Duration::from_millis(50);
/// The text-size scenario's scrollback, the default one, and the R8 atlas
/// it may reach: 1024×1024, what the glyphs of 72 px alone may need.
const TEXT_SIZE_LINES: usize = 10_000;
const TEXT_SIZE_ATLAS: u64 = 1024 * 1024;
/// Memory it may leave behind: mostly the driver's and the heap's, and it does
/// not grow with more changes.
const TEXT_SIZE_BUDGET_MB: f64 = 2.5;
/// Lines the emoji scenario prints.
const EMOJI_LINES: usize = 200;
/// `DETACHED_PROCESS`: `bench-attach` starts without a console.
const DETACHED_PROCESS: u32 = 0x0000_0008;

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  mem-bench [--scenario idle|scrollback|tabs|minimized|windows|fallback|
                        blocks|search|links|quick-select|history|throughput|latency|
                        emoji|text-size|startup]
            [--conpty inbox|bundled] [--lines <n>] [--no-build]
            [--settle <secs>] [--exe <path>] [--budget <MB>]
            [--launches <n>] [--pause <secs>] [--fresh]
      Launch the terminal and check its RAM against the budget.
      idle (default): 1 window, 1 tab, shell idle (< 35 MB).
      scrollback: memory added by <n> lines of scrollback (default 100000,
      < 15 MB), and whether a clear gives it back.
      tabs: 4 extra tabs and 4 split panes (< 3 MB each), a round of
      tab switches, output in a hidden tab (no frames), and whether closing
      them gives the memory and the threads back.
      minimized: memory and GPU memory while minimized, after output while
      minimized and after restoring; no frames while minimized, restore
      < 50 ms; then no frames while cloaked; then a pane closed while
      minimized, whose neighbour keeps its scrollback.
      windows: 2 extra windows (< 8 MB each, GPU memory recorded), the
      newest minimized and restored (only its surface trimmed, < 50 ms),
      and whether closing them gives the memory and the threads back.
      fallback: memory added by the first use of the font fallback (a block
      of chars Hack lacks and a CJK title, < 2 MB), with nothing of it at
      idle.
      blocks: 10000 blocks of 8 lines with OSC 133 marks (< 64 B per block
      by the BlockList's heap; the private delta over the same output
      without marks, median of 3 rounds, < 128 B), and whether a clear
      gives it back.
      search: scrollback search over <n> lines (< 1 MB while open, back on
      close, < 250 ms per search, no frame over 16 ms), then the command
      palette with 20 shells of the config (< 0.5 MB, back on close, open
      in less than a frame).
      links: <n> lines with an OSC 8 link each (< 15 MB), and whether a
      clear gives it back.
      quick-select: labels over a full screen of paths (< 0.5 MB, back on
      close, open in less than a frame), and no frames for the output that
      comes while it is open.
      history: 10000 entries loaded as by the first keystroke (< 1 MB,
      < 20 ms), nothing read before it, a suggestion looked up over them
      with a match and without one (< 1 ms each), and dropped when every
      window is minimized.
      throughput: 100 MiB flooded into a 100k-line scrollback with a ping
      every 250 ms: MB/s, no frame over 50 ms, every ping answered within
      a frame (17 ms), memory back within 1 MB of idle after a clear.
      latency: 200 keys and their Backspaces at a pwsh prompt (needs pwsh
      7): from the key to the present that shows it, p99 within a frame
      with the editor; the shell's own echo with it off, unbudgeted.
      emoji: 200 lines of emoji (< 2 MB over idle), a color atlas once they
      are drawn and none at idle or minimized.
      text-size: text from 6 to 72 px and back, a step at a time and in
      bursts, over a full 10000-line scrollback: memory back within 2.5
      MB, the atlas, one resize per frame however many steps, no frame over
      16 ms, also with 4 more tabs as full, and every row there at the end.
      startup: 20 launches (or --launches) of each --exe (repeat it to
      compare builds; none: the release build), alternated: median and
      maximum of the first frame, and for those over 150 ms where the time
      went and how busy the machine was. --pause: seconds between launches
      (default 1). --fresh: a new copy of the exe for each launch.
      --conpty: the ConPTY the scenario's shell runs in (default inbox);
      bundled runs fetch-conpty first and fails a scenario whose shell is
      not hosted by OpenConsole.exe.
      Ops a later milestone answers are reported as skipped.
  fetch-conpty
      Fetch Windows Terminal's ConPTY (conpty.dll, OpenConsole.exe) from
      its pinned NuGet package into target\\conpty\\<version>, check its
      SHA-256, and copy both next to every target\\<profile>\\brizna.exe.
      With the files there and hashed it changes nothing.
  fetch-inno
      Fetch Inno Setup's compiler into target\\inno\\<version>: its pinned
      installer, checked by SHA-256 and run in its portable mode, which
      writes nothing outside that folder. With it there, does nothing.
  dist [--no-build] [--check] [--older] [--tag <tag>]
      Build brizna.exe for x86-64-v2 into target\\dist\\build, stage it with
      the bundled ConPTY, the licenses, THIRD-PARTY.md and README.txt in
      target\\dist\\brizna-<version>, and zip that into
      target\\dist\\brizna-<version>-x86_64-windows.zip with its .sha256.
      The same files go into the installer (fetch-inno,
      installer\\brizna.iss), brizna-<version>-x86_64-setup.exe, with its
      .sha256.
      The version's section of CHANGELOG.md goes to brizna-<version>-notes.md.
      --tag: fail unless <tag> is v<version> and that section has its date.
      --older: also build the installer as 0.1.99 into target\\dist\\older,
      for installer-check to update from.
      --check: unpack the zip into target\\dist\\check, run it portable with
      APPDATA and LOCALAPPDATA empty, type a command and close it; its
      files must all be in data\\ beside the exe. Moves the mouse and types:
      leave the machine alone while it runs.
  installer-check [--published <setup.exe> --older <setup.exe>]
      Install, update and uninstall a test variant of the installer, built
      from the files of the last dist: other names than a real brizna, which
      it does not touch. Its logs go to target\\installer-check\\logs.
      --published: the file to be published, with the real names; only on a
      GitHub-hosted runner that has no brizna.
  profile [--check] [--no-build]
      Build the Tracy build (profile `profiling`, feature `profile`) and run
      it; connect the Tracy profiler to it. --check: fail if the release
      brizna.exe or its PDB holds any Tracy symbol or string.
  screenshot [--theme dark|light] [--sample themes|glyphs|ui|editor|dock|blocks|readme|search|palette|maximized|marks|links|quick-select|emoji]
             [--line-height <x>] [--fallback <family>] [--no-build]
             [--exe <path>]
      Capture a sample in each theme (default: both, switched live through
      config.toml, plus a switch while minimized) into
      target\\screenshots\\[glyphs-|ui-|editor-|dock-|blocks-|readme-|search-|palette-|maximized-|marks-|links-|quick-select-|emoji-]<theme>[-lh<x>]-<scale>.bmp.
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
  theme-sample, glyph-sample, ui-sample, editor-sample, dock-sample, blocks-sample,
  readme-sample, search-sample, palette-sample, maximized-sample, marks-sample, links-sample,
  quick-select-sample, emoji-sample
      Internal: the shells used by screenshot.
  emit-corpus <dir> <lines>
      Internal: the shell used by the scrollback scenario.
  bench-shell <dir> [ascii]
      Internal: the shell used by the tabs, minimized, windows, fallback,
      blocks, search, links, quick-select, history, throughput and emoji scenarios.
  bench-attach <dir> <pid>
      Internal: the latency scenario's driver, attached to pwsh's console.
";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Idle,
    Scrollback,
    Tabs,
    Minimized,
    Windows,
    Fallback,
    Blocks,
    Search,
    Links,
    QuickSelect,
    History,
    Throughput,
    Latency,
    Emoji,
    TextSize,
    Startup,
}

/// The ConPTY a scenario's shell runs in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Conpty {
    Inbox,
    Bundled,
}

impl Conpty {
    /// Its `[shell] conpty` value.
    fn key(self) -> &'static str {
        match self {
            Conpty::Inbox => "inbox",
            Conpty::Bundled => "bundled",
        }
    }

    /// The console host it starts as brizna's child.
    fn host(self) -> &'static str {
        match self {
            Conpty::Inbox => "conhost.exe",
            Conpty::Bundled => "OpenConsole.exe",
        }
    }
}

/// This run's `--conpty`, written into every scenario's config.
static CONPTY: std::sync::OnceLock<Conpty> = std::sync::OnceLock::new();
/// Set when a scenario's shell ran in another console host than
/// `--conpty`'s: the run fails.
static WRONG_HOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn conpty() -> Conpty {
    CONPTY.get().copied().unwrap_or(Conpty::Inbox)
}

struct Opts {
    build: bool,
    settle: u64,
    exe: Option<PathBuf>,
    budget: Option<f64>,
    scenario: Scenario,
    lines: usize,
    conpty: Conpty,
    startup: startup::Options,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        build: true,
        settle: 5,
        exe: None,
        budget: None,
        scenario: Scenario::Idle,
        lines: SCROLLBACK_LINES,
        conpty: Conpty::Inbox,
        startup: Default::default(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-build" => o.build = false,
            "--settle" => o.settle = it.next().and_then(|v| v.parse().ok()).ok_or("--settle needs seconds")?,
            "--exe" => {
                let exe = PathBuf::from(it.next().ok_or("--exe needs a path")?);
                o.exe = Some(exe.clone());
                o.startup.exes.push(exe);
            }
            "--launches" => {
                let n = it.next().and_then(|v| v.parse().ok()).filter(|&n| n > 0).ok_or("--launches needs a count")?;
                o.startup.launches = Some(n);
            }
            "--pause" => {
                let secs = it.next().and_then(|v| v.parse().ok()).ok_or("--pause needs seconds")?;
                o.startup.pause = Some(Duration::from_secs(secs));
            }
            "--fresh" => o.startup.fresh = true,
            "--budget" => o.budget = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--budget needs MB")?),
            "--lines" => o.lines = it.next().and_then(|v| v.parse().ok()).ok_or("--lines needs a count")?,
            "--conpty" => {
                o.conpty = match it.next().map(String::as_str) {
                    Some("inbox") => Conpty::Inbox,
                    Some("bundled") => Conpty::Bundled,
                    _ => return Err("--conpty needs inbox or bundled".into()),
                }
            }
            "--scenario" => {
                o.scenario = match it.next().map(String::as_str) {
                    Some("idle") => Scenario::Idle,
                    Some("scrollback") => Scenario::Scrollback,
                    Some("tabs") => Scenario::Tabs,
                    Some("minimized") => Scenario::Minimized,
                    Some("windows") => Scenario::Windows,
                    Some("fallback") => Scenario::Fallback,
                    Some("blocks") => Scenario::Blocks,
                    Some("search") => Scenario::Search,
                    Some("links") => Scenario::Links,
                    Some("quick-select") => Scenario::QuickSelect,
                    Some("history") => Scenario::History,
                    Some("throughput") => Scenario::Throughput,
                    Some("latency") => Scenario::Latency,
                    Some("emoji") => Scenario::Emoji,
                    Some("text-size") => Scenario::TextSize,
                    Some("startup") => Scenario::Startup,
                    _ => {
                        return Err("--scenario needs idle, scrollback, tabs, minimized, windows, fallback, blocks, \
                                    search, links, quick-select, history, throughput, latency, emoji, \
                                    text-size or startup"
                            .into());
                    }
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let s = &o.startup;
    if o.scenario != Scenario::Startup && (s.exes.len() > 1 || s.launches.is_some() || s.pause.is_some() || s.fresh) {
        return Err("several --exe, --launches, --pause and --fresh are for --scenario startup".into());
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

/// The brizna.exe to measure (built first unless `--no-build`), with the
/// bundled ConPTY's files beside it for `--conpty bundled`.
fn terminal_exe(o: &Opts) -> Result<PathBuf, String> {
    let exe = build_exe(o)?;
    if o.conpty == Conpty::Bundled {
        let dir = exe.parent().ok_or("the exe has no folder")?.to_path_buf();
        conpty::fetch(&workspace_root(), &[dir])?;
    }
    Ok(exe)
}

fn build_exe(o: &Opts) -> Result<PathBuf, String> {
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
            // Commands submitted in a scenario go to its own history, not
            // the user's.
            if *k == "APPDATA" {
                cmd.env("BRIZNA_HISTORY", v.join("brizna").join("history"));
            }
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

/// Also checks that the console host is `--conpty`'s.
fn print_children(kids: &[(String, Mem)]) {
    for (n, m) in kids {
        print_mem(n, *m, "   (child)");
    }
    let total: usize = kids.iter().map(|(_, m)| m.private).sum();
    println!("  children total private: {:.1} MB", mb(total));
    let want = conpty().host();
    let hosts: Vec<&str> = kids
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| n.eq_ignore_ascii_case("conhost.exe") || n.eq_ignore_ascii_case("OpenConsole.exe"))
        .collect();
    if !hosts.is_empty() && hosts.iter().all(|h| h.eq_ignore_ascii_case(want)) {
        println!("  conpty: {} ({want})", conpty().key());
    } else {
        println!("  conpty: FAIL, asked for {} ({want}), console hosts {hosts:?}", conpty().key());
        WRONG_HOST.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The budget is "under 150 ms", and the app's figure is truncated.
fn misses_first_frame(ms: u64) -> bool {
    ms >= FIRST_FRAME_BUDGET_MS
}

fn print_first_frame(ms: Option<u64>) {
    match ms {
        Some(ms) => println!(
            "  first frame: {ms} ms (budget {FIRST_FRAME_BUDGET_MS} ms) {}",
            if misses_first_frame(ms) { "OVER" } else { "OK" }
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

/// The folder of a scenario's files.
fn bench_dir(name: &str) -> PathBuf {
    workspace_root().join("target").join("mem-bench").join(name)
}

/// Idle and startup run on the defaults, the window's size too, each in its
/// own `APPDATA` with only `--conpty`'s `[shell] conpty` in the config (not
/// the user's `APPDATA`, whose `window.toml` moves with every resize and
/// whose `auto` would take the bundled ConPTY beside the release build).
fn idle_config(name: &str) -> Result<PathBuf, String> {
    let dir = bench_dir(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let config = format!("[shell]\nconpty = '{}'\n", conpty().key());
    std::fs::write(dir.join("brizna").join("config.toml"), config).map_err(|e| format!("write config: {e}"))?;
    Ok(dir)
}

fn bench_idle(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let dir = idle_config("idle")?;
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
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

/// Creates an empty `target\mem-bench\<name>` and writes `config` there as
/// brizna's config, its window 1400×800 and its `[shell] conpty` the
/// run's `--conpty` (never `auto`: the release build has the bundled
/// ConPTY's files beside it once fetched). Returns the directory to use as
/// `APPDATA`.
fn bench_config(name: &str, config: &str) -> Result<PathBuf, String> {
    let dir = bench_dir(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let key = format!("conpty = '{}'\n", conpty().key());
    let config = match config.find("[shell]\n") {
        Some(i) => {
            let at = i + "[shell]\n".len();
            format!("{}{key}{}", &config[..at], &config[at..])
        }
        None => format!("{config}\n[shell]\n{key}"),
    };
    let config = format!("[window]\nwidth = 1400\nheight = 800\n\n{config}");
    std::fs::write(dir.join("brizna").join("config.toml"), config).map_err(|e| format!("write config: {e}"))?;
    Ok(dir)
}

/// `bench_config` with `xtask <task> <dir> <args...>` as the shell, plus
/// `extra` TOML.
fn bench_setup(name: &str, task: &str, args: &[String], extra: &str) -> Result<PathBuf, String> {
    let dir = bench_dir(name);
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    // TOML literal strings: no escaping needed for Windows paths.
    let mut shell_args = format!("'{task}', '{}'", dir.display());
    for a in args {
        shell_args.push_str(&format!(", '{a}'"));
    }
    bench_config(name, &format!("{extra}[shell]\nprogram = '{me}'\nargs = [{shell_args}]\n", me = me.display()))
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

/// Columns of the pseudo console this process writes to (132 if it has
/// none), so a sample can place a soft wrap whatever the scale.
pub(crate) fn console_cols() -> usize {
    use std::os::windows::io::AsRawHandle;
    let Ok(out) = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$") else { return 132 };
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    match unsafe { GetConsoleScreenBufferInfo(HANDLE(out.as_raw_handle()), &mut info) } {
        Ok(()) => (info.srWindow.Right - info.srWindow.Left + 1).max(1) as usize,
        Err(_) => 132,
    }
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
        std::fs::rename(&tmp, self.dir.join(format!("cmd.{}", self.next))).map_err(|e| format!("send command: {e}"))?;
        self.next += 1;
        Ok(())
    }
}

/// One applied change of the text size, from the app's ack.
struct SizeStep {
    steps: u64,
    size: u64,
    us: u64,
}

/// Sends the steps `args` in one title and waits for the frame that applies
/// them.
fn text_size(t: &mut Launched, cmds: &mut Commands, args: &str) -> Result<SizeStep, String> {
    let ack = bench_try(t, cmds, "text-size", args, Duration::from_secs(10))?
        .ok_or_else(|| format!("no answer to text-size {args}"))?;
    let get = |k| field(&ack, k).unwrap_or(0);
    Ok(SizeStep { steps: get("steps"), size: get("size"), us: get("us") })
}

fn bench_text_size(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let extra = format!("[font]\nsize = 17.0\n\n[scrollback]\nlines = {TEXT_SIZE_LINES}\n\n");
    let dir = bench_setup("text-size", "bench-shell", &["ascii".into()], &extra)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    cmds.send(&format!("lines {}", TEXT_SIZE_LINES + 1000))?;
    bench_sync(&mut t, &mut cmds, "full", Duration::from_secs(60))?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let full = bench_sync(&mut t, &mut cmds, "before", SEARCH_WAIT)?;
    let before = sample_stable(t.pid, Duration::from_secs(30));
    let atlas = |t: &mut Launched, cmds: &mut Commands| -> Result<u64, String> {
        Ok(bench_try(t, cmds, "atlas", "", SKIP_AFTER)?.and_then(|a| field(&a, "r8")).unwrap_or(0))
    };
    let atlas_before = atlas(&mut t, &mut cmds)?;
    // Resets the longest frame.
    bench_step(&mut t, &mut cmds, "stats")?;

    // 17 to 6, to 72, and back to 17, a step at a time.
    let mut all = Vec::new();
    let mut atlas_max = 0;
    let mut largest = TermStats::default();
    for (n, by) in [(11, "-1"), (66, "1"), (55, "-1")] {
        for _ in 0..n {
            all.push(text_size(&mut t, &mut cmds, by)?);
        }
        atlas_max = atlas_max.max(atlas(&mut t, &mut cmds)?);
        if by == "1" {
            largest = bench_sync(&mut t, &mut cmds, "largest", SEARCH_WAIT)?;
        }
    }
    let stats = bench_step(&mut t, &mut cmds, "stats")?;
    let (frames, frame_max) = (field(&stats, "frames"), field(&stats, "frame_max_us").unwrap_or(u64::MAX));
    // The same in bursts, ending with a reset.
    let bursts = [["-1"; 11].join(" "), ["1"; 66].join(" "), ["-1"; 30].join(" "), "reset".into()];
    let mut burst = Vec::new();
    for b in &bursts {
        burst.push(text_size(&mut t, &mut cmds, b)?);
    }
    let back = bench_sync(&mut t, &mut cmds, "back", SEARCH_WAIT)?;
    let after = sample_stable(t.pid, Duration::from_secs(30));

    // More tabs as full: each change refits them all.
    std::fs::write(dir.join("fill"), (TEXT_SIZE_LINES + 1000).to_string()).map_err(|e| format!("write fill: {e}"))?;
    let mut tab_rows = Vec::new();
    for _ in 0..TABS {
        bench_step(&mut t, &mut cmds, "tab-new")?;
        let filled = t.wait_line("bench title=bench:filled ", Duration::from_secs(60))?.ok_or("a tab never filled")?;
        tab_rows.push(parse_stats(&filled).lines);
    }
    // Round to the first one, whose shell is the driver.
    bench_step(&mut t, &mut cmds, "tab-next")?;
    std::thread::sleep(Duration::from_secs(1));
    bench_step(&mut t, &mut cmds, "stats")?;
    let mut tabs_us = Vec::new();
    for (n, by) in [(11, "-1"), (66, "1"), (55, "-1")] {
        for _ in 0..n {
            tabs_us.push(text_size(&mut t, &mut cmds, by)?.us);
        }
    }
    let tabs_frame = field(&bench_step(&mut t, &mut cmds, "stats")?, "frame_max_us").unwrap_or(u64::MAX);
    let (kids, log) = t.finish();

    println!("mem-bench: text size 17 to 6 to 72 to 17 over {} scrollback rows (settle {} s)", full.lines, o.settle);
    let name = exe_name(&exe);
    print_header();
    print_mem(&format!("{name} before"), before, "");
    print_mem(&format!("{name} after"), after, &format!("   {:+.2} MB", delta_mb(before, after)));
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);
    let mut us: Vec<u64> = all.iter().map(|s| s.us).collect();
    us.sort_unstable();
    println!(
        "  {} changes ({} frames since launch): refit p50 {} µs, max {} µs",
        all.len(),
        frames.unwrap_or(0),
        quantile(&us, 0.5),
        us.last().copied().unwrap_or(0)
    );
    println!("  rows at 72 px: {} (cap {TEXT_SIZE_LINES})", largest.lines);
    let mut ok = true;
    let mut check = |what: String, pass: bool| {
        println!("  {what}: {}", verdict(pass));
        ok &= pass;
    };
    let budget = o.budget.unwrap_or(TEXT_SIZE_BUDGET_MB);
    let added = delta_mb(before, after);
    check(format!("private delta {added:+.2} MB, budget {budget:.1} MB"), added < budget);
    check(
        format!("atlas {} KiB before, {} KiB at most", atlas_before / 1024, atlas_max / 1024),
        atlas_before > 0 && atlas_max <= TEXT_SIZE_ATLAS,
    );
    check(format!("longest frame {frame_max} µs, budget {FRAME_BUDGET_US} µs"), frame_max < FRAME_BUDGET_US);
    tabs_us.sort_unstable();
    println!(
        "  with {TABS} more tabs of {tab_rows:?} rows: refit p50 {} µs, max {} µs",
        quantile(&tabs_us, 0.5),
        tabs_us.last().copied().unwrap_or(0)
    );
    check(format!("their longest frame {tabs_frame} µs, budget {FRAME_BUDGET_US} µs"), tabs_frame < FRAME_BUDGET_US);
    let applied: Vec<_> = burst.iter().map(|b| (b.steps, b.size)).collect();
    check(
        format!("bursts applied once each, (steps, size): {applied:?}"),
        applied == [(11, 6), (66, 72), (30, 42), (1, 17)],
    );
    // The rows the screen gave while it was shorter may stay past the cap.
    let kept = back.cols == full.cols && back.lines >= full.lines;
    check(format!("rows back at 17 px: {} of {}", back.lines, full.lines), kept);
    Ok(ok)
}

/// The shell of the scenarios driven through command files. Every tab and
/// pane runs it, so the first instance to create `<dir>/driver` is the
/// driver; the others print one line, then as many corpus lines as
/// `<dir>/fill` says, if it exists, and stay idle. The driver warms the
/// renderer (with ASCII only after `ascii`), then runs the commands (see
/// `run_commands`).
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
        if let Ok(n) = std::fs::read_to_string(dir.join("fill")) {
            let n = n.parse().map_err(|_| format!("bench-shell: bad fill {n:?}"))?;
            let mut corpus = Corpus::new(LINES_SEED);
            emit_chunked(&mut out, &mut String::new(), n, |_, buf| {
                corpus.line(buf);
            })
            .map_err(io)?;
            out.write_all(b"\x1b]0;bench:filled\x07").map_err(io)?;
            out.flush().map_err(io)?;
        }
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    let mut corpus = Corpus::new(1);
    let mut buf = String::with_capacity(16 * 1024);
    warm_up(&mut out, &mut corpus, &mut buf, ascii).map_err(io)?;
    run_commands(&mut out, &dir, &mut corpus, &mut buf)
}

/// The driver of the latency scenario, whose shell is a real pwsh: started
/// by xtask without a console, it attaches to the pseudo console of `pid`
/// (the pwsh brizna started), sets the title `bench:attached`, then runs
/// the commands like `bench-shell` (its titles reach brizna as pwsh's
/// would; it never reads input, which stays pwsh's).
fn bench_attach(args: &[String]) -> Result<(), String> {
    use windows::Win32::System::Console::{AttachConsole, FreeConsole};
    let [dir, pid] = args else { return Err("bench-attach needs <dir> <pid>".into()) };
    let pid: u32 = pid.parse().map_err(|_| format!("bench-attach: bad pid {pid:?}"))?;
    unsafe {
        let _ = FreeConsole();
        AttachConsole(pid).map_err(|e| format!("attach to the console of {pid}: {e}"))?;
    }
    let dir = PathBuf::from(dir);
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    out.write_all(b"\x1b]0;bench:attached\x07").and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    let mut corpus = Corpus::new(1);
    let mut buf = String::with_capacity(16 * 1024);
    run_commands(&mut out, &dir, &mut corpus, &mut buf)
}

/// Runs `<dir>/cmd.0`, `cmd.1`, ... in order: `title <name>` sets the title
/// `bench:<name>`, `fill` prints one screen of corpus text, `stream <ms>`
/// keeps printing screens of it for that long, `fallback` prints the
/// fallback block and sets the title `bench:fallback <CJK>`, `lines <n>`
/// prints `n` corpus lines (from `LINES_SEED`), `links <n>` the same lines
/// with an OSC 8 link each, `blocks <n> <lines> [plain]` prints `n` command
/// blocks (see `push_block`), `flood <mb>` floods the pipe (see `flood`),
/// `emoji <n>` prints `n` lines of emoji (see `push_emoji_line`), `bell`
/// rings the bell, `paths` fills the screen with them (see `push_paths`)
/// and `clear` clears the screen and the scrollback.
fn run_commands(out: &mut std::fs::File, dir: &Path, corpus: &mut Corpus, buf: &mut String) -> Result<(), String> {
    let io = |e: std::io::Error| format!("write: {e}");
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
                stream(out, corpus, buf, ms).map_err(io)?;
            }
            Some(("flood", mb)) => {
                let mb = mb.parse().map_err(|_| format!("bench-shell: bad flood size {mb:?}"))?;
                flood(out, buf, mb, i).map_err(io)?;
            }
            Some(("emoji", n)) => {
                let n = n.parse().map_err(|_| format!("bench-shell: bad line count {n:?}"))?;
                emit_chunked(out, buf, n, push_emoji_line).map_err(io)?;
            }
            Some(("lines", n)) => {
                let n = n.parse().map_err(|_| format!("bench-shell: bad line count {n:?}"))?;
                let mut corpus = Corpus::new(LINES_SEED);
                emit_chunked(out, buf, n, |_, buf| {
                    corpus.line(buf);
                })
                .map_err(io)?;
            }
            Some(("links", n)) => {
                let n = n.parse().map_err(|_| format!("bench-shell: bad line count {n:?}"))?;
                let (mut corpus, mut line) = (Corpus::new(LINES_SEED), String::with_capacity(512));
                emit_chunked(out, buf, n, |i, buf| push_link_line(buf, &mut line, &mut corpus, i)).map_err(io)?;
            }
            Some(("blocks", a)) => {
                let bad = || format!("bench-shell: blocks needs <n> <lines> [plain], got {a:?}");
                let mut it = a.split(' ');
                let n = it.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
                let lines = it.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
                let marks = match it.next() {
                    None => true,
                    Some("plain") => false,
                    Some(_) => return Err(bad()),
                };
                let mut corpus = Corpus::new(BLOCKS_SEED);
                emit_chunked(out, buf, n, |i, buf| push_block(buf, &mut corpus, i, lines, marks)).map_err(io)?;
            }
            _ if cmd == "bell" => {
                out.write_all(b"\x07").map_err(io)?;
                out.flush().map_err(io)?;
            }
            _ if cmd == "paths" => {
                buf.clear();
                push_paths(buf, console_rows(out), console_cols());
                out.write_all(buf.as_bytes()).map_err(io)?;
                out.flush().map_err(io)?;
                buf.clear();
            }
            _ if cmd == "clear" => {
                out.write_all(b"\x1b[H\x1b[2J\x1b[3J").map_err(io)?;
                out.flush().map_err(io)?;
            }
            _ if cmd == "fill" => fill_screen(out, corpus, buf).map_err(io)?,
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

/// A screen full of short paths, all different, from the top-left corner.
fn push_paths(out: &mut String, rows: usize, cols: usize) {
    use std::fmt::Write;
    const WIDTH: usize = "src/m000/f00.rs ".len();
    out.push_str("\x1b[H\x1b[2J");
    for r in 0..rows {
        for c in 0..cols / WIDTH {
            let _ = write!(out, "src/m{r:03}/f{c:02}.rs ");
        }
        if r + 1 < rows {
            out.push_str("\r\n");
        }
    }
}

/// Prints `n` items, each appended to `buf` by `push(i, buf)`, in writes of
/// about 64 KiB.
fn emit_chunked(
    out: &mut std::fs::File,
    buf: &mut String,
    n: usize,
    mut push: impl FnMut(usize, &mut String),
) -> std::io::Result<()> {
    buf.clear();
    for i in 0..n {
        push(i, buf);
        if buf.len() >= 64 * 1024 {
            out.write_all(buf.as_bytes())?;
            buf.clear();
        }
    }
    out.write_all(buf.as_bytes())?;
    buf.clear();
    out.flush()
}

/// `flood <mb>` (command `cmd`): `mb` MiB of corpus text (`LINES_SEED`,
/// with its SGR runs) as fast as the pipe takes it, in writes of about
/// 64 KiB. Starts with the title `bench:flood-start#<cmd>`, puts a
/// `bench:ping#<cmd>.<k>` title in the stream every `PING_EVERY` (none in
/// the last `PING_TAIL` bytes), and ends with
/// `bench:flood-done#<cmd> bytes=<b> ms=<wall time> pings=<k>`.
fn flood(out: &mut std::fs::File, buf: &mut String, mb: usize, cmd: usize) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let mut corpus = Corpus::new(LINES_SEED);
    let total = mb << 20;
    out.write_all(format!("\x1b]0;bench:flood-start#{cmd}\x07").as_bytes())?;
    out.flush()?;
    let t0 = Instant::now();
    let (mut sent, mut pings) = (0, 0);
    let mut next_ping = t0 + PING_EVERY;
    buf.clear();
    while sent < total {
        while buf.len() < 64 * 1024 {
            corpus.line(buf);
        }
        sent += buf.len();
        // A ping right before the done title could share a frame with it,
        // which would take the terminal's one title slot first.
        if sent + PING_TAIL < total && Instant::now() >= next_ping {
            pings += 1;
            let _ = write!(buf, "\x1b]0;bench:ping#{cmd}.{pings}\x07");
            next_ping += PING_EVERY;
        }
        out.write_all(buf.as_bytes())?;
        buf.clear();
    }
    let ms = t0.elapsed().as_millis();
    out.write_all(format!("\x1b]0;bench:flood-done#{cmd} bytes={sent} ms={ms} pings={pings}\x07").as_bytes())?;
    out.flush()
}

/// Emoji with the default emoji presentation, and symbols whose default is
/// text: `push_emoji_line` writes the symbols once with U+FE0F (emoji) and
/// once without.
const EMOJI: [&str; 12] = ["😀", "🚀", "✅", "🎉", "🔥", "👍", "🐍", "🦀", "📦", "💡", "❌", "⭐"];
const EMOJI_SYMBOLS: [&str; 8] = ["❤", "⚠", "☀", "✔", "☎", "✂", "✈", "♻"];

/// Appends line `i` of the `emoji` command: its number, four emoji, then
/// two symbols with U+FE0F and the same two without, cycling through both
/// lists.
fn push_emoji_line(i: usize, out: &mut String) {
    use std::fmt::Write as _;
    let _ = write!(out, "{i:>4} ");
    for k in 0..4 {
        out.push_str(EMOJI[(i + k) % EMOJI.len()]);
        out.push(' ');
    }
    let (a, b) = (EMOJI_SYMBOLS[i % EMOJI_SYMBOLS.len()], EMOJI_SYMBOLS[(i + 3) % EMOJI_SYMBOLS.len()]);
    let _ = write!(out, "{a}\u{fe0f} {b}\u{fe0f} {a} {b}\r\n");
}

/// Appends block `i` of the blocks scenario: a prompt line with its
/// command, then `lines` corpus lines. With `marks` they carry the OSC 133
/// marks a shell integration emits (`A` prompt `B` command `C` output
/// `D;<exit>`, every seventh block exiting 1), and every hundredth block
/// starts with an OSC 7 for a new directory. Without them the text is the
/// same, so the two outputs differ only by the marks.
fn push_block(out: &mut String, corpus: &mut Corpus, i: usize, lines: usize, marks: bool) {
    use std::fmt::Write as _;
    let mark = |out: &mut String, m: &str| {
        if marks {
            let _ = write!(out, "\x1b]133;{m}\x07");
        }
    };
    if marks && i.is_multiple_of(100) {
        let _ = write!(out, "\x1b]7;file://localhost/C:/bench/dir{}\x07", i / 100);
    }
    mark(out, "A");
    out.push_str("PS C:\\bench> ");
    mark(out, "B");
    let _ = write!(out, "echo block {i}\r\n");
    mark(out, "C");
    for _ in 0..lines {
        corpus.line(out);
    }
    if marks {
        let _ = write!(out, "\x1b]133;D;{}\x07", u8::from(i % 7 == 6));
    }
}

/// Appends corpus line `i` with its first word of 3 or more letters (or the
/// whole line) in an OSC 8 link, `id=<k>;https://example.com/<k>` with `k`
/// cycling through `LINK_URIS`, as real output repeats links. `line` is
/// scratch.
fn push_link_line(out: &mut String, line: &mut String, corpus: &mut Corpus, i: usize) {
    use std::fmt::Write as _;
    line.clear();
    corpus.line(line);
    let body = line.strip_suffix("\r\n").unwrap_or(line);
    let (start, end) = link_word(body).unwrap_or((0, body.len()));
    let k = i % LINK_URIS;
    let _ = write!(
        out,
        "{}\x1b]8;id={k};https://example.com/{k}\x1b\\{}\x1b]8;;\x1b\\{}\r\n",
        &body[..start],
        &body[start..end],
        &body[end..]
    );
}

/// Byte range of the first run of 3 or more ASCII letters in `s` outside
/// its SGR sequences.
fn link_word(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0x1b {
            // `ESC [ ... m`
            while i < b.len() && b[i] != b'm' {
                i += 1;
            }
            i += 1;
        } else if b[i].is_ascii_alphabetic() {
            let start = i;
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            if i - start >= 3 {
                return Some((start, i));
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Matches of `needle` (lowercase) in the first `lines` lines the `lines`
/// command prints, without their SGR and case-insensitively, as the
/// search's default: what a full search must report.
fn corpus_matches(lines: usize, needle: &str) -> (usize, usize) {
    let mut corpus = Corpus::new(LINES_SEED);
    let (mut raw, mut text) = (String::new(), String::new());
    let (mut matches, mut with) = (0, 0);
    for _ in 0..lines {
        raw.clear();
        corpus.line(&mut raw);
        text.clear();
        let mut esc = false;
        for c in raw.chars() {
            match c {
                '\x1b' => esc = true,
                'm' if esc => esc = false,
                _ if !esc => text.extend(c.to_lowercase()),
                _ => {}
            }
        }
        let n = text.matches(needle).count();
        matches += n;
        with += usize::from(n > 0);
    }
    (matches, with)
}

/// Sets the title `bench:<name>#<n>` after the commands sent so far and
/// waits for it: everything printed before it has been parsed. Returns the
/// terminal's stats from its `bench title=` line.
fn bench_sync(t: &mut Launched, cmds: &mut Commands, name: &str, timeout: Duration) -> Result<TermStats, String> {
    let title = format!("{name}#{}", cmds.next);
    cmds.send(&format!("title {title}"))?;
    match t.wait_line(&format!("bench title=bench:{title} "), timeout)? {
        Some(rest) => Ok(parse_stats(&rest)),
        None => Err(format!("the output before bench:{title} never finished")),
    }
}

/// Sends `title <op>#<n>[ <arg>]` and waits up to `wait` for the app's
/// `bench op=<op> ` ack; returns the rest of it, or `None` when nothing
/// answers the op (a later milestone's): the scenario reports it skipped.
fn bench_try(
    t: &mut Launched,
    cmds: &mut Commands,
    op: &str,
    arg: &str,
    wait: Duration,
) -> Result<Option<String>, String> {
    let sep = if arg.is_empty() { "" } else { " " };
    cmds.send(&format!("title {op}#{}{sep}{arg}", cmds.next))?;
    t.wait_line(&format!("bench op={op} "), wait)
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
    /// The longest frame since the previous `bench:stats`, up to the
    /// present.
    frame_max_us: u64,
}

fn bench_stats(t: &mut Launched, cmds: &mut Commands) -> Result<Stats, String> {
    let line = bench_step(t, cmds, "stats")?;
    let get = |k| field(&line, k).ok_or_else(|| format!("bad stats ack: {line}"));
    Ok(Stats {
        at: Instant::now(),
        frames: get("frames")?,
        ticks: get("ticks")?,
        cpu_ms: get("ui_cpu_ms")?,
        frame_max_us: get("frame_max_us")?,
    })
}

/// What `bench_maximized` saw.
struct Maximized {
    /// Four panes in view, one of them maximized, and restored.
    tiled: Mem,
    full: Mem,
    restored: Mem,
    /// The covered pane's output, between these two.
    s0: Stats,
    s1: Stats,
    /// The panes' rects and grids, before and after.
    before: String,
    after: String,
    /// The acks say one pane was in view, then all of them.
    shown_ok: bool,
}

/// In the driver's tab, alone in its window: three splits, which leave the
/// driver out of the focus, then the focused pane is maximized over it and
/// restored, and once more while the driver streams; then they are closed.
fn bench_maximized(t: &mut Launched, cmds: &mut Commands) -> Result<Maximized, String> {
    let wait = Duration::from_secs(30);
    let panes = |t: &mut Launched| -> Result<String, String> {
        t.wait_line("bench op=panes ", wait)?.ok_or_else(|| "no `bench op=panes` line".into())
    };
    let mut before = String::new();
    for _ in 0..3 {
        cmds.send(&format!("title split#{}", cmds.next))?;
        before = panes(t)?;
        if t.wait_line("bench op=split ", wait)?.is_none() {
            return Err("no ack for bench:split".into());
        }
    }
    let tiled = sample_stable(t.pid, wait);
    let on = bench_step(t, cmds, "maximize")?;
    let full = sample_stable(t.pid, wait);
    cmds.send(&format!("title maximize#{}", cmds.next))?;
    let after = panes(t)?;
    let off = t.wait_line("bench op=maximize ", wait)?.ok_or("no ack for bench:maximize")?;
    let restored = sample_stable(t.pid, wait);
    // The output after the samples: its scrollback would count in them.
    bench_step(t, cmds, "maximize")?;
    let s0 = bench_stats(t, cmds)?;
    cmds.send(&format!("stream {STREAM_MS}"))?;
    bench_sync(t, cmds, "covered", wait)?;
    let s1 = bench_stats(t, cmds)?;
    bench_step(t, cmds, "maximize")?;
    for _ in 0..3 {
        bench_step(t, cmds, "close")?;
    }
    // The focus is the newest pane's after a split and does not move here, so
    // the lines differ only if a rect or a grid does.
    let places = |s: &str| s.split_once(" cell=").map_or(String::new(), |(_, p)| p.to_string());
    Ok(Maximized {
        tiled,
        full,
        restored,
        s0,
        s1,
        before: places(&before),
        after: places(&after),
        shown_ok: on == "on=1 shown=1" && off == "on=0 shown=4",
    })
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

    // It rings the bell: a mark on its tab, which then stays without a frame.
    cmds.send("bell")?;
    let mark = t.wait_line("bench op=mark ", Duration::from_secs(10))?;
    // The frame that draws it, before the count starts.
    std::thread::sleep(Duration::from_millis(300));
    let m0 = bench_stats(&mut t, &mut cmds)?;
    std::thread::sleep(Duration::from_millis(MARK_MS));
    let m1 = bench_stats(&mut t, &mut cmds)?;
    // Its tab, the first, comes after the newest. The mark goes only if the
    // window has the focus, which another program can take meanwhile.
    bench_step(&mut t, &mut cmds, "tab-next")?;
    let unmark = t.wait_line("bench op=mark ", Duration::from_secs(5))?;
    let front = window_of(t.pid).is_some_and(|h| h == unsafe { GetForegroundWindow() });
    for _ in 0..TABS {
        bench_step(&mut t, &mut cmds, "tab-next")?;
    }

    let mut close_ms = Vec::new();
    for _ in 0..TABS + PANES {
        let ack = bench_step(&mut t, &mut cmds, "close")?;
        close_ms.extend(field(&ack, "ms"));
    }
    let closed = sample_stable(t.pid, Duration::from_secs(30));
    let threads_closed = named_threads_settle(t.pid, "pty-", threads_idle, Duration::from_secs(10));
    let max = bench_maximized(&mut t, &mut cmds)?;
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
    print_mem(&format!("{name} 4 panes in a tab"), max.tiled, "");
    print_mem(&format!("{name} one maximized"), max.full, "");
    print_mem(&format!("{name} restored"), max.restored, "");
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

    let marked = mark.as_deref().is_some_and(|m| m.ends_with("mark=attention"));
    let (mark_frames, mark_cpu) = (m1.frames - m0.frames, m1.cpu_ms - m0.cpu_ms);
    // One scheduler tick (~15.6 ms) can fall in the titles that ask for it.
    let mark_ok = marked && mark_frames == 0 && mark_cpu <= 16;
    println!(
        "  a mark on a hidden tab: {}; {mark_frames} frames and {mark_cpu} ms of CPU over {MARK_MS} ms: {}",
        mark.as_deref().unwrap_or("none"),
        verdict(mark_ok)
    );
    let cleared = unmark.as_deref().is_some_and(|m| m.ends_with("mark=none"));
    let unmark_ok = cleared || !front;
    match (cleared, front) {
        (false, false) => {
            println!("  the mark goes when its tab is shown: skipped, the window does not have the focus")
        }
        _ => println!("  the mark goes when its tab is shown: {}", verdict(cleared)),
    }

    let threads_ok = threads_idle == 2 && threads_peak == 2 + 2 * (TABS + PANES) && threads_closed == threads_idle;
    println!(
        "  pty-* threads: {threads_idle} idle, {threads_peak} at the peak, {threads_closed} after closing: {}",
        verdict(threads_ok)
    );
    // A covered pane is like a hidden tab's: no frames, a few ticks. The
    // maximized one is idle.
    let covered_ms = max.s1.at.duration_since(max.s0.at).as_millis() as u64;
    let (frames, ticks) = (max.s1.frames - max.s0.frames, max.s1.ticks - max.s0.ticks);
    let covered_ok = frames == 0 && ticks <= covered_ms / 250 + 1;
    println!(
        "  covered pane under output: {frames} frames, {ticks} ticks over {covered_ms} ms: {}",
        verdict(covered_ok)
    );
    // No more memory than with every pane in view, and as before once restored.
    let over = mb(max.full.private) - mb(max.tiled.private);
    let back = mb(max.restored.private) - mb(max.tiled.private);
    let max_mem_ok = over <= ROUND_SLACK_MB && back.abs() <= ROUND_SLACK_MB;
    println!(
        "  maximized: {over:+.2} MB, restored: {back:+.2} MB (within {ROUND_SLACK_MB} MB): {}",
        verdict(max_mem_ok)
    );
    let places_ok = max.shown_ok && !max.before.is_empty() && max.before == max.after;
    println!("  restored panes have their places and grids: {}", verdict(places_ok));
    if !places_ok {
        println!("    before {}\n    after  {}", max.before, max.after);
    }
    let max_ok = covered_ok && max_mem_ok && places_ok;
    println!("  spawn ms (tab-new, split): {spawn_ms:?}; close ms: {close_ms:?}");
    let hidden_ok = frames_ok && ticks_ok && cpu_ok && title_ok && mark_ok && unmark_ok;
    Ok(tab_ok && pane_ok && returned && round_ok && hidden_ok && threads_ok && max_ok)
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
        return Err(
            "the window was restored before the scenario restored it; run it again without touching the window".into(),
        );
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

    // A pane closed while minimized (its shell ended): the one beside it
    // gets its space, and keeps its scrollback.
    cmds.send(&format!("lines {MINIMIZED_LINES}"))?;
    let alone = bench_sync(&mut t, &mut cmds, "alone", Duration::from_secs(30))?;
    bench_step(&mut t, &mut cmds, "split")?;
    show(hwnd, SW_MINIMIZE);
    t.wait_line("bench op=minimized", Duration::from_secs(10))?.ok_or("the second minimize was not seen")?;
    bench_step(&mut t, &mut cmds, "close")?;
    let closed = bench_sync(&mut t, &mut cmds, "closed", Duration::from_secs(10)).unwrap_or_default();
    show(hwnd, SW_RESTORE);
    t.wait_line("bench op=restored ", Duration::from_secs(10))?.ok_or("the second restore was not seen")?;
    let back = bench_sync(&mut t, &mut cmds, "back", Duration::from_secs(30))?;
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
    // The screen may have given or taken a few rows.
    let kept = (closed.cols, back.cols) == (alone.cols, alone.cols) && back.lines + 100 >= alone.lines;
    println!(
        "  pane closed while minimized: its neighbour had {}x{} columns x rows, then {}x{}, restored {}x{}: {}",
        alone.cols,
        alone.lines,
        closed.cols,
        closed.lines,
        back.cols,
        back.lines,
        verdict(kept)
    );
    Ok(gpu_ok && private_ok && title_ok && restore_ok && cloak_ok && kept)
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

/// Private Bytes `b − a` in MB, signed.
fn delta_mb(a: Mem, b: Mem) -> f64 {
    mb(b.private) - mb(a.private)
}

fn verdict(ok: bool) -> &'static str {
    if ok { "PASS" } else { "FAIL" }
}

fn bench_blocks(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let extra = format!("[scrollback]\nlines = {BLOCKS_SCROLLBACK}\n\n");
    let dir = bench_setup("blocks", "bench-shell", &[], &extra)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    let ingest = Duration::from_secs(600);

    // The output alone and the same output with the marks, each cleared
    // after its sample, in rounds that alternate which goes first: the
    // second run of a round finds the heap the first one grew and gave
    // back (Phase 4, milestone 2).
    let mut rounds = Vec::new();
    let mut list = None;
    let mut ingest_s = 0.0;
    for round in 0..BLOCK_ROUNDS {
        let mut runs = [None, None];
        for k in 0..2 {
            let marks = (round + k) % 2 == 1;
            let t0 = Instant::now();
            let plain_arg = if marks { "" } else { " plain" };
            cmds.send(&format!("blocks {BLOCKS} {BLOCK_LINES}{plain_arg}"))?;
            let stats = bench_sync(&mut t, &mut cmds, if marks { "marked" } else { "plain" }, ingest)?;
            if marks {
                ingest_s = t0.elapsed().as_secs_f64();
            }
            let mem = sample_stable(t.pid, Duration::from_secs(30));
            if marks {
                list = bench_try(&mut t, &mut cmds, "blocks", "", SKIP_AFTER)?;
            }
            // The last round ends with the marked run: the prompt jumps
            // walk its blocks before the clear.
            if round + 1 < BLOCK_ROUNDS || k == 0 {
                cmds.send("clear")?;
                bench_sync(&mut t, &mut cmds, "cleared", Duration::from_secs(60))?;
            }
            runs[usize::from(marks)] = Some((mem, stats));
        }
        let [Some(plain), Some(marked)] = runs else { unreachable!() };
        rounds.push((round % 2 == 1, plain, marked));
    }
    // Ctrl+Shift+Up from the bottom to the oldest prompt, then Down back
    // to the bottom, through the cold pages.
    // First in steps of `BLOCKS_STEP` prompts, each drawn: frames over cold
    // pages with cards and pinned headers (what an `alloc-count` build
    // checks).
    for op in ["prompt-prev", "prompt-next"] {
        for _ in 0..BLOCKS.div_ceil(BLOCKS_STEP) {
            bench_try(&mut t, &mut cmds, op, &BLOCKS_STEP.to_string(), Duration::from_secs(10))?;
        }
    }
    let walk = (2 * BLOCKS).to_string();
    let walk_up = bench_try(&mut t, &mut cmds, "prompt-prev", &walk, Duration::from_secs(60))?;
    let walk_down = bench_try(&mut t, &mut cmds, "prompt-next", &walk, Duration::from_secs(60))?;
    cmds.send("clear")?;
    bench_sync(&mut t, &mut cmds, "cleared", Duration::from_secs(60))?;
    let cleared = sample_stable(t.pid, Duration::from_secs(30));
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!(
        "mem-bench: blocks, {BLOCKS} blocks of 1 + {BLOCK_LINES} lines, with and without OSC 133 marks, \
         {BLOCK_ROUNDS} rounds (settle {} s)",
        o.settle
    );
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    for (r, (marked_first, (plain, _), (marked, _))) in rounds.iter().enumerate() {
        let runs = [("no marks", plain), ("with marks", marked)];
        for (label, m) in if *marked_first { [runs[1], runs[0]] } else { runs } {
            print_mem(&format!("{name} {} {label}", r + 1), *m, &format!("   {:+.2} MB", delta_mb(idle, *m)));
        }
    }
    print_mem(&format!("{name} after clear"), cleared, "");
    print_children(&kids);
    print_first_frame(first_frame);
    let lines = BLOCKS * (1 + BLOCK_LINES);
    let mut evicted = false;
    let mut per_round = Vec::new();
    for (r, (marked_first, (plain, ps), (marked, ms))) in rounds.iter().enumerate() {
        let per_block = (marked.private as f64 - plain.private as f64) / BLOCKS as f64;
        let heap_per_block = (ms.heap_bytes as f64 - ps.heap_bytes as f64) / BLOCKS as f64;
        println!(
            "  round {} ({} first): {} cols, {} / {} scrollback lines, {:.2} / {:.2} MB heap by Term accounting; \
             {per_block:+.1} B private per block ({heap_per_block:+.1} B by Term accounting)",
            r + 1,
            if *marked_first { "marks" } else { "no marks" },
            ms.cols,
            ps.lines,
            ms.lines,
            mb(ps.heap_bytes),
            mb(ms.heap_bytes),
        );
        evicted |= ps.lines != ms.lines || ms.lines + 64 < lines;
        per_round.push(per_block);
    }
    println!("  ingest with marks: {ingest_s:.1} s");
    if evicted {
        println!("  WARNING: expected ~{lines} scrollback lines in every run");
    }
    print_log(&log);

    // The budget is the BlockList's own heap, which is exact; the private
    // delta only catches a cost it does not account for.
    let block_ok = match &list {
        Some(ack) => {
            let (n, bytes) = (field(ack, "blocks").unwrap_or(0), field(ack, "bytes").unwrap_or(0));
            let per = bytes as f64 / n.max(1) as f64;
            let ok = n as usize == BLOCKS && per < BLOCK_BUDGET_B;
            println!(
                "  bench:blocks: {n} blocks, {bytes} B, {per:.1} B per block, budget {BLOCK_BUDGET_B:.0} B: {}",
                verdict(ok)
            );
            ok
        }
        None => {
            println!("  bench:blocks: no ack: FAIL");
            false
        }
    };
    per_round.sort_by(f64::total_cmp);
    let median = per_round[per_round.len() / 2];
    let leak_ok = median < BLOCK_LEAK_B;
    println!(
        "  private per block over the output alone: median {median:+.1} B of {:+.1} .. {:+.1} B, \
         leak check {BLOCK_LEAK_B:.0} B: {}",
        per_round[0],
        per_round[per_round.len() - 1],
        verdict(leak_ok)
    );
    // Every jump lands on a block's first row (Down's last ones on the
    // bottom); Up stops at the oldest block, Down at the bottom. The few
    // blocks on the last page are not reached by Up from there.
    let blocks_n = list.as_deref().and_then(|a| field(a, "blocks")).unwrap_or(0);
    let mut walk_ok = true;
    for (dir, ack) in [("up", &walk_up), ("down", &walk_down)] {
        match ack {
            Some(a) => {
                let (moved, landed) = (field(a, "moved").unwrap_or(0), field(a, "landed").unwrap_or(0));
                let (offset, top) = (field(a, "offset").unwrap_or(0), field(a, "top").unwrap_or(0));
                let end_ok = if dir == "up" { moved + 16 >= blocks_n } else { offset == 0 };
                let ok = moved > 0 && moved == landed && end_ok;
                walk_ok &= ok;
                println!(
                    "  prompt jumps {dir}: {moved} moved, {landed} on a prompt, ended at line {top} offset {offset}: {}",
                    verdict(ok)
                );
            }
            None => println!("  prompt jumps {dir}: skipped"),
        }
    }
    let left = delta_mb(idle, cleared);
    let returned = left < RETURNED_SLACK_MB;
    println!("  after clear: {left:.1} MB above idle, memory returned: {}", if returned { "yes" } else { "NO" });
    Ok(block_ok && leak_ok && returned && !evicted && walk_ok)
}

fn bench_search(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let lines = o.lines;
    let mut extra = format!("[scrollback]\nlines = {lines}\n\n");
    for i in 0..PALETTE_SHELLS {
        extra += &format!("[[shells]]\nname = \"Bench shell {i}\"\nprogram = \"wsl.exe\"\nargs = [\"-d\", \"x\"]\n\n");
    }
    let dir = bench_setup("search", "bench-shell", &[], &extra)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);

    cmds.send(&format!("lines {lines}"))?;
    let stats = bench_sync(&mut t, &mut cmds, "filled", Duration::from_secs(600))?;
    let full = sample_stable(t.pid, Duration::from_secs(30));

    let s0 = bench_stats(&mut t, &mut cmds)?;
    // The worst case first (every page scanned), then a word with matches
    // to step through.
    let mut searches = Vec::new();
    for needle in [SEARCH_NONE, SEARCH_WORD] {
        let ack = bench_try(&mut t, &mut cmds, "search", needle, SEARCH_WAIT)?;
        let open = ack.as_ref().map(|_| sample_stable(t.pid, Duration::from_secs(30)));
        searches.push((needle, ack, open));
    }
    let mut nexts = 0;
    for _ in 0..SEARCH_NEXT {
        if bench_try(&mut t, &mut cmds, "search-next", "", SKIP_AFTER)?.is_none() {
            break;
        }
        nexts += 1;
    }
    let s1 = bench_stats(&mut t, &mut cmds)?;
    let close = bench_try(&mut t, &mut cmds, "search-close", "", SKIP_AFTER)?;
    // The view back where the `full` sample saw it (see the module docs).
    bench_step(&mut t, &mut cmds, "scroll-end")?;
    let closed = sample_stable(t.pid, Duration::from_secs(30));
    // The same again: what the first search leaves is paid once, what each
    // one leaves would be a leak.
    for needle in [SEARCH_NONE, SEARCH_WORD] {
        bench_try(&mut t, &mut cmds, "search", needle, SEARCH_WAIT)?;
    }
    for _ in 0..nexts {
        bench_try(&mut t, &mut cmds, "search-next", "", SKIP_AFTER)?;
    }
    bench_try(&mut t, &mut cmds, "search-close", "", SKIP_AFTER)?;
    bench_step(&mut t, &mut cmds, "scroll-end")?;
    let first_closed = closed;
    let closed = sample_stable(t.pid, Duration::from_secs(30));

    // Typed one char at a time, as from the keyboard: each a filter frame.
    // The first opens it, which looks for the shells.
    let mut palette_us = None;
    for n in 1..PALETTE_FILTER.len() {
        let ack = bench_try(&mut t, &mut cmds, "palette", &PALETTE_FILTER[..n], SKIP_AFTER)?;
        palette_us = palette_us.or(ack.and_then(|a| field(&a, "open_us")));
    }
    let palette = bench_try(&mut t, &mut cmds, "palette", PALETTE_FILTER, SKIP_AFTER)?;
    let palette_open = palette.as_ref().map(|_| sample_stable(t.pid, Duration::from_secs(30)));
    let palette_close = bench_try(&mut t, &mut cmds, "palette-close", "", SKIP_AFTER)?;
    let palette_closed = sample_stable(t.pid, Duration::from_secs(30));
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: search, {lines} corpus lines, then the palette (settle {} s)", o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    print_mem(&format!("{name} full scrollback"), full, &format!("   {:+.2} MB", delta_mb(idle, full)));
    for (needle, _, open) in &searches {
        if let Some(m) = open {
            print_mem(&format!("{name} search {needle:?} open"), *m, &format!("   {:+.2} MB", delta_mb(full, *m)));
        }
    }
    let left = format!("   {:+.2} MB", delta_mb(full, first_closed));
    print_mem(&format!("{name} search closed"), first_closed, &left);
    let left = format!("   {:+.2} MB", delta_mb(first_closed, closed));
    print_mem(&format!("{name} search closed again"), closed, &left);
    if let Some(m) = palette_open {
        print_mem(&format!("{name} palette open"), m, &format!("   {:+.2} MB", delta_mb(closed, m)));
    }
    let back = format!("   {:+.2} MB", delta_mb(closed, palette_closed));
    print_mem(&format!("{name} palette closed"), palette_closed, &back);
    print_children(&kids);
    print_first_frame(first_frame);
    println!(
        "  terminal: {} cols, {} scrollback lines, {:.2} MB heap by Term accounting",
        stats.cols,
        stats.lines,
        mb(stats.heap_bytes)
    );
    print_log(&log);

    let mut ok = true;
    let mut answered = false;
    for (needle, ack, open) in &searches {
        let (want, with) = corpus_matches(lines, needle);
        let Some(ack) = ack else {
            println!("  search {needle:?}: skipped (expected {want} matches in {with} lines)");
            continue;
        };
        answered = true;
        let (matches, ms) = (field(ack, "matches"), field(ack, "ms").unwrap_or(u64::MAX));
        let fast = ms < SEARCH_BUDGET_MS;
        let found = matches == Some(want as u64);
        println!(
            "  search {needle:?}: {} matches (expected {want}): {}; {ms} ms (budget {SEARCH_BUDGET_MS} ms): {}",
            matches.map_or("no".into(), |m| m.to_string()),
            verdict(found),
            verdict(fast)
        );
        let open = open.map_or(0.0, |m| delta_mb(full, m));
        let small = open < SEARCH_OPEN_BUDGET_MB;
        println!("  search {needle:?} open: {open:+.2} MB, budget {SEARCH_OPEN_BUDGET_MB:.0} MB: {}", verdict(small));
        ok &= fast && found && small;
    }
    if nexts == 0 {
        println!("  search-next: skipped");
    } else {
        let all = nexts == SEARCH_NEXT;
        println!("  search-next: {nexts} of {SEARCH_NEXT} acked: {}", verdict(all));
        ok &= all;
    }
    let frames = s1.frames - s0.frames;
    let frame_ok = s1.frame_max_us < FRAME_BUDGET_US;
    println!(
        "  longest frame while searching: {} µs over {frames} frames (budget {FRAME_BUDGET_US} µs): {}",
        s1.frame_max_us,
        verdict(frame_ok)
    );
    ok &= frame_ok;
    match close {
        Some(_) => {
            let first = delta_mb(full, first_closed);
            let small = first < SEARCH_OPEN_BUDGET_MB;
            let v = verdict(small);
            println!("  first search closed: {first:+.2} MB kept, budget {SEARCH_OPEN_BUDGET_MB:.0} MB: {v}");
            let left = delta_mb(first_closed, closed);
            let back = left < CLOSED_SLACK_MB;
            let v = verdict(back);
            println!("  second search closed: {left:+.2} MB over the first (within {CLOSED_SLACK_MB} MB): {v}");
            ok &= small && back;
        }
        None if answered => {
            println!("  search-close: no ack: FAIL");
            ok = false;
        }
        None => println!("  search-close: skipped"),
    }
    match (palette_open, palette_close) {
        (Some(open), Some(_)) => {
            let (size, left) = (delta_mb(closed, open), delta_mb(closed, palette_closed));
            let (small, back) = (size < PALETTE_BUDGET_MB, left < CLOSED_SLACK_MB);
            let (vs, vb) = (verdict(small), verdict(back));
            println!("  palette {PALETTE_FILTER:?} open: {size:+.2} MB, budget {PALETTE_BUDGET_MB} MB: {vs}");
            println!("  palette closed: {left:+.2} MB from before it opened (within {CLOSED_SLACK_MB} MB): {vb}");
            let us = palette_us.unwrap_or(u64::MAX);
            let (fast, matches) = (us < FRAME_BUDGET_US, palette.as_deref().and_then(|a| field(a, "matches")));
            // "New tab: ..." matches the filter, so every shell is listed.
            let listed = matches.is_some_and(|m| m >= PALETTE_SHELLS as u64);
            println!(
                "  palette opened with {PALETTE_SHELLS} shells of the config in {us} µs (budget {FRAME_BUDGET_US} µs), \
                 {} matches: {}",
                matches.unwrap_or(0),
                verdict(fast && listed)
            );
            ok &= small && back && fast && listed;
        }
        (Some(_), None) => {
            println!("  palette-close: no ack: FAIL");
            ok = false;
        }
        (None, _) => println!("  palette: skipped"),
    }
    Ok(ok)
}

fn bench_links(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let lines = o.lines;
    let dir = bench_setup("links", "bench-shell", &[], &format!("[scrollback]\nlines = {lines}\n\n"))?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);

    let t0 = Instant::now();
    cmds.send(&format!("links {lines}"))?;
    let stats = bench_sync(&mut t, &mut cmds, "done", Duration::from_secs(600))?;
    let ingest = t0.elapsed();
    let full = sample_stable(t.pid, Duration::from_secs(30));
    cmds.send("clear")?;
    bench_sync(&mut t, &mut cmds, "cleared", Duration::from_secs(60))?;
    let cleared = sample_stable(t.pid, Duration::from_secs(30));
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: links, {lines} corpus lines with an OSC 8 link each (settle {} s)", o.settle);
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
    if stats.lines + 64 < lines {
        println!("  WARNING: expected ~{lines} scrollback lines, got {}", stats.lines);
    }
    print_log(&log);
    let budget = o.budget.unwrap_or(SCROLLBACK_BUDGET_MB);
    let added = delta_mb(idle, full);
    let ok = added < budget;
    println!("  links scrollback private delta {added:.1} MB, budget {budget:.0} MB: {}", verdict(ok));
    let left = delta_mb(idle, cleared);
    let returned = left < RETURNED_SLACK_MB;
    println!("  after clear: {left:.1} MB above idle, memory returned: {}", if returned { "yes" } else { "NO" });
    Ok(ok && returned)
}

fn bench_quick_select(o: &Opts) -> Result<bool, String> {
    let wait = Duration::from_secs(30);
    let exe = terminal_exe(o)?;
    let dir = bench_setup("quick-select", "bench-shell", &["ascii".into()], "")?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    cmds.send("paths")?;
    bench_sync(&mut t, &mut cmds, "filled", wait)?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let before = sample_stable(t.pid, wait);
    // Resets the longest frame.
    bench_stats(&mut t, &mut cmds)?;
    let (mut acks, mut open, mut first_closed) = (Vec::new(), before, before);
    for i in 1..=2 * QUICK_ROUNDS {
        acks.push(bench_step(&mut t, &mut cmds, "quick-select")?);
        if i == QUICK_ROUNDS {
            open = sample_stable(t.pid, wait);
        }
        bench_step(&mut t, &mut cmds, "quick-close")?;
        if i == QUICK_ROUNDS {
            first_closed = sample_stable(t.pid, wait);
        }
    }
    let closed = sample_stable(t.pid, wait);
    let opened = bench_stats(&mut t, &mut cmds)?;

    // The labels stay on what they had under a flood.
    bench_step(&mut t, &mut cmds, "quick-select")?;
    let s0 = bench_stats(&mut t, &mut cmds)?;
    cmds.send(&format!("stream {STREAM_MS}"))?;
    bench_sync(&mut t, &mut cmds, "streamed", wait)?;
    let s1 = bench_stats(&mut t, &mut cmds)?;
    bench_step(&mut t, &mut cmds, "quick-close")?;
    let s2 = bench_stats(&mut t, &mut cmds)?;
    cmds.send("stream 500")?;
    bench_sync(&mut t, &mut cmds, "drawn", wait)?;
    let s3 = bench_stats(&mut t, &mut cmds)?;
    let (kids, log) = t.finish();

    println!("mem-bench: quick select on a full screen of paths, 2 x {QUICK_ROUNDS} times (settle {} s)", o.settle);
    let name = exe_name(&exe);
    print_header();
    print_mem(&format!("{name} before"), before, "");
    print_mem(&format!("{name} open"), open, &format!("   {:+.2} MB", delta_mb(before, open)));
    print_mem(&format!("{name} closed"), first_closed, &format!("   {:+.2} MB", delta_mb(before, first_closed)));
    let more = format!("   {:+.2} MB", delta_mb(first_closed, closed));
    print_mem(&format!("{name} closed again"), closed, &more);
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);
    let max = |k| acks.iter().map(|a| field(a, k).unwrap_or(u64::MAX)).max().unwrap_or(u64::MAX);
    let labels = acks.iter().map(|a| field(a, "labels").unwrap_or(0)).min().unwrap_or(0);
    println!("  {labels} labels, {} KiB of heap, found and drawn in {} µs at most", max("heap") / 1024, max("scan_us"));
    let mut ok = true;
    let mut check = |what: String, pass: bool| {
        println!("  {what}: {}", verdict(pass));
        ok &= pass;
    };
    check(format!("{labels} labels, more than 26"), labels > 26);
    let us = max("open_us");
    check(format!("from the key to the labels {us} µs, budget {FRAME_BUDGET_US} µs"), us < FRAME_BUDGET_US);
    let frame = opened.frame_max_us;
    check(format!("longest frame {frame} µs, budget {FRAME_BUDGET_US} µs"), frame < FRAME_BUDGET_US);
    let budget = o.budget.unwrap_or(QUICK_BUDGET_MB);
    let added = delta_mb(before, open);
    check(format!("open {added:+.2} MB, budget {budget} MB"), added < budget);
    let first = delta_mb(before, first_closed);
    check(format!("first {QUICK_ROUNDS} rounds {first:+.2} MB kept, budget {budget} MB"), first < budget);
    let left = delta_mb(first_closed, closed);
    let what = format!("{QUICK_ROUNDS} more rounds {left:+.2} MB over the first (within {CLOSED_SLACK_MB} MB)");
    check(what, left < CLOSED_SLACK_MB);
    let (frames, ticks) = (s1.frames - s0.frames, s1.ticks - s0.ticks);
    check(format!("{frames} frames and {ticks} ticks under {STREAM_MS} ms of output"), frames == 0 && ticks > 0);
    check(format!("{} frames under output once closed", s3.frames - s2.frames), s3.frames > s2.frames);
    Ok(ok)
}

/// Writes a history file of `n` distinct commands of typical length
/// (~40 B), one in fifty multi-line, in the app's format (`\` as `\`, a
/// line break as `\n`).
fn write_history(path: &Path, n: usize) -> Result<usize, String> {
    let mut out = String::with_capacity(n * 48);
    let mut text = 0;
    for i in 0..n {
        let cmd = match i % 5 {
            0 => format!("git checkout -b feature/history-{i}"),
            1 => format!("cargo test -p brizna-term grid_{i} -- --nocapture"),
            2 => format!(r"cd C:\Users\me\src\project-{i}"),
            3 => format!("ls -la /var/log/app{i} | grep error"),
            _ if i % 50 == 4 => format!("for f in *.log; do\n  gzip \"$f\" # {i}\ndone"),
            _ => format!("ssh deploy@host{i} 'systemctl restart app'"),
        };
        text += cmd.len();
        out.push_str(&cmd.replace('\\', r"\\").replace('\n', r"\n"));
        out.push('\n');
    }
    std::fs::write(path, out).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(text)
}

fn bench_history(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let dir = bench_setup("history", "bench-shell", &[], "")?;
    let text = write_history(&dir.join("brizna").join("history"), HISTORY_ENTRIES)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    let at_idle = bench_step(&mut t, &mut cmds, "history")?;
    // What the first Up does.
    let load = bench_try(&mut t, &mut cmds, "history", "load", Duration::from_secs(10))?
        .ok_or("no ack for bench:history load")?;
    let loaded = sample_stable(t.pid, Duration::from_secs(30));
    // The editor's suggestion for a buffer: one that matches thousands of
    // entries down (the newest `…history-1…` is entry 1995, so 8000 are
    // scanned first) and one that matches none (all of them scanned).
    let hit =
        bench_try(&mut t, &mut cmds, "history", "suggest git checkout -b feature/history-1", Duration::from_secs(10))?
            .ok_or("no ack for bench:history suggest")?;
    let miss = bench_try(&mut t, &mut cmds, "history", "suggest docker compose up", Duration::from_secs(10))?
        .ok_or("no ack for bench:history suggest")?;
    // Every window minimized: dropped.
    let Some(hwnd) = window_of(t.pid) else {
        let (_, log) = t.finish();
        print_log(&log);
        return Err("no visible window found for the terminal".into());
    };
    show(hwnd, SW_MINIMIZE);
    let minimized = t.wait_line("bench op=minimized", Duration::from_secs(10))?;
    let after_minimize = bench_step(&mut t, &mut cmds, "history")?;
    show(hwnd, SW_RESTORE);
    t.wait_line("bench op=restored ", Duration::from_secs(10))?;
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: history, {HISTORY_ENTRIES} entries ({:.2} MB of text) (settle {} s)", mb(text), o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    print_mem(&format!("{name} history loaded"), loaded, "");
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);
    let get = |line: &str, k| field(line, k).unwrap_or(u64::MAX);
    let lazy = get(&at_idle, "loaded") == 0;
    println!("  nothing read before the first keystroke: {}", verdict(lazy));
    let entries = get(&load, "entries") as usize;
    let entries_ok = entries == HISTORY_ENTRIES;
    println!("  entries loaded {entries}: {}", verdict(entries_ok));
    let load_ms = get(&load, "load_us") as f64 / 1000.0;
    let load_ok = load_ms < HISTORY_LOAD_BUDGET_MS as f64;
    println!("  load {load_ms:.1} ms, budget {HISTORY_LOAD_BUDGET_MS} ms: {}", verdict(load_ok));
    let budget = o.budget.unwrap_or(HISTORY_BUDGET_MB);
    let heap = mb(get(&load, "bytes") as usize);
    let added = delta_mb(idle, loaded);
    let mem_ok = added < budget && heap < budget;
    println!(
        "  loaded private delta {added:+.2} MB ({heap:.2} MB of heap by its own accounting), budget {budget:.0} MB: {}",
        verdict(mem_ok)
    );
    let mut suggest_ok = true;
    for (what, line, found) in [("a match", &hit, 1), ("no match", &miss, 0)] {
        let us = get(line, "suggest_ns") as f64 / 1000.0;
        let ok = get(line, "found") == found && us < SUGGEST_BUDGET_US as f64;
        println!("  suggestion with {what}: {us:.0} us, budget {SUGGEST_BUDGET_US} us: {}", verdict(ok));
        suggest_ok &= ok;
    }
    let dropped = minimized.is_some() && get(&after_minimize, "loaded") == 0;
    println!("  dropped with every window minimized: {}", verdict(dropped));
    Ok(lazy && entries_ok && load_ok && mem_ok && suggest_ok && dropped)
}

/// The `us=` of every `bench op=<op>` line in `log`.
fn acks_us(log: &[String], op: &str) -> Vec<u64> {
    let prefix = format!("bench op={op} ");
    log.iter().filter_map(|l| field(l.strip_prefix(&prefix)?, "us")).collect()
}

/// The value at quantile `q` of `sorted` (0 when empty).
fn quantile(sorted: &[u64], q: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

fn bench_throughput(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let extra = format!("[scrollback]\nlines = {SCROLLBACK_LINES}\n\n");
    let dir = bench_setup("throughput", "bench-shell", &[], &extra)?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);

    let s0 = bench_stats(&mut t, &mut cmds)?;
    cmds.send(&format!("flood {FLOOD_MB}"))?;
    t.wait_line("bench title=bench:flood-start#", Duration::from_secs(30))?
        .ok_or("the flood never started (no bench:flood-start title)")?;
    let t0 = Instant::now();
    let done = t
        .wait_line("bench title=bench:flood-done#", Duration::from_secs(600))?
        .ok_or("the flood never finished (no bench:flood-done title)")?;
    let wall = t0.elapsed();
    let s1 = bench_stats(&mut t, &mut cmds)?;
    let full = sample_stable(t.pid, Duration::from_secs(30));
    cmds.send("clear")?;
    bench_sync(&mut t, &mut cmds, "cleared", Duration::from_secs(60))?;
    let cleared = sample_stable(t.pid, Duration::from_secs(30));
    let (kids, log) = t.finish();

    let stats = parse_stats(&done);
    let bytes = field(&done, "bytes").unwrap_or(0);
    let (shell_ms, pings_sent) = (field(&done, "ms").unwrap_or(0), field(&done, "pings").unwrap_or(0));
    let mut pings = acks_us(&log, "ping");
    pings.sort_unstable();
    let name = exe_name(&exe);
    println!(
        "mem-bench: throughput, {FLOOD_MB} MiB of corpus into a {SCROLLBACK_LINES}-line scrollback (settle {} s)",
        o.settle
    );
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    print_mem(&format!("{name} after the flood"), full, &format!("   {:+.2} MB", delta_mb(idle, full)));
    print_mem(&format!("{name} after clear"), cleared, "");
    print_children(&kids);
    print_first_frame(first_frame);
    println!(
        "  terminal: {} cols, {} scrollback lines, {:.2} MB heap by Term accounting",
        stats.cols,
        stats.lines,
        mb(stats.heap_bytes)
    );
    print_log(&log);
    let mbs = mb(bytes as usize) / wall.as_secs_f64();
    println!(
        "  throughput: {:.1} MiB in {:.2} s from the first byte to the last parsed, {mbs:.1} MiB/s \
         (the shell wrote it in {:.2} s)",
        mb(bytes as usize),
        wall.as_secs_f64(),
        shell_ms as f64 / 1000.0
    );
    let frames = s1.frames - s0.frames;
    let frame_ok = s1.frame_max_us <= FLOOD_FRAME_BUDGET_US;
    println!(
        "  longest frame: {} µs over {frames} frames (budget {FLOOD_FRAME_BUDGET_US} µs): {}",
        s1.frame_max_us,
        verdict(frame_ok)
    );
    let slowest = pings.last().copied().unwrap_or(0);
    let ping_ok = pings.len() as u64 == pings_sent && pings_sent > 0 && slowest <= ONE_FRAME_US;
    println!(
        "  pings: {} of {pings_sent} answered, p50 {} µs, slowest {slowest} µs (budget {ONE_FRAME_US} µs): {}",
        pings.len(),
        quantile(&pings, 0.5),
        verdict(ping_ok)
    );
    let left = delta_mb(idle, cleared);
    let returned = left < RETURNED_SLACK_MB;
    println!("  after clear: {left:.1} MB above idle, memory returned: {}", if returned { "yes" } else { "NO" });
    Ok(frame_ok && ping_ok && returned)
}

/// A child process killed when dropped (a scenario that fails midway).
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One launch of the latency scenario.
struct KeyRun {
    idle: Mem,
    first_frame: Option<u64>,
    kids: Vec<(String, Mem)>,
    log: Vec<String>,
    /// Keys sent, and the acks: µs from the key to the present that showed
    /// it, the presents in between, and whether the editor took it.
    sent: usize,
    acks: Vec<(u64, u64, bool)>,
}

/// pwsh with the shell integration, the editor on or off: its driver
/// attached, the prompt up (a block open), then `KEYS` chars, each followed
/// by a Backspace, `KEY_EVERY` apart.
fn latency_run(exe: &Path, o: &Opts, editor: bool) -> Result<KeyRun, String> {
    let name = if editor { "latency" } else { "latency-echo" };
    let dir = bench_config(
        name,
        &format!(
            "[editor]\nenabled = {editor}\n\n[shell]\nprogram = 'pwsh.exe'\nargs = ['-NoLogo', '-NoProfile']\n\
             integration = true\n"
        ),
    )?;
    let mut t = Launched::spawn(exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    let t0 = Instant::now();
    let pwsh = loop {
        let kids = descendants(t.pid);
        if let Some((pid, _)) = kids.iter().find(|(_, n)| n.eq_ignore_ascii_case("pwsh.exe")) {
            break *pid;
        }
        if t0.elapsed() > Duration::from_secs(15) {
            return Err("pwsh.exe never started (the latency scenario needs PowerShell 7)".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    let driver = Command::new(me)
        .arg("bench-attach")
        .arg(&dir)
        .arg(pwsh.to_string())
        .creation_flags(DETACHED_PROCESS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("start bench-attach: {e}"))?;
    let _driver = KillOnDrop(driver);
    t.wait_line("bench title=bench:attached", Duration::from_secs(15))?
        .ok_or("the driver never attached to pwsh's console (no bench:attached title)")?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    // The prompt: the integration's marks opened a block (and, with the
    // editor on, it is active there).
    let t0 = Instant::now();
    loop {
        let blocks = bench_try(&mut t, &mut cmds, "blocks", "", SKIP_AFTER)?;
        if blocks.as_deref().and_then(|a| field(a, "blocks")).is_some_and(|n| n > 0) {
            break;
        }
        if t0.elapsed() > Duration::from_secs(30) {
            return Err("pwsh's prompt never came (no block from the shell integration)".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if editor {
        let t0 = Instant::now();
        while !bench_try(&mut t, &mut cmds, "editor-type", "", SKIP_AFTER)?
            .is_some_and(|a| field(&a, "active") == Some(1))
        {
            if t0.elapsed() > Duration::from_secs(10) {
                return Err("the editor never became active at pwsh's prompt".into());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    // PSReadLine reads keys a moment after the prompt is drawn.
    std::thread::sleep(Duration::from_secs(1));
    let (mut sent, mut acks) = (0, Vec::with_capacity(2 * KEYS));
    for i in 0..KEYS {
        let c = char::from(b'a' + (i % 26) as u8).to_string();
        for arg in [c.as_str(), "BS"] {
            sent += 1;
            if let Some(a) = bench_try(&mut t, &mut cmds, "key", arg, SKIP_AFTER)? {
                let get = |k| field(&a, k).unwrap_or(u64::MAX);
                acks.push((get("us"), get("presents"), get("editor") == 1));
            }
            std::thread::sleep(KEY_EVERY);
        }
    }
    let (kids, log) = t.finish();
    Ok(KeyRun { idle, first_frame, kids, log, sent, acks })
}

/// Prints a latency run's quantiles; returns p99 in µs and in presents.
fn print_keys(label: &str, run: &KeyRun) -> (u64, u64) {
    let mut us: Vec<u64> = run.acks.iter().map(|a| a.0).collect();
    let mut presents: Vec<u64> = run.acks.iter().map(|a| a.1).collect();
    us.sort_unstable();
    presents.sort_unstable();
    let q = |v: &[u64]| (quantile(v, 0.5), quantile(v, 0.99), v.last().copied().unwrap_or(0));
    let ((u50, u99, umax), (p50, p99, pmax)) = (q(&us), q(&presents));
    println!(
        "  {label}: {} of {} keys shown; p50 {u50} µs, p99 {u99} µs, max {umax} µs; \
         presents in between p50 {p50}, p99 {p99}, max {pmax}",
        run.acks.len(),
        run.sent
    );
    (u99, p99)
}

fn bench_latency(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    let editor = latency_run(&exe, o, true)?;
    let echo = latency_run(&exe, o, false)?;

    let name = exe_name(&exe);
    println!(
        "mem-bench: latency, {KEYS} chars each followed by a Backspace, {} ms apart, at a pwsh prompt (settle {} s)",
        KEY_EVERY.as_millis(),
        o.settle
    );
    print_header();
    print_mem(&format!("{name} idle, editor on"), editor.idle, "");
    print_children(&editor.kids);
    print_first_frame(editor.first_frame);
    print_log(&editor.log);
    print_log(&echo.log);
    let (u99, p99) = print_keys("editor (local echo)", &editor);
    let all = editor.acks.len() == editor.sent && editor.acks.iter().all(|a| a.2);
    let ok = all && u99 <= ONE_FRAME_US && p99 == 0;
    println!(
        "  key-to-pixel with the editor: every key taken by the editor and shown, p99 by the next present \
         within {ONE_FRAME_US} µs: {}",
        verdict(ok)
    );
    print_keys("shell echo through ConPTY (editor off, no budget)", &echo);
    if echo.acks.iter().any(|a| a.2) {
        println!("  WARNING: the editor took keys with [editor] enabled = false");
    }
    Ok(ok)
}

fn bench_emoji(o: &Opts) -> Result<bool, String> {
    let exe = terminal_exe(o)?;
    // ASCII only before the idle sample: the emoji are the first non-ASCII
    // text, so their cost includes the font fallback's first use.
    let dir = bench_setup("emoji", "bench-shell", &["ascii".into()], "")?;
    let mut cmds = Commands { dir: dir.clone(), next: 0 };
    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    let first_frame = t.first_frame_ms()?;
    std::thread::sleep(Duration::from_secs(o.settle));
    let idle = sample(t.pid);
    let atlas_idle = bench_try(&mut t, &mut cmds, "atlas", "", SKIP_AFTER)?;
    cmds.send(&format!("emoji {EMOJI_LINES}"))?;
    bench_sync(&mut t, &mut cmds, "emoji", Duration::from_secs(60))?;
    let drawn = sample_stable(t.pid, Duration::from_secs(30));
    let atlas_drawn = bench_try(&mut t, &mut cmds, "atlas", "", SKIP_AFTER)?;
    let Some(hwnd) = window_of(t.pid) else {
        let (_, log) = t.finish();
        print_log(&log);
        return Err("no visible window found for the terminal".into());
    };
    show(hwnd, SW_MINIMIZE);
    let minimized_ack = t.wait_line("bench op=minimized", Duration::from_secs(10))?;
    let minimized = sample_stable(t.pid, Duration::from_secs(30));
    let atlas_minimized = bench_try(&mut t, &mut cmds, "atlas", "", SKIP_AFTER)?;
    show(hwnd, SW_RESTORE);
    t.wait_line("bench op=restored ", Duration::from_secs(10))?;
    let (kids, log) = t.finish();

    let name = exe_name(&exe);
    println!("mem-bench: emoji, {EMOJI_LINES} lines of emoji after an ASCII-only warm-up (settle {} s)", o.settle);
    print_header();
    print_mem(&format!("{name} idle"), idle, "");
    print_mem(&format!("{name} emoji drawn"), drawn, &format!("   {:+.2} MB", delta_mb(idle, drawn)));
    print_mem(&format!("{name} minimized"), minimized, &format!("   {:+.2} MB", delta_mb(idle, minimized)));
    print_children(&kids);
    print_first_frame(first_frame);
    print_log(&log);
    let atlas = |a: &Option<String>| a.as_deref().map(|a| (field(a, "r8").unwrap_or(0), field(a, "rgba").unwrap_or(0)));
    let mut ok = true;
    for (label, a) in [("idle", &atlas_idle), ("emoji drawn", &atlas_drawn), ("minimized", &atlas_minimized)] {
        match atlas(a) {
            Some((r8, rgba)) => println!("  atlas {label}: R8 {} KiB, RGBA {} KiB", r8 / 1024, rgba / 1024),
            None => println!("  atlas {label}: skipped"),
        }
    }
    let budget = o.budget.unwrap_or(EMOJI_BUDGET_MB);
    let added = delta_mb(idle, drawn);
    let small = added < budget;
    println!("  emoji private delta {added:+.2} MB, budget {budget:.0} MB: {}", verdict(small));
    ok &= small;
    if let (Some((_, idle_rgba)), Some((_, min_rgba))) = (atlas(&atlas_idle), atlas(&atlas_minimized)) {
        let none = idle_rgba == 0 && min_rgba == 0;
        println!("  no color atlas at idle or minimized: {}", verdict(none));
        ok &= none;
    }
    if let Some((_, rgba)) = atlas(&atlas_drawn) {
        let drawn = rgba > 0;
        println!("  color atlas with the emoji drawn: {}", verdict(drawn));
        ok &= drawn;
    }
    if minimized_ack.is_none() {
        println!("  minimized: not observed (no bench op=minimized line)");
        ok = false;
    }
    Ok(ok)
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
        Some("mem-bench") => parse(&args[1..]).and_then(|o| {
            let _ = CONPTY.set(o.conpty);
            let ok = match o.scenario {
                Scenario::Idle => bench_idle(&o),
                Scenario::Scrollback => bench_scrollback(&o),
                Scenario::Tabs => bench_tabs(&o),
                Scenario::Minimized => bench_minimized(&o),
                Scenario::Windows => bench_windows(&o),
                Scenario::Fallback => bench_fallback(&o),
                Scenario::Blocks => bench_blocks(&o),
                Scenario::Search => bench_search(&o),
                Scenario::Links => bench_links(&o),
                Scenario::QuickSelect => bench_quick_select(&o),
                Scenario::History => bench_history(&o),
                Scenario::Throughput => bench_throughput(&o),
                Scenario::Latency => bench_latency(&o),
                Scenario::Emoji => bench_emoji(&o),
                Scenario::TextSize => bench_text_size(&o),
                Scenario::Startup => startup::bench(&o),
            }?;
            Ok(ok && !WRONG_HOST.load(std::sync::atomic::Ordering::Relaxed))
        }),
        Some("emit-corpus") => emit_corpus(&args[1..]).map(|()| true),
        Some("bench-shell") => bench_shell(&args[1..]).map(|()| true),
        Some("bench-attach") => bench_attach(&args[1..]).map(|()| true),
        Some("icon") => icon::icon().map(|()| true),
        Some("fetch-conpty") => conpty::fetch_conpty(&args[1..], &workspace_root()),
        Some("fetch-inno") => inno::fetch_inno(&args[1..], &workspace_root()),
        Some("dist") => dist::dist(&args[1..]),
        Some("installer-check") => installer_check::installer_check(&args[1..]),
        Some("hold-dll") => installer_check::hold_dll(&args[1..]).map(|()| true),
        Some("profile") => profile::profile(&args[1..]),
        Some("screenshot") => screenshot::screenshot(&args[1..]),
        Some("chrome-check") => chrome::chrome_check(&args[1..]),
        Some("window-check") => window_check::window_check(&args[1..]),
        Some("theme-sample") => screenshot::theme_sample().map(|()| true),
        Some("glyph-sample") => screenshot::glyph_sample().map(|()| true),
        Some("ui-sample") => screenshot::ui_sample().map(|()| true),
        Some("editor-sample") => screenshot::editor_sample().map(|()| true),
        Some("dock-sample") => screenshot::dock_sample().map(|()| true),
        Some("blocks-sample") => screenshot::blocks_sample().map(|()| true),
        Some("readme-sample") => screenshot::readme_sample().map(|()| true),
        Some("search-sample") => screenshot::search_sample().map(|()| true),
        Some("maximized-sample") => screenshot::maximized_sample().map(|()| true),
        Some("marks-sample") => screenshot::marks_sample().map(|()| true),
        Some("palette-sample") => screenshot::palette_sample().map(|()| true),
        Some("links-sample") => screenshot::links_sample().map(|()| true),
        Some("quick-select-sample") => screenshot::quick_select_sample().map(|()| true),
        Some("emoji-sample") => screenshot::emoji_sample().map(|()| true),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the share of lines with each candidate word: run with
    /// `--nocapture` to pick another `SEARCH_WORD`.
    #[test]
    fn search_words() {
        let lines = SCROLLBACK_LINES;
        for w in ["テスト", "cache hit", ":59:", ":30:"] {
            let (m, with) = corpus_matches(lines, w);
            eprintln!("{w:?}: {m} matches in {with} lines ({:.2} %)", 100.0 * with as f64 / lines as f64);
        }
        let (_, with) = corpus_matches(lines, SEARCH_WORD);
        let share = with as f64 / lines as f64;
        assert!((0.005..0.02).contains(&share), "{SEARCH_WORD:?} in {:.2} % of the lines", share * 100.0);
        assert_eq!(corpus_matches(lines, SEARCH_NONE).0, 0);
    }

    #[test]
    fn link_lines() {
        assert_eq!(link_word("12:00:01.000 \x1b[32mINFO\x1b[0m the"), Some((18, 22)));
        assert_eq!(link_word("42 ok \x1b[38;5;75mcargo\x1b[0m"), Some((16, 21)));
        assert_eq!(link_word("42 = 3.14159 -> {"), None);
        let (mut corpus, mut a, mut b) = (Corpus::new(LINES_SEED), String::new(), String::new());
        let mut plain = Corpus::new(LINES_SEED);
        for i in 0..2000 {
            a.clear();
            push_link_line(&mut a, &mut b, &mut corpus, i);
            let k = i % LINK_URIS;
            let open = format!("\x1b]8;id={k};https://example.com/{k}\x1b\\");
            assert_eq!(a.matches(&open).count(), 1, "{a:?}");
            assert_eq!(a.matches("\x1b]8;;\x1b\\").count(), 1, "{a:?}");
            // The text is the corpus line's.
            let mut want = String::new();
            plain.line(&mut want);
            assert_eq!(a.replace(&open, "").replace("\x1b]8;;\x1b\\", ""), want);
        }
    }

    #[test]
    fn emoji_lines() {
        let mut s = String::new();
        for i in 0..EMOJI_LINES {
            push_emoji_line(i, &mut s);
        }
        assert_eq!(s.matches("\r\n").count(), EMOJI_LINES);
        // Two symbols with U+FE0F on every line, and every emoji used.
        assert_eq!(s.matches('\u{fe0f}').count(), 2 * EMOJI_LINES);
        assert!(EMOJI.iter().chain(&EMOJI_SYMBOLS).all(|e| s.contains(e)));
        assert!(s.lines().next().unwrap().starts_with("   0 😀 🚀 ✅ 🎉 ❤\u{fe0f} ✔\u{fe0f} ❤ ✔"));
    }

    #[test]
    fn blocks_differ_only_by_marks() {
        let (mut a, mut b) = (String::new(), String::new());
        let (mut ca, mut cb) = (Corpus::new(BLOCKS_SEED), Corpus::new(BLOCKS_SEED));
        for i in 0..300 {
            push_block(&mut a, &mut ca, i, BLOCK_LINES, true);
            push_block(&mut b, &mut cb, i, BLOCK_LINES, false);
        }
        assert_eq!(a.matches("\x1b]133;A\x07").count(), 300);
        assert_eq!(a.matches("\x1b]133;D;1\x07").count(), 300 / 7);
        assert_eq!(a.matches("\x1b]7;").count(), 3);
        assert_eq!(b.matches("\r\n").count(), 300 * (1 + BLOCK_LINES));
        let mut stripped = String::new();
        let mut rest = a.as_str();
        while let Some(i) = rest.find("\x1b]") {
            stripped.push_str(&rest[..i]);
            rest = &rest[i + rest[i..].find('\x07').unwrap() + 1..];
        }
        stripped.push_str(rest);
        assert_eq!(stripped, b);
    }
}
