//! OSC 52 clipboard writes, intercepted before `vte`.
//!
//! `vte` without its `std` feature keeps OSC strings in a fixed 1 KiB
//! buffer and silently cuts longer ones, and copies from vim or tmux are
//! often longer. With `std` the buffer grows without bound and keeps its
//! capacity. So `ESC ] 52 ;` is recognized here, in front of the parser,
//! and the payload is base64-decoded as it streams in, up to `MAX_BYTES`;
//! the buffer is handed out (or freed) when the sequence ends.
//!
//! `ESC ] 52 ; Pc ; Pd` ends with BEL or ST (`ESC \`); any ESC ends it, as
//! in `vte`, and is parsed normally. CAN/SUB abort it. `Pc` (the target
//! clipboards) is ignored: Windows has one. Queries (`Pd = ?`), invalid
//! base64, empty payloads and payloads over the cap are dropped.

/// Largest decoded payload accepted.
pub const MAX_BYTES: usize = 1 << 20;

const PREFIX: &[u8] = b"\x1b]52;";
const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Passing bytes through; `matched` bytes of `PREFIX` ended the last
    /// chunk and are held back.
    Ground { matched: usize },
    /// Skipping `Pc` up to its `;`.
    Target,
    /// Decoding `Pd`.
    Data,
}

pub(crate) struct Osc52 {
    state: State,
    /// Pending bits of the base64 stream (`bits` of them, low end).
    acc: u32,
    bits: u32,
    buf: Vec<u8>,
    /// Padding (`=`) was seen.
    padded: bool,
    /// Invalid char, query or over the cap: the payload is dropped.
    bad: bool,
    done: Option<String>,
}

