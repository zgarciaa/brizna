//! TOML configuration: `%APPDATA%\<APP_NAME>\config.toml`, or
//! `<exe dir>\data\config.toml` in portable mode (see `data_path`).
//! A missing or invalid file falls back to the defaults (errors are reported
//! to the caller; they never abort startup). The app watches the directory
//! and calls `reload` when the file changes.

use serde::Deserialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Used for the config directory name.
pub const APP_NAME: &str = "brizna";

/// A file named so next to the exe (its content ignored) turns portable
/// mode on: everything brizna writes goes to `PORTABLE_DATA` beside it.
pub const PORTABLE_MARKER: &str = "portable";
/// The folder beside the exe that holds brizna's files in portable mode.
pub const PORTABLE_DATA: &str = "data";

/// Something brizna writes to disk. `data_path` gives its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFile {
    /// `config.toml`, written only when the user asks for it.
    Config,
    /// `window.toml`, the last closed window's size.
    WindowState,
    /// `history`, the commands submitted from the input editor.
    History,
    /// `shell\`, the shell integration scripts.
    ShellScripts,
}

impl DataFile {
    fn name(self) -> &'static str {
        match self {
            Self::Config => "config.toml",
            Self::WindowState => "window.toml",
            Self::History => "history",
            Self::ShellScripts => "shell",
        }
    }

    /// The variable naming its usual folder: settings roam with the user
    /// (`APPDATA`), the rest stays on the machine (`LOCALAPPDATA`).
    fn base_var(self) -> &'static str {
        match self {
            Self::Config | Self::WindowState => "APPDATA",
            Self::History | Self::ShellScripts => "LOCALAPPDATA",
        }
    }
}

/// `<exe dir>\data` when a `portable` file sits next to the exe, else
/// `None`. Looked up once: the mode never changes while brizna runs.
pub fn portable_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        dir.join(PORTABLE_MARKER).is_file().then(|| dir.join(PORTABLE_DATA))
    })
    .as_deref()
}

/// Where `f` lives: in the portable data folder when there is one, else
/// under `%APPDATA%\brizna` or `%LOCALAPPDATA%\brizna`. `None` when that
/// variable is not set.
pub fn data_path(f: DataFile) -> Option<PathBuf> {
    resolve(f, portable_dir(), |v| std::env::var_os(v))
}

fn resolve(f: DataFile, portable: Option<&Path>, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    match portable {
        Some(dir) => Some(dir.join(f.name())),
        None => env(f.base_var()).map(|d| PathBuf::from(d).join(APP_NAME).join(f.name())),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Config {
    pub theme: ThemeChoice,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub shell: ShellConfig,
    /// More shells for the command palette. Read when it opens.
    pub shells: Vec<ShellEntry>,
    pub scrollback: ScrollbackConfig,
    pub editor: EditorConfig,
    pub blocks: BlocksConfig,
    pub notices: NoticesConfig,
    pub gpu: GpuPreference,
    pub keys: Keys,
}

/// The `[keys]` table: chords to actions, as written. The app resolves
/// them over its default keymap (`crates/app/src/keymap.rs`), logging and
/// skipping the entries it cannot use; here they are only read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys(pub Vec<KeyBinding>);

/// One `"chord" = "action"` entry of `[keys]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    /// As written, e.g. `ctrl+shift+t`.
    pub chord: String,
    /// As written, e.g. `new_tab` or `none`.
    pub action: String,
    /// The entry's line in the file (1-based), for the app's messages.
    /// Holds the key's byte offset until `parse` converts it.
    pub line: usize,
}

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = Keys;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a table of \"chord\" = \"action\" strings")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut out = Vec::new();
                while let Some((chord, action)) = map.next_entry::<toml::Spanned<String>, String>()? {
                    let line = chord.span().start;
                    out.push(KeyBinding { chord: chord.into_inner(), action, line });
                }
                // The parser's table is sorted by key: back to file order.
                out.sort_by_key(|b| b.line);
                Ok(Keys(out))
            }
        }
        d.deserialize_map(Visit)
    }
}

