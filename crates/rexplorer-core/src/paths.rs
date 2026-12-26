//! Standard Rexplorer filesystem locations (config, logs, and system backups).

use std::path::PathBuf;

use crate::error::{CoreError, Result};

const APP_DIR_NAME: &str = "Rexplorer";

/// Returns `%APPDATA%\Rexplorer` (roaming configuration root).
///
/// # Errors
/// Returns [`CoreError::MissingDirectory`] if the OS config directory cannot be resolved.
pub fn config_dir() -> Result<PathBuf> {
    let base = dirs::config_dir().ok_or(CoreError::MissingDirectory("config_dir"))?;
    Ok(base.join(APP_DIR_NAME))
}

/// Returns `%LOCALAPPDATA%\Rexplorer` (local runtime data root).
///
/// # Errors
/// Returns [`CoreError::MissingDirectory`] if the OS local data directory cannot be resolved.
pub fn data_dir() -> Result<PathBuf> {
    let base = dirs::data_local_dir().ok_or(CoreError::MissingDirectory("data_local_dir"))?;
    Ok(base.join(APP_DIR_NAME))
}

/// Returns `%LOCALAPPDATA%\Rexplorer\logs`.
///
/// # Errors
/// Returns [`CoreError::MissingDirectory`] if the OS local data directory cannot be resolved.
pub fn logs_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("logs"))
}

/// Returns `%LOCALAPPDATA%\Rexplorer\backups`.
///
/// # Errors
/// Returns [`CoreError::MissingDirectory`] if the OS local data directory cannot be resolved.
pub fn backups_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("backups"))
}

/// Returns `%LOCALAPPDATA%\Rexplorer\bin` (deployed service executable and `user-mode` DLLs).
///
/// # Errors
/// Returns [`CoreError::MissingDirectory`] if the OS local data directory cannot be resolved.
pub fn bin_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("bin"))
}
