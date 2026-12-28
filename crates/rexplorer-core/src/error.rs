//! Error types for `rexplorer-core`.

use std::path::PathBuf;
use thiserror::Error;
use windows::Win32::Foundation::ERROR_ACCESS_DENIED;

/// Unified result alias for `rexplorer-core`.
pub type Result<T> = std::result::Result<T, CoreError>;

/// Errors returned by low-level Rexplorer core operations.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Standard I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// TOML deserialization failure.
    #[error("TOML parse error: {0}")]
    TomlDe(#[from] toml::de::Error),

    /// TOML serialization failure.
    #[error("TOML serialization error: {0}")]
    TomlSer(#[from] toml::ser::Error),

    /// JSON serialization or deserialization failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// A Win32 API call returned a failure status.
    #[error("Win32 error in {context} (code {code:#010x}): {message}")]
    Win32 {
        context: &'static str,
        code: u32,
        message: String,
    },

    /// Operation requires administrator privileges.
    #[error("administrator privileges are required for this operation")]
    ElevationRequired,

    /// System Restore point creation failed.
    #[error("failed to create Windows restore point (Win32 error {code}): {message}")]
    RestorePointFailed { code: u32, message: String },

    /// System Protection is turned off in Windows, which then refuses any restore point.
    #[error("System Protection is turned off in Windows")]
    RestoreDisabled,

    /// Expected backup file was not found on disk.
    #[error("backup file not found: {0}")]
    BackupNotFound(PathBuf),

    /// Standard OS directory could not be resolved.
    #[error("unable to resolve system directory: {0}")]
    MissingDirectory(&'static str),

    /// Invalid input or handle passed to a core API.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),

    /// Tracing / logging initialization failure.
    #[error("logging initialization failed: {0}")]
    LoggingInit(String),
}

impl CoreError {
    /// Whether Windows refused a Win32 call for lack of rights.
    #[must_use]
    pub const fn is_access_denied(&self) -> bool {
        matches!(self, Self::Win32 { code, .. } if *code == ERROR_ACCESS_DENIED.0)
    }

    /// Builds a [`CoreError::Win32`] from a [`windows::core::Error`].
    #[must_use]
    pub fn from_windows(context: &'static str, err: &windows::core::Error) -> Self {
        Self::Win32 {
            context,
            code: err.code().0.cast_unsigned(),
            message: err.message(),
        }
    }

    /// Builds a [`CoreError::Win32`] from a raw Win32 error code.
    #[must_use]
    pub fn from_win32_code(context: &'static str, code: u32) -> Self {
        let message = std::io::Error::from_raw_os_error(code.cast_signed()).to_string();
        Self::Win32 {
            context,
            code,
            message,
        }
    }
}