/// Command block cards (with the shell integration's marks).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct BlocksConfig {
    /// Blank rows above and below every card: 0 or 1 (more is taken as
    /// 1).
    pub padding: usize,
}

impl Default for BlocksConfig {
    fn default() -> Self {
        Self { padding: 1 }
    }
}

/// What marks the tab of a pane out of view.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct NoticesConfig {
    /// A command that ran for this many seconds or more finishes; 0: never.
    pub after: u64,
    /// A program rings the bell (BEL).
    pub bell: bool,
}

impl Default for NoticesConfig {
    fn default() -> Self {
        Self { after: 10, bell: true }
    }
}

/// Color theme. A top-level key: `theme = "light"`.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    /// Follows the Windows app mode (Settings > Personalization > Colors).
    System,
}

/// The smallest and largest `font.size`, logical px.
pub const FONT_SIZE: (f32, f32) = (6.0, 72.0);

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// Size in logical px (multiplied by the monitor scale factor).
    pub size: f32,
    /// Line height relative to the font size.
    pub line_height: f32,
    /// Font families asked, in order, for a char Hack lacks, before the
    /// system fallback (e.g. a Nerd Font for its Private Use Area icons).
    pub fallback: Vec<String>,
    /// Emoji in color (Segoe UI Emoji); `false` draws them as monochrome
    /// masks like any other char.
    pub color_emoji: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    /// Inner padding in logical px.
    pub padding: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CursorShape {
    #[default]
    Bar,
    Block,
    Underline,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CursorConfig {
    pub shape: CursorShape,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ShellConfig {
    /// Program to launch. `None` -> `pwsh.exe`, falling back to `powershell.exe`.
    pub program: Option<String>,
    pub args: Vec<String>,
    /// Initial directory. `None` -> `%USERPROFILE%`.
    pub cwd: Option<PathBuf>,
    /// Inject brizna's shell integration (OSC 133 marks, the cwd) into
    /// pwsh, Windows PowerShell and the shells of WSL. Read at spawn: a
    /// change applies to new panes.
    pub integration: bool,
    /// Which ConPTY the shell runs in. Read at spawn: a change applies to
    /// new panes.
    pub conpty: ConptyChoice,
}

/// A `[[shells]]` entry: a shell the command palette opens a tab with. One
/// with the name of a shell brizna finds takes its place.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShellEntry {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Where its tabs start. `None` -> the focused pane's folder.
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

/// Which ConPTY a shell runs in.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ConptyChoice {
    /// Windows Terminal's when its `conpty.dll` and `OpenConsole.exe` sit
    /// next to the exe, else the inbox one.
    #[default]
    Auto,
    /// The one in Windows (its conhost).
    Inbox,
    /// Windows Terminal's; without its files, the inbox one (logged).
    Bundled,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ScrollbackConfig {
    pub lines: usize,
}

/// brizna's own line editor, docked at the bottom of a pane while its
/// shell is at a prompt (needs the shell integration's marks).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct EditorConfig {
    pub enabled: bool,
    /// The newest history entry that starts with the buffer, shown after
    /// the cursor (Right or End takes it).
    pub suggestions: bool,
    /// The buffer colored by token kind, as PSReadLine colors its line.
    pub highlight: bool,
    /// Where a shell's lines sit while they do not fill the pane.
    pub anchor: Anchor,
}

/// Where a shell's lines sit while they do not fill the pane (with the
/// shell integration's marks, on the primary screen).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    /// Just above the editor, pushed up by new lines, as a chat stacks
    /// its messages.
    #[default]
    Bottom,
    /// From the pane's top down, as a terminal does.
    Top,
}

/// Which GPU to use on hybrid (iGPU + dGPU) machines.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum GpuPreference {
    /// iGPU: less driver RAM and less battery. Default.
    #[default]
    LowPower,
    HighPerformance,
    /// Whatever Windows picks.
    System,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self { size: 17.0, line_height: 1.2, fallback: Vec::new(), color_emoji: true }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { padding: 12.0, width: 1000.0, height: 640.0 }
    }
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self { program: None, args: Vec::new(), cwd: None, integration: true, conpty: ConptyChoice::Auto }
    }
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self { enabled: true, suggestions: true, highlight: true, anchor: Anchor::Bottom }
    }
}

