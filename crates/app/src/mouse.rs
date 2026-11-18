//! Mouse events -> bytes for the PTY (xterm mouse reporting).
//!
//! The application picks what is reported with `CSI ? 1000/1002/1003 h`
//! (`MouseMode`) and the encoding with `CSI ? 1006 h` (SGR); without SGR
//! the X10 encoding `CSI M Cb Cx Cy` is used. ConPTY passes both modes and
//! reports through unchanged (checked with WSL).

use crate::input::Mods;
use brizna_term::MouseMode;
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

impl Button {
    fn code(self) -> u8 {
        match self {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
            Button::WheelUp => 64,
            Button::WheelDown => 65,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Press,
    Release,
    /// The pointer entered another cell (with `button` held, if any).
    Motion,
}

/// Largest 0-based coordinate the X10 encoding sends: `32 + 1 + 94` is the
/// last ASCII byte. Bytes from 0x80 on would not survive ConPTY's UTF-8
/// input decoding, so events past it are dropped (as Windows Terminal does).
const X10_MAX: usize = 94;

/// Whether `mode` reports `action`; `held` says whether a button is down.
pub fn wants(mode: MouseMode, action: Action, held: bool) -> bool {
    match (mode, action) {
        (MouseMode::Off, _) => false,
        (_, Action::Press | Action::Release) => true,
        (MouseMode::Click, Action::Motion) => false,
        (MouseMode::Drag, Action::Motion) => held,
        (MouseMode::Motion, Action::Motion) => true,
    }
}

/// Encodes one report at the 0-based view cell (`col`, `row`). `button` is
/// `None` only for motion with no button held. Returns false (and writes
/// nothing) when the X10 encoding cannot express the position.
pub fn encode(
    button: Option<Button>,
    action: Action,
    mods: Mods,
    col: usize,
    row: usize,
    sgr: bool,
    out: &mut Vec<u8>,
) -> bool {
    let mut code = match (button, action) {
        // X10 has no button number on release.
        (_, Action::Release) if !sgr => 3,
        (Some(b), _) => b.code(),
        (None, _) => 3,
    };
    if action == Action::Motion {
        code += 32;
    }
    code += 4 * mods.shift as u8 + 8 * mods.alt as u8 + 16 * mods.ctrl as u8;
    if sgr {
        let fin = if action == Action::Release { 'm' } else { 'M' };
        let _ = write!(out, "\x1b[<{code};{};{}{fin}", col + 1, row + 1);
    } else {
        if col > X10_MAX || row > X10_MAX {
            return false;
        }
        out.extend_from_slice(&[0x1b, b'[', b'M', 32 + code, 33 + col as u8, 33 + row as u8]);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { shift: false, ctrl: false, alt: false };

    fn enc(button: Option<Button>, action: Action, mods: Mods, col: usize, row: usize, sgr: bool) -> Vec<u8> {
        let mut out = Vec::new();
        encode(button, action, mods, col, row, sgr, &mut out);
        out
    }

    #[test]
    fn x10_press_and_release() {
        assert_eq!(enc(Some(Button::Left), Action::Press, NONE, 0, 0, false), b"\x1b[M !!");
        assert_eq!(enc(Some(Button::Right), Action::Press, NONE, 4, 6, false), b"\x1b[M\"%'");
        // Release is button 3 whatever was pressed.
        assert_eq!(enc(Some(Button::Right), Action::Release, NONE, 4, 6, false), b"\x1b[M#%'");
    }

    #[test]
    fn x10_drops_positions_past_94() {
        assert_eq!(enc(Some(Button::Left), Action::Press, NONE, 94, 94, false), b"\x1b[M \x7f\x7f");
        assert!(!encode(Some(Button::Left), Action::Press, NONE, 95, 0, false, &mut Vec::new()));
        assert_eq!(enc(Some(Button::Left), Action::Press, NONE, 0, 95, false), b"");
    }

    #[test]
    fn sgr_press_release_keeps_the_button() {
        assert_eq!(enc(Some(Button::Left), Action::Press, NONE, 4, 6, true), b"\x1b[<0;5;7M");
        assert_eq!(enc(Some(Button::Middle), Action::Release, NONE, 4, 6, true), b"\x1b[<1;5;7m");
        assert_eq!(enc(Some(Button::Right), Action::Press, NONE, 299, 99, true), b"\x1b[<2;300;100M");
    }

    #[test]
    fn motion_adds_32() {
        assert_eq!(enc(Some(Button::Left), Action::Motion, NONE, 8, 2, true), b"\x1b[<32;9;3M");
        // No button held: 3 + 32.
        assert_eq!(enc(None, Action::Motion, NONE, 8, 2, true), b"\x1b[<35;9;3M");
        assert_eq!(enc(None, Action::Motion, NONE, 0, 0, false), b"\x1b[MC!!");
    }

    #[test]
    fn wheel_is_64_65_press_only() {
        assert_eq!(enc(Some(Button::WheelUp), Action::Press, NONE, 8, 2, true), b"\x1b[<64;9;3M");
        assert_eq!(enc(Some(Button::WheelDown), Action::Press, NONE, 0, 0, false), b"\x1b[Ma!!");
    }

    #[test]
    fn modifiers() {
        let all = Mods { shift: true, ctrl: true, alt: true };
        assert_eq!(enc(Some(Button::Left), Action::Press, all, 0, 0, true), b"\x1b[<28;1;1M");
        let ctrl = Mods { ctrl: true, ..NONE };
        assert_eq!(enc(Some(Button::WheelUp), Action::Press, ctrl, 0, 0, true), b"\x1b[<80;1;1M");
        let alt = Mods { alt: true, ..NONE };
        assert_eq!(enc(Some(Button::Left), Action::Release, alt, 0, 0, false), b"\x1b[M+!!");
    }

    #[test]
    fn modes_filter_events() {
        use Action::*;
        for a in [Press, Release, Motion] {
            assert!(!wants(MouseMode::Off, a, true));
        }
        assert!(wants(MouseMode::Click, Press, false));
        assert!(wants(MouseMode::Click, Release, false));
        assert!(!wants(MouseMode::Click, Motion, true));
        assert!(wants(MouseMode::Drag, Motion, true));
        assert!(!wants(MouseMode::Drag, Motion, false));
        assert!(wants(MouseMode::Motion, Motion, false));
    }
}
