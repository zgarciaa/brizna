//! Keyboard -> bytes for the PTY.
//!
//! ConPTY turns on win32-input-mode (`CSI ? 9001 h`) at startup: every key
//! press and release then goes as a console `KEY_EVENT_RECORD`
//! (`encode_win32`), so combos like Ctrl+Backspace reach PSReadLine
//! losslessly. Without it keys use the xterm encoding (`encode_key`).

use std::io::Write;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// `dwControlKeyState` flags of a console key event.
pub mod cs {
    pub const RIGHT_ALT: u32 = 0x0001;
    pub const LEFT_ALT: u32 = 0x0002;
    pub const RIGHT_CTRL: u32 = 0x0004;
    pub const LEFT_CTRL: u32 = 0x0008;
    pub const SHIFT: u32 = 0x0010;
    pub const NUMLOCK: u32 = 0x0020;
    pub const SCROLLLOCK: u32 = 0x0040;
    pub const CAPSLOCK: u32 = 0x0080;
    pub const ENHANCED: u32 = 0x0100;
}

/// One key event in win32-input-mode: the fields of a console
/// `KEY_EVENT_RECORD`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Win32Key {
    /// Virtual-key code.
    pub vk: u16,
    /// Scan code (without the 0xE0 prefix; `cs::ENHANCED` carries it).
    pub sc: u16,
    /// UTF-16 code unit the key produces, 0 if none.
    pub uc: u16,
    pub down: bool,
    /// `cs::*` flags.
    pub cs: u32,
}

/// `CSI Vk ; Sc ; Uc ; Kd ; Cs ; Rc _` (Windows Terminal's
/// win32-input-mode spec). Repeats arrive as separate events, so `Rc` is 1.
pub fn encode_win32(k: Win32Key, out: &mut Vec<u8>) {
    let _ = write!(out, "\x1b[{};{};{};{};{};1_", k.vk, k.sc, k.uc, k.down as u8, k.cs);
}

/// The key only changes modifier or lock state: pressing it does not
/// count as typing (no scroll to the prompt, the selection stays).
pub fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Shift
                | NamedKey::Control
                | NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::Super
                | NamedKey::Meta
                | NamedKey::Hyper
                | NamedKey::CapsLock
                | NamedKey::NumLock
                | NamedKey::ScrollLock
                | NamedKey::Fn
        )
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl From<ModifiersState> for Mods {
    fn from(m: ModifiersState) -> Self {
        Self { shift: m.shift_key(), ctrl: m.control_key(), alt: m.alt_key() }
    }
}

impl Mods {
    /// xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    /// On Windows, AltGr arrives as Ctrl+Alt.
    fn is_altgr(self) -> bool {
        self.ctrl && self.alt
    }
}

/// Encodes a key press. `text` is the text winit produced for the key (it
/// already accounts for layout, dead keys and AltGr).
pub fn encode_key(key: &Key, text: Option<&str>, mods: Mods, app_cursor: bool, out: &mut Vec<u8>) {
    match key {
        Key::Named(named) => encode_named(*named, text, mods, app_cursor, out),
        Key::Character(s) => {
            if mods.ctrl && !mods.alt
                && let Some(b) = ctrl_byte(s) {
                    out.push(b);
                    return;
                }
            let t = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).unwrap_or(s);
            if mods.alt && !mods.is_altgr() {
                out.push(0x1b);
            }
            out.extend_from_slice(t.as_bytes());
        }
        _ => {
            if let Some(t) = text {
                out.extend_from_slice(t.as_bytes());
            }
        }
    }
}

/// What Alt+Enter sends; ConPTY reads it back as Alt+Enter.
pub const ALT_ENTER: &[u8] = b"\x1b\r";

/// What Alt+V sends: the key Claude Code (and other CLI agents) paste an
/// image from the clipboard with on Windows, where Ctrl+V pastes text.
pub const ALT_V: &[u8] = b"\x1bv";

