//! Rexplorer file manager (navigation, tabs, Quick Look, Recycle Bin).
#![windows_subsystem = "windows"]

mod app;
mod archive;
mod code;
mod dialogs;
mod drives;
mod folder;
mod icons;
mod index;
mod jobs;
mod menu;
mod motion;
mod office;
mod preview;
mod quick_look;
mod search;
mod tab;
mod view;
mod watch;

use std::path::PathBuf;
use std::process::ExitCode;

use rexplorer_core::{config, logs};

/// Opens the folder given on the command line, or the personal folder.
fn main() -> ExitCode {
    let _ = logs::init(&logs::LogConfig {
        console: false,
        ..logs::LogConfig::for_app("rexplorer-files")
    });
    let start = std::env::args_os().nth(1).map(PathBuf::from);
    match app::run(config::load().unwrap_or_default(), start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(%err, "Could not open the window");
            ExitCode::FAILURE
        }
    }
}
