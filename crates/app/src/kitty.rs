//! Kitty keyboard protocol
//! (https://sw.kovidgoyal.net/kitty/keyboard-protocol/): keys for an app
//! that set its flags (`Term::keyboard_flags`), every modifier told apart:
//! Shift+Enter is not Enter, Ctrl+I is not Tab, Esc is not the start of an
//! Alt+key. ConPTY passes the bytes untouched to an app that reads VT input
//! (Claude Code, and everything in WSL).
//!
//! `encode` is pure; `key_in` reads a winit key event.

use std::io::Write;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_NUMLOCK};
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

/// The progressive enhancements an app asks for.
pub mod flag {
    pub const DISAMBIGUATE: u8 = 1;
    pub const EVENTS: u8 = 2;
    pub const ALTERNATES: u8 = 4;
    pub const ALL_KEYS: u8 = 8;
    pub const TEXT: u8 = 16;
}

/// Modifier bits; the escape code carries `1 + bits`.
pub mod m {
    pub const SHIFT: u8 = 1;
    pub const ALT: u8 = 2;
    pub const CTRL: u8 = 4;
    pub const SUPER: u8 = 8;
    pub const CAPS_LOCK: u8 = 64;
    pub const NUM_LOCK: u8 = 128;
}

const LOCKS: u8 = m::CAPS_LOCK | m::NUM_LOCK;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Press = 1,
    Repeat = 2,
    Release = 3,
}

/// How a key is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// A key that types: its unshifted codepoint, or a typing keypad key's
    /// number. Plain or with Shift it stays text below flag 8.
    Text(u32),
    /// Enter (13), Tab (9), Backspace (127) and the keypad's Enter: their
    /// legacy bytes when plain below flag 8, so `reset` can still be typed
    /// after an app died with its flags set.
    Legacy(u32),
    /// `CSI n ; mods u`: Escape, the keypad's non-typing keys, F13 and up,
    /// PrintScreen, media keys.
    U(u32),
    /// `CSI n ; mods ~`: Insert, Delete, PageUp/Down, F3, F5–F12.
    Tilde(u32),
    /// `CSI 1 ; mods X`, or `CSI X` with nothing to add: arrows, Home, End,
    /// F1, F2, F4 and the keypad's 5 without NumLock.
    Letter(u8),
    /// Modifier and lock keys: reported under flag 8 only.
    Modifier(u32),
}

/// One key event, as the protocol sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyIn<'a> {
    pub code: Code,
    /// The key with Shift in the active layout (flag 4).
    pub shifted: Option<u32>,
    /// The key at the same place on a US layout, if it differs (flag 4).
    pub base: Option<u32>,
    /// `m::*` bits, locks included.
    pub mods: u8,
    pub event: Event,
    /// Printable text the key types (flag 16).
    pub text: Option<&'a str>,
}

