//! Standard Rexplorer filesystem locations (config, logs, and system backups).

use std::path::PathBuf;

use windows::Win32::UI::Shell::{CSIDL_PROGRAM_FILES, SHGetFolderPathW};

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

/// Returns `%ProgramFiles%\Rexplorer` (deployed executables and `user-mode` DLLs).
///
/// Only administrators can write there. That matters: these files run as `NT AUTHORITY\SYSTEM` or
/// inside `dwm.exe` / `LogonUI.exe`, so a user-writable location would let any program take over
/// the machine. The path comes from the shell rather than the environment, which a user can edit.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows cannot resolve the Program Files directory.
pub fn bin_dir() -> Result<PathBuf> {
    let mut buffer = [0u16; 260];
    // SAFETY: `buffer` is a writable `MAX_PATH` buffer, as the API requires.
    unsafe {
        SHGetFolderPathW(
            None,
            CSIDL_PROGRAM_FILES.cast_signed(),
            None,
            0,
            &mut buffer,
        )
    }
    .map_err(|err| CoreError::from_windows("SHGetFolderPathW", &err))?;
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..len])).join(APP_DIR_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binaries_live_outside_the_user_profile() {
        let bin = bin_dir().expect("resolve Program Files");
        assert!(bin.is_absolute());
        assert!(!bin.starts_with(data_dir().expect("resolve local data")));
    }
}
