//! Rexplorer installer: Welcome, options, progress, simulation (`--dry-run`) and full rollback
//! (`--restore`).
#![windows_subsystem = "windows"]

mod app;
mod engine;
mod plan;

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser};
use rexplorer_core::i18n::{CliStrings, Language};
use rexplorer_core::{admin, config, logs, restore, session};

use crate::plan::{Component, Selection};

const OWN_CONSOLE: &str = "--own-console";

/// Command line. The help texts are filled in by [`parse`], in the language of the interface.
#[derive(Debug, Parser)]
#[allow(clippy::struct_excessive_bools)] // One per command-line flag.
#[command(name = "rexplorer-setup", version)]
struct Cli {
    #[arg(long)]
    dry_run: bool,

    #[arg(long, conflicts_with_all = ["apply", "welcome"])]
    restore: bool,

    #[arg(long, conflicts_with = "apply")]
    welcome: bool,

    // Installs these options right away; used after the elevation prompt.
    #[arg(long, hide = true, value_delimiter = ',', conflicts_with = "dry_run")]
    apply: Option<Vec<Component>>,

    // Opens a separate console; used after the elevation prompt.
    #[arg(long, hide = true)]
    own_console: bool,
}

fn parse(text: &'static CliStrings) -> Cli {
    let matches = Cli::command()
        .about(text.about)
        .mut_arg("dry_run", |arg| arg.help(text.help_dry_run))
        .mut_arg("restore", |arg| arg.help(text.help_restore))
        .mut_arg("welcome", |arg| arg.help(text.help_welcome))
        .get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit())
}

fn main() -> ExitCode {
    // Must come before parsing, so `--help` and argument errors reach the terminal.
    let own_console = std::env::args().any(|arg| arg == OWN_CONSOLE);
    let has_console = !own_console && session::attach_parent_console();
    let language = config::load().unwrap_or_default().interface_language();
    let text = &language.strings().cli;
    let cli = parse(text);

    let _ = logs::init(&logs::LogConfig {
        console: false,
        ..logs::LogConfig::for_app("rexplorer-setup")
    });

    if cli.restore {
        if !has_console {
            // Fails when output is already redirected; printing then works anyway.
            let _ = session::open_console();
        }
        let code = run_restore(cli.dry_run, language);
        if own_console {
            println!("\n{}", text.press_enter);
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        return code;
    }

    let start = if cli.welcome {
        app::Start::AfterRestart
    } else if let Some(components) = &cli.apply {
        app::Start::Install(Selection::from_components(components))
    } else {
        app::Start::Welcome
    };
    match app::run(start, cli.dry_run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(%err, "Could not open the window");
            eprintln!("{}", fill(text.window_failed, &err));
            ExitCode::FAILURE
        }
    }
}

/// Puts `value` in place of the `{}` of a translated text.
fn fill(template: &str, value: &impl ToString) -> String {
    template.replace("{}", &value.to_string())
}

fn run_restore(dry_run: bool, language: Language) -> ExitCode {
    let text = &language.strings().cli;
    let result = if dry_run {
        preview_restore(text)
    } else {
        restore_windows(language)
    };
    result.unwrap_or_else(|err| {
        eprintln!("{}", fill(text.restore_failed, &err));
        ExitCode::FAILURE
    })
}

fn preview_restore(text: &CliStrings) -> rexplorer_core::Result<ExitCode> {
    let changes = restore::preview(None)?;
    if changes.is_empty() {
        println!("{}", text.nothing_to_restore);
    } else {
        println!("{}", text.preview_header);
        for change in changes {
            println!("  - {change}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn restore_windows(language: Language) -> rexplorer_core::Result<ExitCode> {
    let text = &language.strings().cli;
    if !admin::is_elevated()? {
        admin::relaunch_elevated(Some(&["--restore", OWN_CONSOLE]))?;
        println!("{}", text.continues_as_admin);
        return Ok(ExitCode::SUCCESS);
    }

    println!("{}", text.restoring);
    let report = restore::undo_installation(&language.strings().setup)?;
    if report.used_fallback_defaults {
        println!("{}", text.no_backup);
    }
    println!("{}", fill(text.restored_shell, &report.restored_shell));
    let settings = report.restored_entries + report.deleted_entries;
    println!("{}", fill(text.restored_settings, &settings));
    println!("{}", fill(text.removed_files, &report.removed_files));
    if report.failures.is_empty() {
        println!("{}", text.restore_done);
        return Ok(ExitCode::SUCCESS);
    }
    println!("{}", text.restore_partial);
    for failure in &report.failures {
        println!("  - {failure}");
    }
    Ok(ExitCode::FAILURE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_consistent() {
        Cli::command().debug_assert();
        assert!(Cli::try_parse_from(["setup", "--dry-run", "--apply", "debloat"]).is_err());
        assert!(Cli::try_parse_from(["setup", "--dry-run", "--restore"]).is_ok());
    }
}
