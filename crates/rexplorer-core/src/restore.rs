//! Reversible restoration back to the default Windows shell and original registry state.

use std::path::Path;

use crate::admin;
use crate::backup::{
    DEFAULT_WINDOWS_SHELL, SystemBackup, WINLOGON_SHELL_VALUE, WINLOGON_SUBKEY,
    default_backup_path, load_backup,
};
use crate::error::{CoreError, Result};
use crate::paths;
use crate::registry::{self, Hive, RegistryValue};
use crate::service;
use crate::window_frames::{self, OfficialDwmBackend};

/// Summary returned after restoring Windows registry, service/DLLs, IFEO, DWM frames, and shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    /// Final value written to `HKLM\...\Winlogon\Shell`.
    pub restored_shell: String,
    /// Number of registry values restored to their original value.
    pub restored_entries: usize,
    /// Number of registry values deleted because they did not exist before installation.
    pub deleted_entries: usize,
    /// `true` if `rexplorer-svc` was installed and cleanly stopped/unregistered.
    pub service_uninstalled: bool,
    /// Number of deployed `user-mode` DLLs (`rexplorer_dwm.dll`, `rexplorer_logon.dll`) removed or retired.
    pub removed_dlls: usize,
    /// `true` if the `taskmgr.exe` IFEO `Debugger` redirect was restored or cleared.
    pub taskmgr_ifeo_restored: bool,
    /// Drop-shadow state restored, if applicable.
    pub restored_drop_shadows: Option<bool>,
    /// Number of currently visible windows reset to default DWM frame attributes.
    pub reset_windows: usize,
    /// `true` when no backup snapshot was found and emergency defaults (`explorer.exe`) were used.
    pub used_fallback_defaults: bool,
}

/// Restores `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell` directly to
/// `explorer.exe`.
///
/// Designed for emergency rollback and crash recovery when no backup file is available.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, or a registry write error.
pub fn restore_shell_to_explorer() -> Result<()> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    registry::write_value(
        Hive::Hklm,
        WINLOGON_SUBKEY,
        WINLOGON_SHELL_VALUE,
        &RegistryValue::Sz(DEFAULT_WINDOWS_SHELL.to_owned()),
    )?;

    tracing::info!(
        shell = DEFAULT_WINDOWS_SHELL,
        "Restored Winlogon\\Shell to default Windows Explorer"
    );
    Ok(())
}

