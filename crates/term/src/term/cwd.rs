//! The shell's working directory, from OSC 7 and OSC 9;9.
//!
//! - `OSC 7 ; file://<host>/<path>` (what bash, zsh and fish integrations
//!   send): the path is percent-decoded. When the host is this machine
//!   (empty, `localhost` or `COMPUTERNAME`) and the path starts with a
//!   drive (`/C:/...`), it is a Windows path, turned into `C:\...`.
//!   Anything else keeps the path as reported, as POSIX with its host: WSL
//!   reports the distro's hostname (by default the Windows one) with a
//!   POSIX path, so the drive letter decides, not the host.
//! - `OSC 9 ; 9 ; "<path>"` (Windows Terminal, what pwsh prompts already
//!   send): a Windows path, the quotes optional.
//!
//! `vte` keeps an OSC in a 1 KiB buffer and silently cuts it there; a
//! sequence that fills it is taken as cut and ignored. A `;` in the path
//! splits it into parameters, so they are joined back.
//!
//! Strings are reused: a shell reports its directory at every prompt, and
//! only a change is a `BlockEvents::CWD`.

use super::{State, Term};
use crate::blocks::BlockEvents;

/// `vte`'s OSC buffer (`MAX_OSC_RAW`): parameters reaching it were cut.
const OSC_RAW_MAX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CwdKind {
    /// A path on this machine, as Windows writes it (`C:\Users\me`).
    Windows,
    /// A path as the host reported it: WSL, an SSH session, or anything
    /// that is not a local drive.
    Posix,
}

/// The working directory the shell reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cwd {
    path: String,
    host: String,
    kind: CwdKind,
}