/// Writes `k`'s escape code for `flags` and returns true; false when the
/// key keeps its legacy encoding (the caller sends it as it would without
/// the protocol: typed text, a plain Enter, a release the app did not ask
/// for).
pub fn encode(k: &KeyIn, flags: u8, out: &mut Vec<u8>) -> bool {
    let all = flags & flag::ALL_KEYS != 0;
    if !all && flags & flag::DISAMBIGUATE == 0 {
        return false;
    }
    let events = flags & flag::EVENTS != 0;
    let event = match k.event {
        Event::Repeat if !events => Event::Press,
        Event::Release if !events => return false,
        e => e,
    };
    // Lock bits only under flag 8: the spec keeps them off text keys below
    // it, and on every key here, or NumLock (on by default on Windows)
    // would turn each plain arrow into `CSI 1;129A`.
    let mods = if all { k.mods } else { k.mods & !LOCKS };
    if !all {
        match k.code {
            Code::Modifier(_) => return false,
            // Text, plain or shifted: no events for it below flag 8.
            Code::Text(_) if mods & !m::SHIFT == 0 => return false,
            Code::Legacy(_) if mods == 0 || event == Event::Release => return false,
            _ => {}
        }
    }
    let text = match k.code {
        Code::Text(_) if all && flags & flag::TEXT != 0 && event != Event::Release => k.text,
        _ => None,
    };
    let p = 1 + mods as u32;
    let params = p != 1 || event != Event::Press || text.is_some();
    out.extend_from_slice(b"\x1b[");
    let final_byte = match k.code {
        Code::Text(n) | Code::Legacy(n) | Code::U(n) | Code::Modifier(n) => {
            let _ = write!(out, "{n}");
            if flags & flag::ALTERNATES != 0 && matches!(k.code, Code::Text(_)) {
                // The shifted key only with Shift held.
                let _ = match (k.shifted.filter(|_| mods & m::SHIFT != 0), k.base) {
                    (Some(s), Some(b)) => write!(out, ":{s}:{b}"),
                    (Some(s), None) => write!(out, ":{s}"),
                    (None, Some(b)) => write!(out, "::{b}"),
                    (None, None) => Ok(()),
                };
            }
            b'u'
        }
        Code::Tilde(n) => {
            let _ = write!(out, "{n}");
            b'~'
        }
        Code::Letter(x) => {
            if params {
                out.push(b'1');
            }
            x
        }
    };
    if params {
        let _ = write!(out, ";{p}");
        if event != Event::Press {
            let _ = write!(out, ":{}", event as u8);
        }
        if let Some(t) = text {
            out.push(b';');
            for (i, c) in t.chars().enumerate() {
                if i > 0 {
                    out.push(b':');
                }
                let _ = write!(out, "{}", c as u32);
            }
        }
    }
    out.push(final_byte);
    true
}

/// `event` for `encode`, with the modifiers held (`state`); `None` for a
/// key the protocol has no code for (the caller sends it as without it).
pub fn key_in(event: &KeyEvent, state: ModifiersState) -> Option<KeyIn<'_>> {
    let pressed = event.state == ElementState::Pressed;
    let ev = match (pressed, event.repeat) {
        (false, _) => Event::Release,
        (true, true) => Event::Repeat,
        (true, false) => Event::Press,
    };
    let mut mods = 0;
    for (on, bit) in [
        (state.shift_key(), m::SHIFT),
        (state.alt_key(), m::ALT),
        (state.control_key(), m::CTRL),
        (state.super_key(), m::SUPER),
    ] {
        if on {
            mods |= bit;
        }
    }
    let toggled = |vk: i32| unsafe { GetKeyState(vk) } & 1 != 0;
    if toggled(VK_CAPITAL.0 as i32) {
        mods |= m::CAPS_LOCK;
    }
    if toggled(VK_NUMLOCK.0 as i32) {
        mods |= m::NUM_LOCK;
    }
    let text = event.text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    // AltGr arrives as Ctrl+Alt on Windows: the char it types, without them.
    if text.is_some() && mods & (m::CTRL | m::ALT) == m::CTRL | m::ALT {
        mods &= !(m::CTRL | m::ALT);
    }
    let numpad = event.location == KeyLocation::Numpad;
    let (code, shifted, base) = match &event.logical_key {
        Key::Named(n) => {
            let code = named(*n, numpad, event.location == KeyLocation::Right)?;
            // A modifier's own bit as the key leaves it (the spec's rule).
            if let Code::Modifier(c) = code {
                let bit = match c {
                    57441 | 57447 => m::SHIFT,
                    57442 | 57448 => m::CTRL,
                    57443 | 57449 => m::ALT,
                    57444 | 57450 => m::SUPER,
                    _ => 0,
                };
                if pressed { mods |= bit } else { mods &= !bit }
            }
            (code, None, None)
        }
        Key::Character(s) => match keypad_text(event.physical_key).filter(|_| numpad) {
            Some(n) => (Code::Text(n), None, None),
            None => {
                let cp = match event.key_without_modifiers() {
                    Key::Character(u) => lower(u.chars().next()?),
                    _ => return None,
                };
                let shifted = s.chars().next().map(|c| c as u32).filter(|&c| c != cp && mods & m::SHIFT != 0);
                let base = us_key(event.physical_key).filter(|&b| b != cp);
                (Code::Text(cp), shifted, base)
            }
        },
        _ => return None,
    };
    Some(KeyIn { code, shifted, base, mods, event: ev, text })
}

