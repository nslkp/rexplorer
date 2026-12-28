//! Runs the installation steps on a background thread and reports their progress.

use std::thread;
use std::time::Duration;

use iced::futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use rexplorer_core::context_menu::ContextMenuMode;
use rexplorer_core::i18n::{Language, SetupStrings};
use rexplorer_core::ipc::Target;
use rexplorer_core::{
    CoreError, admin, backup, config, debloat, ipc, paths, service, session, takeover,
};

use crate::plan::{Component, Selection, Step};

/// How long each step lasts in a simulation.
const SIMULATED_STEP: Duration = Duration::from_millis(750);

/// Progress report. Indices refer to [`Selection::steps`].
#[derive(Debug, Clone)]
pub enum Event {
    Started(usize),
    Finished(usize),
    Failed(usize, String),
    Completed,
}

/// Starts the installation. With `dry_run`, steps are only waited for and nothing is touched.
pub fn install(
    selection: Selection,
    language: Language,
    dry_run: bool,
) -> UnboundedReceiver<Event> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || run(&selection, &language.strings().setup, dry_run, &sender));
    receiver
}

fn run(selection: &Selection, text: &SetupStrings, dry_run: bool, events: &UnboundedSender<Event>) {
    let send = |event| {
        // The receiver only disappears with the window, when nobody is left to inform.
        let _ = events.unbounded_send(event);
    };
    let mut restore_point = None;
    for (index, step) in selection.steps().into_iter().enumerate() {
        send(Event::Started(index));
        let result = if dry_run {
            thread::sleep(SIMULATED_STEP);
            Ok(())
        } else {
            execute(step, selection, text, &mut restore_point)
        };
        if let Err(error) = result {
            tracing::error!(?step, %error, "Installation step failed");
            send(Event::Failed(index, error));
            return;
        }
        send(Event::Finished(index));
    }
    send(Event::Completed);
}

fn execute(
    step: Step,
    selection: &Selection,
    text: &SetupStrings,
    restore_point: &mut Option<i64>,
) -> Result<(), String> {
    // Checked on every step rather than trusting the caller: these are system-wide changes.
    if !admin::is_elevated().map_err(|err| err.to_string())? {
        return Err(text.needs_admin.to_owned());
    }
    if let Some(component) = selection.first_not_ready() {
        return Err(text.not_ready.replace("{}", component.label(text).title));
    }

    let bin = paths::bin_dir().map_err(|err| err.to_string())?;
    match step {
        Step::RestorePoint => backup::create_restore_point(text.restore_point_name)
            .map(|id| *restore_point = Some(id)),
        Step::Backup => backup::save_new_backup(*restore_point, &[]).map(|_| ()),
        Step::Deploy => {
            std::env::current_exe()
                .map_err(Into::into)
                .and_then(|exe| match exe.parent() {
                    Some(source) => service::deploy_files(source, &bin, &selection.files()),
                    None => Err(CoreError::MissingDirectory("setup")),
                })
        }
        // What Windows protects stays as it is, and is only written to the log.
        Step::Debloat => debloat::apply().map(drop),
        Step::ContextMenu => {
            config::update(|settings| settings.context_menu.mode = ContextMenuMode::Rexplorer)
                .map(drop)
        }
        Step::TaskManager => {
            service::set_taskmgr_ifeo_debugger(&bin.join(service::TASKMGR_EXE_NAME))
        }
        Step::Service => service::install_and_start_service(
            service::SERVICE_NAME,
            service::SERVICE_DISPLAY_NAME,
            &bin.join(service::SERVICE_EXE_NAME),
        )
        .and_then(|()| {
            [
                (Component::Windows, Target::Dwm),
                (Component::Logon, Target::Logon),
                (Component::Logon, Target::Lock),
            ]
            .into_iter()
            .filter(|(component, _)| selection.contains(*component))
            .try_for_each(|(_, target)| ipc::enable(target))
        }),
        // For this account only: `explorer.exe` stays the desktop of the PC, to come back to.
        Step::Shell => takeover::register(&bin.join(service::SHELL_EXE_NAME)),
        Step::Welcome => session::schedule_welcome(&bin.join(service::SETUP_EXE_NAME)),
    }
    .map_err(|err| match err {
        CoreError::RestoreDisabled => text
            .restore_disabled
            .replace("{}", text.restore_point.title),
        err => err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use iced::futures::StreamExt;
    use iced::futures::executor::block_on;

    use super::*;
    use crate::plan::Component;

    #[test]
    fn simulation_reports_every_step_in_order() {
        let selection = Selection::from_components(&[Component::Debloat]);
        let steps = selection.steps().len();
        let events: Vec<_> = block_on(install(selection, Language::English, true).collect());
        assert_eq!(events.len(), steps * 2 + 1);
        assert!(matches!(events[0], Event::Started(0)));
        assert!(matches!(events.last(), Some(Event::Completed)));
    }
}
