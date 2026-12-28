//! Low-level core engine for Rexplorer (Win32/COM, DWM, window frames, context menus,
//! registry, config, logging, backup/restore, and IPC).

pub mod account;
pub mod admin;
pub mod appearance;
pub mod backup;
pub mod composition;
pub mod config;
pub mod context_menu;
pub mod debloat;
pub mod desktop;
pub mod dwm;
pub mod error;
pub mod files;
pub mod i18n;
pub mod ipc;
pub mod logs;
pub mod media;
pub mod monitor;
pub mod paths;
pub mod pdf;
pub mod permissions;
pub mod process;
pub mod progress;
pub mod recycle_bin;
pub mod registry;
pub mod restore;
pub mod search;
pub mod service;
pub mod session;
pub mod shadow;
pub mod startup;
pub mod takeover;
pub mod wallpaper;
pub mod window_frames;
pub mod windows_settings;

pub use error::{CoreError, Result};
pub use window_frames as dwm_theme;

/// Application display name shared across crates.
pub const APP_NAME: &str = "Rexplorer";