/// Applies every entry recorded in a [`SystemBackup`] snapshot, unregisters `rexplorer-svc`,
/// removes/retires injected DLLs (`dwm.exe` / `LogonUI.exe`), restores `taskmgr.exe` IFEO, and
/// guarantees `Winlogon\Shell` is restored to a valid shell executable.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, or the first system error encountered.
pub fn restore_from_backup(backup: &SystemBackup) -> Result<RestoreReport> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    // 1. Stop and unregister `rexplorer-svc`, then remove/retire deployed DLLs so `dwm.exe`
    //    and `LogonUI.exe` return to native Windows rendering cleanly.
    let service_uninstalled = service::stop_and_uninstall_service(service::SERVICE_NAME)?;
    let removed_dlls = paths::bin_dir()
        .and_then(|dir| service::remove_injected_dlls(&dir))
        .map_or(0, |report| report.total_cleaned());

    let mut restored_entries = 0usize;
    let mut deleted_entries = 0usize;
    let mut had_ifeo_entry = false;

    for entry in &backup.entries {
        if entry.hive == Hive::Hklm
            && entry
                .subkey
                .eq_ignore_ascii_case(service::TASKMGR_IFEO_SUBKEY)
            && entry
                .value_name
                .eq_ignore_ascii_case(service::IFEO_DEBUGGER_VALUE)
        {
            had_ifeo_entry = true;
        }

        if let Some(value) = &entry.previous_value {
            registry::write_value(entry.hive, &entry.subkey, &entry.value_name, value)?;
            restored_entries += 1;
        } else {
            registry::delete_value(entry.hive, &entry.subkey, &entry.value_name)?;
            deleted_entries += 1;
        }
    }

    // Older backups captured before IFEO tracking still clear any Rexplorer `taskmgr.exe` redirect.
    if !had_ifeo_entry {
        service::clear_taskmgr_ifeo_debugger()?;
    }

    let shell = if backup.winlogon_shell.trim().is_empty() {
        DEFAULT_WINDOWS_SHELL.to_owned()
    } else {
        backup.winlogon_shell.clone()
    };

    // Always guarantee Winlogon\Shell is explicitly restored even if omitted from `entries`.
    registry::write_value(
        Hive::Hklm,
        WINLOGON_SUBKEY,
        WINLOGON_SHELL_VALUE,
        &RegistryValue::Sz(shell.clone()),
    )?;

    if let Some(shadows) = backup.drop_shadows_enabled {
        window_frames::set_drop_shadows_enabled(shadows)?;
    }

    let reset_windows = window_frames::reset_visible_windows(&OfficialDwmBackend)
        .map_or(0, |report| report.updated);
    window_frames::broadcast_theme_change();

    tracing::info!(
        shell = %shell,
        restored_entries,
        deleted_entries,
        service_uninstalled,
        removed_dlls,
        reset_windows,
        "Completed Windows restoration from backup snapshot"
    );

    Ok(RestoreReport {
        restored_shell: shell,
        restored_entries,
        deleted_entries,
        service_uninstalled,
        removed_dlls,
        taskmgr_ifeo_restored: true,
        restored_drop_shadows: backup.drop_shadows_enabled,
        reset_windows,
        used_fallback_defaults: false,
    })
}

/// Performs a full rollback to default Windows settings.
///
/// If a backup snapshot exists at `backup_path` (or [`default_backup_path`] when `None`),
/// `rexplorer-svc` is unregistered, deployed DLLs are removed/retired, and all backed-up registry
/// keys (shell, IFEO `taskmgr.exe`, DWM borders, context menus, debloat) are restored verbatim.
/// If no backup file is found, falls back safely to uninstalling `rexplorer-svc`, retiring DLLs,
/// clearing `taskmgr.exe` IFEO, restoring `Winlogon\Shell` to `explorer.exe`, enabling default
/// drop shadows, and resetting visible window frames.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated, or an error if reading a present
/// backup file or writing system state fails.
pub fn restore_default_windows(backup_path: Option<&Path>) -> Result<RestoreReport> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    let resolved_path = match backup_path {
        Some(path) => path.to_path_buf(),
        None => default_backup_path()?,
    };

    match load_backup(&resolved_path) {
        Ok(backup) => restore_from_backup(&backup),
        Err(CoreError::BackupNotFound(missing)) => {
            tracing::warn!(
                path = %missing.display(),
                "Backup snapshot not found; falling back to restoring default Windows shell, service, IFEO, and DWM frames"
            );
            let service_uninstalled = service::stop_and_uninstall_service(service::SERVICE_NAME)?;
            let removed_dlls = paths::bin_dir()
                .and_then(|dir| service::remove_injected_dlls(&dir))
                .map_or(0, |report| report.total_cleaned());
            service::clear_taskmgr_ifeo_debugger()?;
            restore_shell_to_explorer()?;
            let restored_drop_shadows = window_frames::set_drop_shadows_enabled(true)
                .ok()
                .map(|()| true);
            let reset_windows = window_frames::reset_visible_windows(&OfficialDwmBackend)
                .map_or(0, |report| report.updated);
            window_frames::broadcast_theme_change();

            Ok(RestoreReport {
                restored_shell: DEFAULT_WINDOWS_SHELL.to_owned(),
                restored_entries: 1,
                deleted_entries: 1,
                service_uninstalled,
                removed_dlls,
                taskmgr_ifeo_restored: true,
                restored_drop_shadows,
                reset_windows,
                used_fallback_defaults: true,
            })
        }
        Err(err) => Err(err),
    }
}
