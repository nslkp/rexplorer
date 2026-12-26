//! Rexplorer installer: Welcome, options, progress, simulation (`--dry-run`) and full rollback
//! (`--restore`).
#![windows_subsystem = "windows"]

mod app;
mod engine;
mod plan;

use std::process::ExitCode;

use clap::Parser;
use rexplorer_core::{admin, logs, restore, session};

use crate::plan::{Component, Selection};

const OWN_CONSOLE: &str = "--own-console";

/// Installe Rexplorer, ou remet Windows comme avant.
#[derive(Debug, Parser)]
#[command(name = "rexplorer-setup", version)]
struct Cli {
    /// Simule l'installation (ou la restauration) sans rien modifier
    #[arg(long)]
    dry_run: bool,

    /// Retire Rexplorer et remet Windows comme avant
    #[arg(long, conflicts_with_all = ["apply", "welcome"])]
    restore: bool,

    /// Affiche l'écran de bienvenue, comme après le redémarrage
    #[arg(long, conflicts_with = "apply")]
    welcome: bool,

    /// Installe directement ces options (utilisé après la demande d'autorisation)
    #[arg(long, hide = true, value_delimiter = ',', conflicts_with = "dry_run")]
    apply: Option<Vec<Component>>,

    /// Ouvre une console séparée (utilisé après la demande d'autorisation)
    #[arg(long, hide = true)]
    own_console: bool,
}

fn main() -> ExitCode {
    // Must come before parsing, so `--help` and argument errors reach the terminal.
    let own_console = std::env::args().any(|arg| arg == OWN_CONSOLE);
    let has_console = !own_console && session::attach_parent_console();
    let cli = Cli::parse();

    let _ = logs::init(&logs::LogConfig {
        console: false,
        ..logs::LogConfig::for_app("rexplorer-setup")
    });

    if cli.restore {
        if !has_console {
            // Fails when output is already redirected; printing then works anyway.
            let _ = session::open_console();
        }
        let code = run_restore(cli.dry_run);
        if own_console {
            println!("\nAppuie sur Entrée pour fermer.");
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
            eprintln!("Impossible d'ouvrir la fenêtre : {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_restore(dry_run: bool) -> ExitCode {
    let result = if dry_run {
        preview_restore()
    } else {
        restore_windows()
    };
    result.unwrap_or_else(|err| {
        eprintln!("Restauration impossible : {err}");
        ExitCode::FAILURE
    })
}

fn preview_restore() -> rexplorer_core::Result<ExitCode> {
    let changes = restore::preview(None)?;
    if changes.is_empty() {
        println!("Rien à restaurer : Windows est déjà dans son état d'origine.");
    } else {
        println!("Simulation, rien n'est modifié. La restauration ferait :");
        for change in changes {
            println!("  - {change}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn restore_windows() -> rexplorer_core::Result<ExitCode> {
    if !admin::is_elevated()? {
        admin::relaunch_elevated(Some(&["--restore", OWN_CONSOLE]))?;
        println!("La restauration continue dans la fenêtre administrateur.");
        return Ok(ExitCode::SUCCESS);
    }

    println!("Restauration de Windows...");
    let report = engine::roll_back()?;
    if report.used_fallback_defaults {
        println!("Aucune sauvegarde utilisable : réglages Windows par défaut appliqués.");
    }
    println!("Bureau Windows : {}", report.restored_shell);
    println!(
        "Réglages remis : {}",
        report.restored_entries + report.deleted_entries
    );
    println!("Fichiers retirés : {}", report.removed_files);
    if report.failures.is_empty() {
        println!("Terminé. Redémarre pour finir.");
        return Ok(ExitCode::SUCCESS);
    }
    println!("Windows a refusé ces éléments, le reste est restauré :");
    for failure in &report.failures {
        println!("  - {failure}");
    }
    Ok(ExitCode::FAILURE)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn command_line_is_consistent() {
        Cli::command().debug_assert();
        assert!(Cli::try_parse_from(["setup", "--dry-run", "--apply", "debloat"]).is_err());
        assert!(Cli::try_parse_from(["setup", "--dry-run", "--restore"]).is_ok());
    }
}