/// Shift+Enter goes as Alt+Enter (`ALT_ENTER`) to CLI agents (Claude Code
/// and the like), which read either as "new line": a console app only
/// ever sees Alt, since a key record's Shift is lost on the way to VT
/// input. That is a command running on the primary screen, or an app that
/// set kitty keyboard flags (`keyboard_flags`, asking for keys told apart:
/// Claude Code draws on the alternate screen). At the shell's prompt
/// (PSReadLine's `AddLine`) and in other alternate-screen apps (vim, where
/// Esc+Enter would leave insert mode) it stays as is.
pub fn shift_enter_as_alt(key: &Key, mods: Mods, running: bool, alt_screen: bool, keyboard_flags: u8) -> bool {
    let wants = (running && !alt_screen) || (keyboard_flags != 0 && (running || alt_screen));
    matches!(key, Key::Named(NamedKey::Enter)) && mods.shift && !mods.ctrl && !mods.alt && wants
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Encodes pasted text. Line breaks (`\r\n` or `\n`) become `\r`, what
/// Enter sends. With bracketed paste the text is wrapped in
/// `ESC[200~ … ESC[201~` and any end marker inside it is removed, so the
/// pasted text cannot end the paste early (removal runs on the output, so
/// a marker split around another one is caught too).
pub fn encode_paste(text: &str, bracketed: bool, out: &mut Vec<u8>) {
    if bracketed {
        out.extend_from_slice(PASTE_START);
    }
    let body = out.len();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        match b {
            b'\r' if bytes.get(i) == Some(&b'\n') => {
                i += 1;
                out.push(b'\r');
            }
            b'\n' => out.push(b'\r'),
            _ => out.push(b),
        }
        if bracketed && b == b'~' && out.len() - body >= PASTE_END.len() && out.ends_with(PASTE_END) {
            out.truncate(out.len() - PASTE_END.len());
        }
    }
    if bracketed {
        out.extend_from_slice(PASTE_END);
    }
}

