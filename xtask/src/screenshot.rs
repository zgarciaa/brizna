//! `theme-sample`, `glyph-sample`, `ui-sample` and `screenshot`: fixed
//! screens for reviewing the themes, the procedural glyphs and the UI
//! primitives, and captures of them in each theme.
//!
//! `screenshot` launches the terminal with one of the samples as its shell and
//! captures the client area with `PrintWindow(PW_RENDERFULLCONTENT)` (a GDI
//! screen capture shows stale content for flip-model windows). Each theme
//! after the first is switched to by rewriting `config.toml`, so the run
//! also checks the live reload, and with both themes a last step switches
//! back to dark while minimized and captures after the restore. Every
//! capture's padding is checked against the theme's background.

use crate::{
    Conpty, Launched, Opts, Scenario, client_size, open_console, show, terminal_exe, window_of, workspace_root,
};
use brizna_theme::{DARK, LIGHT, Theme};
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GdiFlush, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, PW_RENDERFULLCONTENT, SW_MINIMIZE, SW_RESTORE};

/// Time for the frame after an event to reach the screen.
pub(crate) const SETTLE: Duration = Duration::from_millis(400);

/// The shell of `screenshot`: prints the theme sample, sets the title
/// `bench:sample` and stays alive until killed.
pub fn theme_sample() -> Result<(), String> {
    print_sample(sample)
}

/// Like `theme_sample`, with the glyph sample.
pub fn glyph_sample() -> Result<(), String> {
    print_sample(glyphs)
}

/// The shell of `screenshot --sample ui`: terminal text across the column
/// where the app's UI sample clips the pane (`ui_sample::CLIP_COL` in
/// `brizna-app`, 60.5), then the title `bench:ui-sample` that turns the
/// sample on. A counter redraws a row every 100 ms, so the sample keeps
/// drawing frames (`alloc-count` checks them).
pub fn ui_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(16 * 1024);
    ui(&mut s);
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    for n in 0u64.. {
        std::thread::sleep(Duration::from_millis(100));
        let tick = format!("\x1b[30;3Hframe {n}");
        out.write_all(tick.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    }
    Ok(())
}

fn ui(s: &mut String) {
    use std::fmt::Write;
    s.push_str("\x1b[H\x1b[2J\x1b[1mbrizna ui sample\x1b[0m: the pane ends in the middle of column 61\r\n");
    // A ruler: tens, then units, so the clipped column shows.
    for i in 0..8 {
        let _ = write!(s, "{i:<10}");
    }
    s.push_str("\r\n");
    for _ in 0..8 {
        s.push_str("0123456789");
    }
    s.push_str("\r\n\r\n");
    // Each starts a few columns before the edge and runs past it.
    let rows = [
        format!("{:56}\x1b[3mWWWWWWWWWW italic overhang ffff\x1b[0m", ""),
        format!("{:56}\x1b[1;3mWWWWWWWWWW bold italic ffff\x1b[0m", ""),
        format!("{:52}├────────┼────────┼────────┤", ""),
        format!("{:52}███████▓▓▓▓▒▒▒▒░░░░", ""),
        format!("{:50}\x1b[30;44m blue background across the edge \x1b[0m", ""),
        format!("{:50}\x1b[4:3;58:5:1mcurly red underline across the edge\x1b[0m", ""),
        format!("{:54}\x1b[7m inverse \x1b[0m 漢字漢字漢字", ""),
    ];
    for row in rows {
        s.push_str(&row);
        s.push_str("\r\n\r\n");
    }
    s.push_str("\x1b]0;bench:ui-sample\x07");
}

