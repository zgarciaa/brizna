//! The app's own keys (tabs, splits, windows, the clipboard), checked
//! before any key is encoded for the shell. A default table that the
//! config's `[keys]` rebinds or unbinds, chord by chord (see
//! `docs/phase-4/m06-keybindings.md`).
//!
//! Letters match the logical key, so they follow the keyboard layout.
//! Digits match the physical key, so Ctrl+1 … Ctrl+9 work on layouts whose
//! digit row needs Shift (AZERTY). The defaults use Ctrl+Alt only with the
//! arrows (pane focus): AltGr layouts type characters with Ctrl+Alt, and no
//! layout types one with an arrow.
//!
//! The `Keymap` is built when the config loads or reloads; a key press
//! scans its few dozen chords and allocates nothing.

use crate::input::Mods;
use crate::panes::Toward;
use brizna_config::KeyBinding;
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
    /// Esc, only while a tab is dragged. A mode, not a binding: fixed.
    CancelDrag,
    /// Ctrl+Shift+D: the focused pane splits, the new one to its right.
    SplitRight,
    /// Ctrl+Shift+E: the new pane below.
    SplitDown,
    /// Ctrl+Alt+arrows.
    FocusPane(Toward),
    /// Ctrl+Shift+Z: the focused pane takes its whole tab, or gives it back.
    ToggleMaximizePane,
    /// Ctrl++ and Ctrl+-: the window's text a step larger or smaller.
    LargerText,
    SmallerText,
    /// Ctrl+0: back to the configured size.
    ResetTextSize,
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
    /// Ctrl+Shift+Space: a label on every link, path and hash of the pane.
    QuickSelect,
    /// Ctrl+Shift+P: the command palette (closes it when open).
    Palette,
    /// Ctrl+Shift+C, and Ctrl+C: the selection (the search bar's query,
    /// the grid's, the editor's) to the clipboard. With nothing selected a
    /// chord without Shift goes on to the shell, so Ctrl+C is ^C then.
    Copy,
    /// Ctrl+V, Ctrl+Shift+V: the clipboard into the search bar, the
    /// editor or the shell.
    Paste,
}

/// The config's name of each action but `CancelDrag` (`none` removes a
/// chord).
const NAMES: [(&str, Action); 31] = [
    ("new_tab", Action::NewTab),
    ("close_pane", Action::ClosePane),
    ("next_tab", Action::NextTab),
    ("prev_tab", Action::PrevTab),
    ("go_to_tab_1", Action::GoToTab(0)),
    ("go_to_tab_2", Action::GoToTab(1)),
    ("go_to_tab_3", Action::GoToTab(2)),
    ("go_to_tab_4", Action::GoToTab(3)),
    ("go_to_tab_5", Action::GoToTab(4)),
    ("go_to_tab_6", Action::GoToTab(5)),
    ("go_to_tab_7", Action::GoToTab(6)),
    ("go_to_tab_8", Action::GoToTab(7)),
    ("last_tab", Action::LastTab),
    ("split_right", Action::SplitRight),
    ("split_down", Action::SplitDown),
    ("focus_pane_left", Action::FocusPane(Toward::Left)),
    ("focus_pane_right", Action::FocusPane(Toward::Right)),
    ("focus_pane_up", Action::FocusPane(Toward::Up)),
    ("focus_pane_down", Action::FocusPane(Toward::Down)),
    ("toggle_maximize_pane", Action::ToggleMaximizePane),
    ("larger_text", Action::LargerText),
    ("smaller_text", Action::SmallerText),
    ("reset_text_size", Action::ResetTextSize),
    ("new_window", Action::NewWindow),
    ("prev_prompt", Action::PrevPrompt),
    ("next_prompt", Action::NextPrompt),
    ("search", Action::Search),
    ("quick_select", Action::QuickSelect),
    ("palette", Action::Palette),
    ("copy", Action::Copy),
    ("paste", Action::Paste),
];

