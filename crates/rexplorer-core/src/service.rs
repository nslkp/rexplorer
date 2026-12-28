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

use windows::Win32::Foundation::{
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
    VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_CREATE_SERVICE, SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP,
    SERVICE_ERROR_NORMAL, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
    SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows::core::PCWSTR;

use crate::admin;
use crate::backup::RegistryTarget;
use crate::error::{CoreError, Result};
use crate::ipc::Target;
use crate::registry::{self, Hive, RegistryValue};

/// Windows SCM service name for Rexplorer's `NT AUTHORITY\SYSTEM` background service.
pub const SERVICE_NAME: &str = "rexplorer-svc";

/// Human-readable display name for the Windows service.
pub const SERVICE_DISPLAY_NAME: &str = "Rexplorer System Service";

/// `HKLM` key where the service remembers the user's choices and past failures.
pub const SERVICE_STATE_SUBKEY: &str = r"SOFTWARE\Rexplorer\Service";
/// Value of this key that keeps where the functions of `udwm.dll` are.
pub const DWM_SYMBOLS_VALUE: &str = "dwm-symbols";
/// Every value of this key.
pub const SERVICE_STATE_VALUES: [&str; 4] = [
    Target::Dwm.name(),
    Target::Logon.name(),
    Target::Lock.name(),
    DWM_SYMBOLS_VALUE,
];

/// What the service remembers about a target. Anyone can read it, unlike the answers of the service.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TargetChoice {
    pub is_enabled: bool,
    /// The service gave the target back to Windows after a problem.
    pub is_blocked: bool,
}

/// Reads what the user chose for `target`, and whether it holds.
#[must_use]
pub fn target_choice(target: Target) -> TargetChoice {
    let stored = registry::read_value(Hive::Hklm, SERVICE_STATE_SUBKEY, target.name());
    let Ok(Some(RegistryValue::Sz(json))) = stored else {
        return TargetChoice::default();
    };
    parse_choice(&json)
}

fn parse_choice(json: &str) -> TargetChoice {
    let state: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    TargetChoice {
        is_enabled: state["enabled"].as_bool().unwrap_or_default(),
        is_blocked: !state["blocked"].is_null(),
    }
}

/// Filename of the `user-mode` DLL injected into `dwm.exe`.
pub const DWM_DLL_NAME: &str = "rexplorer_dwm.dll";

/// Filename of the `user-mode` DLL injected into `LogonUI.exe` and `LockApp.exe`.
pub const LOGON_DLL_NAME: &str = "rexplorer_logon.dll";

/// Filename of the deployed service executable.
pub const SERVICE_EXE_NAME: &str = "rexplorer-svc.exe";

/// Filename of the deployed Task Manager executable.
pub const TASKMGR_EXE_NAME: &str = "rexplorer-taskmgr.exe";

/// Filename of the deployed installer, kept on disk for `--welcome` and `--restore`.
pub const SETUP_EXE_NAME: &str = "rexplorer-setup.exe";

/// Desktop, that replaces `explorer.exe`.
pub const SHELL_EXE_NAME: &str = "rexplorer-shell.exe";

/// File manager.
pub const FILES_EXE_NAME: &str = "rexplorer-files.exe";

/// Settings.
pub const SETTINGS_EXE_NAME: &str = "rexplorer-settings.exe";

/// Every file the installer may deploy into [`crate::paths::bin_dir`].
pub const DEPLOYED_FILES: [&str; 8] = [
    SHELL_EXE_NAME,
    FILES_EXE_NAME,
    SETTINGS_EXE_NAME,
    DWM_DLL_NAME,
    LOGON_DLL_NAME,
    SERVICE_EXE_NAME,
    TASKMGR_EXE_NAME,
    SETUP_EXE_NAME,
];

/// IFEO registry subkey used to redirect `taskmgr.exe` cleanly without modifying `Taskmgr.exe`.
pub const TASKMGR_IFEO_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";

/// IFEO registry value name that redirects launches of `taskmgr.exe`.
pub const IFEO_DEBUGGER_VALUE: &str = "Debugger";

const STANDARD_RIGHTS_DELETE: u32 = 0x0001_0000;
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Enough for the service to take its DLLs out of the system processes.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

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

