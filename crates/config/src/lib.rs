//! TOML configuration: `%APPDATA%\<APP_NAME>\config.toml`.
//! A missing or invalid file falls back to the defaults (errors are reported
//! to the caller; they never abort startup). The app watches the directory
//! and calls `reload` when the file changes.

use serde::Deserialize;
use std::path::PathBuf;

/// Used for the config directory name.
pub const APP_NAME: &str = "brizna";

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Config {
    pub theme: ThemeChoice,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub shell: ShellConfig,
    pub scrollback: ScrollbackConfig,
    pub editor: EditorConfig,
    pub gpu: GpuPreference,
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
        Self { size: 17.0, line_height: 1.2, fallback: Vec::new() }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { padding: 12.0, width: 1000.0, height: 640.0 }
    }
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self { program: None, args: Vec::new(), cwd: None, integration: true }
    }
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self { enabled: true }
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

[scrollback]
lines = 10000

[editor]
# brizna's own line editor at the prompt (needs the shell integration).
enabled = true
"#;

pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(APP_NAME).join("config.toml"))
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

pub fn parse(text: &str) -> Result<Config, String> {
    let mut cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    cfg.font.size = cfg.font.size.clamp(6.0, 72.0);
    cfg.font.line_height = cfg.font.line_height.clamp(1.0, 2.5);
    cfg.window.padding = cfg.window.padding.clamp(0.0, 64.0);
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn integration_and_editor() {
        let c = parse("").unwrap();
        assert!(c.shell.integration && c.editor.enabled);
        let c = parse("[shell]\nintegration = false\n[editor]\nenabled = false\n").unwrap();
        assert!(!c.shell.integration && !c.editor.enabled);
        assert!(parse("[editor]\nenable = true\n").is_err());
    }

    #[test]
    fn the_default_file_is_the_defaults() {
        assert_eq!(parse(DEFAULT_TOML).unwrap(), Config::default());
        // Uncommenting the optional keys gives a valid file too.
        let open = DEFAULT_TOML.replace("# program", "program").replace("# cwd", "cwd");
        let c = parse(&open).unwrap();
        assert_eq!(c.shell.program.as_deref(), Some("pwsh.exe"));
        assert!(c.shell.cwd.is_some());
    }

    #[test]
    fn unknown_key_is_error() {
        assert!(parse("[font]\nsise = 14\n").is_err());
    }
}
