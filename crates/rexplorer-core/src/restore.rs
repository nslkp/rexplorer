//! Reversible restoration back to the default Windows shell and original registry state.

use std::path::Path;

use crate::admin;
use crate::backup::{
    self, DEFAULT_WINDOWS_SHELL, RUN_ONCE_SUBKEY, RUN_ONCE_WELCOME_VALUE, RegistryBackupEntry,
    SystemBackup, WINLOGON_SHELL_VALUE, WINLOGON_SUBKEY, default_backup_path, load_backup,
};
use crate::config;
use crate::context_menu::ContextMenuMode;
use crate::error::{CoreError, Result};
use crate::i18n::SetupStrings;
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
    /// Number of deployed files (DLLs, service, Task Manager, installer) removed or retired.
    pub removed_files: usize,
    /// `true` if the `taskmgr.exe` IFEO `Debugger` redirect was restored or cleared.
    pub taskmgr_ifeo_restored: bool,
    /// Drop-shadow state restored, if applicable.
    pub restored_drop_shadows: Option<bool>,
    /// Number of currently visible windows reset to default DWM frame attributes.
    pub reset_windows: usize,
    /// Steps that failed. The rollback carries on past them, so everything else is restored.
    pub failures: Vec<String>,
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
/// removes the deployed files, restores `taskmgr.exe` IFEO, and guarantees `Winlogon\Shell` is
/// restored to a valid shell executable.
///
/// One refused value never blocks the rest: Windows protects some keys (for instance `TaskbarDa`,
/// guarded by the UCPD driver). The shell and Task Manager are therefore restored first, and
/// anything that fails is listed in [`RestoreReport::failures`].
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated.
pub fn restore_from_backup(backup: &SystemBackup) -> Result<RestoreReport> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }
    Ok(roll_back(Some(backup)))
}

/// Performs a full rollback to default Windows settings.
///
/// Uses the backup snapshot at `backup_path` (or [`default_backup_path`] when `None`). Without a
/// usable snapshot, falls back to Windows defaults: `explorer.exe` as the shell, the original Task
/// Manager and default window frames.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated.
pub fn restore_default_windows(backup_path: Option<&Path>) -> Result<RestoreReport> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    match load(backup_path) {
        Ok(backup) => Ok(roll_back(Some(&backup))),
        Err(err) => {
            tracing::warn!(%err, "No usable backup; restoring Windows defaults");
            let mut report = roll_back(None);
            if !matches!(err, CoreError::BackupNotFound(_)) {
                report.failures.insert(0, format!("Backup: {err}"));
            }
            Ok(report)
        }
    }
}

/// Puts Windows back as it was before the installation, down to the menus of Rexplorer, and retires
/// the backup once nothing is left to restore.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not elevated.
pub fn undo_installation(text: &SetupStrings) -> Result<RestoreReport> {
    let mut report = restore_default_windows(None)?;
    // Without a configuration file the menu was never enabled.
    if config::default_path().is_ok_and(|path| path.exists())
        && let Err(err) = config::update(|settings| {
            settings.context_menu.mode = ContextMenuMode::ClassicWindows;
        })
    {
        report
            .failures
            .push(format!("{}: {err}", text.context_menu.title));
    }
    // Keep the baseline while something is left to restore, so the rollback can be run again.
    if report.failures.is_empty()
        && let Err(err) = backup::archive_baseline()
    {
        report.failures.push(format!("{}: {err}", text.step_backup));
    }
    Ok(report)
}

/// Lists what [`restore_default_windows`] would change, without changing anything or requiring
/// elevation.
///
/// # Errors
/// Returns an error if the backup is unreadable or the system state cannot be queried.
pub fn preview(backup_path: Option<&Path>) -> Result<Vec<String>> {
    let mut changes = Vec::new();

    if service::query_service_status(service::SERVICE_NAME)? != service::ServiceState::NotInstalled
    {
        changes.push(format!("Service: remove {}", service::SERVICE_NAME));
    }
    let bin_dir = paths::bin_dir()?;
    for name in service::DEPLOYED_FILES {
        let path = bin_dir.join(name);
        if path.exists() {
            changes.push(format!("File: remove {}", path.display()));
        }
    }

    for name in service::SERVICE_STATE_VALUES {
        if registry::read_value(Hive::Hklm, service::SERVICE_STATE_SUBKEY, name)?.is_some() {
            let key = service::SERVICE_STATE_SUBKEY;
            changes.push(format!(r"Registry: delete HKLM\{key}\{name}"));
        }
    }

    let entries = match load(backup_path) {
        Ok(backup) => backup.entries,
        Err(CoreError::BackupNotFound(_)) => default_entries(),
        Err(err) => return Err(err),
    };
    for entry in &entries {
        if registry::read_value(entry.hive, &entry.subkey, &entry.value_name)?
            != entry.previous_value
        {
            let action = if entry.previous_value.is_some() {
                "restore"
            } else {
                "delete"
            };
            changes.push(format!("Registry: {action} {}", describe(entry)));
        }
    }
    Ok(changes)
}