/// Summary of the deployed file cleanup performed during rollback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Files deleted immediately from disk.
    pub removed: Vec<PathBuf>,
    /// In-use files renamed aside (`*.removed`) so `dwm.exe` / `LogonUI.exe` cannot reload them.
    pub retired: Vec<PathBuf>,
}

impl CleanupReport {
    /// Total number of files removed or retired.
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

/// Registers `service_exe` as an auto-start `NT AUTHORITY\SYSTEM` service, or points an existing
/// registration at it, then starts it and waits until it runs.
///
/// Undone by [`stop_and_uninstall_service`]. Requires administrator privileges.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, [`CoreError::InvalidArgument`] if the
/// executable is missing or the service does not reach the running state, or a Win32 SCM error.
pub fn install_and_start_service(
    service_name: &str,
    display_name: &str,
    service_exe: &Path,
) -> Result<()> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }
    if !service_exe.is_file() {
        return Err(CoreError::InvalidArgument("service executable not found"));
    }

    // SAFETY: Opening the local SCM to register one service.
    let scm = OwnedScHandle(
        unsafe {
            OpenSCManagerW(
                PCWSTR::null(),
                PCWSTR::null(),
                SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE,
            )
        }
        .map_err(|err| CoreError::from_windows("OpenSCManagerW(create)", &err))?,
    );

    let name = to_wide_null(OsStr::new(service_name));
    let display = to_wide_null(OsStr::new(display_name));
    // Quoted: an unquoted path with spaces lets `C:\Program.exe` run in its place.
    let command = to_wide_null(OsStr::new(&format!("\"{}\"", service_exe.display())));
    let access = SERVICE_CHANGE_CONFIG | SERVICE_START | SERVICE_QUERY_STATUS;

    // SAFETY: `scm.0` is valid and `name` is NUL-terminated UTF-16.
    let service = match unsafe { OpenServiceW(scm.0, PCWSTR(name.as_ptr()), access) } {
        Ok(handle) => {
            let service = OwnedScHandle(handle);
            // SAFETY: All strings are NUL-terminated UTF-16; null keeps the existing setting.
            unsafe {
                ChangeServiceConfigW(
                    service.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(command.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR(display.as_ptr()),
                )
            }
            .map_err(|err| CoreError::from_windows("ChangeServiceConfigW", &err))?;
            service
        }
        Err(err) if is_win32_error(&err, ERROR_SERVICE_DOES_NOT_EXIST.0) => OwnedScHandle(
            // SAFETY: All strings are NUL-terminated UTF-16; a null account means `LocalSystem`.
            unsafe {
                CreateServiceW(
                    scm.0,
                    PCWSTR(name.as_ptr()),
                    PCWSTR(display.as_ptr()),
                    access,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(command.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                )
            }
            .map_err(|err| CoreError::from_windows("CreateServiceW", &err))?,
        ),
        Err(err) => return Err(CoreError::from_windows("OpenServiceW(install)", &err)),
    };

    // SAFETY: `service.0` was opened with `SERVICE_START`.
    match unsafe { StartServiceW(service.0, None) } {
        Ok(()) => {}
        Err(err) if is_win32_error(&err, ERROR_SERVICE_ALREADY_RUNNING.0) => {}
        Err(err) => return Err(CoreError::from_windows("StartServiceW", &err)),
    }
    if !wait_for_service_running(service.0) {
        return Err(CoreError::InvalidArgument("the service did not start"));
    }

    tracing::info!(service = service_name, "Registered and started service");
    Ok(())
}

/// Copies `files` from `source_dir` into `bin_dir`, checking that all of them exist first.
///
/// # Errors
/// Returns an I/O error if a file is missing or cannot be copied.
pub fn deploy_files(source_dir: &Path, bin_dir: &Path, files: &[&str]) -> Result<()> {
    for name in files {
        let source = source_dir.join(name);
        if !source.is_file() {
            return Err(CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} not found", source.display()),
            )));
        }
    }

    // Already running from the installed copy.
    if fs::canonicalize(source_dir).is_ok_and(|source| {
        fs::canonicalize(bin_dir).is_ok_and(|destination| destination == source)
    }) {
        return Ok(());
    }

    fs::create_dir_all(bin_dir)?;
    for name in files {
        let (source, target) = (source_dir.join(name), bin_dir.join(name));
        match fs::copy(&source, &target) {
            // The former version is running, for instance as the desktop of this session.
            Err(err) if is_file_locked(&err) && target.exists() => {
                let retired = retire(&target)?;
                if let Err(err) = fs::copy(&source, &target) {
                    // The desktop of the next sign-in must not be missing.
                    let _ = fs::remove_file(&target);
                    fs::rename(&retired, &target)?;
                    return Err(err.into());
                }
            }
            result => drop(result?),
        }
    }
    tracing::info!(path = %bin_dir.display(), ?files, "Deployed files");
    Ok(())
}

