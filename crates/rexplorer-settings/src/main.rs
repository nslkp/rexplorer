//! Rexplorer unified settings (replaces SystemSettings.exe and control.exe + Windows rollback).
#![windows_subsystem = "windows"]

mod app;
mod catalogue;
mod choices;
mod pages;
mod place;
mod rows;
mod system;
mod view;
mod words;

use std::process::ExitCode;

use rexplorer_core::{config, logs, windows_settings};

use crate::place::Place;

/// Opens the page named on the command line, or the first one.
///
/// The changes that take an administrator run in a second process without a window, started by
/// [`system::as_admin`].
fn main() -> ExitCode {
    let _ = logs::init(&logs::LogConfig {
        console: false,
        ..logs::LogConfig::for_app("rexplorer-settings")
    });
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .first()
        .is_some_and(|arg| arg == windows_settings::HOST_ARGUMENT)
    {
        windows_settings::run_host();
        return ExitCode::SUCCESS;
    }
    let settings = config::load().unwrap_or_default();
    if let Some(code) = system::run_as_admin(&args, settings.interface_language()) {
        return code;
    }
    let place = args.first().and_then(|name| Place::from_name(name));
    match app::run(settings, place.unwrap_or(Place::Home)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(%err, "Could not open the window");
            ExitCode::FAILURE
        }
    }
}