impl Cwd {
    const fn empty() -> Self {
        Self { path: String::new(), host: String::new(), kind: CwdKind::Windows }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The host a POSIX path was reported from (empty if none was); always
    /// empty for a Windows path.
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn kind(&self) -> CwdKind {
        self.kind
    }
}

/// The working directory and the scratch it is decoded into.
pub(super) struct CwdState {
    cwd: Cwd,
    known: bool,
    next: Cwd,
    /// Scratch: the sequence's parameters joined back.
    bytes: Vec<u8>,
    /// Scratch: percent-decoded bytes.
    scratch: Vec<u8>,
    /// Scratch: a path being rewritten.
    text: String,
    /// This machine's name (`COMPUTERNAME`), for OSC 7's host.
    local_host: String,
}

impl CwdState {
    pub(super) fn new() -> Self {
        Self {
            cwd: Cwd::empty(),
            known: false,
            next: Cwd::empty(),
            bytes: Vec::new(),
            scratch: Vec::new(),
            text: String::new(),
            local_host: std::env::var("COMPUTERNAME").unwrap_or_default(),
        }
    }
}

impl Term {
    /// The working directory the shell last reported, if any.
    pub fn cwd(&self) -> Option<&Cwd> {
        let c = &self.s.cwd;
        c.known.then_some(&c.cwd)
    }
}

/// Params cut by `vte`'s buffer.
fn cut(params: &[&[u8]]) -> bool {
    params.iter().map(|p| p.len()).sum::<usize>() >= OSC_RAW_MAX
}

/// Appends `parts` joined by `;` to `out`.
fn join(parts: &[&[u8]], out: &mut Vec<u8>) {
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push(b';');
        }
        out.extend_from_slice(p);
    }
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Percent-decodes `src` into `out` as UTF-8 (invalid bytes become U+FFFD,
/// a `%` without two hex digits stays as it is).
fn percent_decode(src: &[u8], scratch: &mut Vec<u8>, out: &mut String) {
    scratch.clear();
    let mut i = 0;
    while i < src.len() {
        if src[i] == b'%'
            && let (Some(h), Some(l)) = (src.get(i + 1).and_then(|&b| hex(b)), src.get(i + 2).and_then(|&b| hex(b)))
        {
            scratch.push(h << 4 | l);
            i += 3;
        } else {
            scratch.push(src[i]);
            i += 1;
        }
    }
    out.clear();
    out.push_str(&String::from_utf8_lossy(scratch));
}

/// `/C:` or `/C:/...`: the drive letter, if `path` starts with one.
fn drive(path: &str) -> Option<char> {
    let b = path.as_bytes();
    let ok = b.len() >= 3
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && b[2] == b':'
        && b.get(3).is_none_or(|&c| c == b'/');
    ok.then(|| b[1] as char)
}

impl State {
    /// `OSC 7 ; <uri>`; `params` starts at the `7`.
    pub(super) fn osc_7(&mut self, params: &[&[u8]]) {
        if cut(params) {
            return;
        }
        let c = &mut self.cwd;
        c.bytes.clear();
        join(&params[1..], &mut c.bytes);
        if !c.bytes.get(..7).is_some_and(|s| s.eq_ignore_ascii_case(b"file://")) {
            return;
        }
        let rest = &c.bytes[7..];
        let Some(slash) = rest.iter().position(|&b| b == b'/') else { return };
        percent_decode(&rest[..slash], &mut c.scratch, &mut c.next.host);
        percent_decode(&rest[slash..], &mut c.scratch, &mut c.next.path);
        let n = &mut c.next;
        let local =
            n.host.is_empty() || n.host.eq_ignore_ascii_case("localhost") || n.host.eq_ignore_ascii_case(&c.local_host);
        match drive(&n.path) {
            Some(d) if local => {
                // "/c:/Users/me" -> "C:\Users\me"; "/C:" -> "C:\".
                c.text.clear();
                c.text.push(d.to_ascii_uppercase());
                c.text.push(':');
                if n.path.len() == 3 {
                    c.text.push('\\');
                }
                c.text.extend(n.path[3..].chars().map(|ch| if ch == '/' { '\\' } else { ch }));
                std::mem::swap(&mut n.path, &mut c.text);
                // Local: the host says nothing more.
                n.host.clear();
                n.kind = CwdKind::Windows;
            }
            _ => n.kind = CwdKind::Posix,
        }
        self.commit_cwd();
    }

    /// `OSC 9 ; 9 ; <path>`; `params` starts at the first `9`.
    pub(super) fn osc_9_9(&mut self, params: &[&[u8]]) {
        if cut(params) {
            return;
        }
        let c = &mut self.cwd;
        c.bytes.clear();
        join(&params[2..], &mut c.bytes);
        let path = match c.bytes.as_slice() {
            [b'"', inner @ .., b'"'] => inner,
            p => p,
        };
        if path.is_empty() {
            return;
        }
        c.next.path.clear();
        c.next.path.push_str(&String::from_utf8_lossy(path));
        c.next.host.clear();
        c.next.kind = CwdKind::Windows;
        self.commit_cwd();
    }

    /// Makes the decoded `next` the working directory if it changed.
    fn commit_cwd(&mut self) {
        let c = &mut self.cwd;
        if c.known && c.next == c.cwd {
            return;
        }
        std::mem::swap(&mut c.cwd, &mut c.next);
        c.known = true;
        self.blocks.add_events(BlockEvents::CWD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> Term {
        let mut t = Term::new(20, 5, 100);
        t.s.cwd.local_host = "MYPC".into();
        t
    }

    /// The cwd after `bytes`, as (path, host, kind).
    fn cwd_after(bytes: &str) -> Option<(String, String, CwdKind)> {
        let mut t = term();
        t.advance(bytes.as_bytes());
        t.cwd().map(|c| (c.path().to_string(), c.host().to_string(), c.kind()))
    }

    fn win(path: &str, host: &str) -> Option<(String, String, CwdKind)> {
        Some((path.into(), host.into(), CwdKind::Windows))
    }

    fn posix(path: &str, host: &str) -> Option<(String, String, CwdKind)> {
        Some((path.into(), host.into(), CwdKind::Posix))
    }

    #[test]
    fn osc7_local_drive_paths_are_windows_paths() {
        assert_eq!(cwd_after("\x1b]7;file://localhost/C:/Users/me\x07"), win(r"C:\Users\me", ""));
        assert_eq!(cwd_after("\x1b]7;file:///c:/x%20y/\x1b\\"), win(r"C:\x y\", ""));
        assert_eq!(cwd_after("\x1b]7;file://mypc/D:\x07"), win(r"D:\", ""));
        assert_eq!(cwd_after("\x1b]7;FILE://LOCALHOST/e:/a\x07"), win(r"E:\a", ""));
    }

    #[test]
    fn osc7_other_paths_are_kept_as_reported() {
        // WSL: the Windows hostname with a POSIX path.
        assert_eq!(cwd_after("\x1b]7;file://MYPC/home/me\x07"), posix("/home/me", "MYPC"));
        assert_eq!(cwd_after("\x1b]7;file://debian/home/me\x07"), posix("/home/me", "debian"));
        // A drive on another machine is not ours.
        assert_eq!(cwd_after("\x1b]7;file://server/C:/x\x07"), posix("/C:/x", "server"));
        // "/C:x" is not a drive root.
        assert_eq!(cwd_after("\x1b]7;file:///C:x\x07"), posix("/C:x", ""));
    }

    #[test]
    fn osc7_percent_decoding() {
        assert_eq!(cwd_after("\x1b]7;file:///home/%C3%B1and%C3%BA\x07"), posix("/home/ñandú", ""));
        assert_eq!(cwd_after("\x1b]7;file:///a%zz%4\x07"), posix("/a%zz%4", ""));
        assert_eq!(cwd_after("\x1b]7;file:///bad%FF\x07"), posix("/bad\u{fffd}", ""));
        assert_eq!(cwd_after("\x1b]7;file://my%20host/x\x07"), posix("/x", "my host"));
        // A `;` splits the parameters; it is part of the path.
        assert_eq!(cwd_after("\x1b]7;file:///a;b;c\x07"), posix("/a;b;c", ""));
    }

    #[test]
    fn osc7_invalid_uris_are_ignored() {
        assert_eq!(cwd_after("\x1b]7;http://x/y\x07"), None);
        assert_eq!(cwd_after("\x1b]7;file://hostonly\x07"), None);
        assert_eq!(cwd_after("\x1b]7;\x07"), None);
        assert_eq!(cwd_after("\x1b]7\x07"), None);
    }

    #[test]
    fn a_uri_cut_by_the_parser_is_ignored() {
        let mut t = term();
        t.advance(b"\x1b]7;file:///kept\x07");
        // "7" + "file://" + the path: 1023 bytes fit.
        let fits = format!("/{}", "a".repeat(1023 - 1 - 7 - 1));
        t.advance(format!("\x1b]7;file://{fits}\x07").as_bytes());
        assert_eq!(t.cwd().unwrap().path(), fits);
        // Longer ones are cut at 1024 bytes: the previous cwd stays.
        t.advance(format!("\x1b]7;file:///{}\x07", "b".repeat(2000)).as_bytes());
        assert_eq!(t.cwd().unwrap().path(), fits);
        t.advance(format!("\x1b]9;9;C:\\{}\x07", "b".repeat(2000)).as_bytes());
        assert_eq!(t.cwd().unwrap().path(), fits);
        // And nothing of it leaked as text.
        assert!(t.s.screens[0].rows[0].cells.iter().all(|&c| c == crate::cell::Cell::EMPTY));
    }

    #[test]
    fn osc9_9_windows_terminal_cwd() {
        assert_eq!(cwd_after("\x1b]9;9;\"C:\\Users\\me\"\x07"), win(r"C:\Users\me", ""));
        assert_eq!(cwd_after("\x1b]9;9;C:\\Users\\me\x1b\\"), win(r"C:\Users\me", ""));
        assert_eq!(cwd_after("\x1b]9;9;\"C:\\a;b\"\x07"), win(r"C:\a;b", ""));
        assert_eq!(cwd_after("\x1b]9;9;\"\"\x07"), None);
        assert_eq!(cwd_after("\x1b]9;9\x07"), None);
        // Other ConEmu OSC 9 commands (progress) are not a cwd.
        assert_eq!(cwd_after("\x1b]9;4;1;50\x07"), None);
    }

    #[test]
    fn only_a_change_is_an_event() {
        let mut t = term();
        t.advance(b"\x1b]9;9;\"C:\\a\"\x07");
        assert_eq!(t.take_block_event(), BlockEvents::CWD);
        // pwsh reports it at every prompt.
        t.advance(b"\x1b]9;9;\"C:\\a\"\x07\x1b]7;file://localhost/C:/a\x07");
        assert!(t.take_block_event().is_empty());
        t.advance(b"\x1b]7;file://localhost/C:/b\x07");
        assert_eq!(t.take_block_event(), BlockEvents::CWD);
        assert_eq!(t.cwd().unwrap().path(), r"C:\b");
        // It survives a reset: the shell is still there.
        t.advance(b"\x1bc");
        assert_eq!(t.cwd().unwrap().path(), r"C:\b");
    }
}
