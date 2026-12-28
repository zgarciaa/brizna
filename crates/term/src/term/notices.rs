//! What may deserve the user's attention while they look elsewhere: a
//! command that finished (OSC 133), a message (OSC 9, OSC 777) and BEL. Only
//! what happened is kept, for the UI to take; it decides what to show.
//!
//! `OSC 9 ; <text>` is iTerm2's notification, and ConEmu's prefix for its own
//! commands: a number and another parameter after it (`9;4;1;50`, a progress
//! bar) is one of those and gives nothing. `9;9;<path>` is the working
//! directory (`cwd.rs`). `OSC 777 ; notify ; <title> ; <text>` is rxvt's. The
//! texts are not kept.

use super::{State, Term};

/// A command that ran to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finished {
    /// How long it ran, in milliseconds.
    pub ms: u32,
    /// Its exit code, if the shell gave one.
    pub exit: Option<i32>,
}

/// What happened since the UI last asked (`Term::take_notices`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Notices {
    /// BEL.
    pub bell: bool,
    /// OSC 9 with a text, or OSC 777 `notify`.
    pub message: bool,
    /// The command that ran the longest of those that finished: a short one
    /// right after it does not hide it.
    pub command: Option<Finished>,
}

impl Term {
    pub fn take_notices(&mut self) -> Notices {
        std::mem::take(&mut self.s.notices)
    }
}

impl State {
    /// `OSC 9 ; ...` that is not the working directory; `params` starts after
    /// the `9`.
    pub(super) fn osc_9(&mut self, params: &[&[u8]]) {
        let number = |p: &[u8]| !p.is_empty() && p.iter().all(u8::is_ascii_digit);
        let conemu = params.len() > 1 && number(params[0]);
        if !conemu && params.iter().any(|p| !p.is_empty()) {
            self.notices.message = true;
        }
    }

    /// The newest block just finished.
    pub(super) fn command_finished(&mut self) {
        let Some(b) = self.blocks.iter().next_back() else { return };
        let Some(ms) = b.duration_ms() else { return };
        if self.notices.command.is_none_or(|c| ms >= c.ms) {
            self.notices.command = Some(Finished { ms, exit: b.exit() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(bytes: &str) -> Notices {
        let mut t = Term::new(20, 5, 100);
        t.advance(bytes.as_bytes());
        let n = t.take_notices();
        assert_eq!(t.take_notices(), Notices::default(), "taken once");
        n
    }

    const MESSAGE: Notices = Notices { bell: false, message: true, command: None };
    const NOTHING: Notices = Notices { bell: false, message: false, command: None };

    #[test]
    fn osc_9_is_a_message_or_a_conemu_command() {
        assert_eq!(after("\x1b]9;done\x07"), MESSAGE);
        assert_eq!(after("\x1b]9;done\x1b\\"), MESSAGE);
        // `;` in the text, also when it looks like a parameter.
        assert_eq!(after("\x1b]9;one;two; 3\x07"), MESSAGE);
        assert_eq!(after("\x1b]9;4 tests failed;see the log\x07"), MESSAGE);
        // A number alone is a text.
        assert_eq!(after("\x1b]9;42\x07"), MESSAGE);
        // ConEmu's: the folder, the progress bar.
        assert_eq!(after("\x1b]9;9;C:\\src\x07"), NOTHING);
        assert_eq!(after("\x1b]9;4;1;50\x07\x1b]9;4;0\x07"), NOTHING);
        // No text.
        assert_eq!(after("\x1b]9\x07\x1b]9;\x07"), NOTHING);
    }

    #[test]
    fn osc_777_notify() {
        assert_eq!(after("\x1b]777;notify;Title;Text\x07"), MESSAGE);
        assert_eq!(after("\x1b]777;notify;Title\x1b\\"), MESSAGE);
        assert_eq!(after("\x1b]777;preexec;x;y\x07\x1b]777;notify\x07\x1b]777\x07"), NOTHING);
    }

    #[test]
    fn bel_alone_and_not_the_end_of_an_osc() {
        let bell = Notices { bell: true, ..NOTHING };
        assert_eq!(after("a\x07b"), bell);
        assert_eq!(after("\x1b[?1049h\x07"), bell);
        // It ends a title, a clipboard write (cut out before the parser) and
        // a mark.
        assert_eq!(after("\x1b]0;title\x07\x1b]52;c;aGk=\x07\x1b]133;A\x07"), NOTHING);
        assert_eq!(after("\x1b]9;x\x07\x07"), Notices { bell: true, ..MESSAGE });
    }

    #[test]
    fn the_longest_command_that_finished() {
        let mut t = Term::new(20, 5, 100);
        let mut run = |ms: &[(u32, u32, &str)]| {
            for &(start, end, exit) in ms {
                t.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07");
                t.s.fake_ms = Some(start);
                t.advance(b"\x1b]133;C\x07");
                t.s.fake_ms = Some(end);
                t.advance(format!("\x1b]133;D{exit}\x07").as_bytes());
            }
            t.take_notices().command
        };
        assert_eq!(run(&[(0, 12_000, ";1"), (12_100, 12_200, ";0")]), Some(Finished { ms: 12_000, exit: Some(1) }));
        assert_eq!(run(&[(20_000, 20_010, ";0"), (21_000, 33_000, "")]), Some(Finished { ms: 12_000, exit: None }));
        assert_eq!(run(&[]), None);
        // One that still runs, an empty line (no `C`) and a second `D`.
        t.advance(b"\x1b]133;A\x07\x1b]133;B\x07\x1b]133;C\x07");
        assert_eq!(t.take_notices().command, None);
        t.advance(b"\x1b]133;D;0\x07");
        assert!(t.take_notices().command.is_some());
        t.advance(b"\x1b]133;D;0\x07\x1b]133;A\x07\x1b]133;B\x07\x1b]133;D;0\x07");
        assert_eq!(t.take_notices().command, None);
    }
}