fn lower(c: char) -> u32 {
    c.to_lowercase().next().unwrap_or(c) as u32
}

/// A named key's code (`numpad`: on the keypad, `right`: the right one of
/// a modifier pair).
fn named(n: NamedKey, numpad: bool, right: bool) -> Option<Code> {
    use Code::*;
    let pick = |kp: u32, other: Code| if numpad { U(kp) } else { other };
    Some(match n {
        NamedKey::Enter => Legacy(if numpad { 57414 } else { 13 }),
        NamedKey::Tab => Legacy(9),
        NamedKey::Backspace => Legacy(127),
        NamedKey::Escape => U(27),
        NamedKey::Space => Text(32),
        NamedKey::ArrowUp => pick(57419, Letter(b'A')),
        NamedKey::ArrowDown => pick(57420, Letter(b'B')),
        NamedKey::ArrowRight => pick(57418, Letter(b'C')),
        NamedKey::ArrowLeft => pick(57417, Letter(b'D')),
        NamedKey::Home => pick(57423, Letter(b'H')),
        NamedKey::End => pick(57424, Letter(b'F')),
        NamedKey::PageUp => pick(57421, Tilde(5)),
        NamedKey::PageDown => pick(57422, Tilde(6)),
        NamedKey::Insert => pick(57425, Tilde(2)),
        NamedKey::Delete => pick(57426, Tilde(3)),
        // The keypad's 5 without NumLock.
        NamedKey::Clear => Letter(b'E'),
        NamedKey::F1 => Letter(b'P'),
        NamedKey::F2 => Letter(b'Q'),
        NamedKey::F3 => Tilde(13),
        NamedKey::F4 => Letter(b'S'),
        NamedKey::F5 => Tilde(15),
        NamedKey::F6 => Tilde(17),
        NamedKey::F7 => Tilde(18),
        NamedKey::F8 => Tilde(19),
        NamedKey::F9 => Tilde(20),
        NamedKey::F10 => Tilde(21),
        NamedKey::F11 => Tilde(23),
        NamedKey::F12 => Tilde(24),
        NamedKey::F13 => U(57376),
        NamedKey::F14 => U(57377),
        NamedKey::F15 => U(57378),
        NamedKey::F16 => U(57379),
        NamedKey::F17 => U(57380),
        NamedKey::F18 => U(57381),
        NamedKey::F19 => U(57382),
        NamedKey::F20 => U(57383),
        NamedKey::F21 => U(57384),
        NamedKey::F22 => U(57385),
        NamedKey::F23 => U(57386),
        NamedKey::F24 => U(57387),
        NamedKey::CapsLock => Modifier(57358),
        NamedKey::ScrollLock => Modifier(57359),
        NamedKey::NumLock => Modifier(57360),
        NamedKey::PrintScreen => U(57361),
        NamedKey::Pause => U(57362),
        NamedKey::ContextMenu => U(57363),
        NamedKey::MediaPlay => U(57428),
        NamedKey::MediaPause => U(57429),
        NamedKey::MediaPlayPause => U(57430),
        NamedKey::MediaStop => U(57432),
        NamedKey::MediaFastForward => U(57433),
        NamedKey::MediaRewind => U(57434),
        NamedKey::MediaTrackNext => U(57435),
        NamedKey::MediaTrackPrevious => U(57436),
        NamedKey::MediaRecord => U(57437),
        NamedKey::AudioVolumeDown => U(57438),
        NamedKey::AudioVolumeUp => U(57439),
        NamedKey::AudioVolumeMute => U(57440),
        NamedKey::Shift => Modifier(if right { 57447 } else { 57441 }),
        NamedKey::Control => Modifier(if right { 57448 } else { 57442 }),
        NamedKey::Alt => Modifier(if right { 57449 } else { 57443 }),
        NamedKey::Super => Modifier(if right { 57450 } else { 57444 }),
        NamedKey::AltGraph => Modifier(57453),
        _ => return None,
    })
}