fn ctrl_byte(s: &str) -> Option<u8> {
    let mut chars = s.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(match c {
        'a'..='z' | 'A'..='Z' => c.to_ascii_lowercase() as u8 & 0x1f,
        '@' | '2' | ' ' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' | '/' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn csi_tilde(code: u8, mods: Mods, out: &mut Vec<u8>) {
    let m = mods.param();
    if m > 1 {
        out.extend_from_slice(format!("\x1b[{code};{m}~").as_bytes());
    } else {
        out.extend_from_slice(format!("\x1b[{code}~").as_bytes());
    }
}

/// Cursor-style keys: `CSI 1;m X` with modifiers, `SS3 X` in application
/// cursor mode, `CSI X` otherwise.
fn cursor_key(final_byte: u8, mods: Mods, app_cursor: bool, out: &mut Vec<u8>) {
    let m = mods.param();
    if m > 1 {
        out.extend_from_slice(format!("\x1b[1;{m}").as_bytes());
        out.push(final_byte);
    } else if app_cursor {
        out.extend_from_slice(&[0x1b, b'O', final_byte]);
    } else {
        out.extend_from_slice(&[0x1b, b'[', final_byte]);
    }
}

fn encode_named(key: NamedKey, text: Option<&str>, mods: Mods, app_cursor: bool, out: &mut Vec<u8>) {
    let esc_if_alt = |out: &mut Vec<u8>| {
        if mods.alt && !mods.ctrl {
            out.push(0x1b);
        }
    };
    match key {
        NamedKey::Enter => {
            esc_if_alt(out);
            out.push(b'\r');
        }
        NamedKey::Backspace => {
            esc_if_alt(out);
            out.push(if mods.ctrl { 0x08 } else { 0x7f });
        }
        NamedKey::Tab => {
            if mods.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                esc_if_alt(out);
                out.push(b'\t');
            }
        }
        NamedKey::Escape => out.push(0x1b),
        NamedKey::Space => {
            if mods.ctrl && !mods.alt {
                out.push(0);
            } else {
                esc_if_alt(out);
                out.push(b' ');
            }
        }
        NamedKey::ArrowUp => cursor_key(b'A', mods, app_cursor, out),
        NamedKey::ArrowDown => cursor_key(b'B', mods, app_cursor, out),
        NamedKey::ArrowRight => cursor_key(b'C', mods, app_cursor, out),
        NamedKey::ArrowLeft => cursor_key(b'D', mods, app_cursor, out),
        NamedKey::Home => cursor_key(b'H', mods, app_cursor, out),
        NamedKey::End => cursor_key(b'F', mods, app_cursor, out),
        NamedKey::Insert => csi_tilde(2, mods, out),
        NamedKey::Delete => csi_tilde(3, mods, out),
        NamedKey::PageUp => csi_tilde(5, mods, out),
        NamedKey::PageDown => csi_tilde(6, mods, out),
        NamedKey::F1 => cursor_key(b'P', mods, true, out),
        NamedKey::F2 => cursor_key(b'Q', mods, true, out),
        NamedKey::F3 => cursor_key(b'R', mods, true, out),
        NamedKey::F4 => cursor_key(b'S', mods, true, out),
        NamedKey::F5 => csi_tilde(15, mods, out),
        NamedKey::F6 => csi_tilde(17, mods, out),
        NamedKey::F7 => csi_tilde(18, mods, out),
        NamedKey::F8 => csi_tilde(19, mods, out),
        NamedKey::F9 => csi_tilde(20, mods, out),
        NamedKey::F10 => csi_tilde(21, mods, out),
        NamedKey::F11 => csi_tilde(23, mods, out),
        NamedKey::F12 => csi_tilde(24, mods, out),
        _ => {
            if let Some(t) = text {
                out.extend_from_slice(t.as_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: Key, text: Option<&str>, mods: Mods, app_cursor: bool) -> Vec<u8> {
        let mut out = Vec::new();
        encode_key(&key, text, mods, app_cursor, &mut out);
        out
    }

    const NONE: Mods = Mods { shift: false, ctrl: false, alt: false };
    const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };
    const ALT: Mods = Mods { shift: false, ctrl: false, alt: true };
    const ALTGR: Mods = Mods { shift: false, ctrl: true, alt: true };

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn text() {
        assert_eq!(enc(ch("a"), Some("a"), NONE, false), b"a");
        assert_eq!(enc(ch("ñ"), Some("ñ"), NONE, false), "ñ".as_bytes());
    }

    #[test]
    fn ctrl_letters() {
        assert_eq!(enc(ch("c"), Some("\u{3}"), CTRL, false), [3]);
        assert_eq!(enc(ch("["), None, CTRL, false), [0x1b]);
        assert_eq!(enc(Key::Named(NamedKey::Space), None, CTRL, false), [0]);
    }

    #[test]
    fn alt_prefixes_escape() {
        assert_eq!(enc(ch("b"), Some("b"), ALT, false), b"\x1bb");
    }

    #[test]
    fn altgr_types_text() {
        // '@' on a Latin American layout is AltGr+Q.
        assert_eq!(enc(ch("@"), Some("@"), ALTGR, false), b"@");
    }

    #[test]
    fn arrows() {
        assert_eq!(enc(Key::Named(NamedKey::ArrowUp), None, NONE, false), b"\x1b[A");
        assert_eq!(enc(Key::Named(NamedKey::ArrowUp), None, NONE, true), b"\x1bOA");
        assert_eq!(enc(Key::Named(NamedKey::ArrowLeft), None, CTRL, false), b"\x1b[1;5D");
    }

    fn paste(text: &str, bracketed: bool) -> Vec<u8> {
        let mut out = Vec::new();
        encode_paste(text, bracketed, &mut out);
        out
    }

    #[test]
    fn paste_turns_line_breaks_into_cr() {
        assert_eq!(paste("a\r\nb\nc\rd", false), b"a\rb\rc\rd");
        assert_eq!(paste("ñ\r\n", false), "ñ\r".as_bytes());
    }

    #[test]
    fn bracketed_paste_wraps_and_filters_the_end_marker() {
        assert_eq!(paste("ls\n", true), b"\x1b[200~ls\r\x1b[201~");
        assert_eq!(paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
        // A marker hidden around another one.
        assert_eq!(paste("a\x1b[20\x1b[201~1~b", true), b"\x1b[200~ab\x1b[201~");
        // Other escapes and the start marker are kept.
        assert_eq!(paste("\x1b[200~\x1b[1m", true), b"\x1b[200~\x1b[200~\x1b[1m\x1b[201~");
        assert_eq!(paste("\x1b[201~", false), b"\x1b[201~");
    }

    fn win32(k: Win32Key) -> Vec<u8> {
        let mut out = Vec::new();
        encode_win32(k, &mut out);
        out
    }

    #[test]
    fn win32_input_mode_records() {
        // 'a' down and up.
        let a = Win32Key { vk: 0x41, sc: 0x1e, uc: 'a' as u16, down: true, cs: 0 };
        assert_eq!(win32(a), b"\x1b[65;30;97;1;0;1_");
        assert_eq!(win32(Win32Key { uc: 0, down: false, ..a }), b"\x1b[65;30;0;0;0;1_");
        // Ctrl+Backspace: the case plain VT cannot tell from Backspace.
        let k = Win32Key { vk: 0x08, sc: 0x0e, uc: 0x7f, down: true, cs: cs::LEFT_CTRL };
        assert_eq!(win32(k), b"\x1b[8;14;127;1;8;1_");
        // Left arrow is an enhanced key, with NumLock on.
        let k = Win32Key { vk: 0x25, sc: 0x4b, uc: 0, down: true, cs: cs::ENHANCED | cs::NUMLOCK };
        assert_eq!(win32(k), b"\x1b[37;75;0;1;288;1_");
        // AltGr+Q = '@' (Latin American layout): Windows reports LCtrl + RAlt.
        let k = Win32Key { vk: 0x51, sc: 0x10, uc: '@' as u16, down: true, cs: cs::LEFT_CTRL | cs::RIGHT_ALT };
        assert_eq!(win32(k), b"\x1b[81;16;64;1;9;1_");
    }

    #[test]
    fn shift_enter_is_alt_enter_only_for_a_running_command() {
        let enter = Key::Named(NamedKey::Enter);
        let shift = Mods { shift: true, ..NONE };
        assert!(shift_enter_as_alt(&enter, shift, true, false, 0));
        // Claude Code: the alternate screen with kitty flags, run from a
        // shell or not (no shell integration).
        assert!(shift_enter_as_alt(&enter, shift, true, true, 5));
        assert!(shift_enter_as_alt(&enter, shift, false, true, 5));
        // At the prompt (stale flags too), vim (alternate screen, no flags),
        // plain Enter, other mods.
        assert!(!shift_enter_as_alt(&enter, shift, false, false, 0));
        assert!(!shift_enter_as_alt(&enter, shift, false, false, 5));
        assert!(!shift_enter_as_alt(&enter, shift, true, true, 0));
        assert!(!shift_enter_as_alt(&enter, NONE, true, true, 5));
        assert!(!shift_enter_as_alt(&enter, Mods { ctrl: true, ..shift }, true, false, 0));
        assert!(!shift_enter_as_alt(&Key::Named(NamedKey::Tab), shift, true, false, 0));
    }

    #[test]
    fn modifiers_are_not_typing() {
        assert!(is_modifier(&Key::Named(NamedKey::Shift)));
        assert!(is_modifier(&Key::Named(NamedKey::CapsLock)));
        assert!(!is_modifier(&Key::Named(NamedKey::Enter)));
        assert!(!is_modifier(&ch("a")));
    }

    #[test]
    fn editing_keys() {
        assert_eq!(enc(Key::Named(NamedKey::Enter), None, NONE, false), b"\r");
        assert_eq!(enc(Key::Named(NamedKey::Backspace), None, NONE, false), [0x7f]);
        assert_eq!(enc(Key::Named(NamedKey::Backspace), None, CTRL, false), [0x08]);
        assert_eq!(
            enc(Key::Named(NamedKey::Tab), None, Mods { shift: true, ..NONE }, false),
            b"\x1b[Z"
        );
        assert_eq!(enc(Key::Named(NamedKey::Delete), None, NONE, false), b"\x1b[3~");
        assert_eq!(enc(Key::Named(NamedKey::PageUp), None, CTRL, false), b"\x1b[5;5~");
        assert_eq!(enc(Key::Named(NamedKey::F1), None, NONE, false), b"\x1bOP");
        assert_eq!(enc(Key::Named(NamedKey::F5), None, NONE, false), b"\x1b[15~");
    }
}