/// The default bindings, in the order their labels are taken (an action's
/// first chord is the one the palette shows). `DEFAULT_TOML`'s commented
/// `[keys]` lists the same (a test checks).
const DEFAULTS: [(&str, Action); 33] = [
    ("ctrl+shift+t", Action::NewTab),
    ("ctrl+shift+w", Action::ClosePane),
    ("ctrl+tab", Action::NextTab),
    ("ctrl+shift+tab", Action::PrevTab),
    ("ctrl+1", Action::GoToTab(0)),
    ("ctrl+2", Action::GoToTab(1)),
    ("ctrl+3", Action::GoToTab(2)),
    ("ctrl+4", Action::GoToTab(3)),
    ("ctrl+5", Action::GoToTab(4)),
    ("ctrl+6", Action::GoToTab(5)),
    ("ctrl+7", Action::GoToTab(6)),
    ("ctrl+8", Action::GoToTab(7)),
    ("ctrl+9", Action::LastTab),
    ("ctrl+shift+d", Action::SplitRight),
    ("ctrl+shift+e", Action::SplitDown),
    ("ctrl+alt+left", Action::FocusPane(Toward::Left)),
    ("ctrl+alt+right", Action::FocusPane(Toward::Right)),
    ("ctrl+alt+up", Action::FocusPane(Toward::Up)),
    ("ctrl+alt+down", Action::FocusPane(Toward::Down)),
    ("ctrl+shift+z", Action::ToggleMaximizePane),
    ("ctrl+plus", Action::LargerText),
    ("ctrl+minus", Action::SmallerText),
    ("ctrl+0", Action::ResetTextSize),
    ("ctrl+shift+n", Action::NewWindow),
    ("ctrl+shift+up", Action::PrevPrompt),
    ("ctrl+shift+down", Action::NextPrompt),
    ("ctrl+shift+f", Action::Search),
    ("ctrl+shift+space", Action::QuickSelect),
    ("ctrl+shift+p", Action::Palette),
    ("ctrl+shift+c", Action::Copy),
    ("ctrl+c", Action::Copy),
    ("ctrl+v", Action::Paste),
    ("ctrl+shift+v", Action::Paste),
];

/// The named keys a chord can end with, and their labels.
const NAMED: [(&str, NamedKey, &str); 15] = [
    ("tab", NamedKey::Tab, "Tab"),
    ("enter", NamedKey::Enter, "Enter"),
    ("esc", NamedKey::Escape, "Esc"),
    ("space", NamedKey::Space, "Space"),
    ("backspace", NamedKey::Backspace, "Backspace"),
    ("up", NamedKey::ArrowUp, "Up"),
    ("down", NamedKey::ArrowDown, "Down"),
    ("left", NamedKey::ArrowLeft, "Left"),
    ("right", NamedKey::ArrowRight, "Right"),
    ("home", NamedKey::Home, "Home"),
    ("end", NamedKey::End, "End"),
    ("pageup", NamedKey::PageUp, "PageUp"),
    ("pagedown", NamedKey::PageDown, "PageDown"),
    ("insert", NamedKey::Insert, "Insert"),
    ("delete", NamedKey::Delete, "Delete"),
];

/// F1 … F24.
const FUNCTION: [NamedKey; 24] = [
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
    NamedKey::F13,
    NamedKey::F14,
    NamedKey::F15,
    NamedKey::F16,
    NamedKey::F17,
    NamedKey::F18,
    NamedKey::F19,
    NamedKey::F20,
    NamedKey::F21,
    NamedKey::F22,
    NamedKey::F23,
    NamedKey::F24,
];

/// The digit row, by digit.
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

/// The key of a chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChordKey {
    /// An ASCII letter, lowercase: the logical key.
    Letter(u8),
    /// 0 … 9: the physical key of the digit row.
    Digit(u8),
    /// A named key, logical.
    Named(NamedKey),
    /// `+` or `-` (logical, the numpad's too). Shift is not compared: some
    /// layouts need it to type them, others do not.
    Symbol(u8),
}

/// Modifiers and a key: one binding's trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    mods: Mods,
    key: ChordKey,
}