/// The number of a keypad key that types (NumLock on, or an operator).
fn keypad_text(key: PhysicalKey) -> Option<u32> {
    let PhysicalKey::Code(c) = key else { return None };
    Some(match c {
        KeyCode::Numpad0 => 57399,
        KeyCode::Numpad1 => 57400,
        KeyCode::Numpad2 => 57401,
        KeyCode::Numpad3 => 57402,
        KeyCode::Numpad4 => 57403,
        KeyCode::Numpad5 => 57404,
        KeyCode::Numpad6 => 57405,
        KeyCode::Numpad7 => 57406,
        KeyCode::Numpad8 => 57407,
        KeyCode::Numpad9 => 57408,
        KeyCode::NumpadDecimal => 57409,
        KeyCode::NumpadDivide => 57410,
        KeyCode::NumpadMultiply => 57411,
        KeyCode::NumpadSubtract => 57412,
        KeyCode::NumpadAdd => 57413,
        KeyCode::NumpadEqual => 57415,
        KeyCode::NumpadComma => 57416,
        _ => return None,
    })
}

/// The char of the key at `key`'s place on a US (PC-101) layout.
fn us_key(key: PhysicalKey) -> Option<u32> {
    let PhysicalKey::Code(c) = key else { return None };
    const LETTERS: [KeyCode; 26] = [
        KeyCode::KeyA,
        KeyCode::KeyB,
        KeyCode::KeyC,
        KeyCode::KeyD,
        KeyCode::KeyE,
        KeyCode::KeyF,
        KeyCode::KeyG,
        KeyCode::KeyH,
        KeyCode::KeyI,
        KeyCode::KeyJ,
        KeyCode::KeyK,
        KeyCode::KeyL,
        KeyCode::KeyM,
        KeyCode::KeyN,
        KeyCode::KeyO,
        KeyCode::KeyP,
        KeyCode::KeyQ,
        KeyCode::KeyR,
        KeyCode::KeyS,
        KeyCode::KeyT,
        KeyCode::KeyU,
        KeyCode::KeyV,
        KeyCode::KeyW,
        KeyCode::KeyX,
        KeyCode::KeyY,
        KeyCode::KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        KeyCode::Digit0,
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ];
    if let Some(i) = LETTERS.iter().position(|&k| k == c) {
        return Some('a' as u32 + i as u32);
    }
    if let Some(i) = DIGITS.iter().position(|&k| k == c) {
        return Some('0' as u32 + i as u32);
    }
    Some(match c {
        KeyCode::Backquote => '`',
        KeyCode::Minus => '-',
        KeyCode::Equal => '=',
        KeyCode::BracketLeft => '[',
        KeyCode::BracketRight => ']',
        KeyCode::Backslash => '\\',
        KeyCode::Semicolon => ';',
        KeyCode::Quote => '\'',
        KeyCode::Comma => ',',
        KeyCode::Period => '.',
        KeyCode::Slash => '/',
        KeyCode::Space => ' ',
        _ => return None,
    } as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Code::*;

    const D: u8 = flag::DISAMBIGUATE;

    fn key(code: Code, mods: u8) -> KeyIn<'static> {
        KeyIn { code, shifted: None, base: None, mods, event: Event::Press, text: None }
    }

    /// What `k` sends under `flags`; `None` when it stays legacy.
    fn enc(k: KeyIn, flags: u8) -> Option<String> {
        let mut out = Vec::new();
        encode(&k, flags, &mut out).then(|| String::from_utf8(out).unwrap().replace('\x1b', "^["))
    }

    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn disambiguate() {
        // What Claude Code asks for (1 | 4) starts here.
        assert_eq!(enc(key(Legacy(13), m::SHIFT), D), s("^[[13;2u"));
        assert_eq!(enc(key(Legacy(13), m::CTRL), D), s("^[[13;5u"));
        assert_eq!(enc(key(Legacy(9), m::SHIFT), D), s("^[[9;2u"));
        assert_eq!(enc(key(Legacy(9), m::CTRL), D), s("^[[9;5u"));
        assert_eq!(enc(key(Legacy(127), m::CTRL), D), s("^[[127;5u"));
        assert_eq!(enc(key(U(27), 0), D), s("^[[27u"));
        assert_eq!(enc(key(U(27), m::ALT), D), s("^[[27;3u"));
        assert_eq!(enc(key(Text(97), m::CTRL), D), s("^[[97;5u"));
        assert_eq!(enc(key(Text(105), m::CTRL), D), s("^[[105;5u"), "Ctrl+I is not Tab");
        assert_eq!(enc(key(Text(97), m::ALT), D), s("^[[97;3u"));
        assert_eq!(enc(key(Text(97), m::CTRL | m::SHIFT), D), s("^[[97;6u"));
        assert_eq!(enc(key(Text(97), m::ALT | m::SHIFT), D), s("^[[97;4u"));
        assert_eq!(enc(key(Text(32), m::CTRL), D), s("^[[32;5u"));
        // Functional keys: the letter forms drop the 1 when plain.
        assert_eq!(enc(key(Letter(b'A'), 0), D), s("^[[A"));
        assert_eq!(enc(key(Letter(b'A'), m::CTRL), D), s("^[[1;5A"));
        assert_eq!(enc(key(Letter(b'H'), m::SHIFT), D), s("^[[1;2H"));
        assert_eq!(enc(key(Letter(b'P'), 0), D), s("^[[P"));
        assert_eq!(enc(key(Tilde(13), 0), D), s("^[[13~"), "F3 is not CSI R (a cursor report)");
        assert_eq!(enc(key(Tilde(15), m::SHIFT), D), s("^[[15;2~"));
        assert_eq!(enc(key(Tilde(3), 0), D), s("^[[3~"));
        assert_eq!(enc(key(U(57376), 0), D), s("^[[57376u"));
        assert_eq!(enc(key(U(57419), 0), D), s("^[[57419u"), "the keypad's Up");
        assert_eq!(enc(key(Legacy(57414), m::CTRL), D), s("^[[57414;5u"));
        // Legacy: typing, plain Enter / Tab / Backspace / keypad Enter,
        // modifier keys, and the keypad's typing keys.
        for k in [
            key(Text(97), 0),
            key(Text(97), m::SHIFT),
            key(Text(57404), 0),
            key(Legacy(13), 0),
            key(Legacy(9), 0),
            key(Legacy(127), 0),
            key(Legacy(57414), 0),
            key(Modifier(57441), m::SHIFT),
        ] {
            assert_eq!(enc(k, D), None, "{k:?}");
        }
        // Locks are left out below flag 8: NumLock is on by default.
        assert_eq!(enc(key(Letter(b'A'), m::NUM_LOCK), D), s("^[[A"));
        assert_eq!(enc(key(Text(97), m::CTRL | m::CAPS_LOCK), D), s("^[[97;5u"));
        assert_eq!(enc(key(Text(97), m::CAPS_LOCK), D), None);
        // No flags that encode anything: legacy.
        assert_eq!(enc(key(Text(97), m::CTRL), 0), None);
        assert_eq!(enc(key(Text(97), m::CTRL), flag::EVENTS | flag::ALTERNATES), None);
    }

    #[test]
    fn events() {
        let ev = |k: KeyIn<'static>, event| KeyIn { event, ..k };
        // Without flag 2: releases stay legacy, repeats are presses.
        assert_eq!(enc(ev(key(Text(97), m::CTRL), Event::Release), D), None);
        assert_eq!(enc(ev(key(Text(97), m::CTRL), Event::Repeat), D), s("^[[97;5u"));
        let f = D | flag::EVENTS;
        assert_eq!(enc(ev(key(Text(97), m::CTRL), Event::Repeat), f), s("^[[97;5:2u"));
        assert_eq!(enc(ev(key(Text(97), m::CTRL), Event::Release), f), s("^[[97;5:3u"));
        assert_eq!(enc(ev(key(Letter(b'A'), 0), Event::Release), f), s("^[[1;1:3A"));
        assert_eq!(enc(ev(key(U(27), 0), Event::Release), f), s("^[[27;1:3u"));
        // No events for text sent as text, nor for Enter / Tab / Backspace
        // below flag 8.
        assert_eq!(enc(ev(key(Text(97), 0), Event::Release), f), None);
        assert_eq!(enc(ev(key(Legacy(13), m::SHIFT), Event::Release), f), None);
        assert_eq!(enc(ev(key(Legacy(13), m::SHIFT), Event::Repeat), f), s("^[[13;2:2u"));
    }

    #[test]
    fn alternate_keys() {
        let f = D | flag::ALTERNATES;
        let k = KeyIn { shifted: Some(65), ..key(Text(97), m::CTRL | m::SHIFT) };
        assert_eq!(enc(k, f), s("^[[97:65;6u"));
        // The shifted key only with Shift held.
        assert_eq!(enc(KeyIn { mods: m::CTRL, ..k }, f), s("^[[97;5u"));
        // Ctrl+С on a Russian layout: the US key at its place.
        let k = KeyIn { base: Some(99), ..key(Text(0x441), m::CTRL) };
        assert_eq!(enc(k, f), s("^[[1089::99;5u"));
        assert_eq!(enc(KeyIn { shifted: Some(0x421), mods: m::CTRL | m::SHIFT, ..k }, f), s("^[[1089:1057:99;6u"));
        // Only on typing keys, and only with the flag.
        assert_eq!(enc(KeyIn { base: Some(99), ..key(Text(0x441), m::CTRL) }, D), s("^[[1089;5u"));
    }

    #[test]
    fn all_keys_and_text() {
        let f = flag::ALL_KEYS;
        assert_eq!(enc(key(Text(97), 0), f), s("^[[97u"));
        assert_eq!(enc(key(Text(97), m::SHIFT), f), s("^[[97;2u"));
        assert_eq!(enc(key(Legacy(13), 0), f), s("^[[13u"));
        assert_eq!(enc(key(Text(57404), 0), f), s("^[[57404u"));
        assert_eq!(enc(key(Modifier(57441), m::SHIFT), f), s("^[[57441;2u"));
        assert_eq!(enc(key(Text(97), m::CAPS_LOCK), f), s("^[[97;65u"), "locks under flag 8");
        let release = KeyIn { event: Event::Release, ..key(Modifier(57441), 0) };
        assert_eq!(enc(release, f | flag::EVENTS), s("^[[57441;1:3u"));
        assert_eq!(enc(KeyIn { event: Event::Release, ..key(Legacy(13), 0) }, f | flag::EVENTS), s("^[[13;1:3u"));
        // Flag 16: the text, on presses of typing keys.
        let f = flag::ALL_KEYS | flag::TEXT;
        assert_eq!(enc(KeyIn { text: Some("a"), ..key(Text(97), 0) }, f), s("^[[97;1;97u"));
        assert_eq!(enc(KeyIn { text: Some("A"), ..key(Text(97), m::SHIFT) }, f), s("^[[97;2;65u"));
        assert_eq!(enc(KeyIn { text: Some("é"), ..key(Text(101), 0) }, f), s("^[[101;1;233u"));
        let release = KeyIn { text: Some("a"), event: Event::Release, ..key(Text(97), 0) };
        assert_eq!(enc(release, f | flag::EVENTS), s("^[[97;1:3u"));
        // Undefined without flag 8: left out.
        assert_eq!(enc(KeyIn { text: Some("a"), ..key(Text(97), m::CTRL) }, D | flag::TEXT), s("^[[97;5u"));
    }

    #[test]
    fn us_layout_places() {
        assert_eq!(us_key(PhysicalKey::Code(KeyCode::KeyC)), Some('c' as u32));
        assert_eq!(us_key(PhysicalKey::Code(KeyCode::Digit2)), Some('2' as u32));
        assert_eq!(us_key(PhysicalKey::Code(KeyCode::Semicolon)), Some(';' as u32));
        assert_eq!(us_key(PhysicalKey::Code(KeyCode::F1)), None);
        assert_eq!(keypad_text(PhysicalKey::Code(KeyCode::Numpad5)), Some(57404));
        assert_eq!(named(NamedKey::ArrowUp, true, false), Some(U(57419)));
        assert_eq!(named(NamedKey::ArrowUp, false, false), Some(Letter(b'A')));
        assert_eq!(named(NamedKey::Enter, true, false), Some(Legacy(57414)));
        assert_eq!(named(NamedKey::Shift, false, true), Some(Modifier(57447)));
    }
}
