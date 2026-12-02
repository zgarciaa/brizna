//! The app's own keys (tabs, splits and windows), checked before any
//! key is encoded for the shell. A fixed table for now; configurable
//! keybindings come later (see `docs/phase-2/README.md`, *Keybindings*).
//!
//! Letters match the logical key, as the clipboard keys do, so they follow
//! the keyboard layout. Digits match the physical key, so Ctrl+1 … Ctrl+9
//! work on layouts whose digit row needs Shift (AZERTY). Ctrl+Alt matches
//! only the arrows (pane focus): AltGr layouts type characters with Ctrl+Alt,
//! and no layout types one with an arrow.

use crate::input::Mods;
use crate::panes::Toward;
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    /// Closes the focused pane, and its tab when it is the last pane.
    ClosePane,
    NextTab,
    PrevTab,
    /// Ctrl+1 … Ctrl+8: the tab at this index, if it exists.
    GoToTab(usize),
    /// Ctrl+9.
    LastTab,
    /// Esc, only while a tab is dragged.
    CancelDrag,
    /// Ctrl+Shift+D: the focused pane splits, the new one to its right.
    SplitRight,
    /// Ctrl+Shift+E: the new pane below.
    SplitDown,
    /// Ctrl+Alt+arrows.
    FocusPane(Toward),
    /// Ctrl+Shift+N: a new window with one tab.
    NewWindow,
    /// Ctrl+Shift+Up: the previous prompt at the pane's top row (not on
    /// the alternate screen: there the key goes to the app).
    PrevPrompt,
    /// Ctrl+Shift+Down: the next prompt, or the bottom.
    NextPrompt,
    /// Ctrl+Shift+F: the scrollback search bar (not on the alternate
    /// screen: there the key goes to the app).
    Search,
    /// Ctrl+Shift+P: the command palette (closes it when open).
    Palette,
}

/// The keys of `a` as the palette shows them. The `labels_round_trip` test
/// reads each label back through `action`, so they cannot drift from it.
pub fn keys(a: Action) -> Option<&'static str> {
    const TABS: [&str; 8] = ["Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8"];
    Some(match a {
        Action::NewTab => "Ctrl+Shift+T",
        Action::ClosePane => "Ctrl+Shift+W",
        Action::NextTab => "Ctrl+Tab",
        Action::PrevTab => "Ctrl+Shift+Tab",
        Action::GoToTab(i) => TABS.get(i)?,
        Action::LastTab => "Ctrl+9",
        Action::CancelDrag => "Esc",
        Action::SplitRight => "Ctrl+Shift+D",
        Action::SplitDown => "Ctrl+Shift+E",
        Action::FocusPane(Toward::Left) => "Ctrl+Alt+Left",
        Action::FocusPane(Toward::Right) => "Ctrl+Alt+Right",
        Action::FocusPane(Toward::Up) => "Ctrl+Alt+Up",
        Action::FocusPane(Toward::Down) => "Ctrl+Alt+Down",
        Action::NewWindow => "Ctrl+Shift+N",
        Action::PrevPrompt => "Ctrl+Shift+Up",
        Action::NextPrompt => "Ctrl+Shift+Down",
        Action::Search => "Ctrl+Shift+F",
        Action::Palette => "Ctrl+Shift+P",
    })
}

/// Every action, for the tests that walk the enum (`keys`, the palette's
/// table). A new variant fails to compile in `_every_variant` until it is
/// added here.
#[cfg(test)]
pub const ALL: [Action; 25] = [
    Action::NewTab,
    Action::ClosePane,
    Action::NextTab,
    Action::PrevTab,
    Action::GoToTab(0),
    Action::GoToTab(1),
    Action::GoToTab(2),
    Action::GoToTab(3),
    Action::GoToTab(4),
    Action::GoToTab(5),
    Action::GoToTab(6),
    Action::GoToTab(7),
    Action::LastTab,
    Action::CancelDrag,
    Action::SplitRight,
    Action::SplitDown,
    Action::FocusPane(Toward::Left),
    Action::FocusPane(Toward::Right),
    Action::FocusPane(Toward::Up),
    Action::FocusPane(Toward::Down),
    Action::NewWindow,
    Action::PrevPrompt,
    Action::NextPrompt,
    Action::Search,
    Action::Palette,
];