/// Removes or retires every [`DEPLOYED_FILES`] entry (injected DLLs, service, Task Manager and
/// installer) from `bin_dir` so `dwm.exe` and `LogonUI.exe` return to native Windows rendering cleanly.
///
/// If a file is still mapped in a running process and cannot be unlinked immediately, it is renamed
/// to `<filename>.removed` so Windows cannot reload it on process restart.
///
/// # Errors
/// Returns an I/O error if a file exists and neither deletion nor retiring succeeds.
pub fn remove_deployed_files(bin_dir: &Path) -> Result<CleanupReport> {
    let mut report = CleanupReport::default();

    for file_name in DEPLOYED_FILES {
        // Best-effort cleanup of any previously retired copy.
        for index in 0..RETIRED_COPIES {
            let _ = fs::remove_file(retired_path(&bin_dir.join(file_name), index));
        }

        let path = bin_dir.join(file_name);
        if !path.exists() {
            continue;
        }

        match fs::remove_file(&path) {
            Ok(()) => {
                tracing::info!(path = %path.display(), "Removed deployed file");
                report.removed.push(path);
            }
            Err(err) if is_file_locked(&err) => {
                let retired_path = retire(&path)?;
                tracing::warn!(
                    from = %path.display(),
                    to = %retired_path.display(),
                    "File was in use; renamed aside to prevent reload"
                );
                report.retired.push(retired_path);
            }
            Err(err) => return Err(err.into()),
        }
    }

    if report.retired.is_empty() {
        // Refused while it holds anything else, which is not ours to remove.
        let _ = fs::remove_dir(bin_dir);
    } else {
        // The desktop still runs from there: Windows finishes at its next start.
        for path in report.retired.iter().map(PathBuf::as_path).chain([bin_dir]) {
            if let Err(err) = remove_at_restart(path) {
                tracing::warn!(%err, path = %path.display(), "Stays after the restart");
            }
        }
    }

    Ok(report)
}

/// Asks Windows to delete a file, or an empty folder, at its next start.
fn remove_at_restart(path: &Path) -> Result<()> {
    let path = to_wide_null(path.as_os_str());
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe {
        MoveFileExW(
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    }
    .map_err(|err| CoreError::from_windows("MoveFileExW", &err))
}

/// How many running versions of a file can be waiting for their removal.
const RETIRED_COPIES: usize = 8;

fn retired_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".removed");
    if index > 0 {
        name.push(index.to_string());
    }
    name.into()
}