#[inline]
fn b64(b: u8) -> Option<u32> {
    Some(match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

impl Osc52 {
    pub fn new() -> Self {
        Self {
            state: State::Ground { matched: 0 },
            acc: 0,
            bits: 0,
            buf: Vec::new(),
            padded: false,
            bad: false,
            done: None,
        }
    }

    /// The text of the last completed write, if any.
    pub fn take(&mut self) -> Option<String> {
        self.done.take()
    }

    /// Feeds PTY output; everything that is not OSC 52 goes to `vt`, in order.
    pub fn feed(&mut self, bytes: &[u8], mut vt: impl FnMut(&[u8])) {
        let mut i = 0;
        while i < bytes.len() {
            match self.state {
                State::Ground { matched: 0 } => i = self.scan(bytes, i, &mut vt),
                State::Ground { matched } => {
                    // Continue the prefix the last chunk ended with.
                    let rest = &bytes[i..];
                    let n = rest.len().min(PREFIX.len() - matched);
                    if rest[..n] == PREFIX[matched..matched + n] {
                        i += n;
                        if matched + n == PREFIX.len() {
                            self.begin(&mut vt);
                        } else {
                            self.state = State::Ground { matched: matched + n };
                        }
                    } else {
                        // Not ours: release the held bytes, rescan from here.
                        vt(&PREFIX[..matched]);
                        self.state = State::Ground { matched: 0 };
                    }
                }
                State::Target => match bytes[i..].iter().position(|&b| matches!(b, b';' | BEL | ESC | CAN | SUB)) {
                    None => i = bytes.len(),
                    Some(k) => {
                        i += k;
                        if bytes[i] == b';' {
                            i += 1;
                            self.state = State::Data;
                        } else {
                            // Ended without a payload.
                            self.bad = true;
                            i = self.end(bytes, i);
                        }
                    }
                },
                State::Data => {
                    if self.bad {
                        // Only the terminator matters now.
                        match bytes[i..].iter().position(|&b| matches!(b, BEL | ESC | CAN | SUB)) {
                            None => i = bytes.len(),
                            Some(k) => i = self.end(bytes, i + k),
                        }
                        continue;
                    }
                    let b = bytes[i];
                    match b {
                        BEL | ESC | CAN | SUB => i = self.end(bytes, i),
                        b'=' => {
                            self.padded = true;
                            i += 1;
                        }
                        // Other C0 controls are ignored inside strings.
                        0x00..=0x1f => i += 1,
                        _ => {
                            match b64(b) {
                                Some(v) if !self.padded => self.push6(v),
                                _ => self.bad = true,
                            }
                            i += 1;
                        }
                    }
                }
            }
        }
    }

    /// Passes bytes through from `i` up to the next OSC 52 start (or a
    /// possible start cut by the chunk's end). Returns where to go on.
    fn scan(&mut self, bytes: &[u8], i: usize, vt: &mut impl FnMut(&[u8])) -> usize {
        let mut j = i;
        while let Some(k) = bytes[j..].iter().position(|&b| b == ESC) {
            let e = j + k;
            let rest = &bytes[e..];
            let n = rest.len().min(PREFIX.len());
            if rest[..n] == PREFIX[..n] {
                if e > i {
                    vt(&bytes[i..e]);
                }
                if n == PREFIX.len() {
                    self.begin(vt);
                } else {
                    self.state = State::Ground { matched: n };
                }
                return e + n;
            }
            j = e + 1;
        }
        vt(&bytes[i..]);
        bytes.len()
    }

    fn begin(&mut self, vt: &mut impl FnMut(&[u8])) {
        // CAN sends `vte` back to ground from any state (ending a string it
        // was in, like the ESC we swallowed would have); our `execute`
        // ignores it.
        vt(&[CAN]);
        self.state = State::Target;
        self.acc = 0;
        self.bits = 0;
        self.padded = false;
        self.bad = false;
    }

    #[inline]
    fn push6(&mut self, v: u32) {
        self.acc = (self.acc << 6 | v) & 0xfff;
        self.bits += 6;
        if self.bits >= 8 {
            self.bits -= 8;
            if self.buf.len() >= MAX_BYTES {
                self.bad = true;
                self.buf = Vec::new();
                return;
            }
            self.buf.push((self.acc >> self.bits) as u8);
        }
    }

    /// Ends the sequence at terminator `bytes[i]`. Returns where to go on:
    /// an ESC is left for the parser (it starts the next sequence, or is
    /// the first half of ST).
    fn end(&mut self, bytes: &[u8], i: usize) -> usize {
        let terminator = bytes[i];
        let buf = std::mem::take(&mut self.buf);
        if !self.bad && !matches!(terminator, CAN | SUB) && !buf.is_empty() {
            self.done = Some(match String::from_utf8(buf) {
                Ok(s) => s,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            });
        }
        self.state = State::Ground { matched: 0 };
        if terminator == ESC { i } else { i + 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `chunks` and returns (bytes passed through, last write).
    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Option<String>) {
        let mut f = Osc52::new();
        let mut out = Vec::new();
        for c in chunks {
            f.feed(c, |b| out.extend_from_slice(b));
        }
        (out, f.take())
    }

    fn encode(data: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for ch in data.chunks(3) {
            let n = ch.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= ch.len() {
                    s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    #[test]
    fn bel_and_st_terminated_writes() {
        let (out, text) = run(&[b"a\x1b]52;c;aGVsbG8=\x07b"]);
        assert_eq!(text.as_deref(), Some("hello"));
        assert_eq!(out, b"a\x18b");
        let (out, text) = run(&[b"\x1b]52;;aGk\x1b\\x"]);
        assert_eq!(text.as_deref(), Some("hi"));
        assert_eq!(out, b"\x18\x1b\\x");
    }

    #[test]
    fn split_at_every_byte() {
        let seq = format!("x\x1b[1m\x1b]52;c;{}\x07y\x1b]0;t\x07", encode("ñandú 日本".as_bytes()));
        let bytes = seq.as_bytes();
        let one: Vec<&[u8]> = bytes.chunks(1).collect();
        let (out, text) = run(&one);
        assert_eq!(text.as_deref(), Some("ñandú 日本"));
        assert_eq!(out, b"x\x1b[1m\x18y\x1b]0;t\x07");
        for cut in 0..bytes.len() {
            let (a, b) = bytes.split_at(cut);
            assert_eq!(run(&[a, b]), (out.clone(), text.clone()), "cut at {cut}");
        }
    }

    #[test]
    fn other_sequences_pass_through() {
        let input: &[u8] = b"\x1b]5;x\x07\x1b]520;y\x07\x1b]0;title\x07\x1b[52;1H\x1b\x1b]5";
        let (out, text) = run(&[input, b"x"]);
        assert_eq!(out, [input, b"x"].concat());
        assert_eq!(text, None);
    }

    #[test]
    fn queries_and_bad_payloads_are_dropped() {
        assert_eq!(run(&[b"\x1b]52;c;?\x07"]).1, None);
        assert_eq!(run(&[b"\x1b]52;c;a$b=\x07"]).1, None);
        assert_eq!(run(&[b"\x1b]52;c;\x07"]).1, None);
        assert_eq!(run(&[b"\x1b]52;c\x07"]).1, None);
        assert_eq!(run(&[b"\x1b]52;c;aGk=aGk=\x07"]).1, None);
        // CAN aborts it.
        let (out, text) = run(&[b"\x1b]52;c;aGk=\x18z"]);
        assert_eq!((out, text), (b"\x18z".to_vec(), None));
    }

    #[test]
    fn the_last_write_wins_and_the_buffer_is_released() {
        let mut f = Osc52::new();
        f.feed(b"\x1b]52;c;YQ==\x07\x1b]52;c;Yg==\x07", |_| {});
        assert_eq!(f.take().as_deref(), Some("b"));
        assert_eq!(f.buf.capacity(), 0);
    }

    #[test]
    fn payload_over_the_cap_is_dropped() {
        let big = vec![b'x'; MAX_BYTES + 1];
        let seq = format!("\x1b]52;c;{}\x07ok", encode(&big));
        let (out, text) = run(&[seq.as_bytes()]);
        assert_eq!(text, None);
        assert_eq!(out, b"\x18ok");
        let fits = vec![b'x'; MAX_BYTES];
        let seq = format!("\x1b]52;c;{}\x07", encode(&fits));
        assert_eq!(run(&[seq.as_bytes()]).1.map(|s| s.len()), Some(MAX_BYTES));
    }
}
