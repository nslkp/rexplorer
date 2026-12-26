//! Windows service (`rexplorer-svc`), `user-mode` DLL cleanup, and `taskmgr.exe` IFEO helpers.
//!
//! All Service Control Manager (SCM) and Image File Execution Options (IFEO) operations stay
//! strictly confined to `rexplorer-core`, with idempotent rollback support for `--restore`.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOP_PENDING,
    SERVICE_STOPPED,
};
use windows::core::PCWSTR;

use crate::admin;
use crate::backup::RegistryTarget;
use crate::error::{CoreError, Result};
use crate::registry::{self, Hive, RegistryValue};

/// Windows SCM service name for Rexplorer's `NT AUTHORITY\SYSTEM` background service.
pub const SERVICE_NAME: &str = "rexplorer-svc";

/// Human-readable display name for the Windows service.
pub const SERVICE_DISPLAY_NAME: &str = "Rexplorer System Service";

/// Filename of the `user-mode` DLL injected into `dwm.exe`.
pub const DWM_DLL_NAME: &str = "rexplorer_dwm.dll";

/// Filename of the `user-mode` DLL injected into `LogonUI.exe`.
pub const LOGON_DLL_NAME: &str = "rexplorer_logon.dll";

/// IFEO registry subkey used to redirect `taskmgr.exe` cleanly without modifying `Taskmgr.exe`.
pub const TASKMGR_IFEO_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";

/// IFEO registry value name that redirects launches of `taskmgr.exe`.
pub const IFEO_DEBUGGER_VALUE: &str = "Debugger";

const STANDARD_RIGHTS_DELETE: u32 = 0x0001_0000;
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Observed state of a Windows service in the Service Control Manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    /// Service is not registered in SCM.
    NotInstalled,
    /// Service is registered and stopped.
    Stopped,
    /// Service is currently running.
    Running,
    /// Service is starting.
    StartPending,
    /// Service is stopping.
    StopPending,
    /// Another SCM state code.
    Other(u32),
}

/// Summary of `user-mode` DLL cleanup performed during rollback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DllCleanupReport {
    /// DLL files deleted immediately from disk.
    pub removed: Vec<PathBuf>,
    /// In-use DLL files renamed aside (`*.removed`) so `dwm.exe` / `LogonUI.exe` cannot reload them.
    pub retired: Vec<PathBuf>,
}

impl DllCleanupReport {
    /// Total number of DLL files removed or retired.
    #[must_use]
    pub const fn total_cleaned(&self) -> usize {
        self.removed.len() + self.retired.len()
    }
}

struct OwnedScHandle(SC_HANDLE);

impl Drop for OwnedScHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle was returned by `OpenSCManagerW` or `OpenServiceW`.
            let _ = unsafe { CloseServiceHandle(self.0) };
        }
    }
}

/// Returns IFEO registry targets tracked by `backup` / `restore`.
#[must_use]
pub fn tracked_registry_targets() -> Vec<RegistryTarget> {
    vec![RegistryTarget::new(
        Hive::Hklm,
        TASKMGR_IFEO_SUBKEY,
        IFEO_DEBUGGER_VALUE,
    )]
}

