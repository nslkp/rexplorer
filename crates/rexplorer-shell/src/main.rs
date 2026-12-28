//! Rexplorer desktop: top bar, dock, control center, quick search, window switcher and desktop
//! menu.
//!
//! Runs next to `explorer.exe` and changes nothing in Windows, unless it was installed in its place.
//! `--only` opens chosen parts alone.
// Development builds keep their console, so Ctrl+C always stops them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod catalog;
mod dock;
mod launchpad;
mod services;
mod session;
mod view;

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};
use rexplorer_core::i18n::ShellStrings;
use rexplorer_core::{config, desktop, logs};

/// Part of the desktop that can run alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Component {
    Bar,
    Dock,
    Control,
    Search,
    /// Every installed application.
    Apps,
    Switcher,
    Menu,
    /// Icons of the applications next to the clock.
    Tray,
    /// Notifications.
    Notices,
}

impl Component {
    /// Parts that `explorer.exe` also shows while its task bar is there.
    const fn needs_hidden_explorer(self) -> bool {
        matches!(self, Self::Tray | Self::Notices)
    }
}

/// Command line. The help texts are filled in by [`parse`], in the language of the interface.
#[derive(Debug, Parser)]
#[command(name = "rexplorer-shell", version)]
struct Cli {
    #[arg(long, value_delimiter = ',')]
    only: Option<Vec<Component>>,

    // Replaces `explorer.exe`; Windows starts it at sign-in.
    #[arg(long, hide = true, conflicts_with = "only")]
    session: bool,

    // Interface with `explorer.exe` hidden; the process above starts it.
    #[arg(long, hide = true, conflicts_with_all = ["only", "session"])]
    replace: bool,

    // Puts back what was changed in `explorer.exe`.
    #[arg(long, hide = true, conflicts_with_all = ["only", "session", "replace"])]
    give_back: bool,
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
    let _ = rexplorer_core::session::attach_parent_console();
    let settings = config::load().unwrap_or_default();
    let cli = parse(&settings.interface_language().strings().shell);
    let _ = logs::init(&logs::LogConfig {
        console: cfg!(debug_assertions),
        ..logs::LogConfig::for_app("rexplorer-shell")
    });

    if cli.session {
        return session::guard();
    }
    if cli.give_back {
        return match desktop::engine::give_back() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                tracing::error!(%err, "Could not put everything back");
                ExitCode::FAILURE
            }
        };
    }

    let components = cli.only.unwrap_or_else(|| {
        Component::value_variants()
            .iter()
            .copied()
            .filter(|part| cli.replace || !part.needs_hidden_explorer())
            .collect()
    });
    match app::run(settings, components, cli.replace) {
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
        // What the other programs start.
        let installed = rexplorer_core::takeover::SESSION_ARGUMENT;
        assert!(Cli::try_parse_from(["shell", installed]).is_ok_and(|cli| cli.session));
        assert!(
            Cli::try_parse_from(["shell", session::REPLACE_ARGUMENT]).is_ok_and(|cli| cli.replace)
        );
    }
}
