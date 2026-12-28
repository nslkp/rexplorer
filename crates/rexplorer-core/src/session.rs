//! Session helpers: console access for windowed programs, restart, and next sign-in launch.

use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Shell::{IShellDispatch, Shell};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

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

/// Whether the user is signing out, or Windows stopping: programs end by themselves then.
#[must_use]
pub fn is_ending() -> bool {
    // SAFETY: only reads a number.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Locks the session, as Win+L does.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses.
pub fn lock() -> Result<()> {
    // SAFETY: Takes no argument.
    unsafe { LockWorkStation() }.map_err(|err| CoreError::from_windows("LockWorkStation", &err))
}

/// Puts the PC to sleep. Returns once it wakes up.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if the PC does not support sleeping this way.
pub fn sleep() -> Result<()> {
    // SAFETY: Plain flags: sleep rather than hibernate, and keep wake events enabled.
    if unsafe { SetSuspendState(0, 0, 0) } != 0 {
        Ok(())
    } else {
        Err(CoreError::InvalidArgument("Windows refused to sleep"))
    }
}

/// Opens the Windows dialog that offers to shut down or restart.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `explorer.exe` is not there to show it.
pub fn shut_down_dialog() -> Result<()> {
    crate::desktop::with_com(|| {
        // SAFETY: COM is initialized for the duration of this closure.
        unsafe {
            CoCreateInstance::<_, IShellDispatch>(&Shell, None, CLSCTX_ALL)
                .and_then(|shell| shell.ShutdownWindows())
        }
    })
    .map_err(|err| CoreError::from_windows("ShutdownWindows", &err))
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