fn load(backup_path: Option<&Path>) -> Result<SystemBackup> {
    match backup_path {
        Some(path) => load_backup(path),
        None => load_backup(&default_backup_path()?),
    }
}

/// Minimal rollback used when no snapshot is available.
fn default_entries() -> Vec<RegistryBackupEntry> {
    vec![
        RegistryBackupEntry {
            hive: Hive::Hklm,
            subkey: WINLOGON_SUBKEY.to_owned(),
            value_name: WINLOGON_SHELL_VALUE.to_owned(),
            previous_value: Some(RegistryValue::Sz(DEFAULT_WINDOWS_SHELL.to_owned())),
        },
        RegistryBackupEntry {
            hive: Hive::Hkcu,
            subkey: WINLOGON_SUBKEY.to_owned(),
            value_name: WINLOGON_SHELL_VALUE.to_owned(),
            previous_value: None,
        },
        RegistryBackupEntry {
            hive: Hive::Hklm,
            subkey: service::TASKMGR_IFEO_SUBKEY.to_owned(),
            value_name: service::IFEO_DEBUGGER_VALUE.to_owned(),
            previous_value: None,
        },
        RegistryBackupEntry {
            hive: Hive::Hkcu,
            subkey: RUN_ONCE_SUBKEY.to_owned(),
            value_name: RUN_ONCE_WELCOME_VALUE.to_owned(),
            previous_value: None,
        },
    ]
}

/// Orders the entries so the ones that make Windows usable come first, and appends the shell and
/// Task Manager when an older snapshot lacks them.
fn ordered_entries(backup: Option<&SystemBackup>) -> Vec<RegistryBackupEntry> {
    let Some(backup) = backup else {
        return default_entries();
    };
    let mut entries = backup.entries.clone();
    for mut default in default_entries() {
        if !entries.iter().any(|entry| same_value(entry, &default)) {
            if is_shell(&default) && !backup.winlogon_shell.trim().is_empty() {
                default.previous_value = Some(RegistryValue::Sz(backup.winlogon_shell.clone()));
            }
            entries.push(default);
        }
    }
    for entry in entries.iter_mut().filter(|entry| is_shell(entry)) {
        // Deleting or emptying the shell would leave a black screen at the next sign-in.
        if !matches!(&entry.previous_value, Some(RegistryValue::Sz(v) | RegistryValue::ExpandSz(v)) if !v.trim().is_empty())
        {
            entry.previous_value = Some(RegistryValue::Sz(DEFAULT_WINDOWS_SHELL.to_owned()));
        }
    }
    entries.sort_by_key(|entry| {
        // The choice of the PC, then the one of the user, which wins over it.
        if is_shell(entry) {
            0
        } else if entry.subkey.eq_ignore_ascii_case(WINLOGON_SUBKEY) {
            1
        } else if entry
            .subkey
            .eq_ignore_ascii_case(service::TASKMGR_IFEO_SUBKEY)
        {
            2
        } else {
            3
        }
    });
    entries
}

