//! Session helpers: console access for windowed programs, restart, and next sign-in launch.

use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole};

use crate::backup::{RUN_ONCE_SUBKEY, RUN_ONCE_WELCOME_VALUE};
use crate::error::{CoreError, Result};
use crate::registry::{self, Hive, RegistryValue};

/// Connects a windowed program to the terminal it was started from, if there is one.
#[must_use]
pub fn attach_parent_console() -> bool {
    // SAFETY: No pointer is involved; failing simply means there is no console to attach to.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok()
}

/// Opens a new console window for a windowed program.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the process already has a console.
pub fn open_console() -> Result<()> {
    // SAFETY: No pointer is involved.
    unsafe { AllocConsole() }.map_err(|err| CoreError::from_windows("AllocConsole", &err))
}

/// Restarts Windows right away, letting applications ask to save their work.
///
/// # Errors
/// Returns an I/O error if `shutdown.exe` cannot be started or refuses.
pub fn restart_windows() -> Result<()> {
    let root =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let status = Command::new(root.join(r"System32\shutdown.exe"))
        .args(["/r", "/t", "0"])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(CoreError::InvalidArgument("Windows refused to restart"))
    }
}

/// Opens the Welcome screen of `setup_exe` once, at the next sign-in. Removed by a rollback.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the registry write fails.
pub fn schedule_welcome(setup_exe: &Path) -> Result<()> {
    registry::write_value(
        Hive::Hkcu,
        RUN_ONCE_SUBKEY,
        RUN_ONCE_WELCOME_VALUE,
        &RegistryValue::Sz(format!("\"{}\" --welcome", setup_exe.display())),
    )
}
