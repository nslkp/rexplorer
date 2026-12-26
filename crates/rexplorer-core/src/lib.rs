//! Low-level core engine for Rexplorer (Win32/COM, DWM, window frames, context menus,
//! registry, config, logging, backup/restore, and IPC).

pub mod admin;
pub mod backup;
pub mod config;
pub mod context_menu;
pub mod debloat;
pub mod desktop;
pub mod dwm;
pub mod error;
pub mod i18n;
pub mod ipc;
pub mod logs;
pub mod paths;
pub mod registry;
pub mod restore;
pub mod service;
pub mod session;
pub mod wallpaper;
pub mod window_frames;

pub use error::{CoreError, Result};
pub use window_frames as dwm_theme;

/// Application display name shared across crates.
pub const APP_NAME: &str = "Rexplorer";