/// Queries the current SCM status of `service_name` (read-only, no elevation required).
///
/// # Errors
/// Returns [`CoreError::Win32`] if SCM cannot be opened or queried.
pub fn query_service_status(service_name: &str) -> Result<ServiceState> {
    // SAFETY: Connecting to the local SCM with `SC_MANAGER_CONNECT` is read-only.
    let scm = OwnedScHandle(
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(|err| CoreError::from_windows("OpenSCManagerW", &err))?,
    );

    let name_wide = to_wide_null(OsStr::new(service_name));
    // SAFETY: `scm.0` is open and `name_wide` is NUL-terminated UTF-16.
    let service =
        match unsafe { OpenServiceW(scm.0, PCWSTR(name_wide.as_ptr()), SERVICE_QUERY_STATUS) } {
            Ok(handle) => OwnedScHandle(handle),
            Err(err) if is_win32_error(&err, ERROR_SERVICE_DOES_NOT_EXIST.0) => {
                return Ok(ServiceState::NotInstalled);
            }
            Err(err) => return Err(CoreError::from_windows("OpenServiceW", &err)),
        };

    let mut status = SERVICE_STATUS::default();
    // SAFETY: `service.0` is valid and `status` is a writable `SERVICE_STATUS`.
    unsafe { QueryServiceStatus(service.0, &raw mut status) }
        .map_err(|err| CoreError::from_windows("QueryServiceStatus", &err))?;

    let state = match status.dwCurrentState {
        SERVICE_STOPPED => ServiceState::Stopped,
        SERVICE_RUNNING => ServiceState::Running,
        SERVICE_START_PENDING => ServiceState::StartPending,
        SERVICE_STOP_PENDING => ServiceState::StopPending,
        other => ServiceState::Other(other.0),
    };
    Ok(state)
}

/// Stops (if running) and unregisters a Windows service cleanly via SCM.
///
/// Returns `Ok(true)` if the service existed and was unregistered, or `Ok(false)` if it was not
/// installed. Requires administrator privileges.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, or a Win32 SCM error.
pub fn stop_and_uninstall_service(service_name: &str) -> Result<bool> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    // SAFETY: Opening the local SCM to stop and delete a registered service.
    let scm = OwnedScHandle(
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(|err| CoreError::from_windows("OpenSCManagerW", &err))?,
    );

    let name_wide = to_wide_null(OsStr::new(service_name));
    let access = SERVICE_STOP | SERVICE_QUERY_STATUS | STANDARD_RIGHTS_DELETE;

    // SAFETY: `scm.0` is valid and `name_wide` is NUL-terminated UTF-16.
    let service = match unsafe { OpenServiceW(scm.0, PCWSTR(name_wide.as_ptr()), access) } {
        Ok(handle) => OwnedScHandle(handle),
        Err(err) if is_win32_error(&err, ERROR_SERVICE_DOES_NOT_EXIST.0) => {
            return Ok(false);
        }
        Err(err) => return Err(CoreError::from_windows("OpenServiceW(uninstall)", &err)),
    };

    let mut status = SERVICE_STATUS::default();
    // SAFETY: Sends `SERVICE_CONTROL_STOP` so `rexplorer-svc` can cleanly unload its DLLs.
    match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &raw mut status) } {
        Ok(()) => {
            wait_for_service_stopped(service.0);
        }
        Err(err) if is_win32_error(&err, ERROR_SERVICE_NOT_ACTIVE.0) => {}
        Err(err) => return Err(CoreError::from_windows("ControlService(STOP)", &err)),
    }

    // SAFETY: Marks the service for deletion in SCM; takes full effect once handles close.
    unsafe { DeleteService(service.0) }
        .map_err(|err| CoreError::from_windows("DeleteService", &err))?;

    tracing::info!(
        service = service_name,
        "Stopped and unregistered Windows service"
    );
    Ok(true)
}

/// Removes or retires deployed `user-mode` DLLs (`rexplorer_dwm.dll`, `rexplorer_logon.dll`) from
/// `bin_dir` so `dwm.exe` and `LogonUI.exe` return to native Windows rendering cleanly.
///
/// If a DLL is still mapped in a running process and cannot be unlinked immediately, it is renamed
/// to `<filename>.removed` so Windows cannot reload it on process restart.
///
/// # Errors
/// Returns an I/O error if a file exists and neither deletion nor retiring succeeds.
pub fn remove_injected_dlls(bin_dir: &Path) -> Result<DllCleanupReport> {
    let mut report = DllCleanupReport::default();

    for dll_name in [DWM_DLL_NAME, LOGON_DLL_NAME] {
        // Best-effort cleanup of any previously retired copy.
        let retired_path = bin_dir.join(format!("{dll_name}.removed"));
        if retired_path.exists() {
            let _ = fs::remove_file(&retired_path);
        }

        let dll_path = bin_dir.join(dll_name);
        if !dll_path.exists() {
            continue;
        }

        match fs::remove_file(&dll_path) {
            Ok(()) => {
                tracing::info!(path = %dll_path.display(), "Removed deployed user-mode DLL");
                report.removed.push(dll_path);
            }
            Err(err) if is_file_locked(&err) => {
                fs::rename(&dll_path, &retired_path)?;
                tracing::warn!(
                    from = %dll_path.display(),
                    to = %retired_path.display(),
                    "DLL was in use; renamed aside to prevent reload"
                );
                report.retired.push(retired_path);
            }
            Err(err) => return Err(err.into()),
        }
    }

    Ok(report)
}

