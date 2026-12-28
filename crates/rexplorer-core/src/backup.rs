//! System backup utilities: Windows restore points and reversible registry snapshots.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_SERVICE_DISABLED, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Restore::{
    BEGIN_SYSTEM_CHANGE, END_SYSTEM_CHANGE, MAX_DESC_W, MODIFY_SETTINGS, RESTOREPOINTINFOW,
    SRSetRestorePointW, STATEMGRSTATUS,
};

use crate::admin;
use crate::context_menu;
use crate::error::{CoreError, Result};
use crate::paths;
use crate::registry::{self, Hive, RegistryValue};
use crate::service;
use crate::window_frames;

/// Current backup snapshot file schema version.
pub const BACKUP_SCHEMA_VERSION: u32 = 1;

/// Default filename for the baseline system backup snapshot.
pub const DEFAULT_BACKUP_FILE: &str = "system-backup.json";

/// `HKLM` subkey controlling the active Windows desktop shell.
pub const WINLOGON_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";

/// Registry value name inside [`WINLOGON_SUBKEY`].
pub const WINLOGON_SHELL_VALUE: &str = "Shell";

/// Standard Windows desktop shell fallback.
pub const DEFAULT_WINDOWS_SHELL: &str = "explorer.exe";

/// Identifies a single Windows registry value to include in a backup snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegistryTarget {
    /// Registry hive (`HKLM` or `HKCU`).
    pub hive: Hive,
    /// Registry subkey path (e.g. `SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon`).
    pub subkey: String,
    /// Named value inside `subkey`.
    pub value_name: String,
}

impl RegistryTarget {
    /// Creates a new registry target descriptor.
    #[must_use]
    pub fn new(hive: Hive, subkey: impl Into<String>, value_name: impl Into<String>) -> Self {
        Self {
            hive,
            subkey: subkey.into(),
            value_name: value_name.into(),
        }
    }
}

/// Captures the pre-modification state of one registry value.
///
/// Storing `Option<RegistryValue>` guarantees complete reversibility: a value that did not exist
/// (`None`) will be deleted upon restore rather than left behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryBackupEntry {
    /// Registry hive.
    pub hive: Hive,
    /// Registry subkey path.
    pub subkey: String,
    /// Registry value name.
    pub value_name: String,
    /// Original value before Rexplorer modified the system (`None` if previously absent).
    pub previous_value: Option<RegistryValue>,
}

/// Complete reversible snapshot of Windows shell and debloat registry state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemBackup {
    /// Format version for forward-compatible restores.
    pub schema_version: u32,
    /// Creation timestamp (seconds since Unix epoch).
    pub created_unix_secs: u64,
    /// Windows System Restore sequence number, when a restore point was created.
    pub restore_point_sequence: Option<i64>,
    /// Original `Winlogon\Shell` value prior to installation.
    pub winlogon_shell: String,
    /// Original Windows window/menu drop-shadow setting (`SPI_GETDROPSHADOW`).
    #[serde(default)]
    pub drop_shadows_enabled: Option<bool>,
    /// Captured registry values (including `Winlogon\Shell`, debloat, DWM, and context menu keys).
    pub entries: Vec<RegistryBackupEntry>,
}

/// Returns the default backup file path (`%LOCALAPPDATA%\Rexplorer\backups\system-backup.json`).
///
/// # Errors
/// Returns an error if the OS local data directory cannot be resolved.
pub fn default_backup_path() -> Result<PathBuf> {
    Ok(paths::backups_dir()?.join(DEFAULT_BACKUP_FILE))
}

/// Returns the default set of Windows shell, debloat, DWM border, and context menu registry
/// values tracked by Rexplorer.
#[must_use]
pub fn default_tracked_targets() -> Vec<RegistryTarget> {
    let mut targets = vec![
        // Active Windows shell
        RegistryTarget::new(Hive::Hklm, WINLOGON_SUBKEY, WINLOGON_SHELL_VALUE),
        crate::takeover::tracked_registry_target(),
        // Welcome screen shown once after the restart
        RegistryTarget::new(Hive::Hkcu, RUN_ONCE_SUBKEY, RUN_ONCE_WELCOME_VALUE),
        // Windows widgets / feeds & taskbar bloat policies
        RegistryTarget::new(
            Hive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Dsh",
            "AllowNewsAndInterests",
        ),
        RegistryTarget::new(
            Hive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
            "DisableWindowsConsumerFeatures",
        ),
        RegistryTarget::new(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SubscribedContent-338388Enabled",
        ),
        RegistryTarget::new(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SubscribedContent-338389Enabled",
        ),
        RegistryTarget::new(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SystemPaneSuggestionsEnabled",
        ),
        RegistryTarget::new(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "ShowCopilotButton",
        ),
        RegistryTarget::new(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "TaskbarDa",
        ),
        RegistryTarget::new(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\Search",
            "BingSearchEnabled",
        ),
    ];

    targets.extend(window_frames::tracked_registry_targets());
    targets.extend(context_menu::tracked_registry_targets());
    targets.extend(service::tracked_registry_targets());
    targets
}

