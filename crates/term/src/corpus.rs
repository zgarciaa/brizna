//! Deterministic synthetic terminal output for benchmarking the scrollback
//! (`cargo xtask mem-bench --scenario scrollback` and the budget test below).
//!
//! Log-like lines exactly 40–80 columns wide: about half start with a
//! timestamp, a quarter carry a colored log level, some words use 256-color
//! or truecolor SGR from a small fixed palette, and a few contain non-ASCII
//! and wide (CJK) chars. Every line ends with CRLF.

use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

const WORDS: &[&str] = &[
    "the",
    "build",
    "request",
    "cargo",
    "src/main.rs",
    "error",
    "warning",
    "compiling",
    "target",
    "finished",
    "release",
    "debug",
    "GET",
    "/api/v1/items",
    "200",
    "404",
    "ms",
    "bytes",
    "thread",
    "worker",
    "connection",
    "timeout",
    "retry",
    "cache",
    "hit",
    "miss",
    "user",
    "session",
    "token",
    "config",
    "loaded",
    "file",
    "C:\\Users\\dev\\project",
    "deadbeef",
    "0x7ffe12ab",
    "value",
    "=",
    "->",
    "{",
    "}",
    "ok",
    "done",
    "pending",
    "queue",
    "job",
    "42",
    "3.14159",
    "café",
    "ñandú",
    "crates/term/src/grid.rs",
    "Scrollback::push",
    "--release",
    "2026-11-18",
    "λ",
    "naïve",
];

const WIDE_WORDS: &[&str] = &["日本語", "文字", "テスト"];

const LEVELS: &[(&str, u8)] = &[("INFO", 32), ("WARN", 33), ("ERROR", 31), ("DEBUG", 36), ("TRACE", 90)];

const PALETTE: &[&str] = &["38;5;75", "38;5;141", "38;5;208", "38;2;230;120;80", "38;2;90;200;160", "1;34", "4", "2"];

/// Line generator; the same seed always yields the same lines.
pub struct Corpus {
    state: u64,
}

impl Corpus {
    pub fn new(seed: u64) -> Self {
        Self { state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1 }
    }

    /// xorshift64*
    fn next(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len() as u64) as usize]
    }

    /// Appends one line (SGR included, CRLF-terminated) to `out` and returns
    /// its width in columns (always 40..=80).
    pub fn line(&mut self, out: &mut String) -> usize {
        let target = 40 + self.below(41) as usize;
        let mut w = 0;
        if self.below(2) == 0 {
            let _ = write!(
                out,
                "{:02}:{:02}:{:02}.{:03} ",
                self.below(24),
                self.below(60),
                self.below(60),
                self.below(1000)
            );
            w += 13;
        }
        if self.below(4) == 0 {
            let (level, sgr) = LEVELS[self.below(LEVELS.len() as u64) as usize];
            let _ = write!(out, "\x1b[{sgr}m{level}\x1b[0m ");
            w += level.len() + 1;
        }
        let mut first = true;
        loop {
            let word = if self.below(100) == 0 { self.pick(WIDE_WORDS) } else { self.pick(WORDS) };
            let sep = usize::from(!first);
            let ww = word.width();
            if w + sep + ww > target {
                break;
            }
            if sep == 1 {
                out.push(' ');
            }
            if self.below(8) == 0 {
                let sgr = self.pick(PALETTE);
                let _ = write!(out, "\x1b[{sgr}m{word}\x1b[0m");
            } else {
                out.push_str(word);
            }
            w += sep + ww;
            first = false;
        }
        // Pad with digits so the line never ends in a (trimmed) space.
        while w < target {
            out.push(char::from(b'0' + self.below(10) as u8));
            w += 1;
        }
        out.push_str("\r\n");
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Term;

    /// Feeds `lines` corpus lines into a 120-column terminal.
    fn feed(lines: usize, scrollback: usize) -> Term {
        let mut t = Term::new(120, 30, scrollback);
        let mut corpus = Corpus::new(1);
        let mut buf = String::new();
        for i in 0..lines {
            corpus.line(&mut buf);
            if i % 1024 == 1023 {
                t.advance(buf.as_bytes());
                buf.clear();
            }
        }
        t.advance(buf.as_bytes());
        t
    }

    #[test]
    fn deterministic_and_widths_in_range() {
        let (mut a, mut b) = (Corpus::new(7), Corpus::new(7));
        let (mut sa, mut sb) = (String::new(), String::new());
        for _ in 0..500 {
            let w = a.line(&mut sa);
            assert!((40..=80).contains(&w), "width {w}");
            b.line(&mut sb);
        }
        assert_eq!(sa, sb);
    }

    #[test]
    fn terminal_sees_the_declared_widths() {
        let mut t = feed(1000, 10_000);
        // 1000 CRLFs on a 30-row screen push 1000 - 29 rows out.
        assert_eq!(t.scrollback_len(), 971);
        for i in 0..t.scrollback_len() {
            let len = t.scrollback_line_len(i);
            assert!((40..=80).contains(&len), "line {i}: {len} cells");
        }
    }

    /// Phase 1 gate: 100k lines x 120 cols under 15 MB. See the numbers
    /// with `cargo test -p brizna-term --release budget -- --nocapture`.
    #[test]
    fn scrollback_100k_lines_budget() {
        const LINES: usize = 100_000;
        const BUDGET: usize = 15 * 1024 * 1024;
        let t = feed(LINES + 29, LINES);
        assert_eq!(t.scrollback_len(), LINES);
        let bytes = t.scrollback_heap_bytes();
        eprintln!(
            "scrollback: {LINES} lines, {:.2} MB heap ({:.1} B/line), budget {:.0} MB",
            bytes as f64 / (1024.0 * 1024.0),
            bytes as f64 / LINES as f64,
            BUDGET as f64 / (1024.0 * 1024.0)
        );
        assert!(bytes < BUDGET);
    }
}