impl Default for ScrollbackConfig {
    fn default() -> Self {
        Self { lines: 10_000 }
    }
}

/// The file `create_default` writes: every key with its default value,
/// the optional ones commented out. It parses to `Config::default()`.
pub const DEFAULT_TOML: &str = r#"# brizna's config. Saved changes apply while brizna runs, except the
# gpu, the shell and the window size (on the next start).

# "dark", "light" or "system" (follows the Windows app mode).
theme = "dark"
# "low-power", "high-performance" or "system".
gpu = "low-power"

[font]
# Logical px, multiplied by the monitor's scale.
size = 17.0
line_height = 1.2
# Families asked, in order, for a char Hack lacks (e.g. a Nerd Font).
fallback = []
# Emoji in color; false draws them in the text color.
color_emoji = true

[window]
padding = 12.0
width = 1000.0
height = 640.0

[cursor]
# "bar", "block" or "underline".
shape = "bar"

[shell]
# program = "pwsh.exe"
args = []
# cwd = 'C:\Users\you'
# OSC 133 marks and the cwd from pwsh, Windows PowerShell and WSL shells.
integration = true
# "auto" (Windows Terminal's conpty.dll and OpenConsole.exe when both sit
# next to brizna.exe, else the one in Windows), "inbox" or "bundled".
conpty = "auto"

# More shells for "New tab: ..." in the command palette, which already has
# the ones brizna finds. The name of one of those takes its place.
# [[shells]]
# name = "Work"
# program = "wsl.exe"
# args = ["-d", "Ubuntu", "--cd", "~/work"]
# cwd = 'C:\src'

[scrollback]
lines = 10000

[editor]
# brizna's own line editor at the prompt (needs the shell integration).
enabled = true
# The newest matching history entry after the cursor; Right or End takes it.
suggestions = true
# Colors the line by token (command, parameter, string...), as PSReadLine.
highlight = true
# Where the shell's lines sit while they do not fill the pane: "bottom"
# (just above the editor, pushed up by new ones) or "top".
anchor = "bottom"

[blocks]
# Blank rows above and below every command's card: 0 or 1.
padding = 1

[notices]
# A mark on the tab, and the taskbar button flashing, when a command that ran
# for this many seconds finishes out of view; 0: never.
after = 10
# The same when a program rings the bell.
bell = true

[keys]
# "chord" = "action". A chord is ctrl, shift and alt in any order, then a
# letter, a digit or a key (tab, enter, esc, space, backspace, up, down,
# left, right, home, end, pageup, pagedown, insert, delete, f1 to f24,
# plus, minus), joined by "+". An entry replaces the default of its chord;
# "none" removes it. An action can have several chords. Ctrl+Alt+letter
# is AltGr on many layouts: binding one loses the character it types.
# The defaults:
# "ctrl+shift+t" = "new_tab"
# "ctrl+shift+w" = "close_pane"
# "ctrl+tab" = "next_tab"
# "ctrl+shift+tab" = "prev_tab"
# "ctrl+1" = "go_to_tab_1"
# "ctrl+2" = "go_to_tab_2"
# "ctrl+3" = "go_to_tab_3"
# "ctrl+4" = "go_to_tab_4"
# "ctrl+5" = "go_to_tab_5"
# "ctrl+6" = "go_to_tab_6"
# "ctrl+7" = "go_to_tab_7"
# "ctrl+8" = "go_to_tab_8"
# "ctrl+9" = "last_tab"
# "ctrl+shift+d" = "split_right"
# "ctrl+shift+e" = "split_down"
# "ctrl+alt+left" = "focus_pane_left"
# "ctrl+alt+right" = "focus_pane_right"
# "ctrl+alt+up" = "focus_pane_up"
# "ctrl+alt+down" = "focus_pane_down"
# "ctrl+shift+z" = "toggle_maximize_pane"
# "ctrl+plus" = "larger_text"
# "ctrl+minus" = "smaller_text"
# "ctrl+0" = "reset_text_size"
# "ctrl+shift+n" = "new_window"
# "ctrl+shift+up" = "prev_prompt"
# "ctrl+shift+down" = "next_prompt"
# "ctrl+shift+f" = "search"
# "ctrl+shift+space" = "quick_select"
# "ctrl+shift+p" = "palette"
# "ctrl+shift+c" = "copy"
# "ctrl+c" = "copy"
# "ctrl+v" = "paste"
# "ctrl+shift+v" = "paste"
# Copy with nothing selected leaves a chord without shift to the shell
# (ctrl+c is ^C then).
"#;