/// Creates a native Windows System Restore point via `SRSetRestorePointW`.
///
/// Requires administrator privileges and Windows System Protection enabled on the system drive.
/// Returns the Windows restore point sequence number on success.
///
/// # Errors
/// Returns [`CoreError::ElevationRequired`] if not running elevated,
/// [`CoreError::RestoreDisabled`] if System Protection is turned off, or
/// [`CoreError::RestorePointFailed`] if Windows rejects the restore point request.
pub fn create_restore_point(description: &str) -> Result<i64> {
    if !admin::is_elevated()? {
        return Err(CoreError::ElevationRequired);
    }

    let mut desc_buf = [0u16; 256];
    let max_chars = usize::try_from(MAX_DESC_W).unwrap_or(256).saturating_sub(1);
    for (slot, unit) in desc_buf
        .iter_mut()
        .take(max_chars)
        .zip(description.encode_utf16())
    {
        *slot = unit;
    }

    let begin_info = RESTOREPOINTINFOW {
        dwEventType: BEGIN_SYSTEM_CHANGE,
        dwRestorePtType: MODIFY_SETTINGS,
        llSequenceNumber: 0,
        szDescription: desc_buf,
    };

    let mut status = STATEMGRSTATUS::default();

    // SAFETY: `begin_info` and `status` are valid pointers matching the Win32 ABI.
    let begin_ok = unsafe { SRSetRestorePointW(&raw const begin_info, &raw mut status) };
    let begin_err = status.nStatus;
    let sequence = status.llSequenceNumber;

    if !begin_ok.as_bool() || begin_err != ERROR_SUCCESS {
        return Err(restore_point_error(begin_err));
    }

    let end_info = RESTOREPOINTINFOW {
        dwEventType: END_SYSTEM_CHANGE,
        dwRestorePtType: MODIFY_SETTINGS,
        llSequenceNumber: sequence,
        szDescription: [0; 256],
    };
    let mut end_status = STATEMGRSTATUS::default();

    // SAFETY: Finalizes the restore point opened above with the same sequence number.
    let end_ok = unsafe { SRSetRestorePointW(&raw const end_info, &raw mut end_status) };
    let end_err = end_status.nStatus;

    if !end_ok.as_bool() || end_err != ERROR_SUCCESS {
        return Err(restore_point_error(end_err));
    }

    tracing::info!(
        sequence,
        description,
        "Created Windows System Restore point"
    );
    Ok(sequence)
}

/// Tells System Protection being turned off, which the user can fix, from any other refusal.
fn restore_point_error(error: WIN32_ERROR) -> CoreError {
    if error == ERROR_SERVICE_DISABLED {
        return CoreError::RestoreDisabled;
    }
    CoreError::RestorePointFailed {
        code: error.0,
        message: std::io::Error::from_raw_os_error(error.0.cast_signed()).to_string(),
    }
}

/// Captures the current Windows `Winlogon\Shell` and tracked registry values without modifying
/// the system.
///
/// # Errors
/// Returns an error if a registry query fails unexpectedly.
pub fn capture_system_backup(
    extra_targets: &[RegistryTarget],
    restore_point_sequence: Option<i64>,
) -> Result<SystemBackup> {
    let mut targets = default_tracked_targets();
    for target in extra_targets {
        if !targets.contains(target) {
            targets.push(target.clone());
        }
    }

    let mut entries = Vec::with_capacity(targets.len());
    for target in targets {
        let previous_value = registry::read_value(target.hive, &target.subkey, &target.value_name)?;
        entries.push(RegistryBackupEntry {
            hive: target.hive,
            subkey: target.subkey,
            value_name: target.value_name,
            previous_value,
        });
    }

    let winlogon_shell = entries
        .iter()
        .find(|entry| {
            entry.hive == Hive::Hklm
                && entry.subkey.eq_ignore_ascii_case(WINLOGON_SUBKEY)
                && entry.value_name.eq_ignore_ascii_case(WINLOGON_SHELL_VALUE)
        })
        .and_then(|entry| match &entry.previous_value {
            Some(RegistryValue::Sz(val) | RegistryValue::ExpandSz(val))
                if !val.trim().is_empty() =>
            {
                Some(val.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| DEFAULT_WINDOWS_SHELL.to_owned());

    let created_unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_secs());

    let drop_shadows_enabled = window_frames::get_drop_shadows_enabled().ok();

    Ok(SystemBackup {
        schema_version: BACKUP_SCHEMA_VERSION,
        created_unix_secs,
        restore_point_sequence,
        winlogon_shell,
        drop_shadows_enabled,
        entries,
    })
}

/// Persists a [`SystemBackup`] atomically as pretty-printed JSON.
///
/// # Errors
/// Returns an error if directories cannot be created, serialization fails, or writing fails.
pub fn save_backup(backup: &SystemBackup, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let json = serde_json::to_string_pretty(backup)?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json)?;
    fs::rename(&tmp_path, path)?;

    tracing::info!(
        path = %path.display(),
        entries = backup.entries.len(),
        shell = %backup.winlogon_shell,
        "Saved system backup snapshot"
    );
    Ok(())
}

/// Loads a [`SystemBackup`] snapshot from disk.
///
/// # Errors
/// Returns [`CoreError::BackupNotFound`] if the file is missing, or an I/O / JSON error.
pub fn load_backup(path: &Path) -> Result<SystemBackup> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(serde_json::from_str(&raw)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(CoreError::BackupNotFound(path.to_path_buf()))
        }
        Err(err) => Err(err.into()),
    }
}

