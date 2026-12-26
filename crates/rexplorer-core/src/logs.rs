//! Live and file-backed logging powered by `tracing-subscriber`.

use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;

use tracing::level_filters::LevelFilter;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::error::{CoreError, Result};
use crate::paths;

/// Configuration for initializing Rexplorer logging.
#[derive(Debug, Clone)]
pub struct LogConfig {
    /// Application/crate identifier used for the log file name (`<app_name>.log`).
    pub app_name: String,
    /// Optional override for the directory holding log files.
    pub log_dir: Option<PathBuf>,
    /// Maximum log level (overridden by `RUST_LOG` when set to a valid level name).
    pub level: LevelFilter,
    /// Whether to also emit live logs to stderr.
    pub console: bool,
}

impl LogConfig {
    /// Creates a default logging configuration for the given application name.
    #[must_use]
    pub fn for_app(app_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
            log_dir: None,
            level: LevelFilter::INFO,
            console: true,
        }
    }
}

/// Handle returned after initializing the global tracing subscriber.
#[derive(Debug, Clone)]
pub struct LogGuard {
    log_file: PathBuf,
}

impl LogGuard {
    /// Path to the active log file on disk.
    #[must_use]
    pub fn log_file(&self) -> &std::path::Path {
        &self.log_file
    }
}

/// Parses a textual log level (`trace`, `debug`, `info`, `warn`, `error`, `off`).
#[must_use]
pub fn parse_level(raw: &str) -> Option<LevelFilter> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "trace" => Some(LevelFilter::TRACE),
        "debug" => Some(LevelFilter::DEBUG),
        "info" => Some(LevelFilter::INFO),
        "warn" | "warning" => Some(LevelFilter::WARN),
        "error" => Some(LevelFilter::ERROR),
        "off" => Some(LevelFilter::OFF),
        _ => None,
    }
}

/// Initializes the global `tracing` subscriber with live console output and file logging.
///
/// Respects the `RUST_LOG` environment variable when set to a standard level name.
///
/// # Errors
/// Returns an error if the log directory/file cannot be created or if a global subscriber
/// has already been registered.
pub fn init(config: &LogConfig) -> Result<LogGuard> {
    let dir = match &config.log_dir {
        Some(custom) => custom.clone(),
        None => paths::logs_dir()?,
    };
    fs::create_dir_all(&dir)?;

    let sanitized = sanitize_filename(&config.app_name);
    let log_file = dir.join(format!("{sanitized}.log"));
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file)?;

    let effective_level = std::env::var("RUST_LOG")
        .ok()
        .as_deref()
        .and_then(parse_level)
        .unwrap_or(config.level);

    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_thread_names(true)
        .with_writer(Mutex::new(file));

    let console_layer = config
        .console
        .then(|| fmt::layer().with_target(true).with_writer(std::io::stderr));

    tracing_subscriber::registry()
        .with(effective_level)
        .with(file_layer)
        .with(console_layer)
        .try_init()
        .map_err(|err| CoreError::LoggingInit(err.to_string()))?;

    tracing::info!(
        app = %config.app_name,
        path = %log_file.display(),
        level = %effective_level,
        "Rexplorer logging initialized"
    );

    Ok(LogGuard { log_file })
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();

    if cleaned.is_empty() {
        "rexplorer".to_owned()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_log_levels() {
        assert_eq!(parse_level("DEBUG"), Some(LevelFilter::DEBUG));
        assert_eq!(parse_level(" warn "), Some(LevelFilter::WARN));
        assert_eq!(parse_level("warning"), Some(LevelFilter::WARN));
        assert_eq!(parse_level("off"), Some(LevelFilter::OFF));
        assert_eq!(parse_level("unknown"), None);
    }

    #[test]
    fn sanitizes_app_names_for_filenames() {
        assert_eq!(sanitize_filename("rexplorer-shell"), "rexplorer-shell");
        assert_eq!(sanitize_filename("a/b:c"), "a_b_c");
        assert_eq!(sanitize_filename(""), "rexplorer");
    }
}