pub fn config_path() -> Option<PathBuf> {
    data_path(DataFile::Config)
}

/// The config file's path, written with `DEFAULT_TOML` (and its folder
/// created) when it does not exist yet. An existing file is never touched.
pub fn create_default() -> Result<PathBuf, String> {
    let path = config_path().ok_or("APPDATA is not set")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path);
    match file {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(DEFAULT_TOML.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    Ok(path)
}

/// Loads the config. Returns the effective config and, if something went wrong, the error.
pub fn load() -> (Config, Option<String>) {
    match reload() {
        Ok(cfg) => (cfg, None),
        Err(e) => (Config::default(), Some(e)),
    }
}

/// Reads the config again. A missing file (or no `APPDATA`) gives the
/// defaults; an unreadable or invalid one is an error, so a hot reload can
/// keep the previous config.
pub fn reload() -> Result<Config, String> {
    let Some(path) = config_path() else {
        return Ok(Config::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The last closed window's size, kept between runs in
/// `%APPDATA%\<APP_NAME>\window.toml` or the portable data folder (written
/// by brizna, not part of the config): new windows open with it instead of
/// `[window]`'s size.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WindowState {
    /// Inner size in logical px when not maximized.
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// Sizes outside it are not a window someone left: the file is ignored.
const WINDOW_STATE_RANGE: std::ops::RangeInclusive<f32> = 100.0..=20000.0;

pub fn window_state_path() -> Option<PathBuf> {
    data_path(DataFile::WindowState)
}

/// The saved window state; `None` when there is none or it is invalid.
pub fn load_window_state() -> Option<WindowState> {
    parse_window_state(&std::fs::read_to_string(window_state_path()?).ok()?)
}

pub fn parse_window_state(text: &str) -> Option<WindowState> {
    let s: WindowState = toml::from_str(text).ok()?;
    (WINDOW_STATE_RANGE.contains(&s.width) && WINDOW_STATE_RANGE.contains(&s.height)).then_some(s)
}

/// `s` as the file's text (`toml` is built without its serializer).
pub fn window_state_text(s: WindowState) -> String {
    format!(
        "# Written by {APP_NAME} when a window closes: the size new windows open\n\
         # with. Delete this file to use config.toml's [window] size again.\n\
         width = {:.1}\nheight = {:.1}\nmaximized = {}\n",
        s.width, s.height, s.maximized
    )
}

/// Writes `s` to `window_state_path()`, creating its folder.
pub fn save_window_state(s: WindowState) -> Result<(), String> {
    let path = window_state_path().ok_or("APPDATA is not set")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, window_state_text(s)).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn parse(text: &str) -> Result<Config, String> {
    let mut cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    for b in &mut cfg.keys.0 {
        b.line = text.get(..b.line).map_or(0, |t| t.matches('\n').count() + 1);
    }
    cfg.font.size = cfg.font.size.clamp(FONT_SIZE.0, FONT_SIZE.1);
    cfg.font.line_height = cfg.font.line_height.clamp(1.0, 2.5);
    cfg.window.padding = cfg.window.padding.clamp(0.0, 64.0);
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_paths() {
        let env = |v: &str| match v {
            "APPDATA" => Some(OsString::from(r"C:\Users\u\AppData\Roaming")),
            "LOCALAPPDATA" => Some(OsString::from(r"C:\Users\u\AppData\Local")),
            _ => None,
        };
        let usual = |f| resolve(f, None, env).unwrap();
        assert_eq!(usual(DataFile::Config), Path::new(r"C:\Users\u\AppData\Roaming\brizna\config.toml"));
        assert_eq!(usual(DataFile::WindowState), Path::new(r"C:\Users\u\AppData\Roaming\brizna\window.toml"));
        assert_eq!(usual(DataFile::History), Path::new(r"C:\Users\u\AppData\Local\brizna\history"));
        assert_eq!(usual(DataFile::ShellScripts), Path::new(r"C:\Users\u\AppData\Local\brizna\shell"));
        assert_eq!(resolve(DataFile::Config, None, |_| None), None);

        // Portable: all four beside the exe, whatever the environment.
        let data = Path::new(r"D:\tools\brizna\data");
        for (f, name) in [
            (DataFile::Config, "config.toml"),
            (DataFile::WindowState, "window.toml"),
            (DataFile::History, "history"),
            (DataFile::ShellScripts, "shell"),
        ] {
            assert_eq!(resolve(f, Some(data), env), Some(data.join(name)));
            assert_eq!(resolve(f, Some(data), |_| None), Some(data.join(name)));
        }
    }

    /// The uninstaller deletes the data by name (`shell` file by file: the
    /// test in `crates/app/src/shell.rs`).
    #[test]
    fn the_uninstaller_knows_every_file() {
        // A new variant does not compile here until it has its place.
        let next = |f: &DataFile| match f {
            DataFile::Config => Some(DataFile::WindowState),
            DataFile::WindowState => Some(DataFile::History),
            DataFile::History => Some(DataFile::ShellScripts),
            DataFile::ShellScripts => None,
        };
        let ours: Vec<String> = std::iter::successors(Some(DataFile::Config), next)
            .filter(|f| *f != DataFile::ShellScripts)
            .map(|f| format!("DeleteDataFile('{}', '{}');", f.base_var(), f.name()))
            .collect();
        let theirs: Vec<&str> = include_str!("../../../installer/brizna.iss")
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("DeleteDataFile(") && !l.contains(r"'shell\"))
            .collect();
        assert_eq!(theirs, ours);
    }

    #[test]
    fn not_portable_without_the_marker() {
        // The test binary has no `portable` file beside it.
        assert_eq!(portable_dir(), None);
    }

    #[test]
    fn window_state_round_trip() {
        let s = WindowState { width: 1234.4, height: 777.0, maximized: true };
        let back = parse_window_state(&window_state_text(s)).unwrap();
        assert_eq!((back.width.round(), back.height, back.maximized), (1234.0, 777.0, true));
        // Older or hand-written files: maximized is optional.
        assert_eq!(parse_window_state("width = 900.0\nheight = 500.0\n").map(|s| s.maximized), Some(false));
        // Not a size a window had, not the format, or not a file at all.
        assert_eq!(parse_window_state("width = 0.0\nheight = 500.0\n"), None);
        assert_eq!(parse_window_state("width = 900.0\nheight = nan\n"), None);
        assert_eq!(parse_window_state("width = 900.0\n"), None);
        assert_eq!(parse_window_state("width = 900.0\nheight = 500.0\ncols = 3\n"), None);
        assert_eq!(parse_window_state("\u{0}garbage"), None);
    }

    #[test]
    fn empty_is_default() {
        let c = parse("").unwrap();
        assert_eq!(c.font.size, 17.0);
        assert_eq!(c.cursor.shape, CursorShape::Bar);
        assert_eq!(c.gpu, GpuPreference::LowPower);
        assert_eq!(c.theme, ThemeChoice::Dark);
    }

    #[test]
    fn theme() {
        assert_eq!(parse("theme = \"light\"\n").unwrap().theme, ThemeChoice::Light);
        assert_eq!(parse("theme = \"system\"\n[font]\nsize = 14\n").unwrap().theme, ThemeChoice::System);
        assert_eq!(parse("theme = \"dark\"\n").unwrap().theme, ThemeChoice::Dark);
        assert!(parse("theme = \"solarized\"\n").is_err());
    }

    #[test]
    fn partial() {
        let c = parse("[font]\nsize = 14\n[shell]\nprogram = \"wsl.exe\"\nargs = [\"-d\", \"Ubuntu\"]\n").unwrap();
        assert_eq!(c.font.size, 14.0);
        assert_eq!(c.font.line_height, 1.2);
        assert_eq!(c.shell.program.as_deref(), Some("wsl.exe"));
        assert_eq!(c.shell.args, ["-d", "Ubuntu"]);
    }

    #[test]
    fn font_fallback() {
        assert!(parse("").unwrap().font.fallback.is_empty());
        let c = parse("[font]\nfallback = [\"Symbols Nerd Font Mono\", \"Segoe UI Symbol\"]\n").unwrap();
        assert_eq!(c.font.fallback, ["Symbols Nerd Font Mono", "Segoe UI Symbol"]);
        assert_eq!(c.font.size, 17.0);
        assert!(parse("[font]\nfallback = []\n").unwrap().font.fallback.is_empty());
        assert!(parse("[font]\nfallback = \"Symbols Nerd Font Mono\"\n").is_err());
        assert!(parse("[font]\nfallback = [1, 2]\n").is_err());
    }

    #[test]
    fn font_color_emoji() {
        assert!(parse("").unwrap().font.color_emoji);
        assert!(!parse("[font]\ncolor_emoji = false\n").unwrap().font.color_emoji);
        assert!(parse("[font]\ncolor_emoji = \"no\"\n").is_err());
    }

    #[test]
    fn integration_and_editor() {
        let c = parse("").unwrap();
        assert!(c.shell.integration && c.editor.enabled);
        let c = parse("[shell]\nintegration = false\n[editor]\nenabled = false\n").unwrap();
        assert!(!c.shell.integration && !c.editor.enabled);
        assert!(parse("[editor]\nenable = true\n").is_err());
        // Suggestions and highlighting: on by default, each on its own.
        let c = parse("").unwrap();
        assert!(c.editor.suggestions && c.editor.highlight);
        let c = parse("[editor]\nsuggestions = false\n").unwrap();
        assert!(c.editor.enabled && !c.editor.suggestions && c.editor.highlight);
        let c = parse("[editor]\nhighlight = false\n").unwrap();
        assert!(c.editor.enabled && c.editor.suggestions && !c.editor.highlight);
        // The view: anchored at the bottom by default.
        assert_eq!(parse("").unwrap().editor.anchor, Anchor::Bottom);
        assert_eq!(parse("[editor]\nanchor = \"top\"\n").unwrap().editor.anchor, Anchor::Top);
        assert!(parse("[editor]\nanchor = \"middle\"\n").is_err());
        // Block padding: one row by default.
        assert_eq!(parse("").unwrap().blocks.padding, 1);
        assert_eq!(parse("[blocks]\npadding = 0\n").unwrap().blocks.padding, 0);
        assert!(parse("[blocks]\npadding = -1\n").is_err());
    }

    #[test]
    fn notices() {
        assert_eq!(parse("").unwrap().notices, NoticesConfig { after: 10, bell: true });
        let n = |t: &str| parse(&format!("[notices]\n{t}\n")).map(|c| c.notices);
        assert_eq!(n("after = 0"), Ok(NoticesConfig { after: 0, bell: true }));
        assert_eq!(n("after = 60\nbell = false"), Ok(NoticesConfig { after: 60, bell: false }));
        assert!(n("after = -1").is_err() && n("bell = 1").is_err() && n("sound = true").is_err());
    }

    #[test]
    fn conpty() {
        assert_eq!(parse("").unwrap().shell.conpty, ConptyChoice::Auto);
        assert_eq!(parse("[shell]\nconpty = \"inbox\"\n").unwrap().shell.conpty, ConptyChoice::Inbox);
        assert_eq!(parse("[shell]\nconpty = \"bundled\"\n").unwrap().shell.conpty, ConptyChoice::Bundled);
        assert_eq!(parse("[shell]\nconpty = \"auto\"\n").unwrap().shell.conpty, ConptyChoice::Auto);
        assert!(parse("[shell]\nconpty = \"openconsole\"\n").is_err());
    }

    #[test]
    fn the_default_file_is_the_defaults() {
        assert_eq!(parse(DEFAULT_TOML).unwrap(), Config::default());
        // Uncommenting the optional keys gives a valid file too.
        let open = ["[[shells]]", "name =", "program =", "args =", "cwd ="]
            .iter()
            .fold(DEFAULT_TOML.to_string(), |t, key| t.replace(&format!("\n# {key}"), &format!("\n{key}")));
        let c = parse(&open).unwrap();
        assert_eq!(c.shell.program.as_deref(), Some("pwsh.exe"));
        assert!(c.shell.cwd.is_some());
        assert_eq!((c.shells.len(), c.shells[0].name.as_str()), (1, "Work"));
    }

    #[test]
    fn shells() {
        assert!(parse("").unwrap().shells.is_empty());
        let c = parse(
            "[[shells]]\nname = \"Work\"\nprogram = \"wsl.exe\"\nargs = [\"-d\", \"Ubuntu\"]\ncwd = 'C:\\src'\n\
             [[shells]]\nname = \"Nu\"\nprogram = \"nu.exe\"\n",
        )
        .unwrap();
        let entry = |name: &str, program: &str, args: &[&str], cwd: Option<&str>| ShellEntry {
            name: name.into(),
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: cwd.map(PathBuf::from),
        };
        let want = [entry("Work", "wsl.exe", &["-d", "Ubuntu"], Some(r"C:\src")), entry("Nu", "nu.exe", &[], None)];
        assert_eq!(c.shells, want);
        // Both are needed, and only these keys.
        assert!(parse("[[shells]]\nname = \"Work\"\n").is_err());
        assert!(parse("[[shells]]\nprogram = \"nu.exe\"\n").is_err());
        assert!(parse("[[shells]]\nname = \"a\"\nprogram = \"b\"\nconpty = \"inbox\"\n").is_err());
        assert!(parse("[shells]\nname = \"a\"\nprogram = \"b\"\n").is_err());
    }

    #[test]
    fn keys() {
        assert!(parse("").unwrap().keys.0.is_empty());
        assert!(parse("[keys]\n").unwrap().keys.0.is_empty());
        // File order and lines, whatever the keys sort to.
        let text = "theme = \"dark\"\n\n[keys]\n\"ctrl+t\" = \"new_tab\"\n# c\n\"alt+enter\" = \"split_right\"\n\
                    \"Ctrl+Shift+W\" = \"none\"\n";
        let k = parse(text).unwrap().keys.0;
        let got: Vec<_> = k.iter().map(|b| (b.chord.as_str(), b.action.as_str(), b.line)).collect();
        assert_eq!(got, [("ctrl+t", "new_tab", 4), ("alt+enter", "split_right", 6), ("Ctrl+Shift+W", "none", 7)]);
        // Names are the app's to check; only the shape is the config's.
        assert_eq!(parse("[keys]\n\"nope\" = \"nothing\"\n").unwrap().keys.0.len(), 1);
        assert!(parse("[keys]\n\"ctrl+t\" = 1\n").is_err());
        assert!(parse("[keys]\n\"ctrl+t\" = [\"new_tab\"]\n").is_err());
        assert!(parse("keys = \"ctrl+t\"\n").is_err());
        // An inline table reads the same.
        let k = parse("keys = { \"ctrl+t\" = \"new_tab\" }\n").unwrap().keys.0;
        assert_eq!((k[0].chord.as_str(), k[0].line), ("ctrl+t", 1));
    }

    #[test]
    fn unknown_key_is_error() {
        assert!(parse("[font]\nsise = 14\n").is_err());
    }
}
