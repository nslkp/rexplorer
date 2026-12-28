//! Rexplorer `NT AUTHORITY\SYSTEM` background service: loads our `user-mode` DLLs into `dwm.exe`,
//! `LogonUI.exe` and `LockApp.exe` when the user asks for it, and gives them back to Windows at the first
//! problem. It also keeps the names of every file in memory for the search of the file manager.
//!
//! Started by Windows without arguments. An administrator can also talk to the running service:
//! `rexplorer-svc status`, `enable dwm`, `disable logon`.

mod contract;
mod guard;
mod inject;
mod manager;
mod search;
mod symbols;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use rexplorer_core::ipc::{self, Answer, Request, Target};
use rexplorer_core::{CoreError, Result, logs, paths, service};
use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{HSTRING, PWSTR};

use crate::manager::Manager;

/// Pause between two looks at the running processes.
const TICK: Duration = Duration::from_secs(1);
/// Time Windows gives the service to unload its DLLs.
const STOP_HINT_MS: u32 = 15_000;

const USAGE: &str = "\
Usage: rexplorer-svc <COMMAND>

  status                     Shows what the service does
  enable <dwm|logon|lock>    Turns a restyled part on
  disable <dwm|logon|lock>   Gives it back to Windows
  search                     Only runs the file search, without installing anything

The terminal must be run as administrator and, except for `search`, the service must be
installed and running.";

enum Command {
    Stop,
    Ask(Request, Sender<Answer>),
}

static COMMANDS: OnceLock<Sender<Command>> = OnceLock::new();

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    if arguments.is_empty() && run_as_service().is_ok() {
        return ExitCode::SUCCESS;
    }
    if arguments == ["search"] {
        return match search::run_alone() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(request) = parse(&arguments) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match ipc::ask(request) {
        Ok(Ok(targets)) => {
            for target in targets {
                println!(
                    "{} enabled: {} processes: {:?} searching: {} blocked: {:?}",
                    target.target,
                    target.enabled,
                    target.processes,
                    target.searching,
                    target.blocked
                );
            }
            ExitCode::SUCCESS
        }
        Ok(Err(err)) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("The service cannot be reached: {err}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn parse(arguments: &[&str]) -> Option<Request> {
    let target = |name: &str| Target::ALL.into_iter().find(|target| target.name() == name);
    match arguments {
        ["status"] => Some(Request::Status),
        ["enable", name] => target(name).map(Request::Enable),
        ["disable", name] => target(name).map(Request::Disable),
        _ => None,
    }
}

/// Hands the process over to Windows until the service stops. Fails when it was not Windows that
/// started it.
fn run_as_service() -> windows::core::Result<()> {
    let mut name: Vec<u16> = service::SERVICE_NAME.encode_utf16().chain([0]).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: The table ends with an empty entry, and outlives the call.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
}

unsafe extern "system" fn service_main(_count: u32, _arguments: *mut PWSTR) {
    let _ = logs::init(&logs::LogConfig {
        console: false,
        ..logs::LogConfig::for_app(service::SERVICE_NAME)
    });
    let (sender, commands) = mpsc::channel();
    let _ = COMMANDS.set(sender.clone());
    // SAFETY: `on_control` is a static function that needs no context.
    let handle = unsafe {
        RegisterServiceCtrlHandlerExW(
            &HSTRING::from(service::SERVICE_NAME),
            Some(on_control),
            None,
        )
    };
    let handle = match handle {
        Ok(handle) => handle,
        Err(err) => {
            tracing::error!(%err, "Windows refused the service");
            return;
        }
    };

    report(handle, SERVICE_START_PENDING, 0);
    let code = match prepare() {
        Ok(mut manager) => {
            thread::spawn(move || answer_requests(&sender));
            thread::spawn(|| {
                // The rest of the service works without it, and so does the file manager.
                if let Err(err) = search::serve() {
                    tracing::error!(%err, "The search cannot receive requests");
                }
            });
            report(handle, SERVICE_RUNNING, 0);
            loop {
                match commands.recv_timeout(TICK) {
                    Ok(Command::Ask(request, answer)) => {
                        let _ = answer.send(manager.answer(request));
                    }
                    Err(RecvTimeoutError::Timeout) => manager.tick(),
                    Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            report(handle, SERVICE_STOP_PENDING, 0);
            manager.stop();
            0
        }
        Err(err) => {
            tracing::error!(%err, "The service cannot work");
            1
        }
    };
    report(handle, SERVICE_STOPPED, code);
}

fn prepare() -> Result<Manager> {
    let own = std::env::current_exe()?;
    let own = own
        .parent()
        .ok_or(CoreError::MissingDirectory("service folder"))?;
    // Our DLLs end up in system processes: they must come from a folder that only administrators
    // can change.
    if !own
        .as_os_str()
        .eq_ignore_ascii_case(paths::bin_dir()?.as_os_str())
    {
        return Err(CoreError::InvalidArgument(
            "the service only runs from the Program Files folder",
        ));
    }
    inject::allow_system_processes()?;
    Ok(Manager::new(&system_directory()?, own))
}

fn system_directory() -> Result<PathBuf> {
    let mut buffer = [0_u16; 260];
    // SAFETY: Writes at most the length of `buffer`.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) };
    usize::try_from(len)
        .ok()
        .and_then(|len| buffer.get(..len))
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(String::from_utf16_lossy(path)))
        .ok_or(CoreError::MissingDirectory("System32"))
}

fn answer_requests(commands: &Sender<Command>) {
    let served = ipc::serve(|request| {
        let (sender, answer) = mpsc::channel();
        commands
            .send(Command::Ask(request, sender))
            .map_err(|err| err.to_string())?;
        answer.recv().map_err(|err| err.to_string())?
    });
    if let Err(err) = served {
        tracing::error!(%err, "The service cannot receive requests");
    }
}

unsafe extern "system" fn on_control(
    control: u32,
    _event: u32,
    _data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Some(commands) = COMMANDS.get() {
                let _ = commands.send(Command::Stop);
            }
            NO_ERROR.0
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR.0,
        _ => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}

fn report(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit_code,
        dwWaitHint: if state == SERVICE_STOP_PENDING {
            STOP_HINT_MS
        } else {
            0
        },
        ..SERVICE_STATUS::default()
    };
    // SAFETY: `handle` belongs to this service and `status` is valid.
    if let Err(err) = unsafe { SetServiceStatus(handle, &raw const status) } {
        tracing::warn!(%err, "Windows did not take the new state");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_recognized() {
        assert_eq!(parse(&["status"]), Some(Request::Status));
        assert_eq!(
            parse(&["enable", "dwm"]),
            Some(Request::Enable(Target::Dwm))
        );
        assert_eq!(
            parse(&["disable", "logon"]),
            Some(Request::Disable(Target::Logon))
        );
        assert_eq!(parse(&["enable", "explorer"]), None);
        assert_eq!(parse(&[]), None);
    }
}