/// Moves a file in use out of the way and returns its new place. A running program allows that,
/// unlike a change of its content.
fn retire(path: &Path) -> Result<PathBuf> {
    let free = (0..RETIRED_COPIES)
        .map(|index| retired_path(path, index))
        .find(|place| !place.exists() || fs::remove_file(place).is_ok())
        .ok_or(CoreError::InvalidArgument("restart Windows first"))?;
    fs::rename(path, &free)?;
    Ok(free)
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

fn wait_for_service_running(handle: SC_HANDLE) -> bool {
    let deadline = Instant::now() + START_TIMEOUT;
    let mut status = SERVICE_STATUS::default();

    while Instant::now() < deadline {
        // SAFETY: `handle` is an open service handle with `SERVICE_QUERY_STATUS`.
        if unsafe { QueryServiceStatus(handle, &raw mut status) }.is_err() {
            return false;
        }
        match status.dwCurrentState {
            SERVICE_RUNNING => return true,
            SERVICE_STOPPED => return false,
            _ => thread::sleep(POLL_INTERVAL),
        }
    }
    false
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
        thread::sleep(POLL_INTERVAL);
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

/// Build and revision of a file shipped with Windows, such as `26100.1742`. They change with every
/// update.
///
/// The first half of the version is left out: Windows reports `6.2` instead of `10.0` to programs
/// that do not declare support for Windows 10.
#[must_use]
pub fn file_build(path: &Path) -> Option<String> {
    let path = to_wide_null(path.as_os_str());
    let path = PCWSTR(path.as_ptr());
    let mut info = std::ptr::null_mut();
    let mut len = 0;
    // SAFETY: `data` has the size Windows asked for, and `info` points inside it.
    let fixed = unsafe {
        let size = GetFileVersionInfoSizeW(path, None);
        let mut data = vec![0_u8; usize::try_from(size).ok().filter(|&size| size > 0)?];
        GetFileVersionInfoW(path, None, size, data.as_mut_ptr().cast()).ok()?;
        let found = VerQueryValueW(
            data.as_ptr().cast(),
            windows::core::w!("\\"),
            &raw mut info,
            &raw mut len,
        );
        if !found.as_bool() || info.is_null() {
            return None;
        }
        info.cast::<VS_FIXEDFILEINFO>().read_unaligned()
    };
    let version = fixed.dwFileVersionLS;
    Some(format!("{}.{}", version >> 16, version & 0xFFFF))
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
    fn reads_the_choice_kept_by_the_service() {
        let choice = |is_enabled, is_blocked| TargetChoice {
            is_enabled,
            is_blocked,
        };
        let running = r#"{"enabled":true,"trial":null,"blocked":null}"#;
        assert_eq!(parse_choice(running), choice(true, false));
        let blocked = r#"{"enabled":true,"blocked":{"versions":"v1","reason":"crashed"}}"#;
        assert_eq!(parse_choice(blocked), choice(true, true));
        assert_eq!(parse_choice("nonsense"), choice(false, false));
    }

    #[test]
    fn deploys_nothing_when_a_file_is_missing() {
        let dir = std::env::temp_dir().join(format!("rexplorer_deploy_{}", std::process::id()));
        let (source, bin) = (dir.join("source"), dir.join("bin"));
        fs::create_dir_all(&source).expect("create source dir");
        fs::write(source.join(SETUP_EXE_NAME), b"setup").expect("write setup");

        assert!(deploy_files(&source, &bin, &[SETUP_EXE_NAME, SERVICE_EXE_NAME]).is_err());
        assert!(!bin.exists());

        deploy_files(&source, &bin, &[SETUP_EXE_NAME]).expect("deploy setup");
        assert!(bin.join(SETUP_EXE_NAME).is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_program_is_replaced_then_removed() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("rexplorer_update_{}", std::process::id()));
        let (source, bin) = (dir.join("source"), dir.join("bin"));
        for (folder, content) in [(&source, "new"), (&bin, "old")] {
            fs::create_dir_all(folder).expect("create dir");
            fs::write(folder.join(SHELL_EXE_NAME), content).expect("write shell");
        }
        let target = bin.join(SHELL_EXE_NAME);
        // Like Windows does for a running program: it can be read, moved, but not written.
        let hold = || {
            let mut options = fs::OpenOptions::new();
            options.read(true).share_mode(1 | 4).open(&target)
        };
        let old = hold().expect("hold the old version");
        deploy_files(&source, &bin, &[SHELL_EXE_NAME]).expect("update");
        assert_eq!(fs::read(&target).expect("read"), b"new");
        let new = hold().expect("hold the new version");
        // Moved out of the way while still open, or deleted once closed.
        deploy_files(&source, &bin, &[SHELL_EXE_NAME]).expect("second update");
        assert_eq!(fs::read(&target).expect("read"), b"new");
        drop((old, new));

        remove_deployed_files(&bin).expect("cleanup");
        // Its empty folder goes with it.
        assert!(!bin.exists());
        let _ = fs::remove_dir_all(&dir);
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

        let report = remove_deployed_files(&dir).expect("cleanup dlls");
        assert_eq!(report.removed.len(), 2);
        assert_eq!(report.retired.len(), 0);
        assert!(!dwm.exists());
        assert!(!logon.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_build_of_windows_files() {
        let version = file_build(Path::new(r"C:\Windows\System32\udwm.dll")).unwrap();
        let build = version.split('.').next().unwrap();
        assert!(build.parse::<u32>().unwrap() >= 10_240, "{version}");
        assert_eq!(file_build(Path::new(r"C:\missing.dll")), None);
    }
}