impl Chord {
    /// `ctrl+shift+t`, case-insensitive; the error says what is wrong.
    pub fn parse(s: &str) -> Result<Chord, String> {
        let mut mods = Mods::default();
        let mut parts = s.split('+').map(str::trim).peekable();
        while let Some(p) = parts.next() {
            let p = p.to_ascii_lowercase();
            if parts.peek().is_some() {
                let m = match p.as_str() {
                    "ctrl" | "control" => &mut mods.ctrl,
                    "shift" => &mut mods.shift,
                    "alt" => &mut mods.alt,
                    "" => return Err(format!("malformed chord \"{s}\" (use \"plus\" for +)")),
                    _ => return Err(format!("unknown modifier \"{p}\" in \"{s}\"")),
                };
                if *m {
                    return Err(format!("\"{p}\" twice in \"{s}\""));
                }
                *m = true;
                continue;
            }
            let b = p.as_bytes();
            let key = match p.as_str() {
                "" => return Err(format!("malformed chord \"{s}\" (use \"plus\" for +)")),
                "plus" => ChordKey::Symbol(b'+'),
                "minus" => ChordKey::Symbol(b'-'),
                _ if b.len() == 1 && b[0].is_ascii_lowercase() => ChordKey::Letter(b[0]),
                _ if b.len() == 1 && b[0].is_ascii_digit() => ChordKey::Digit(b[0] - b'0'),
                _ => match NAMED.iter().find(|n| n.0 == p) {
                    Some(n) => ChordKey::Named(n.1),
                    None => match p.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()) {
                        Some(n @ 1..=24) if !p.starts_with("f0") => ChordKey::Named(FUNCTION[n - 1]),
                        _ => return Err(format!("unknown key \"{p}\" in \"{s}\"")),
                    },
                },
            };
            if matches!(key, ChordKey::Symbol(_)) {
                mods.shift = false;
            }
            return Ok(Chord { mods, key });
        }
        unreachable!("split yields at least one part")
    }

    fn matches(&self, logical: &Key, physical: PhysicalKey, mods: Mods) -> bool {
        match self.key {
            ChordKey::Letter(c) => {
                mods == self.mods
                    && matches!(logical, Key::Character(s) if s.len() == 1 && s.as_bytes()[0].eq_ignore_ascii_case(&c))
            }
            ChordKey::Digit(d) => mods == self.mods && physical == PhysicalKey::Code(DIGITS[d as usize]),
            ChordKey::Named(n) => mods == self.mods && *logical == Key::Named(n),
            ChordKey::Symbol(c) => {
                Mods { shift: false, ..mods } == self.mods
                    && matches!(logical, Key::Character(s) if s.as_bytes() == [c])
            }
        }
    }

    /// As the palette shows it: `Ctrl+Shift+T`.
    fn label(&self) -> String {
        let mut s = String::new();
        for (on, name) in [(self.mods.ctrl, "Ctrl+"), (self.mods.alt, "Alt+"), (self.mods.shift, "Shift+")] {
            if on {
                s.push_str(name);
            }
        }
        match self.key {
            ChordKey::Letter(c) => s.push(c.to_ascii_uppercase() as char),
            ChordKey::Digit(d) => s.push((b'0' + d) as char),
            ChordKey::Named(n) => match NAMED.iter().find(|x| x.1 == n) {
                Some(x) => s.push_str(x.2),
                None => {
                    let i = FUNCTION.iter().position(|&f| f == n).unwrap_or(0);
                    s.push_str(&format!("F{}", i + 1));
                }
            },
            ChordKey::Symbol(b'+') => s.push_str("Plus"),
            ChordKey::Symbol(_) => s.push_str("Minus"),
        }
        s
    }
}

/// The effective bindings: the defaults with the config's `[keys]` over
/// them. One chord, one action.
#[derive(Clone, Debug, PartialEq)]
pub struct Keymap {
    /// The user's bindings first, in file order, then the defaults they
    /// left.
    binds: Vec<(Chord, Action)>,
    /// Each bound action's first chord, as the palette shows it.
    labels: Vec<(Action, String)>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new(&[]).0
    }
}

