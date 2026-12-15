//! Parse speed of `Term::advance` on the corpus, without a PTY: how fast
//! brizna itself takes output, apart from ConPTY. Ignored by default; run
//! it on a release build:
//!
//! ```text
//! cargo test --release -p brizna-term --test parse_speed -- --ignored --nocapture
//! ```
//!
//! Reports the best of `PASSES` passes over 16 MiB, in MiB/s, with no
//! scrollback and with a full 100k-line one (rows evicted as they arrive,
//! pages compressed and thawed), as the reader thread feeds it: 64 KiB
//! chunks.

use brizna_term::Term;
use brizna_term::corpus::Corpus;
use std::time::Instant;

const MIB: usize = 1 << 20;
const CORPUS_MIB: usize = 16;
const CHUNK: usize = 64 * 1024;
const PASSES: usize = 5;

fn corpus() -> Vec<u8> {
    let mut c = Corpus::new(1);
    let mut s = String::new();
    while s.len() < CORPUS_MIB * MIB {
        c.line(&mut s);
    }
    s.into_bytes()
}

fn feed(t: &mut Term, bytes: &[u8]) {
    for chunk in bytes.chunks(CHUNK) {
        t.advance(chunk);
    }
}

/// Best MiB/s over `PASSES` passes, after one pass that fills the
/// scrollback.
fn best(bytes: &[u8], scrollback: usize) -> f64 {
    let mut t = Term::new(132, 40, scrollback);
    feed(&mut t, bytes);
    let mut best = f64::MAX;
    for _ in 0..PASSES {
        let t0 = Instant::now();
        feed(&mut t, bytes);
        best = best.min(t0.elapsed().as_secs_f64());
    }
    bytes.len() as f64 / MIB as f64 / best
}

#[test]
#[ignore = "a benchmark: run it on a release build"]
fn parse_speed() {
    let bytes = corpus();
    let none = best(&bytes, 0);
    let full = best(&bytes, 100_000);
    eprintln!("parse_speed: no scrollback {none:.1} MiB/s, full 100k scrollback {full:.1} MiB/s");
}