fn roll_back(backup: Option<&SystemBackup>) -> RestoreReport {
    let mut failures = Vec::new();
    let mut restored_entries = 0usize;
    let mut deleted_entries = 0usize;
    let mut restored_shell = DEFAULT_WINDOWS_SHELL.to_owned();
    let mut taskmgr_ifeo_restored = false;

    for entry in ordered_entries(backup) {
        match restore_entry(&entry) {
            Ok(()) => {
                if is_shell(&entry)
                    && let Some(RegistryValue::Sz(shell) | RegistryValue::ExpandSz(shell)) =
                        &entry.previous_value
                {
                    restored_shell.clone_from(shell);
                }
                taskmgr_ifeo_restored |= entry
                    .subkey
                    .eq_ignore_ascii_case(service::TASKMGR_IFEO_SUBKEY);
                if entry.previous_value.is_some() {
                    restored_entries += 1;
                } else {
                    deleted_entries += 1;
                }
            }
            Err(err) => {
                tracing::warn!(%err, value = %describe(&entry), "Could not restore value");
                failures.push(format!("{}: {err}", describe(&entry)));
            }
        }
    }

    if let Err(err) = crate::desktop::engine::give_back() {
        failures.push(format!("Task bar and notifications: {err}"));
    }

    // Stop the service before removing the files it holds open.
    let service_uninstalled = service::stop_and_uninstall_service(service::SERVICE_NAME)
        .unwrap_or_else(|err| {
            failures.push(format!("{}: {err}", service::SERVICE_NAME));
            false
        });
    for name in service::SERVICE_STATE_VALUES {
        if let Err(err) = registry::delete_value(Hive::Hklm, service::SERVICE_STATE_SUBKEY, name) {
            failures.push(format!("{}: {err}", service::SERVICE_STATE_SUBKEY));
        }
    }
    let removed_files = paths::bin_dir()
        .and_then(|dir| service::remove_deployed_files(&dir))
        .map_or_else(
            |err| {
                failures.push(format!("Deployed files: {err}"));
                0
            },
            |report| report.total_cleaned(),
        );

    let shadows = backup.map_or(Some(true), |backup| backup.drop_shadows_enabled);
    let restored_drop_shadows = shadows.filter(|&enabled| {
        window_frames::set_drop_shadows_enabled(enabled)
            .map_err(|err| failures.push(format!("Window shadows: {err}")))
            .is_ok()
    });
    let reset_windows = window_frames::reset_visible_windows(&OfficialDwmBackend)
        .map_or(0, |report| report.updated);
    window_frames::broadcast_theme_change();

    tracing::info!(
        shell = %restored_shell,
        restored_entries,
        deleted_entries,
        service_uninstalled,
        removed_files,
        failures = failures.len(),
        "Completed Windows restoration"
    );

    RestoreReport {
        restored_shell,
        restored_entries,
        deleted_entries,
        service_uninstalled,
        removed_files,
        taskmgr_ifeo_restored,
        restored_drop_shadows,
        reset_windows,
        failures,
        used_fallback_defaults: backup.is_none(),
    }
}

/// Writes the recorded value back, leaving values that never changed alone.
fn restore_entry(entry: &RegistryBackupEntry) -> Result<()> {
    let current = registry::read_value(entry.hive, &entry.subkey, &entry.value_name)?;
    if current == entry.previous_value {
        return Ok(());
    }
    match &entry.previous_value {
        Some(value) => registry::write_value(entry.hive, &entry.subkey, &entry.value_name, value),
        None => registry::delete_value(entry.hive, &entry.subkey, &entry.value_name),
    }
}

fn same_value(a: &RegistryBackupEntry, b: &RegistryBackupEntry) -> bool {
    a.hive == b.hive
        && a.subkey.eq_ignore_ascii_case(&b.subkey)
        && a.value_name.eq_ignore_ascii_case(&b.value_name)
}

fn is_shell(entry: &RegistryBackupEntry) -> bool {
    entry.hive == Hive::Hklm
        && entry.subkey.eq_ignore_ascii_case(WINLOGON_SUBKEY)
        && entry.value_name.eq_ignore_ascii_case(WINLOGON_SHELL_VALUE)
}

fn describe(entry: &RegistryBackupEntry) -> String {
    let hive = match entry.hive {
        Hive::Hklm => "HKLM",
        Hive::Hkcu => "HKCU",
    };
    format!(r"{hive}\{}\{}", entry.subkey, entry.value_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(entries: Vec<RegistryBackupEntry>, shell: &str) -> SystemBackup {
        SystemBackup {
            schema_version: 1,
            created_unix_secs: 0,
            restore_point_sequence: None,
            winlogon_shell: shell.to_owned(),
            drop_shadows_enabled: None,
            entries,
        }
    }

    #[test]
    fn shell_and_task_manager_come_first() {
        let mut entries = vec![RegistryBackupEntry {
            hive: Hive::Hkcu,
            subkey: "Software\\Example".to_owned(),
            value_name: "TaskbarDa".to_owned(),
            previous_value: None,
        }];
        entries.extend(default_entries().into_iter().rev());
        let ordered = ordered_entries(Some(&snapshot(entries, "explorer.exe")));
        assert_eq!(ordered.len(), 5);
        assert!(is_shell(&ordered[0]));
        assert_eq!(ordered[1].hive, Hive::Hkcu);
        assert_eq!(ordered[2].subkey, service::TASKMGR_IFEO_SUBKEY);
    }

    #[test]
    fn a_missing_or_empty_shell_falls_back_to_explorer() {
        let mut broken = default_entries();
        broken[0].previous_value = None;
        for backup in [snapshot(broken, ""), snapshot(Vec::new(), " ")] {
            let ordered = ordered_entries(Some(&backup));
            assert_eq!(
                ordered[0].previous_value,
                Some(RegistryValue::Sz(DEFAULT_WINDOWS_SHELL.to_owned()))
            );
        }
    }

    #[test]
    fn preview_reads_without_elevation() {
        let missing = std::env::temp_dir().join("rexplorer-no-such-backup.json");
        assert!(preview(Some(&missing)).is_ok());
    }
}