/// `HKCU` subkey listing programs Windows starts once at the next sign-in.
pub const RUN_ONCE_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";

/// Registry value inside [`RUN_ONCE_SUBKEY`] opening the Welcome screen after the restart.
pub const RUN_ONCE_WELCOME_VALUE: &str = "RexplorerWelcome";

/// Creates a Windows restore point (optional), captures the registry baseline, and saves it to
/// the default backup location.
///
/// If a baseline backup already exists at [`default_backup_path`], it is preserved intact and the
/// new snapshot is written to a timestamped sibling file so the original Windows state is never
/// overwritten.
///
/// # Errors
/// Returns an error if restore point creation, registry capture, or saving fails.
pub fn create_full_backup(
    restore_point_description: Option<&str>,
    extra_targets: &[RegistryTarget],
) -> Result<(SystemBackup, PathBuf)> {
    let sequence = match restore_point_description {
        Some(desc) => Some(create_restore_point(desc)?),
        None => None,
    };

    save_new_backup(sequence, extra_targets)
}

/// Captures the registry baseline and saves it, never overwriting an existing baseline.
///
/// # Errors
/// Returns an error if the registry capture or saving fails.
pub fn save_new_backup(
    restore_point_sequence: Option<i64>,
    extra_targets: &[RegistryTarget],
) -> Result<(SystemBackup, PathBuf)> {
    let backup = capture_system_backup(extra_targets, restore_point_sequence)?;
    let baseline_path = default_backup_path()?;

    let target_path = if baseline_path.exists() {
        let dir = paths::backups_dir()?;
        dir.join(format!("system-backup-{}.json", backup.created_unix_secs))
    } else {
        baseline_path
    };

    save_backup(&backup, &target_path)?;
    Ok((backup, target_path))
}

/// Sets the baseline aside after a successful rollback, so that a later installation records a
/// fresh one instead of reusing outdated values. The file is kept for reference.
///
/// # Errors
/// Returns an I/O error if the file exists but cannot be renamed.
pub fn archive_baseline() -> Result<()> {
    let path = default_backup_path()?;
    if path.exists() {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |dur| dur.as_secs());
        fs::rename(&path, path.with_file_name(format!("restored-{secs}.json")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protection_turned_off_is_told_apart_from_other_refusals() {
        assert!(matches!(
            restore_point_error(ERROR_SERVICE_DISABLED),
            CoreError::RestoreDisabled
        ));
        assert!(matches!(
            restore_point_error(WIN32_ERROR(5)),
            CoreError::RestorePointFailed { code: 5, .. }
        ));
    }

    #[test]
    fn round_trips_backup_json() {
        let dir =
            std::env::temp_dir().join(format!("rexplorer_backup_roundtrip_{}", std::process::id()));
        let path = dir.join("backup.json");

        let backup = SystemBackup {
            schema_version: BACKUP_SCHEMA_VERSION,
            created_unix_secs: 1_700_000_000,
            restore_point_sequence: Some(42),
            winlogon_shell: DEFAULT_WINDOWS_SHELL.to_owned(),
            drop_shadows_enabled: Some(true),
            entries: vec![
                RegistryBackupEntry {
                    hive: Hive::Hklm,
                    subkey: WINLOGON_SUBKEY.to_owned(),
                    value_name: WINLOGON_SHELL_VALUE.to_owned(),
                    previous_value: Some(RegistryValue::Sz(DEFAULT_WINDOWS_SHELL.to_owned())),
                },
                RegistryBackupEntry {
                    hive: Hive::Hkcu,
                    subkey: r"Software\Example".to_owned(),
                    value_name: "MissingBefore".to_owned(),
                    previous_value: None,
                },
            ],
        };

        save_backup(&backup, &path).expect("save backup");
        let loaded = load_backup(&path).expect("load backup");
        assert_eq!(loaded, backup);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn captures_real_winlogon_shell_read_only() {
        let snapshot = capture_system_backup(&[], None).expect("read-only capture");
        assert_ne!(snapshot.winlogon_shell, "");
        assert_ne!(snapshot.entries.len(), 0);
        assert!(snapshot.entries.iter().any(|entry| {
            entry
                .subkey
                .eq_ignore_ascii_case(window_frames::DWM_REG_SUBKEY)
        }));
        assert!(snapshot.entries.iter().any(|entry| {
            entry
                .subkey
                .eq_ignore_ascii_case(context_menu::CLASSIC_MENU_CLSID_SUBKEY)
        }));
        assert!(snapshot.entries.iter().any(|entry| {
            entry
                .subkey
                .eq_ignore_ascii_case(service::TASKMGR_IFEO_SUBKEY)
        }));
    }
}