impl Keymap {
    /// The defaults, then each entry of `user` in order: it replaces the
    /// binding of its chord, or removes it (`none`). An entry with an
    /// unknown action or key, or a malformed chord, is skipped; the
    /// messages say which.
    pub fn new(user: &[KeyBinding]) -> (Keymap, Vec<String>) {
        let mut binds = Vec::with_capacity(DEFAULTS.len() + user.len());
        for (chord, a) in DEFAULTS {
            binds.push((Chord::parse(chord).expect("default chord"), a));
        }
        let mut errors = Vec::new();
        let mut front = 0;
        for b in user {
            // `Some(None)`: `none`, which unbinds.
            let name = b.action.trim();
            let action = match name.eq_ignore_ascii_case("none") {
                true => Some(None),
                false => NAMES.iter().find(|n| n.0.eq_ignore_ascii_case(name)).map(|n| Some(n.1)),
            };
            let chord = Chord::parse(&b.chord);
            let (chord, action) = match (chord, action) {
                (Ok(c), Some(a)) => (c, a),
                (Err(e), _) => {
                    errors.push(format!("config line {}: [keys] {e}, skipped", b.line));
                    continue;
                }
                (_, None) => {
                    errors.push(format!(
                        "config line {}: [keys] unknown action \"{}\" for \"{}\", skipped",
                        b.line, b.action, b.chord
                    ));
                    continue;
                }
            };
            if let Some(i) = binds.iter().position(|(c, _)| *c == chord) {
                binds.remove(i);
                front -= usize::from(i < front);
            }
            if let Some(action) = action {
                binds.insert(front, (chord, action));
                front += 1;
            }
        }
        binds.shrink_to_fit();
        let mut labels: Vec<(Action, String)> = Vec::new();
        for (c, a) in &binds {
            if !labels.iter().any(|(l, _)| l == a) {
                let mut s = c.label();
                s.shrink_to_fit();
                labels.push((*a, s));
            }
        }
        labels.shrink_to_fit();
        (Keymap { binds, labels }, errors)
    }

    /// The action of a key press. `dragging`: a tab drag is active, so Esc
    /// cancels it instead of reaching the shell.
    pub fn action(&self, logical: &Key, physical: PhysicalKey, mods: Mods, dragging: bool) -> Option<Action> {
        if dragging && *logical == Key::Named(NamedKey::Escape) {
            return Some(Action::CancelDrag);
        }
        self.binds.iter().find(|(c, _)| c.matches(logical, physical, mods)).map(|&(_, a)| a)
    }

    /// The keys of `a` as the palette shows them (its first chord), `None`
    /// when nothing is bound to it.
    pub fn keys(&self, a: Action) -> Option<&str> {
        if a == Action::CancelDrag {
            return Some("Esc");
        }
        self.labels.iter().find(|(l, _)| *l == a).map(|(_, s)| s.as_str())
    }

    /// What the keymap holds on the heap.
    #[cfg(test)]
    pub fn heap_bytes(&self) -> usize {
        self.binds.capacity() * size_of::<(Chord, Action)>()
            + self.labels.capacity() * size_of::<(Action, String)>()
            + self.labels.iter().map(|(_, s)| s.capacity()).sum::<usize>()
    }
}

