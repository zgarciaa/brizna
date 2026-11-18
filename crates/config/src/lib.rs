//! TOML configuration: `%APPDATA%\<APP_NAME>\config.toml`.
//! A missing or invalid file falls back to the defaults (errors are reported
//! to the caller; they never abort startup).
//! Hot-reload via `notify` arrives in Phase 1.

use serde::Deserialize;
use std::path::PathBuf;

/// Used for the config directory name.
pub const APP_NAME: &str = "wisp";

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub shell: ShellConfig,
    pub scrollback: ScrollbackConfig,
    pub gpu: GpuPreference,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// Size in logical px (multiplied by the monitor scale factor).
    /// 17 matches the author's current Warp setting.
    pub size: f32,
    /// Line height relative to the font size.
    pub line_height: f32,
}

#[derive(Clone, Debug, Deserialize)]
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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CursorConfig {
    pub shape: CursorShape,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShellConfig {
    /// Program to launch. `None` -> `pwsh.exe`, falling back to `powershell.exe`.
    pub program: Option<String>,
    pub args: Vec<String>,
    /// Initial directory. `None` -> `%USERPROFILE%`.
    pub cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScrollbackConfig {
    pub lines: usize,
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

impl Default for Config {
    fn default() -> Self {
        Self {
            font: FontConfig::default(),
            window: WindowConfig::default(),
            cursor: CursorConfig::default(),
            shell: ShellConfig::default(),
            scrollback: ScrollbackConfig::default(),
            gpu: GpuPreference::default(),
        }
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        Self { size: 17.0, line_height: 1.2 }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { padding: 12.0, width: 1000.0, height: 640.0 }
    }
}

impl Default for ScrollbackConfig {
    fn default() -> Self {
        Self { lines: 10_000 }
    }
}

pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(APP_NAME).join("config.toml"))
}

/// Loads the config. Returns the effective config and, if something went wrong, the error.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = config_path() else {
        return (Config::default(), None);
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => match parse(&text) {
            Ok(cfg) => (cfg, None),
            Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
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
    fn unknown_key_is_error() {
        assert!(parse("[font]\nsise = 14\n").is_err());
    }
}
