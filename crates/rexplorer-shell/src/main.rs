//! Rexplorer desktop: top bar, dock, control center, quick search, window switcher and desktop
//! menu.
//!
//! Runs next to `explorer.exe` and changes nothing in Windows. `--only` opens chosen parts alone.
// Development builds keep their console, so Ctrl+C always stops them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod catalog;
mod dock;
mod services;
mod view;

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};
use rexplorer_core::i18n::ShellStrings;
use rexplorer_core::{config, logs, session};

/// Part of the desktop that can run alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Component {
    Bar,
    Dock,
    Control,
    Search,
    Switcher,
    Menu,
}

/// Command line. The help texts are filled in by [`parse`], in the language of the interface.
#[derive(Debug, Parser)]
#[command(name = "rexplorer-shell", version)]
struct Cli {
    #[arg(long, value_delimiter = ',')]
    only: Option<Vec<Component>>,
}

fn parse(text: &'static ShellStrings) -> Cli {
    let matches = Cli::command()
        .about(text.about)
        .mut_arg("only", |arg| arg.help(text.help_only))
        .get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit())
}

fn main() -> ExitCode {
    // Without a parent console there is simply nothing to print to.
    let _ = session::attach_parent_console();
    let settings = config::load().unwrap_or_default();
    let cli = parse(&settings.interface_language().strings().shell);
    let _ = logs::init(&logs::LogConfig {
        console: cfg!(debug_assertions),
        ..logs::LogConfig::for_app("rexplorer-shell")
    });

    let components = cli
        .only
        .unwrap_or_else(|| Component::value_variants().to_vec());
    match app::run(settings, components) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(%err, "Could not open the desktop");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_consistent() {
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from(["shell", "--only", "bar,dock"]).expect("valid arguments");
        assert_eq!(cli.only, Some(vec![Component::Bar, Component::Dock]));
        assert!(Cli::try_parse_from(["shell", "--only", "nothing"]).is_err());
    }
}
