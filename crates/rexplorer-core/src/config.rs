//! Global Rexplorer configuration persisted as TOML via `serde` and `dirs`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::context_menu::ContextMenuConfig;
use crate::dwm::{BackdropType, CornerPreference};
use crate::error::Result;
use crate::i18n::Language;
use crate::paths;
use crate::window_frames::WindowFrameTheme;

const CONFIG_FILE_NAME: &str = "config.toml";

/// Color theme preference for Rexplorer surfaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Follow the Windows dark/light preference.
    #[default]
    System,
    /// Always use dark surfaces.
    Dark,
    /// Always use light surfaces.
    Light,
}

/// Liquid glass and DWM backdrop preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlassConfig {
    /// Enables native DWM backdrop blur and custom WGSL glass shaders.
    pub enabled: bool,
    /// Preferred Windows DWM backdrop material.
    pub backdrop: BackdropType,
    /// Preferred Windows 11 window corner rounding.
    pub corners: CornerPreference,
}

impl Default for GlassConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            backdrop: BackdropType::Acrylic,
            corners: CornerPreference::Round,
        }
    }
}

/// Shell layout preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    /// Height of the top menu bar in logical pixels.
    pub top_bar_height: u32,
    /// Hide the dock while a window reaches it, which leaves windows the whole height.
    pub dock_hides: bool,
    /// Display seconds in the top bar clock.
    pub show_clock_seconds: bool,
    /// Keep notifications without showing them as they arrive.
    pub do_not_disturb: bool,
    /// Applications kept in the dock, by application ID. `None` until the user changes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dock_apps: Option<Vec<String>>,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            top_bar_height: 32,
            dock_hides: false,
            show_clock_seconds: false,
            do_not_disturb: false,
            dock_apps: None,
        }
    }
}

/// File manager preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesConfig {
    /// Large icons instead of a list.
    pub icon_view: bool,
    /// Show hidden files.
    pub show_hidden: bool,
    /// Folders added to the sidebar by the user, in order.
    pub pinned: Vec<PathBuf>,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            icon_view: true,
            show_hidden: false,
            pinned: Vec::new(),
        }
    }
}

/// Persistent logging preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// Default verbosity (`trace`, `debug`, `info`, `warn`, `error`, `off`).
    pub level: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
        }
    }
}

/// Root Rexplorer configuration structure stored in `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RexplorerConfig {
    /// Interface language, or `None` to follow Windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<Language>,
    /// Visual theme mode.
    pub theme: ThemeMode,
    /// Native DWM & liquid glass settings.
    pub glass: GlassConfig,
    /// Desktop window border, corner, accent, and shadow customization.
    pub window_frames: WindowFrameTheme,
    /// Right-click context menu behavior and classic Windows fallback.
    pub context_menu: ContextMenuConfig,
    /// Desktop shell settings.
    pub shell: ShellConfig,
    /// File manager settings.
    pub files: FilesConfig,
    /// Logging verbosity settings.
    pub logging: LoggingConfig,
}

impl RexplorerConfig {
    /// Language to display: the chosen one, or else the language of Windows.
    #[must_use]
    pub fn interface_language(&self) -> Language {
        self.language.unwrap_or_else(Language::system)
    }
}

/// Returns the default configuration file path (`%APPDATA%\Rexplorer\config.toml`).
///
/// # Errors
/// Returns an error if the OS config directory cannot be resolved.
pub fn default_path() -> Result<PathBuf> {
    Ok(paths::config_dir()?.join(CONFIG_FILE_NAME))
}

/// Loads the global configuration from [`default_path`].
///
/// Returns [`RexplorerConfig::default`] if the configuration file does not exist yet.
///
/// # Errors
/// Returns an error if the file cannot be read or contains invalid TOML.
pub fn load() -> Result<RexplorerConfig> {
    let path = default_path()?;
    load_from(&path)
}

/// Loads configuration from a specific path, falling back to defaults if absent.
///
/// # Errors
/// Returns an error if the file exists but cannot be read or parsed as TOML.
pub fn load_from(path: &Path) -> Result<RexplorerConfig> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let cfg: RexplorerConfig = toml::from_str(&raw)?;
            Ok(cfg)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(RexplorerConfig::default()),
        Err(err) => Err(err.into()),
    }
}

/// Saves the global configuration atomically to [`default_path`].
///
/// # Errors
/// Returns an error if serialization or disk writes fail.
pub fn save(config: &RexplorerConfig) -> Result<PathBuf> {
    let path = default_path()?;
    save_to(config, &path)?;
    Ok(path)
}

/// Changes some settings and leaves the others as they are on disk, where another Rexplorer program
/// may have written them.
///
/// # Errors
/// Returns an error if the file cannot be read or written.
pub fn update(change: impl FnOnce(&mut RexplorerConfig)) -> Result<RexplorerConfig> {
    let mut config = load()?;
    change(&mut config);
    save(&config)?;
    Ok(config)
}

/// Saves configuration atomically to `path` using a sibling temporary file.
///
/// # Errors
/// Returns an error if parent directories cannot be created, serialization fails,
/// or the file cannot be written/renamed.
pub fn save_to(config: &RexplorerConfig, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let serialized = toml::to_string_pretty(config)?;
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, serialized)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_returns_defaults() {
        let dir =
            std::env::temp_dir().join(format!("rexplorer_cfg_missing_{}", std::process::id()));
        let missing = dir.join("does-not-exist.toml");
        let cfg = load_from(&missing).expect("missing file should yield defaults");
        assert_eq!(cfg, RexplorerConfig::default());
    }

    #[test]
    fn round_trips_config_toml() {
        let dir =
            std::env::temp_dir().join(format!("rexplorer_cfg_roundtrip_{}", std::process::id()));
        let path = dir.join("config.toml");

        let mut cfg = RexplorerConfig {
            language: Some(Language::Hindi),
            theme: ThemeMode::Dark,
            ..Default::default()
        };
        cfg.shell.dock_hides = true;
        cfg.shell.top_bar_height = 28;
        cfg.glass.backdrop = BackdropType::Mica;

        save_to(&cfg, &path).expect("save config");
        let loaded = load_from(&path).expect("load config");
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }
}