#[cfg(test)]
fn _every_variant(a: Action) {
    match a {
        Action::NewTab
        | Action::ClosePane
        | Action::NextTab
        | Action::PrevTab
        | Action::GoToTab(_)
        | Action::LastTab
        | Action::CancelDrag
        | Action::SplitRight
        | Action::SplitDown
        | Action::FocusPane(_)
        | Action::NewWindow
        | Action::PrevPrompt
        | Action::NextPrompt
        | Action::Search
        | Action::Palette => {}
    }
}

/// The action of a key press. `dragging`: a tab drag is active, so Esc
/// cancels it instead of reaching the shell.
pub fn action(logical: &Key, physical: PhysicalKey, mods: Mods, dragging: bool) -> Option<Action> {
    if dragging && *logical == Key::Named(NamedKey::Escape) {
        return Some(Action::CancelDrag);
    }
    if mods.ctrl && mods.alt && !mods.shift {
        return match logical {
            Key::Named(NamedKey::ArrowLeft) => Some(Action::FocusPane(Toward::Left)),
            Key::Named(NamedKey::ArrowRight) => Some(Action::FocusPane(Toward::Right)),
            Key::Named(NamedKey::ArrowUp) => Some(Action::FocusPane(Toward::Up)),
            Key::Named(NamedKey::ArrowDown) => Some(Action::FocusPane(Toward::Down)),
            _ => None,
        };
    }
    if !mods.ctrl || mods.alt {
        return None;
    }
    match logical {
        Key::Named(NamedKey::Tab) => return Some(if mods.shift { Action::PrevTab } else { Action::NextTab }),
        Key::Named(NamedKey::ArrowUp) if mods.shift => return Some(Action::PrevPrompt),
        Key::Named(NamedKey::ArrowDown) if mods.shift => return Some(Action::NextPrompt),
        Key::Character(s) if mods.shift => {
            if s.eq_ignore_ascii_case("t") {
                return Some(Action::NewTab);
            }
            if s.eq_ignore_ascii_case("w") {
                return Some(Action::ClosePane);
            }
            if s.eq_ignore_ascii_case("d") {
                return Some(Action::SplitRight);
            }
            if s.eq_ignore_ascii_case("e") {
                return Some(Action::SplitDown);
            }
            if s.eq_ignore_ascii_case("n") {
                return Some(Action::NewWindow);
            }
            if s.eq_ignore_ascii_case("f") {
                return Some(Action::Search);
            }
            if s.eq_ignore_ascii_case("p") {
                return Some(Action::Palette);
            }
        }
        _ => {}
    }
    if mods.shift {
        return None;
    }
    let PhysicalKey::Code(code) = physical else { return None };
    let digit = match code {
        KeyCode::Digit1 => 1,
        KeyCode::Digit2 => 2,
        KeyCode::Digit3 => 3,
        KeyCode::Digit4 => 4,
        KeyCode::Digit5 => 5,
        KeyCode::Digit6 => 6,
        KeyCode::Digit7 => 7,
        KeyCode::Digit8 => 8,
        KeyCode::Digit9 => return Some(Action::LastTab),
        _ => return None,
    };
    Some(Action::GoToTab(digit - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };
    const CTRL_SHIFT: Mods = Mods { shift: true, ctrl: true, alt: false };
    const CTRL_ALT: Mods = Mods { shift: false, ctrl: true, alt: true };

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    fn code(c: KeyCode) -> PhysicalKey {
        PhysicalKey::Code(c)
    }

    fn arrow(k: NamedKey) -> Key {
        Key::Named(k)
    }

    #[test]
    fn table() {
        let tab = Key::Named(NamedKey::Tab);
        let rows = [
            (ch("T"), code(KeyCode::KeyT), CTRL_SHIFT, Action::NewTab),
            (ch("t"), code(KeyCode::KeyT), CTRL_SHIFT, Action::NewTab),
            (ch("W"), code(KeyCode::KeyW), CTRL_SHIFT, Action::ClosePane),
            (tab.clone(), code(KeyCode::Tab), CTRL, Action::NextTab),
            (tab, code(KeyCode::Tab), CTRL_SHIFT, Action::PrevTab),
            (ch("1"), code(KeyCode::Digit1), CTRL, Action::GoToTab(0)),
            (ch("8"), code(KeyCode::Digit8), CTRL, Action::GoToTab(7)),
            (ch("9"), code(KeyCode::Digit9), CTRL, Action::LastTab),
            (ch("D"), code(KeyCode::KeyD), CTRL_SHIFT, Action::SplitRight),
            (ch("e"), code(KeyCode::KeyE), CTRL_SHIFT, Action::SplitDown),
            (ch("N"), code(KeyCode::KeyN), CTRL_SHIFT, Action::NewWindow),
            (ch("n"), code(KeyCode::KeyN), CTRL_SHIFT, Action::NewWindow),
            (ch("F"), code(KeyCode::KeyF), CTRL_SHIFT, Action::Search),
            (ch("f"), code(KeyCode::KeyF), CTRL_SHIFT, Action::Search),
            (ch("P"), code(KeyCode::KeyP), CTRL_SHIFT, Action::Palette),
            (arrow(NamedKey::ArrowLeft), code(KeyCode::ArrowLeft), CTRL_ALT, Action::FocusPane(Toward::Left)),
            (arrow(NamedKey::ArrowRight), code(KeyCode::ArrowRight), CTRL_ALT, Action::FocusPane(Toward::Right)),
            (arrow(NamedKey::ArrowUp), code(KeyCode::ArrowUp), CTRL_ALT, Action::FocusPane(Toward::Up)),
            (arrow(NamedKey::ArrowDown), code(KeyCode::ArrowDown), CTRL_ALT, Action::FocusPane(Toward::Down)),
            (arrow(NamedKey::ArrowUp), code(KeyCode::ArrowUp), CTRL_SHIFT, Action::PrevPrompt),
            (arrow(NamedKey::ArrowDown), code(KeyCode::ArrowDown), CTRL_SHIFT, Action::NextPrompt),
        ];
        for (logical, physical, mods, want) in rows {
            assert_eq!(action(&logical, physical, mods, false), Some(want), "{logical:?} {mods:?}");
        }
    }

    #[test]
    fn letters_follow_the_layout() {
        // Dvorak: the key labeled T on QWERTY types "y"; the one typing "t"
        // is physically K.
        assert_eq!(action(&ch("t"), code(KeyCode::KeyK), CTRL_SHIFT, false), Some(Action::NewTab));
        assert_eq!(action(&ch("y"), code(KeyCode::KeyT), CTRL_SHIFT, false), None);
    }

    #[test]
    fn digits_follow_the_physical_key() {
        // Spanish: the digit row types digits.
        assert_eq!(action(&ch("2"), code(KeyCode::Digit2), CTRL, false), Some(Action::GoToTab(1)));
        // AZERTY: the digit row types & é " ' ( without Shift.
        assert_eq!(action(&ch("&"), code(KeyCode::Digit1), CTRL, false), Some(Action::GoToTab(0)));
        assert_eq!(action(&ch("é"), code(KeyCode::Digit2), CTRL, false), Some(Action::GoToTab(1)));
        assert_eq!(action(&ch("ç"), code(KeyCode::Digit9), CTRL, false), Some(Action::LastTab));
        // The numpad is not the digit row.
        assert_eq!(action(&ch("1"), code(KeyCode::Numpad1), CTRL, false), None);
    }

    #[test]
    fn keys_that_must_not_match() {
        let none = [
            // Ctrl+T without Shift goes to the shell (transpose in readline).
            (ch("t"), code(KeyCode::KeyT), CTRL),
            (ch("w"), code(KeyCode::KeyW), CTRL),
            // Ctrl+Alt is AltGr: Spanish AltGr+2 types @, AZERTY AltGr+3 #.
            (ch("@"), code(KeyCode::Digit2), CTRL_ALT),
            (ch("#"), code(KeyCode::Digit3), CTRL_ALT),
            (ch("T"), code(KeyCode::KeyT), Mods { shift: true, ctrl: true, alt: true }),
            (Key::Named(NamedKey::Tab), code(KeyCode::Tab), CTRL_ALT),
            // Without Ctrl.
            (ch("T"), code(KeyCode::KeyT), Mods { shift: true, ctrl: false, alt: false }),
            (ch("1"), code(KeyCode::Digit1), Mods::default()),
            (Key::Named(NamedKey::Tab), code(KeyCode::Tab), Mods::default()),
            // Ctrl+Shift+digits stay with the shell.
            (ch("!"), code(KeyCode::Digit1), CTRL_SHIFT),
            // Other Ctrl+Shift letters (the clipboard keys are elsewhere).
            (ch("C"), code(KeyCode::KeyC), CTRL_SHIFT),
            // Ctrl+N is the next history line in readline.
            (ch("n"), code(KeyCode::KeyN), CTRL),
            // Ctrl+D is EOF, Ctrl+E end of line.
            (ch("d"), code(KeyCode::KeyD), CTRL),
            (ch("e"), code(KeyCode::KeyE), CTRL),
            // Ctrl+Alt+letters (AltGr+E is € on Spanish and German layouts).
            (ch("€"), code(KeyCode::KeyE), CTRL_ALT),
            (ch("e"), code(KeyCode::KeyE), CTRL_ALT),
            // Arrows with other modifiers stay with the shell (word moves).
            (arrow(NamedKey::ArrowLeft), code(KeyCode::ArrowLeft), CTRL),
            (arrow(NamedKey::ArrowLeft), code(KeyCode::ArrowLeft), Mods { shift: true, ctrl: true, alt: true }),
            (arrow(NamedKey::ArrowUp), code(KeyCode::ArrowUp), Mods { shift: false, ctrl: false, alt: true }),
            // Shift+Up selects in the editor; Ctrl+Up is a word move or history.
            (arrow(NamedKey::ArrowUp), code(KeyCode::ArrowUp), Mods { shift: true, ctrl: false, alt: false }),
            (arrow(NamedKey::ArrowUp), code(KeyCode::ArrowUp), CTRL),
        ];
        for (logical, physical, mods) in none {
            assert_eq!(action(&logical, physical, mods, false), None, "{logical:?} {mods:?}");
        }
    }

    /// A label from `keys` as a key press: its modifiers and its key.
    fn press(label: &str) -> (Key, PhysicalKey, Mods) {
        let mut mods = Mods::default();
        let mut parts = label.split('+').peekable();
        let mut last = "";
        while let Some(p) = parts.next() {
            if parts.peek().is_none() {
                last = p;
                break;
            }
            match p {
                "Ctrl" => mods.ctrl = true,
                "Shift" => mods.shift = true,
                "Alt" => mods.alt = true,
                other => panic!("unknown modifier {other} in {label}"),
            }
        }
        let named = |k, c| (Key::Named(k), code(c));
        let (key, physical) = match last {
            "Tab" => named(NamedKey::Tab, KeyCode::Tab),
            "Esc" => named(NamedKey::Escape, KeyCode::Escape),
            "Left" => named(NamedKey::ArrowLeft, KeyCode::ArrowLeft),
            "Right" => named(NamedKey::ArrowRight, KeyCode::ArrowRight),
            "Up" => named(NamedKey::ArrowUp, KeyCode::ArrowUp),
            "Down" => named(NamedKey::ArrowDown, KeyCode::ArrowDown),
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                let codes = [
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
                (ch(d), code(codes[(d.as_bytes()[0] - b'0') as usize]))
            }
            l if l.len() == 1 && l.as_bytes()[0].is_ascii_uppercase() => {
                // The physical key does not matter for letters.
                (ch(&l.to_ascii_lowercase()), code(KeyCode::KeyA))
            }
            other => panic!("unknown key {other} in {label}"),
        };
        (key, physical, mods)
    }

    #[test]
    fn labels_round_trip() {
        for a in ALL {
            let label = keys(a).unwrap_or_else(|| panic!("{a:?} has no keys"));
            let (key, physical, mods) = press(label);
            let dragging = a == Action::CancelDrag;
            assert_eq!(action(&key, physical, mods, dragging), Some(a), "{label}");
        }
        assert_eq!(keys(Action::GoToTab(8)), None);
    }

    #[test]
    fn esc_only_while_dragging() {
        let esc = Key::Named(NamedKey::Escape);
        let k = code(KeyCode::Escape);
        assert_eq!(action(&esc, k, Mods::default(), true), Some(Action::CancelDrag));
        // With modifiers too: any Esc ends the drag.
        assert_eq!(action(&esc, k, CTRL_SHIFT, true), Some(Action::CancelDrag));
        // Without a drag it goes to the shell.
        assert_eq!(action(&esc, k, Mods::default(), false), None);
        assert_eq!(action(&esc, k, CTRL, false), None);
        // The other keys still match while dragging.
        assert_eq!(action(&ch("T"), code(KeyCode::KeyT), CTRL_SHIFT, true), Some(Action::NewTab));
    }
}