/// Redirects `taskmgr.exe` to `taskmgr_exe` via IFEO (`Debugger`) without modifying `Taskmgr.exe`.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, [`CoreError::InvalidArgument`] if the
/// executable path is empty, or a registry write error.
pub fn set_taskmgr_ifeo_debugger(taskmgr_exe: &Path) -> Result<()> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    let raw = taskmgr_exe.to_string_lossy();
    if raw.trim().is_empty() {
        return Err(CoreError::InvalidArgument(
            "taskmgr debugger path must not be empty",
        ));
    }

    registry::write_value(
        Hive::Hklm,
        TASKMGR_IFEO_SUBKEY,
        IFEO_DEBUGGER_VALUE,
        &RegistryValue::Sz(raw.into_owned()),
    )?;

    tracing::info!(
        path = %taskmgr_exe.display(),
        "Configured IFEO Debugger redirect for taskmgr.exe"
    );
    Ok(())
}

/// Removes the IFEO `Debugger` value for `taskmgr.exe` to restore Windows' original Task Manager.
///
/// Succeeds idempotently if the value is already absent. Requires administrator privileges.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, or a registry delete error.
pub fn clear_taskmgr_ifeo_debugger() -> Result<()> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    registry::delete_value(Hive::Hklm, TASKMGR_IFEO_SUBKEY, IFEO_DEBUGGER_VALUE)?;
    tracing::info!("Cleared IFEO Debugger value for taskmgr.exe");
    Ok(())
}

fn wait_for_service_stopped(handle: SC_HANDLE) {
    let deadline = Instant::now() + STOP_TIMEOUT;
    let mut status = SERVICE_STATUS::default();

    while Instant::now() < deadline {
        // SAFETY: `handle` is an open service handle with `SERVICE_QUERY_STATUS`.
        if unsafe { QueryServiceStatus(handle, &raw mut status) }.is_err()
            || status.dwCurrentState == SERVICE_STOPPED
        {
            break;
        }
        thread::sleep(STOP_POLL_INTERVAL);
    }
}

fn is_win32_error(err: &windows::core::Error, win32_code: u32) -> bool {
    let raw = err.code().0.cast_unsigned();
    raw == win32_code || (raw & 0xFFFF) == win32_code
}

fn is_file_locked(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn to_wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_nonexistent_service_returns_not_installed() {
        let state = query_service_status("rexplorer-nonexistent-service-test")
            .expect("SCM read-only query should succeed");
        assert_eq!(state, ServiceState::NotInstalled);
    }

    #[test]
    fn removes_deployed_dll_files_cleanly() {
        let dir =
            std::env::temp_dir().join(format!("rexplorer_dll_cleanup_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");

        let dwm = dir.join(DWM_DLL_NAME);
        let logon = dir.join(LOGON_DLL_NAME);
        fs::write(&dwm, b"dummy").expect("write dwm dll");
        fs::write(&logon, b"dummy").expect("write logon dll");

        let report = remove_injected_dlls(&dir).expect("cleanup dlls");
        assert_eq!(report.removed.len(), 2);
        assert_eq!(report.retired.len(), 0);
        assert!(!dwm.exists());
        assert!(!logon.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
