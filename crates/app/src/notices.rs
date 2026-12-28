//! Notices: the mark a pane out of view leaves on its tab when a long
//! command finishes there or a program asks for attention, and the taskbar
//! button's flash when the window does not have the focus.
//!
//! What happened comes from the terminal (`brizna_term::Notices`), taken with
//! the title in a frame or a background tick; a mark is only state that the
//! bar draws, so one that stays costs no frames.

use brizna_config::NoticesConfig;
use brizna_term::Notices;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx};

/// What a tab shows for a pane nobody has looked at since. In order: the
/// greatest one wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// A program asked for it: BEL, `OSC 9` or `OSC 777`.
    Attention,
    /// A long command finished.
    Done,
    /// A long command failed.
    Failed,
}

impl Mark {
    pub fn name(self) -> &'static str {
        match self {
            Self::Attention => "attention",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

/// The mark `n` deserves with this config, if any.
pub fn mark_of(n: Notices, cfg: &NoticesConfig) -> Option<Mark> {
    let command = n
        .command
        .filter(|c| cfg.after > 0 && u64::from(c.ms) >= cfg.after.saturating_mul(1000))
        .map(|c| if c.exit.is_some_and(|e| e != 0) { Mark::Failed } else { Mark::Done });
    let attention = n.message || (n.bell && cfg.bell);
    command.max(attention.then_some(Mark::Attention))
}

/// A pane's mark after `new`: none while the pane is in view, else the
/// stronger of the two. Returns whether it changed.
pub fn settle(mark: &mut Option<Mark>, new: Option<Mark>, in_view: bool) -> bool {
    let next = if in_view { None } else { (*mark).max(new) };
    std::mem::replace(mark, next) != next
}

/// Flashes the window's taskbar button until the window gets the focus.
pub fn flash(hwnd: HWND) {
    let info = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: u32::MAX,
        dwTimeout: 0,
    };
    // SAFETY: a live window of this thread, and `info` outlives the call. It
    // returns the window's previous state, not an error.
    let _ = unsafe { FlashWindowEx(&info) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use brizna_term::Finished;

    fn command(ms: u32, exit: Option<i32>) -> Notices {
        Notices { command: Some(Finished { ms, exit }), ..Default::default() }
    }

    #[test]
    fn long_commands_give_a_mark() {
        let cfg = NoticesConfig::default();
        assert_eq!(cfg.after, 10);
        assert_eq!(mark_of(command(10_000, Some(0)), &cfg), Some(Mark::Done));
        assert_eq!(mark_of(command(10_000, Some(1)), &cfg), Some(Mark::Failed));
        assert_eq!(mark_of(command(u32::MAX, Some(-1)), &cfg), Some(Mark::Failed));
        // A shell that does not say how it ended.
        assert_eq!(mark_of(command(10_000, None), &cfg), Some(Mark::Done));
        assert_eq!(mark_of(command(9_999, Some(1)), &cfg), None);
        assert_eq!(mark_of(Notices::default(), &cfg), None);
        // 0: none, however long.
        let never = NoticesConfig { after: 0, ..cfg };
        assert_eq!(mark_of(command(u32::MAX, Some(1)), &never), None);
        assert_eq!(mark_of(command(u32::MAX, Some(1)), &NoticesConfig { after: u64::MAX, ..cfg }), None);
    }

    #[test]
    fn a_program_asks_for_attention() {
        let cfg = NoticesConfig::default();
        let quiet = NoticesConfig { bell: false, ..cfg };
        let bell = Notices { bell: true, ..Default::default() };
        let message = Notices { message: true, ..Default::default() };
        assert_eq!((mark_of(bell, &cfg), mark_of(bell, &quiet)), (Some(Mark::Attention), None));
        // The two OSC have no key.
        assert_eq!((mark_of(message, &cfg), mark_of(message, &quiet)), (Some(Mark::Attention), Some(Mark::Attention)));
        // With a command that finished, the command's.
        assert_eq!(mark_of(Notices { bell: true, ..command(20_000, Some(0)) }, &cfg), Some(Mark::Done));
        assert_eq!(mark_of(Notices { bell: true, ..command(20, Some(0)) }, &cfg), Some(Mark::Attention));
    }

    #[test]
    fn the_strongest_mark_stays_until_the_pane_is_in_view() {
        let mut m = None;
        // In view: nothing marks it.
        assert!(!settle(&mut m, Some(Mark::Failed), true) && m.is_none());
        // Out of view: a stronger one replaces it, a weaker one does not.
        for (new, changed, now) in [
            (Some(Mark::Attention), true, Mark::Attention),
            (None, false, Mark::Attention),
            (Some(Mark::Failed), true, Mark::Failed),
            (Some(Mark::Done), false, Mark::Failed),
            (Some(Mark::Attention), false, Mark::Failed),
        ] {
            assert_eq!((settle(&mut m, new, false), m), (changed, Some(now)), "{new:?}");
        }
        // The first frame that shows it, with the focus, clears it.
        assert!(settle(&mut m, None, true) && m.is_none());
        assert!(!settle(&mut m, None, true));
    }
}