/// Every action, for the tests that walk the enum (`keys`, the palette's
/// table). A new variant fails to compile in `_every_variant` until it is
/// added here.
#[cfg(test)]
pub const ALL: [Action; 32] = [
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
    Action::ToggleMaximizePane,
    Action::LargerText,
    Action::SmallerText,
    Action::ResetTextSize,
    Action::NewWindow,
    Action::PrevPrompt,
    Action::NextPrompt,
    Action::Search,
    Action::QuickSelect,
    Action::Palette,
    Action::Copy,
    Action::Paste,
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
        | Action::ToggleMaximizePane
        | Action::LargerText
        | Action::SmallerText
        | Action::ResetTextSize
        | Action::NewWindow
        | Action::PrevPrompt
        | Action::NextPrompt
        | Action::Search
        | Action::QuickSelect
        | Action::Palette
        | Action::Copy
        | Action::Paste => {}
    }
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

    fn action(logical: &Key, physical: PhysicalKey, mods: Mods, dragging: bool) -> Option<Action> {
        Keymap::default().action(logical, physical, mods, dragging)
    }

    fn user(entries: &[(&str, &str)]) -> (Keymap, Vec<String>) {
        let b: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(i, (c, a))| KeyBinding { chord: c.to_string(), action: a.to_string(), line: i + 10 })
            .collect();
        Keymap::new(&b)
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
            (ch("Z"), code(KeyCode::KeyZ), CTRL_SHIFT, Action::ToggleMaximizePane),
            // US: + is Shift+=; Spanish and the numpad need no Shift.
            (ch("+"), code(KeyCode::Equal), CTRL_SHIFT, Action::LargerText),
            (ch("+"), code(KeyCode::BracketRight), CTRL, Action::LargerText),
            (ch("+"), code(KeyCode::NumpadAdd), CTRL, Action::LargerText),
            (ch("-"), code(KeyCode::Minus), CTRL, Action::SmallerText),
            (ch("-"), code(KeyCode::NumpadSubtract), CTRL, Action::SmallerText),
            (ch("0"), code(KeyCode::Digit0), CTRL, Action::ResetTextSize),
            // AZERTY: the 0 key types à without Shift.
            (ch("à"), code(KeyCode::Digit0), CTRL, Action::ResetTextSize),
            (arrow(NamedKey::ArrowUp), code(KeyCode::ArrowUp), CTRL_SHIFT, Action::PrevPrompt),
            (arrow(NamedKey::ArrowDown), code(KeyCode::ArrowDown), CTRL_SHIFT, Action::NextPrompt),
            (ch("C"), code(KeyCode::KeyC), CTRL_SHIFT, Action::Copy),
            (ch("c"), code(KeyCode::KeyC), CTRL, Action::Copy),
            (ch("v"), code(KeyCode::KeyV), CTRL, Action::Paste),
            (ch("V"), code(KeyCode::KeyV), CTRL_SHIFT, Action::Paste),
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
        // A user digit too.
        let (k, _) = user(&[("alt+0", "go_to_tab_1")]);
        let alt = Mods { alt: true, ..Mods::default() };
        assert_eq!(k.action(&ch("à"), code(KeyCode::Digit0), alt, false), Some(Action::GoToTab(0)));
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
            (ch("v"), code(KeyCode::KeyV), Mods::default()),
            // Ctrl+Shift+digits stay with the shell.
            (ch("!"), code(KeyCode::Digit1), CTRL_SHIFT),
            // Ctrl+Z undoes in the editor and suspends in a shell.
            (ch("z"), code(KeyCode::KeyZ), CTRL),
            // Ctrl+N is the next history line in readline.
            (ch("n"), code(KeyCode::KeyN), CTRL),
            // Ctrl+D is EOF, Ctrl+E end of line.
            (ch("d"), code(KeyCode::KeyD), CTRL),
            (ch("e"), code(KeyCode::KeyE), CTRL),
            // Ctrl+Alt+letters (AltGr+E is € on Spanish and German layouts,
            // AltGr+C and V type on Polish).
            (ch("€"), code(KeyCode::KeyE), CTRL_ALT),
            (ch("e"), code(KeyCode::KeyE), CTRL_ALT),
            (ch("ć"), code(KeyCode::KeyC), CTRL_ALT),
            (ch("v"), code(KeyCode::KeyV), CTRL_ALT),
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
        let (key, physical) = match last {
            "Plus" => (ch("+"), code(KeyCode::NumpadAdd)),
            "Minus" => (ch("-"), code(KeyCode::Minus)),
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                (ch(d), code(DIGITS[(d.as_bytes()[0] - b'0') as usize]))
            }
            l if l.len() == 1 && l.as_bytes()[0].is_ascii_uppercase() => {
                // The physical key does not matter for letters.
                (ch(&l.to_ascii_lowercase()), code(KeyCode::KeyA))
            }
            f if f.starts_with('F') && f.len() > 1 => {
                let n: usize = f[1..].parse().unwrap_or_else(|_| panic!("unknown key {f} in {label}"));
                (Key::Named(FUNCTION[n - 1]), code(KeyCode::F1))
            }
            other => {
                let n = NAMED.iter().find(|n| n.2 == other).unwrap_or_else(|| panic!("unknown key {other} in {label}"));
                // The physical key does not matter for named keys.
                (Key::Named(n.1), code(KeyCode::KeyA))
            }
        };
        (key, physical, mods)
    }

    /// Every label of `k` read back to its action through the lookup.
    fn round_trip(k: &Keymap) {
        for a in ALL {
            let Some(label) = k.keys(a) else { continue };
            let (key, physical, mods) = press(label);
            let dragging = a == Action::CancelDrag;
            assert_eq!(k.action(&key, physical, mods, dragging), Some(a), "{label}");
        }
    }

    #[test]
    fn labels_round_trip() {
        let k = Keymap::default();
        for a in ALL {
            assert!(k.keys(a).is_some(), "{a:?} has no keys");
        }
        round_trip(&k);
        assert_eq!(k.keys(Action::GoToTab(8)), None);
        assert_eq!(k.keys(Action::NewTab), Some("Ctrl+Shift+T"));
        assert_eq!(k.keys(Action::FocusPane(Toward::Left)), Some("Ctrl+Alt+Left"));
        // User tables, every kind of key.
        let (k, errors) = user(&[
            ("F11", "new_window"),
            ("shift+f24", "search"),
            ("alt+enter", "split_right"),
            ("ctrl+plus", "next_tab"),
            ("ctrl+alt+shift+minus", "prev_tab"),
            ("ctrl+space", "palette"),
            ("shift+insert", "paste"),
            ("ctrl+insert", "copy"),
            ("alt+pageup", "prev_prompt"),
            ("ALT+PageDown", "next_prompt"),
            ("alt+home", "go_to_tab_1"),
            ("alt+end", "last_tab"),
            ("ctrl+shift+backspace", "close_pane"),
            ("ctrl+shift+delete", "split_down"),
            ("alt+esc", "go_to_tab_2"),
            ("alt+tab", "go_to_tab_3"),
            ("alt+left", "focus_pane_left"),
        ]);
        assert!(errors.is_empty(), "{errors:?}");
        round_trip(&k);
        assert_eq!(k.keys(Action::NewWindow), Some("F11"));
        assert_eq!(k.keys(Action::NextTab), Some("Ctrl+Plus"));
        assert_eq!(k.keys(Action::PrevTab), Some("Ctrl+Alt+Minus"));
        assert_eq!(k.keys(Action::Search), Some("Shift+F24"));
    }

    #[test]
    fn every_name_parses() {
        for a in ALL {
            if a == Action::CancelDrag {
                continue;
            }
            let name = NAMES.iter().find(|n| n.1 == a).unwrap_or_else(|| panic!("{a:?} has no name")).0;
            let (k, errors) = user(&[("f5", name)]);
            assert!(errors.is_empty(), "{name}: {errors:?}");
            assert_eq!(k.keys(a), Some("F5"), "{name}");
        }
        for (name, ..) in NAMED {
            assert!(Chord::parse(name).is_ok(), "{name}");
            assert!(Chord::parse(&format!("Ctrl+Shift+{}", name.to_uppercase())).is_ok(), "{name}");
        }
        for n in 1..=24 {
            assert!(Chord::parse(&format!("f{n}")).is_ok(), "f{n}");
        }
        // The palette reserves 24 bytes for a label (`palette::KEYS_LEN`).
        for name in NAMED.iter().map(|n| n.0).chain(["f24", "plus", "minus", "x"]) {
            let label = Chord::parse(&format!("ctrl+alt+shift+{name}")).unwrap().label();
            assert!(label.len() <= 24, "{label}");
        }
        for s in ["a", "z", "0", "9", "plus", "minus", " ctrl + t ", "control+t", "shift+alt+ctrl+x"] {
            assert!(Chord::parse(s).is_ok(), "{s}");
        }
        for s in [
            "",
            "+",
            "ctrl+",
            "ctrl++",
            "ctrl+shift",
            "win+t",
            "ctrl+ctrl+t",
            "f0",
            "f25",
            "f01",
            "ctrl+ab",
            "ctrl+é",
            "ctrl+,",
            "numpad1",
        ] {
            assert!(Chord::parse(s).is_err(), "{s}");
        }
        // Case and Shift on the symbols do not make another chord.
        assert_eq!(Chord::parse("CTRL+SHIFT+T"), Chord::parse("ctrl+shift+t"));
        assert_eq!(Chord::parse("ctrl+shift+plus"), Chord::parse("ctrl+plus"));
    }

    #[test]
    fn the_default_file_lists_the_defaults() {
        let open: String = brizna_config::DEFAULT_TOML
            .lines()
            // Only the chords: the line explaining the format is no entry.
            .map(|l| l.strip_prefix("# \"ctrl").map_or(l.to_string(), |r| format!("\"ctrl{r}")))
            .collect::<Vec<_>>()
            .join("\n");
        let cfg = brizna_config::parse(&open).unwrap();
        assert_eq!(cfg.keys.0.len(), DEFAULTS.len());
        let (k, errors) = Keymap::new(&cfg.keys.0);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(k, Keymap::default());
    }

    /// `docs/config.md` lists every action with its default chords, and
    /// every key name (its other sections: `brizna-config`'s tests).
    #[test]
    fn the_reference_lists_the_actions_and_keys() {
        let doc = include_str!("../../../docs/config.md").replace('\r', "");
        let doc = &doc[doc.find("\n## `[keys]`\n").unwrap()..];
        let rows = || doc.lines().filter(|l| l.starts_with("| `"));
        for (name, action) in NAMES {
            let chords: Vec<String> = DEFAULTS.iter().filter(|d| d.1 == action).map(|d| format!("`{}`", d.0)).collect();
            let row = format!("| `{name}` | {} | ", chords.join(", "));
            assert!(rows().any(|l| l.starts_with(&row)), "docs/config.md needs a row \"{row}\"");
        }
        assert_eq!(rows().count(), NAMES.len());
        for key in NAMED.iter().map(|n| n.0).chain(["plus", "minus", "f1", "f24", "ctrl", "shift", "alt"]) {
            assert!(doc.contains(&format!("`{key}`")), "docs/config.md does not name the key `{key}`");
        }
    }

    #[test]
    fn override_and_unbind() {
        let (k, errors) = user(&[
            ("ctrl+shift+w", "none"),
            ("ctrl+t", "new_tab"),
            ("ctrl+shift+d", "split_down"),
            ("alt+enter", "split_right"),
        ]);
        assert!(errors.is_empty(), "{errors:?}");
        // Unbound: the key goes on to the shell.
        assert_eq!(k.action(&ch("W"), code(KeyCode::KeyW), CTRL_SHIFT, false), None);
        assert_eq!(k.keys(Action::ClosePane), None);
        // Two chords for one action; the user's is the label.
        assert_eq!(k.action(&ch("t"), code(KeyCode::KeyT), CTRL, false), Some(Action::NewTab));
        assert_eq!(k.action(&ch("T"), code(KeyCode::KeyT), CTRL_SHIFT, false), Some(Action::NewTab));
        assert_eq!(k.keys(Action::NewTab), Some("Ctrl+T"));
        // A chord moved to another action: one chord, one action.
        assert_eq!(k.action(&ch("D"), code(KeyCode::KeyD), CTRL_SHIFT, false), Some(Action::SplitDown));
        assert_eq!(k.action(&ch("E"), code(KeyCode::KeyE), CTRL_SHIFT, false), Some(Action::SplitDown));
        assert_eq!(k.keys(Action::SplitDown), Some("Ctrl+Shift+D"));
        let enter = Key::Named(NamedKey::Enter);
        let alt = Mods { alt: true, ..Mods::default() };
        assert_eq!(k.action(&enter, code(KeyCode::Enter), alt, false), Some(Action::SplitRight));
        assert_eq!(k.keys(Action::SplitRight), Some("Alt+Enter"));
        // The rest is the defaults.
        assert_eq!(k.action(&ch("P"), code(KeyCode::KeyP), CTRL_SHIFT, false), Some(Action::Palette));
        // Later entries win: the same chord spelled two ways.
        let (k, _) = user(&[("ctrl+t", "new_tab"), ("Ctrl+T", "search"), ("ctrl+shift+f", "none")]);
        assert_eq!(k.action(&ch("t"), code(KeyCode::KeyT), CTRL, false), Some(Action::Search));
        assert_eq!(k.keys(Action::Search), Some("Ctrl+T"));
        assert_eq!(k.keys(Action::NewTab), Some("Ctrl+Shift+T"));
        // Unbinding a chord nothing has is fine; every chord of an action
        // can go.
        let (k, errors) = user(&[("f7", "none"), ("ctrl+c", "none"), ("ctrl+shift+c", "none")]);
        assert!(errors.is_empty());
        assert_eq!(k.keys(Action::Copy), None);
        assert_eq!(k.action(&ch("c"), code(KeyCode::KeyC), CTRL, false), None);
        assert_eq!(k.binds.len(), DEFAULTS.len() - 2);
    }

    #[test]
    fn errors_skip_only_their_entry() {
        let (k, errors) = user(&[
            ("ctrl+t", "new_tabs"),
            ("ctrl+shift+q", "cancel_drag"),
            ("hyper+t", "new_tab"),
            ("ctrl+shift+w", "none"),
            ("ctrl++", "next_tab"),
            ("ctrl+alt+x", "split_right"),
        ]);
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(errors[0].starts_with("config line 10:") && errors[0].contains("\"new_tabs\""), "{}", errors[0]);
        assert!(errors[1].starts_with("config line 11:") && errors[1].contains("cancel_drag"), "{}", errors[1]);
        assert!(errors[2].starts_with("config line 12:") && errors[2].contains("hyper"), "{}", errors[2]);
        assert!(errors[3].starts_with("config line 14:") && errors[3].contains("plus"), "{}", errors[3]);
        assert_eq!(k.action(&ch("t"), code(KeyCode::KeyT), CTRL, false), None);
        assert_eq!(k.keys(Action::ClosePane), None);
        // A Ctrl+Alt letter is the user's choice: AltGr+X no longer types.
        assert_eq!(k.action(&ch("x"), code(KeyCode::KeyX), CTRL_ALT, false), Some(Action::SplitRight));
    }

    #[test]
    fn symbols_ignore_shift() {
        let (k, _) = user(&[("ctrl+plus", "next_tab"), ("ctrl+minus", "prev_tab")]);
        // US: + is Shift+=; the numpad's needs no Shift.
        assert_eq!(k.action(&ch("+"), code(KeyCode::Equal), CTRL_SHIFT, false), Some(Action::NextTab));
        assert_eq!(k.action(&ch("+"), code(KeyCode::NumpadAdd), CTRL, false), Some(Action::NextTab));
        assert_eq!(k.action(&ch("-"), code(KeyCode::Minus), CTRL, false), Some(Action::PrevTab));
        assert_eq!(k.action(&ch("="), code(KeyCode::Equal), CTRL, false), None);
        assert_eq!(k.action(&ch("+"), code(KeyCode::NumpadAdd), CTRL_ALT, false), None);
    }

    #[test]
    fn small() {
        let k = Keymap::default();
        assert!(k.heap_bytes() < 4096, "{}", k.heap_bytes());
        // A user table rebinding everything, twice.
        let mut entries = Vec::new();
        for (i, (name, _)) in NAMES.iter().enumerate() {
            entries.push((format!("ctrl+alt+shift+f{}", i % 24 + 1), name.to_string()));
            entries.push((format!("alt+shift+{}", (b'a' + i as u8 % 26) as char), name.to_string()));
        }
        let b: Vec<_> = entries.into_iter().map(|(chord, action)| KeyBinding { chord, action, line: 1 }).collect();
        let (k, errors) = Keymap::new(&b);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(k.heap_bytes() < 4096, "{}", k.heap_bytes());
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
        // A user's Esc binding does not take the drag's.
        let (km, _) = user(&[("esc", "new_tab")]);
        assert_eq!(km.action(&esc, k, Mods::default(), true), Some(Action::CancelDrag));
        assert_eq!(km.action(&esc, k, Mods::default(), false), Some(Action::NewTab));
    }
}