/// The shell of `screenshot --sample editor`: a finished command block, then
/// a prompt with its OSC 133 marks (as the shell integration prints it) and
/// the title `bench:editor-type …`, which types into the editor dock.
pub fn editor_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(4 * 1024);
    editor(&mut s);
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    // Then keeps typing a char every 100 ms, so the dock keeps drawing
    // frames while typing (`alloc-count` checks them); the captures are
    // taken within the first seconds.
    std::thread::sleep(Duration::from_secs(20));
    for n in 2u64.. {
        let c = (b'a' + (n % 26) as u8) as char;
        let title = format!("\x1b]0;bench:editor-type#{n} {c}\x07");
        out.write_all(title.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn editor(s: &mut String) {
    prompt_after_block(s);
    s.push_str(&format!("\x1b]0;bench:editor-type#1 {EDITOR_TYPED}\x07"));
}

/// A finished command block, then a prompt with its OSC 133 marks.
fn prompt_after_block(s: &mut String) {
    const A: &str = "\x1b]133;A\x07";
    const B: &str = "\x1b]133;B\x07";
    let prompt = "\x1b[32mPS\x1b[0m \x1b[34mC:\\src\\brizna\x1b[0m> ";
    s.push_str("\x1b[H\x1b[2J");
    s.push_str(&format!("{A}{prompt}{B}git log --oneline -3\r\n\x1b]133;C\x07"));
    s.push_str("\x1b[33m8828a6c\x1b[0m docs: record phase 3 milestone 3\r\n");
    s.push_str("\x1b[33m8a07dfc\x1b[0m feat(app): answer bench:blocks\r\n");
    s.push_str("\x1b[33m6e70215\x1b[0m feat(term): track the working directory\r\n");
    s.push_str("\x1b]133;D;0\x07\r\n");
    s.push_str(&format!("{A}{prompt}{B}"));
}

/// The shell of `screenshot --sample dock`: the prompt of the editor
/// sample, then a three-line buffer (Shift+Enter between the lines), a
/// selection from the end back across a line break and an IME pre-edit at
/// the cursor, each step a `bench:` title; the last one,
/// `bench:editor-preedit`, is the ready line. Then stays alive until
/// killed.
pub fn dock_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(4 * 1024);
    prompt_after_block(&mut s);
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    // `done`, the line break and `"$f"`: from the end of the last line back
    // into the middle one.
    let steps = [
        "editor-type for f in *.rs; do",
        "editor-newline",
        "editor-type   rustfmt --check \"$f\"",
        "editor-newline",
        "editor-type done",
        "editor-select 9",
        "editor-preedit 日本",
    ];
    for (n, step) in steps.iter().enumerate() {
        // ConPTY forwards a title only when it changed, and two sent within
        // one of its frames may arrive as the last one alone.
        std::thread::sleep(Duration::from_millis(150));
        let (op, args) = step.split_once(' ').unwrap_or((step, ""));
        let title = format!("\x1b]0;bench:{op}#{n} {args}\x07");
        out.write_all(title.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// What `screenshot --sample editor` types: a command, a parameter, a
/// string, a pipe and a variable, colored the same in both dialects (the
/// sample's shell is not pwsh), with a CJK word.
const EDITOR_TYPED: &str = "Get-ChildItem -Filter \"*.rs\" | sls $日本";
/// The sample's history: the entry the typed text suggests (the newest),
/// and an older one that goes on with the letters the sample types later
/// (`c`, `d`, …), so a suggestion keeps showing while `alloc-count` checks
/// the frames.
pub const EDITOR_HISTORY: &str = "Get-ChildItem -Filter \"*.rs\" | sls $日本cdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz\n\
                                  Get-ChildItem -Filter \"*.rs\" | sls $日本 -List | measure\n";

/// The shell of `screenshot --sample blocks`: finished command blocks as
/// the shell integration prints them, timed by pauses between `C` and `D`
/// so their cards show real durations. A long build first, so at the
/// bottom of the view its prompt is above the top row and its header is
/// pinned there; then a success, a failure with exit 2, and output with
/// colors and background cells; then a prompt (the editor dock) and the
/// title `bench:sample`.
pub fn blocks_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(16 * 1024);
    timed_blocks(&mut out, &mut s, [(0, 1340), (1, 420), (2, 180), (3, 2650)])?;
    s.push_str(&format!("{BLOCK_A}{BLOCK_PROMPT}{BLOCK_B}\x1b]0;bench:sample\x07"));
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Prints the blocks `(i, pause)`, each `D` mark `pause` ms after its
/// output; the last one stays in `s`, for the caller to go on.
fn timed_blocks(out: &mut impl Write, s: &mut String, list: [(usize, u64); 4]) -> Result<(), String> {
    for (i, pause) in list {
        blocks(s, i, false);
        out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
        s.clear();
        std::thread::sleep(Duration::from_millis(pause));
        blocks(s, i, true);
    }
    Ok(())
}

/// The shell of `screenshot --sample readme`, the README's pictures: the
/// cards of the blocks sample without its color swatches, then a command
/// half typed in the editor with a suggestion after it. The tab gets a
/// plain title once the terminal has read the `bench:` one.
pub fn readme_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(16 * 1024);
    timed_blocks(&mut out, &mut s, [(0, 1340), (1, 420), (2, 180), (4, 2650)])?;
    s.push_str(&format!("{BLOCK_A}{BLOCK_PROMPT}{BLOCK_B}\x1b]0;bench:editor-type#1 {README_TYPED}\x07"));
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    std::thread::sleep(Duration::from_millis(150));
    out.write_all(b"\x1b]0;PowerShell\x07").and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

const README_TYPED: &str = "Get-ChildItem -Recurse -Filter \"*.rs\"";
/// The readme sample's history: what the typed text suggests.
const README_HISTORY: &str = "Get-ChildItem -Recurse -Filter \"*.rs\" | Get-Content | Measure-Object -Line\n";

const BLOCK_A: &str = "\x1b]133;A\x07";
const BLOCK_B: &str = "\x1b]133;B\x07";
const BLOCK_PROMPT: &str = "\x1b[32mPS\x1b[0m \x1b[34mC:\\src\\brizna\x1b[0m> ";

/// Block `i` of the blocks sample (4: the last one without its swatches): its prompt, command and output (`end`
/// false), or its `D` mark (`end` true).
fn blocks(s: &mut String, i: usize, end: bool) {
    use std::fmt::Write;
    const EXITS: [u8; 5] = [0, 0, 2, 0, 0];
    if end {
        let _ = write!(s, "\x1b]133;D;{}\x07", EXITS[i]);
        return;
    }
    let (a, b, c) = (BLOCK_A, BLOCK_B, "\x1b]133;C\x07");
    const TEST: &str = "cargo test -p brizna-theme";
    let command = ["cargo build --release", "git status --short", "ls missing", TEST, TEST][i];
    if i == 0 {
        s.push_str("\x1b[H\x1b[2J");
    }
    let _ = write!(s, "{a}{BLOCK_PROMPT}{b}{command}\r\n{c}");
    match i {
        0 => {
            for n in 0..64 {
                let _ = write!(s, "\x1b[1;32m   Compiling\x1b[0m crate-{n:02} v0.{}.{}\r\n", n % 7, n % 13);
            }
            s.push_str("\x1b[1;32m    Finished\x1b[0m `release` profile [optimized] target(s) in 1.34s\r\n");
        }
        1 => {
            s.push_str(" \x1b[31mM\x1b[0m crates/app/src/blocks.rs\r\n");
            s.push_str(" \x1b[31mM\x1b[0m crates/theme/src/lib.rs\r\n");
            s.push_str("\x1b[31m??\x1b[0m docs/phase-3/m05-block-cards.md\r\n");
        }
        2 => {
            s.push_str("\x1b[31mls: cannot access 'missing': No such file or directory\x1b[0m\r\n");
        }
        _ => {
            s.push_str("running 7 tests\r\n");
            for name in ["blending", "block_card_contrast", "chrome_contrast", "terminal_contrast"] {
                let _ = write!(s, "test tests::{name} ... \x1b[32mok\x1b[0m\r\n");
            }
            if i == 4 {
                return;
            }
            s.push_str("\x1b[30;42m PASS \x1b[0m 7 passed  \x1b[30;43m SKIP \x1b[0m 0 ignored  \x1b[97;41m FAIL \x1b[0m 0 failed\r\n");
            s.push_str(
                "\x1b[7m inverse \x1b[0m \x1b[38;2;255;255;255;48;5;24m 256-color background \x1b[0m \
                 \x1b[38;2;255;255;255;48;2;60;40;90m rgb background \x1b[0m\r\n",
            );
        }
    }
}

/// The shell of `screenshot --sample search`: build output with matches of
/// "error" in colored text, on a background cell, in a capitalized word,
/// next to wide chars and across a soft wrap, then the title
/// `bench:search error`, which opens the search bar with that query.
pub fn search_sample() -> Result<(), String> {
    print_sample(search)
}

fn search(s: &mut String) {
    use std::fmt::Write;
    s.push_str("\x1b[H\x1b[2J");
    for n in 0..6 {
        let _ = write!(s, "\x1b[1;32m   Compiling\x1b[0m crate-{n:02} v0.{}.{}\r\n", n % 7, n % 13);
    }
    s.push_str("\x1b[1;31merror[E0308]\x1b[0m: mismatched types\r\n");
    s.push_str("  \x1b[34m-->\x1b[0m crates/term/src/search.rs:42:9\r\n");
    s.push_str("\x1b[1;33mwarning\x1b[0m: unused variable: `error_count`\r\n");
    s.push_str("\x1b[97;41m ERROR \x1b[0m the build failed; see the Error above\r\n");
    s.push_str("日本語のエラー: error が二つ、文字 error\r\n");
    // A match the soft wrap cuts after its first 2 letters, at any width.
    let _ = write!(s, "{}error after a soft wrap\r\n", "-".repeat(crate::console_cols().saturating_sub(2)));
    for n in 0..8 {
        let _ = write!(s, "2026-12-01 10:{n:02}:00 INFO request ok in {} ms\r\n", 3 + n * 7);
    }
    s.push_str("\x1b]0;bench:search error\x07");
}

/// The shell of `screenshot --sample palette`: a split of build output
/// and a prompt, then the title `bench:palette pane`, which opens the
/// command palette filtered by "pane" (matches at word starts and
/// scattered, keys at the right, the selected row).
pub fn palette_sample() -> Result<(), String> {
    print_sample(palette)
}

fn palette(s: &mut String) {
    use std::fmt::Write;
    s.push_str("\x1b[H\x1b[2J");
    for n in 0..14 {
        let _ = write!(s, "\x1b[1;32m   Compiling\x1b[0m crate-{n:02} v0.{}.{}\r\n", n % 7, n % 13);
    }
    s.push_str("\x1b[1;32m    Finished\x1b[0m `release` profile [optimized] target(s) in 41.2s\r\n");
    s.push_str("\x1b[34mPS C:\\src\\brizna>\x1b[0m ");
    s.push_str("\x1b]0;bench:palette pane\x07");
}

/// The shell of `screenshot --sample maximized`: two tabs of two panes, one
/// maximized in each, so the mark shows on the active tab and on the other.
/// Every pane runs it; the first to create `<APPDATA>/driver` drives.
pub fn maximized_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut put = |s: &str| out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"));
    let dir = std::path::PathBuf::from(std::env::var_os("APPDATA").ok_or("no APPDATA")?);
    let driver = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join("driver")).is_ok();
    let mut s = String::with_capacity(16 * 1024);
    sample(&mut s);
    put(&s)?;
    if driver {
        for (i, op) in ["split", "maximize", "tab-new", "split", "maximize", "maximized"].iter().enumerate() {
            // Its pane is soon covered, then in a hidden tab: a title waits
            // for a tick, and only the last one of several would be seen.
            std::thread::sleep(2 * SETTLE);
            put(&format!("\x1b]0;bench:{op}#{i}\x07"))?;
        }
    } else {
        put("\x1b]0;cargo watch -x test\x07")?;
    }
    // Output in the maximized pane and in the covered one, for `alloc-count`.
    for n in 0u64.. {
        std::thread::sleep(Duration::from_millis(100));
        put(&format!("\x1b[1;60Hframe {n}"))?;
    }
    Ok(())
}

/// The shell of `screenshot --sample marks`: six tabs in a window without the
/// focus. The first asks for attention, then a command finishes, one fails and
/// another fails in the hovered tab, one gives nothing, and the active one asks
/// for attention. Every pane runs it and takes the next free role.
pub fn marks_sample() -> Result<(), String> {
    const TITLES: [&str; 6] = ["claude", "cargo build", "cargo test", "npm run lint", "pwsh", "Ubuntu"];
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut put = |s: &str| out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"));
    let dir = std::path::PathBuf::from(std::env::var_os("APPDATA").ok_or("no APPDATA")?);
    let create = |name: &str| std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(name)).is_ok();
    let role = (0..TITLES.len()).find(|i| create(&format!("role.{i}"))).ok_or("more panes than roles")?;
    let mut s = String::with_capacity(16 * 1024);
    sample(&mut s);
    // `sample` ends with the title other samples wait for.
    put(&s)?;
    put(&format!("\x1b]0;{}\x07", TITLES[role]))?;
    if role == 0 {
        // Its tab is hidden after the first: a title waits for a tick.
        for i in 1..TITLES.len() {
            std::thread::sleep(2 * SETTLE);
            put(&format!("\x1b]0;bench:tab-new#{i}\x07"))?;
        }
        std::thread::sleep(2 * SETTLE);
        put("\x1b]0;bench:unfocus#6\x07")?;
        std::thread::sleep(SETTLE);
        create("go");
        // The commands below run for a bit over `after`, 1 s.
        std::thread::sleep(Duration::from_millis(1500));
        put("\x1b]0;bench:tab-hover#7 3\x07\x07")?;
        std::thread::sleep(2 * SETTLE);
        put("\x1b]0;bench:marks\x07")?;
    } else {
        while !dir.join("go").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        match role {
            1..=3 => {
                put("\x1b]133;A\x07$ \x1b]133;B\x07\x1b]133;C\x07")?;
                std::thread::sleep(Duration::from_millis(1100));
                put(if role == 1 { "\x1b]133;D;0\x07" } else { "\x1b]133;D;1\x07" })?;
            }
            5 => put("\x07")?,
            _ => {}
        }
    }
    // Output in every pane, for `alloc-count`.
    for n in 0u64.. {
        std::thread::sleep(Duration::from_millis(100));
        put(&format!("\x1b[1;60Hframe {n}"))?;
    }
    Ok(())
}

/// The shell of `screenshot --sample links`: OSC 8 links (one id on two
/// rows) and plain URLs (in parentheses, after punctuation, across a soft
/// wrap), then the title `bench:hover`, which hovers the first link as if
/// Ctrl were held over it. After the captures a counter redraws a row
/// every 100 ms, so frames keep looking the hovered link up (`alloc-count`
/// checks them), and every second the hover moves between the OSC 8 link
/// and the wrapped plain URL.
pub fn links_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(4 * 1024);
    links(&mut s);
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    std::thread::sleep(Duration::from_secs(20));
    for n in 1u64.. {
        let mut tick = format!("\x1b[12;1Hframe {n}");
        if n % 10 == 0 {
            let (row, col) = if n % 20 == 0 { LINK_CELL } else { WRAPPED_URL_CELL };
            tick.push_str(&format!("\x1b]0;bench:hover#{n} {row} {col}\x07"));
        }
        out.write_all(tick.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// A cell of the links sample's first OSC 8 link, and of its plain URL
/// that wraps (on its second row).
const LINK_CELL: (usize, usize) = (2, 10);
const WRAPPED_URL_CELL: (usize, usize) = (7, 3);

fn links(s: &mut String) {
    use std::fmt::Write;
    const ST: &str = "\x1b\\";
    let open = |id: &str, uri: &str| format!("\x1b]8;id={id};{uri}{ST}");
    let close = format!("\x1b]8;;{ST}");
    s.push_str(
        "\x1b[H\x1b[2J\x1b[1mbrizna links sample\x1b[0m: Ctrl+hover underlines a link, Ctrl+click opens it\r\n\r\n",
    );
    let docs = open("docs", "https://example.com/docs");
    let _ = write!(
        s,
        "OSC 8: {docs}the documentation{close} and {}a file{close}\r\n",
        open("f", "file:///C:/Windows/win.ini")
    );
    let _ = write!(s, "  the same id again: {docs}\x1b[1mmore documentation\x1b[0m{close}\r\n\r\n");
    s.push_str(
        "Plain: see https://example.com/a/page?x=1#top, or (https://en.wikipedia.org/wiki/Rust_(language)).\r\n",
    );
    // A URL the soft wrap cuts 12 columns in, at any width.
    let dashes = "-".repeat(crate::console_cols().saturating_sub(12));
    let _ = write!(s, "{dashes}https://example.com/a/long/path/that/wraps.\r\n");
    let _ = write!(s, "\x1b]0;bench:hover {} {}\x07", LINK_CELL.0, LINK_CELL.1);
}

/// The shell of `screenshot --sample quick-select`: what a day's output has
/// to copy (a `git log`, a compiler's error, `rg`, links, a path across a
/// wrap) under quick select. The title that opens it is sent again and again:
/// a theme change closes it. After the captures the tab's title changes every
/// 100 ms, so frames keep coming with it open (`alloc-count` checks them).
pub fn quick_select_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut put = |s: &str| out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"));
    let mut s = String::with_capacity(4 * 1024);
    quick_select(&mut s);
    put(&s)?;
    for n in 0..75 {
        put(&format!("\x1b]0;bench:quick-select#{n}\x07"))?;
        std::thread::sleep(Duration::from_millis(200));
    }
    for n in 0u64.. {
        // Now and then how many frames there were, held until a tick takes it.
        let (title, ms) = if n % 20 == 0 { ("bench:stats#", 600) } else { ("frame ", 100) };
        put(&format!("\x1b]0;{title}{n}\x07"))?;
        std::thread::sleep(Duration::from_millis(ms));
    }
    Ok(())
}

fn quick_select(s: &mut String) {
    use std::fmt::Write;
    s.push_str("\x1b[H\x1b[2J$ git log --oneline\r\n");
    for (sha, text) in [
        ("719d159", "docs: record milestone 5 of phase 6"),
        ("10a413e", "test(xtask): measure and capture the notices' marks"),
        ("cc9c9be", "feat(app): mark the tab of a pane out of view that wants attention"),
    ] {
        let _ = write!(s, "\x1b[33m{sha}\x1b[0m {text}\r\n");
    }
    s.push_str(
        "$ cargo check\r\n\
         \x1b[1;31merror[E0425]\x1b[0;1m: cannot find value `x` in this scope\x1b[0m\r\n   \
         \x1b[1;34m-->\x1b[0m crates\\app\\src\\quick.rs:12:5\r\n\
         $ rg -n label\r\n\
         \x1b[35mcrates/term/src/hints.rs\x1b[0m:\x1b[32m9\x1b[0m:// every \x1b[1;31mlabel\x1b[0m and/or a word, 2026/12/27\r\n\
         \x1b[35mcrates/theme/src/lib.rs\x1b[0m:\x1b[32m141\x1b[0m:    pub \x1b[1;31mlabel\x1b[0m: Rgba,\r\n\
         $ ls\r\n\
         \x1b]8;;file:///C:/src/README.md\x1b\\README.md\x1b]8;;\x1b\\  \
         \x1b]8;;https://example.com/docs\x1b\\the documentation\x1b]8;;\x1b\\  (https://example.com/a?x=1#top), \
         \"C:\\Program Files\\Git\\bin\\bash.exe\"\r\n\
         sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08\r\n",
    );
    // A path the soft wrap cuts 12 columns in, at any width.
    let dashes = "-".repeat(crate::console_cols().saturating_sub(13));
    let _ = write!(s, "{dashes} ~/例え/a/long/path/that/wraps.txt\r\n$ ");
}

/// The shell of `screenshot --sample emoji`: every kind of emoji line
/// (`emoji`), then the title `bench:search 🦀` (a search match on emoji),
/// `bench:select` over the selection row, and last a title with emoji
/// (`bench:sample 🚀 ✅`) for the tab strip's UI text. Each title waits for
/// the one before it: ConPTY forwards only the latest. After the captures
/// a counter redraws a row every 100 ms (`alloc-count` checks the frames).
pub fn emoji_sample() -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(4 * 1024);
    emoji(&mut s);
    let (row, first, last) = EMOJI_SELECTION;
    let titles = [
        "\x1b]0;bench:search \u{1f980}\x07".to_string(),
        format!("\x1b]0;bench:select {row} {first} {last}\x07"),
        "\x1b]0;bench:sample \u{1f680} \u{2705}\x07".to_string(),
    ];
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    for t in titles {
        std::thread::sleep(Duration::from_millis(700));
        out.write_all(t.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    }
    // After the captures, a counter redraws a row every 100 ms: frames with
    // the emoji on screen keep coming (`alloc-count` checks them).
    std::thread::sleep(Duration::from_secs(20));
    for n in 1u64.. {
        let tick = format!("\x1b[13;1Hframe {n} \u{1f980}");
        out.write_all(tick.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// The emoji sample's selection: row, first and last column (`🐍 selected
/// 🐍`, 14 columns).
const EMOJI_SELECTION: (usize, usize, usize) = (10, 0, 13);

fn emoji(s: &mut String) {
    s.push_str("\x1b[H\x1b[2J\x1b[1mbrizna emoji sample\x1b[0m: color emoji from Segoe UI Emoji\r\n\r\n");
    // Default emoji presentation: wide and in color.
    s.push_str("default  😀 🚀 ✅ 🎉 🔥 👍 🐍 🦀 📦 💡 ❌ ⭐ ⌚ 🇪 regional\r\n");
    // Text by default: monochrome masks in the text color.
    s.push_str("text     ❤ ⚠ ☀ ✔ ☎ ✂ ✈ ♻ ✳ © ™\r\n");
    // The same with U+FE0F: in color, in their one cell.
    s.push_str(
        "U+FE0F   ❤\u{fe0f} ⚠\u{fe0f} ☀\u{fe0f} ✔\u{fe0f} ☎\u{fe0f} ✂\u{fe0f} ✈\u{fe0f} ♻\u{fe0f} ✳\u{fe0f}\r\n",
    );
    // Default emoji with U+FE0E: back to text.
    s.push_str("U+FE0E   😀\u{fe0e} ⌚\u{fe0e} ✅\u{fe0e} ⭐\u{fe0e}\r\n");
    // Needs shaping: drawn as their parts.
    s.push_str("ZWJ      👩\u{200d}💻 ❤\u{fe0f}\u{200d}🔥 👍🏽 1\u{fe0f}\u{20e3} (parts until shaping)\r\n");
    s.push_str(
        "styles   \x1b[31mred 😀\x1b[0m \x1b[1;32mbold 🚀\x1b[0m \x1b[3mitalic 🎉\x1b[0m \x1b[2mdim ✅\x1b[0m \
         \x1b[7minverse 🔥\x1b[0m \x1b[44m on blue 💡 \x1b[0m \x1b[4munderlined 📦\x1b[0m\r\n",
    );
    s.push_str("mixed    Hack ASCII 😀 日本語 🚀 한국어 ─┼─ ❤\u{fe0f} end\r\n");
    s.push_str("search   rust 🦀 crab 🦀 matches (query 🦀)\r\n");
    // Row `EMOJI_SELECTION.0`.
    s.push_str("🐍 selected 🐍 in a selection\r\n");
}

fn print_sample(f: fn(&mut String)) -> Result<(), String> {
    let mut out = open_console().map_err(|e| format!("open CONOUT$: {e}"))?;
    let mut s = String::with_capacity(16 * 1024);
    f(&mut s);
    out.write_all(s.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("write: {e}"))?;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn sample(s: &mut String) {
    use std::fmt::Write;
    s.push_str("\x1b[H\x1b[2J\x1b[1mbrizna theme sample\x1b[0m\r\n\r\n");
    const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
    for (base, label) in [(30, "normal"), (90, "bright")] {
        let _ = write!(s, "{label:<8}");
        for (i, n) in NAMES.iter().enumerate() {
            let _ = write!(s, "\x1b[{}m{n:<9}\x1b[0m", base + i);
        }
        s.push_str("\r\n");
    }
    for (base, label) in [(40, "bg"), (100, "bright bg")] {
        let _ = write!(s, "{label:<10}");
        for i in 0..8 {
            let _ = write!(s, "\x1b[{}m  {:>2}  \x1b[0m ", base + i, i + if base == 40 { 0 } else { 8 });
        }
        s.push_str("\r\n");
    }
    s.push_str("\r\n");
    s.push_str(
        "normal \x1b[1mbold\x1b[0m \x1b[2mdim\x1b[0m \x1b[3mitalic\x1b[0m \x1b[1;3mbold italic\x1b[0m \
         \x1b[4munderline\x1b[0m \x1b[21mdouble\x1b[0m \x1b[4:3mcurly\x1b[0m \x1b[4:4mdotted\x1b[0m \
         \x1b[4:5mdashed\x1b[0m \x1b[4;58:5:1mred underline\x1b[0m \x1b[9mstrike\x1b[0m \x1b[7minverse\x1b[0m\r\n",
    );
    s.push_str("\x1b[1;31mbold red\x1b[0m \x1b[2;32mdim green\x1b[0m \x1b[3;34mitalic blue\x1b[0m \x1b[1;97mbold bright white\x1b[0m\r\n\r\n");

    // 256 colors: the cube as 6 rows of 36, then the grays.
    for row in 0..6 {
        for i in 0..36 {
            let _ = write!(s, "\x1b[48;5;{}m  ", 16 + row * 36 + i);
        }
        s.push_str("\x1b[0m\r\n");
    }
    for i in 232..=255 {
        let _ = write!(s, "\x1b[48;5;{i}m   ");
    }
    s.push_str("\x1b[0m\r\n");
    for i in 0..72 {
        let t = i as f32 / 71.0;
        let (r, g, b) = ((255.0 * t) as u8, (128.0 + 127.0 * (1.0 - t)) as u8, (255.0 * (1.0 - t)) as u8);
        let _ = write!(s, "\x1b[48;2;{r};{g};{b}m ");
    }
    s.push_str("\x1b[0m\r\n\r\n");

    s.push_str("\x1b[1mdiff --git a/src/main.rs b/src/main.rs\x1b[0m\r\n");
    s.push_str("\x1b[36m@@ -1,3 +1,3 @@\x1b[0m\r\n");
    s.push_str(" fn main() {\r\n");
    s.push_str("\x1b[31m-    println!(\"hello\");\x1b[0m\r\n");
    s.push_str("\x1b[32m+    println!(\"hello, brizna\");\x1b[0m\r\n");
    s.push_str(" }\r\n\r\n");

    s.push_str(
        "\x1b[1;34mcrates\x1b[0m  \x1b[1;34mdocs\x1b[0m  \x1b[1;32mbuild.ps1\x1b[0m  \x1b[36mlatest -> v0.1\x1b[0m  \
         Cargo.toml  README.md  \x1b[31marchive.zip\x1b[0m  \x1b[34;42mshared\x1b[0m\r\n\r\n",
    );

    // PSReadLine's default token colors, then its inline prediction.
    s.push_str(
        "PS C:\\Users\\dev> \x1b[93mGet-ChildItem\x1b[0m \x1b[90m-Path\x1b[0m \x1b[36m'C:\\src'\x1b[0m \
         \x1b[90m-Recurse\x1b[0m \x1b[32m# comment\x1b[0m\r\n",
    );
    s.push_str("\x1b]0;bench:sample\x07");
    s.push_str("PS C:\\Users\\dev> git st\x1b[97;2;3matus --short\x1b[0m\x1b[12D");
}

/// The family `screenshot` and `--scenario fallback` configure in
/// `font.fallback`, for the Nerd Font icons.
pub(crate) const NERD_FONT: &str = "Symbols Nerd Font Mono";

/// Chars Hack lacks, on three lines: ♦, the vttest menu 3 control
/// pictures (DEC special graphics `` ` `` and `b`–`e`, `h`, `i`: ◆ ␉ ␌ ␍
/// ␊ ␤ ␋), symbols (Claude Code's ⏵⏵ ✳ ◐ among them), Japanese, Chinese
/// and Korean text, an emoji, and Nerd Font icons (Private Use Area: only
/// a configured family has them). The glyph sample puts them beside the
/// DEC graphics; `bench-shell`'s `fallback` prints them.
pub(crate) const FALLBACK: [&str; 3] = [
    "fallback  ♦  \x1b(0`bcdehi\x1b(B  ✓ ✗ ★ → ⏎ ⏵⏵ ✳ ◐",
    "日本語のテキスト 中文文本 한국어 텍스트 😀",
    "nerd font  \u{e0a0} \u{f115} \u{e7a8} \u{f07b}",
];

/// A CJK tab title (the glyph sample's and the fallback scenario's).
pub(crate) const FALLBACK_TITLE: &str = "漢字タブ ✳ ◐";

/// Box drawing, block elements, Powerline, DEC special graphics, the
/// fallback block and the underline styles, laid out to show how
/// neighboring cells join. Fits 29 rows of 128 columns (the screenshot
/// window at line height 1.5).
fn glyphs(s: &mut String) {
    use std::fmt::Write;
    s.push_str("\x1b[H\x1b[2J\x1b[1mbrizna glyph sample\x1b[0m\r\n");
    // Every box char three times, so the horizontal joins show; a blank
    // row between rows keeps their vertical lines apart.
    for row in 0..4 {
        for i in 0..32 {
            let c = char::from_u32(0x2500 + row * 32 + i).unwrap();
            let _ = write!(s, "{c}{c}{c} ");
        }
        s.push_str("\r\n\r\n");
    }
    // Tables: light, heavy, double, rounded, double in single, single in
    // double, heavy in light, dashes and diagonals.
    const TABLES: [[&str; 9]; 5] = [
        ["┌──┬──┐", "┏━━┳━━┓", "╔══╦══╗", "╭──┬──╮", "╒══╤══╕", "╓──╥──╖", "┍━━┯━━┑", "┌┄┄┈┈┐", "╱╲╱╲"],
        ["│  │  │", "┃  ┃  ┃", "║  ║  ║", "│  │  │", "│  │  │", "║  ║  ║", "│  │  │", "┆    ┊", "╲╱╲╱"],
        ["├──┼──┤", "┣━━╋━━┫", "╠══╬══╣", "├──┼──┤", "╞══╪══╡", "╟──╫──╢", "┝━━┿━━┥", "┇    ┋", "╳╳╳╳"],
        ["│  │  │", "┃  ┃  ┃", "║  ║  ║", "│  │  │", "│  │  │", "║  ║  ║", "│  │  │", "╎    ╏", "╱╲╱╲"],
        ["└──┴──┘", "┗━━┻━━┛", "╚══╩══╝", "╰──┴──╯", "╘══╧══╛", "╙──╨──╜", "┕━━┷━━┙", "└╌╌╍╍┘", "╲╱╲╱"],
    ];
    for row in TABLES {
        s.push_str("  ");
        for t in row {
            let _ = write!(s, "{t}   ");
        }
        s.push_str("\r\n");
    }
    // Every block element three times, then blocks stacked on two rows so
    // the vertical joins show, and the shades over colors.
    for i in 0..32 {
        let c = char::from_u32(0x2580 + i).unwrap();
        let _ = write!(s, "{c}{c}{c} ");
    }
    s.push_str("\r\n");
    for top in [true, false] {
        let (quad, eighths) =
            if top { ("▛▜", "▁▂▃▄▅▆▇█") } else { ("▙▟", "█▇▆▅▄▃▂▁") };
        let _ = write!(
            s,
            "  ██████  ▐▌▐▌  {quad}{quad}  {eighths}  \x1b[34m░▒▓█\x1b[0m  \x1b[33;44m░▒▓\x1b[0m  \x1b[97;41m▀▄▀▄\x1b[0m\r\n"
        );
    }
    // Powerline: a prompt from the left, a status from the right.
    s.push_str(
        "  \x1b[30;44m user \x1b[34;42m\u{e0b0}\x1b[30;42m ~/src \x1b[32;43m\u{e0b0}\x1b[30;43m main \u{e0b1} +2 \x1b[0;33m\u{e0b0}\x1b[0m   \
         \x1b[35m\u{e0b2}\x1b[30;45m 12:00 \u{e0b3} ok \x1b[36;45m\u{e0b2}\x1b[30;46m pwsh \x1b[0m   \
         \x1b[32m\u{e0b6}\x1b[30;42m round \x1b[0;32m\u{e0b4}\x1b[0m  \u{e0b7} thin \u{e0b5}\r\n",
    );
    // DEC special graphics, with the scan lines o p q r s; the fallback
    // block beside them, from column 60.
    let dec = [
        "  \x1b(0lqqqqqqk   oooo pppp qqqq rrrr ssss   opqrsrqpo\x1b(B",
        "  \x1b(0x\x1b(B scan \x1b(0x\x1b(B   ⎺⎺⎺⎺ ⎻⎻⎻⎻ ──── ⎼⎼⎼⎼ ⎽⎽⎽⎽",
        "  \x1b(0mqqqqqqj\x1b(B",
    ];
    for (d, f) in dec.iter().zip(FALLBACK) {
        let _ = write!(s, "{d}\x1b[60G{f}\r\n");
    }
    // Underline styles: default color, indexed, RGB, inverted, dimmed, on
    // a wide char. SGR 58 goes in the colon form: conhost forwards
    // `58:5:n` and `58:2::r:g:b`, but splits `58;5;n` into other SGRs.
    let styles = "\x1b[4msingle\x1b[24m \x1b[21mdouble\x1b[24m \x1b[4:3mcurly\x1b[24m \x1b[4:4mdotted\x1b[24m \x1b[4:5mdashed\x1b[24m";
    for (label, sgr) in [
        ("default", "0"),
        ("58:5:1", "0;58:5:1"),
        ("58:2 rgb", "0;58:2::80:200:255"),
        ("inverse", "0;7"),
        ("inv + 58", "0;7;58:5:3"),
        ("dim", "0;2"),
    ] {
        let _ = write!(s, "  {label:<9}\x1b[{sgr}m{styles}\x1b[0m  \x1b[{sgr};4:3m漢字\x1b[0m\r\n");
    }
    // A CJK title, for the tab.
    let _ = write!(s, "\x1b]0;bench:sample {FALLBACK_TITLE}\x07");
    // A block cursor on a curly underline.
    s.push_str("  PS> git \x1b[4:3;58:5:1mstauts\x1b[0m\x1b[4D\x1b[2 q");
}

pub(crate) fn theme_named(name: &str) -> Option<&'static Theme> {
    match name {
        "dark" => Some(&DARK),
        "light" => Some(&LIGHT),
        _ => None,
    }
}

/// What `screenshot` captures.
pub(crate) struct Shot {
    /// The xtask subcommand used as the shell.
    pub shell: &'static str,
    /// Prefix of the capture names.
    pub prefix: &'static str,
    /// `font.line_height`, when not the default.
    pub line_height: Option<f32>,
    /// `blocks.padding`, when not the default.
    pub padding: Option<usize>,
    /// The `font.fallback` family (`NERD_FONT` unless `--fallback`).
    pub fallback: String,
    /// The terminal's log line that says the sample is on screen.
    pub ready: &'static str,
    /// The editor dock covers the bottom padding.
    pub dock: bool,
}

impl Shot {
    fn file(&self, name: &str, scale: u32) -> String {
        let lh = self.line_height.map(|l| format!("-lh{l}")).unwrap_or_default();
        let pad = self.padding.map(|p| format!("-pad{p}")).unwrap_or_default();
        format!("{}{name}{lh}{pad}-{scale}.bmp", self.prefix)
    }
}

/// Writes `config.toml` under a temporary name and renames it, as editors
/// do, so the terminal never reads half a file.
pub(crate) fn write_config(dir: &Path, theme: &str, shot: &Shot) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    let line_height = shot.line_height.map(|l| format!("line_height = {l}\n")).unwrap_or_default();
    let font = format!("[font]\n{line_height}fallback = ['{}']\n\n", shot.fallback);
    let mut blocks = shot.padding.map(|p| format!("[blocks]\npadding = {p}\n\n")).unwrap_or_default();
    if shot.shell == "marks-sample" {
        blocks += "[notices]\nafter = 1\n\n";
    }
    // `theme` is a top-level key, so it goes before any table.
    let config = format!(
        "theme = '{theme}'\n\n{font}{blocks}[window]\nwidth = 1400\nheight = 800\n\n[shell]\nprogram = '{}'\nargs = ['{}']\n",
        me.display(),
        shot.shell
    );
    let tmp = dir.join("brizna").join("config.toml.tmp");
    std::fs::write(&tmp, config).map_err(|e| format!("write config: {e}"))?;
    std::fs::rename(&tmp, dir.join("brizna").join("config.toml")).map_err(|e| format!("rename config: {e}"))
}

pub fn screenshot(args: &[String]) -> Result<bool, String> {
    let mut themes = vec!["dark", "light"];
    const SAMPLE_TITLE: &str = "bench title=bench:sample";
    let mut shot = Shot {
        shell: "theme-sample",
        prefix: "",
        line_height: None,
        padding: None,
        fallback: NERD_FONT.into(),
        ready: SAMPLE_TITLE,
        dock: false,
    };
    let mut opts = Opts {
        build: true,
        settle: 0,
        exe: None,
        budget: None,
        scenario: Scenario::Idle,
        lines: 0,
        conpty: Conpty::Inbox,
        startup: Default::default(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--theme" => {
                let t = it.next().map(String::as_str).filter(|t| theme_named(t).is_some());
                themes = vec![t.ok_or("--theme needs dark or light")?];
            }
            "--sample" => match it.next().map(String::as_str) {
                Some("themes") => (shot.shell, shot.prefix, shot.ready) = ("theme-sample", "", SAMPLE_TITLE),
                Some("glyphs") => (shot.shell, shot.prefix, shot.ready) = ("glyph-sample", "glyphs-", SAMPLE_TITLE),
                Some("ui") => (shot.shell, shot.prefix, shot.ready) = ("ui-sample", "ui-", "bench op=ui-sample"),
                Some("editor") => {
                    (shot.shell, shot.prefix, shot.ready) = ("editor-sample", "editor-", "bench op=editor-type");
                    shot.dock = true;
                }
                Some("dock") => {
                    (shot.shell, shot.prefix, shot.ready) = ("dock-sample", "dock-", "bench op=editor-preedit");
                    shot.dock = true;
                }
                Some("blocks") => {
                    (shot.shell, shot.prefix, shot.ready) = ("blocks-sample", "blocks-", SAMPLE_TITLE);
                    shot.dock = true;
                }
                Some("readme") => {
                    (shot.shell, shot.prefix, shot.ready) = ("readme-sample", "readme-", "bench op=editor-type");
                    shot.dock = true;
                }
                Some("search") => {
                    (shot.shell, shot.prefix, shot.ready) = ("search-sample", "search-", "bench op=search ")
                }
                Some("palette") => {
                    (shot.shell, shot.prefix, shot.ready) = ("palette-sample", "palette-", "bench op=palette ");
                }
                Some("maximized") => {
                    (shot.shell, shot.prefix, shot.ready) =
                        ("maximized-sample", "maximized-", "bench title=bench:maximized");
                }
                Some("marks") => {
                    (shot.shell, shot.prefix, shot.ready) = ("marks-sample", "marks-", "bench title=bench:marks");
                }
                Some("links") => (shot.shell, shot.prefix, shot.ready) = ("links-sample", "links-", "bench op=hover "),
                Some("quick-select") => {
                    (shot.shell, shot.prefix, shot.ready) =
                        ("quick-select-sample", "quick-select-", "bench op=quick-select ");
                }
                Some("emoji") => {
                    (shot.shell, shot.prefix, shot.ready) = ("emoji-sample", "emoji-", "bench title=bench:sample ");
                }
                _ => {
                    return Err(
                        "--sample needs themes, glyphs, ui, editor, dock, blocks, readme, search, palette, maximized, marks, links, quick-select or emoji"
                            .into(),
                    );
                }
            },
            "--fallback" => shot.fallback = it.next().ok_or("--fallback needs a font family")?.clone(),
            "--line-height" => {
                let l = it.next().and_then(|l| l.parse::<f32>().ok()).filter(|l| (1.0..=2.5).contains(l));
                shot.line_height = Some(l.ok_or("--line-height needs a number from 1 to 2.5")?);
            }
            "--padding" => {
                let p = it.next().and_then(|p| p.parse::<usize>().ok()).filter(|&p| p <= 1);
                shot.padding = Some(p.ok_or("--padding needs 0 or 1")?);
            }
            "--no-build" => opts.build = false,
            "--exe" => opts.exe = Some(it.next().ok_or("--exe needs a path")?.into()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let exe = terminal_exe(&opts)?;
    let dir = workspace_root().join("target").join("screenshots");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("brizna")).map_err(|e| format!("create {}: {e}", dir.display()))?;
    write_config(&dir, themes[0], &shot)?;
    // The sample's history (`Launched::spawn` points `BRIZNA_HISTORY` at
    // it), for the suggestion after the typed text.
    let history = match shot.shell {
        "editor-sample" => Some(EDITOR_HISTORY),
        "readme-sample" => Some(README_HISTORY),
        _ => None,
    };
    if let Some(history) = history {
        let path = dir.join("brizna").join("history");
        std::fs::write(&path, history).map_err(|e| format!("write {}: {e}", path.display()))?;
    }

    let mut t = Launched::spawn(&exe, &[("APPDATA", &dir)])?;
    // The title can come before the first frame's log line.
    if t.wait_line(shot.ready, Duration::from_secs(20))?.is_none() {
        return Err("the sample did not set its title".into());
    }
    // The window shows with its first frame, which may come after the title.
    let t0 = std::time::Instant::now();
    let hwnd = loop {
        match window_of(t.pid) {
            Some(h) if client_size(h).0 > 0 => break h,
            _ if t0.elapsed() > Duration::from_secs(10) => {
                return Err("no visible window found for the terminal".into());
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let scale = unsafe { GetDpiForWindow(hwnd) } * 100 / 96;
    std::thread::sleep(SETTLE);

    println!("screenshot: {} at {scale} %", dir.display());
    let mut ok = true;
    for (i, &name) in themes.iter().enumerate() {
        if i > 0 {
            write_config(&dir, name, &shot)?;
            if t.wait_line(&format!("bench op=theme name={name}"), Duration::from_secs(10))?.is_none() {
                println!("  {name}: the config reload did not switch the theme  FAIL");
                ok = false;
                continue;
            }
            std::thread::sleep(SETTLE);
        }
        ok &= capture_checked(hwnd, &dir.join(shot.file(name, scale)), name, shot.dock)?;
    }

    if themes.len() > 1 {
        // A theme change while minimized shows on restore.
        show(hwnd, SW_MINIMIZE);
        if t.wait_line("bench op=minimized", Duration::from_secs(10))?.is_none() {
            return Err("the terminal did not see the minimize".into());
        }
        write_config(&dir, "dark", &shot)?;
        let switched = t.wait_line("bench op=theme name=dark", Duration::from_secs(10))?.is_some();
        if !unsafe { IsIconic(hwnd) }.as_bool() {
            return Err("the window was restored before the scenario restored it".into());
        }
        show(hwnd, SW_RESTORE);
        let restored = t.wait_line("bench op=restored ", Duration::from_secs(10))?.is_some();
        std::thread::sleep(SETTLE);
        if switched && restored {
            ok &= capture_checked(hwnd, &dir.join(shot.file("dark-restored", scale)), "dark", shot.dock)?;
        } else {
            println!("  minimized switch: theme switched {switched}, restored {restored}  FAIL");
            ok = false;
        }
    }
    let (_, log) = t.finish();
    crate::print_log(&log);
    Ok(ok)
}

/// Captures `hwnd` into `path` and checks that a padding pixel has the
/// background of `theme`.
fn capture_checked(hwnd: HWND, path: &Path, theme: &str, dock: bool) -> Result<bool, String> {
    let (w, h, px) = capture(hwnd)?;
    write_bmp(path, w, h, &px)?;
    let t = theme_named(theme).unwrap();
    // Bottom-left corner, inside the padding: the editor dock's band
    // reaches it.
    let bg = if dock { t.block_header } else { t.background };
    let i = ((h - 3) * w + 3) as usize * 4;
    let got = (px[i + 2], px[i + 1], px[i]);
    let want = (bg.r(), bg.g(), bg.b());
    let pass = got == want;
    println!(
        "  {}: padding #{:02x}{:02x}{:02x}, expected #{:02x}{:02x}{:02x}  {}",
        path.file_name().unwrap().to_string_lossy(),
        got.0,
        got.1,
        got.2,
        want.0,
        want.1,
        want.2,
        if pass { "OK" } else { "FAIL" }
    );
    Ok(pass)
}

/// The client area as top-down BGRA rows, in physical px.
pub(crate) fn capture(hwnd: HWND) -> Result<(u32, u32, Vec<u8>), String> {
    let (w, h) = client_size(hwnd);
    if w == 0 || h == 0 {
        return Err("the window has no client area".into());
    }
    unsafe {
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dc = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let result = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bmp) => {
                let prev = SelectObject(dc, bmp.into());
                let printed =
                    PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT)).as_bool();
                let _ = GdiFlush();
                let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
                SelectObject(dc, prev);
                let _ = DeleteObject(bmp.into());
                if printed { Ok((w, h, px)) } else { Err("PrintWindow failed".to_string()) }
            }
            Err(e) => Err(format!("CreateDIBSection: {e}")),
        };
        let _ = DeleteDC(dc);
        SetThreadDpiAwarenessContext(old);
        result
    }
}

/// A 32-bit top-down BMP: no encoder needed.
pub(crate) fn write_bmp(path: &Path, w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let mut f = Vec::with_capacity(54 + bgra.len());
    let size = 54 + bgra.len() as u32;
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&size.to_le_bytes());
    f.extend_from_slice(&0u32.to_le_bytes());
    f.extend_from_slice(&54u32.to_le_bytes());
    f.extend_from_slice(&40u32.to_le_bytes());
    f.extend_from_slice(&(w as i32).to_le_bytes());
    f.extend_from_slice(&(-(h as i32)).to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&32u16.to_le_bytes());
    f.extend_from_slice(&[0; 24]); // BI_RGB, image size, resolution, palette
    f.extend_from_slice(bgra);
    std::fs::write(path, f).map_err(|e| format!("write {}: {e}", path.display()))
}
