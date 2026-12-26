//! Keeps each DLL in the processes the user chose, and out of them at the first problem.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use rexplorer_core::ipc::{Answer, BlockReason, Request, Target, TargetStatus};
use rexplorer_core::service::{DWM_DLL_NAME, LOGON_DLL_NAME, file_build};

use crate::contract::{self, Symbols};
use crate::guard::{Guard, is_crash};
use crate::inject::{self, Process};
use crate::symbols;

/// A process that runs this long with our DLL is considered stable.
const TRIAL: Duration = Duration::from_secs(60);

const LOCK_FOLDER: &str = r"SystemApps\Microsoft.LockApp_cw5n1h2txyewy";

/// Pause before looking for the functions again, doubled after each failure.
const FIRST_RETRY: Duration = Duration::from_mins(1);
const LAST_RETRY: Duration = Duration::from_hours(1);

/// Search for the functions of `udwm.dll`, done aside because it may need the Internet.
enum Search {
    /// This target needs none.
    Useless,
    Waiting {
        until: Instant,
        pause: Duration,
    },
    Running {
        answer: Receiver<rexplorer_core::Result<Option<Symbols>>>,
        pause: Duration,
    },
    Found(Symbols),
}

struct Loaded {
    process: Process,
    since: Instant,
}

struct Watched {
    target: Target,
    program: &'static str,
    image: PathBuf,
    dll: PathBuf,
    /// Versions of Windows and of the DLL. A failure is only remembered for these.
    versions: String,
    guard: Guard,
    search: Search,
    loaded: Vec<Loaded>,
    /// Processes not to look at again, such as another program with the same name.
    ignored: Vec<u32>,
}

pub struct Manager(Vec<Watched>);

impl Manager {
    /// `system` is the folder of Windows programs, `own` the one of ours.
    pub fn new(system: &Path, own: &Path) -> Self {
        Self(
            Target::ALL
                .into_iter()
                .map(|target| {
                    let mut watched = Watched::new(target, system, own);
                    watched.guard.recover();
                    watched.save();
                    watched
                })
                .collect(),
        )
    }

    /// Looks at the processes once. Call it every second or so.
    pub fn tick(&mut self) {
        for watched in &mut self.0 {
            watched.tick();
        }
    }

    pub fn answer(&mut self, request: Request) -> Answer {
        let (chosen, enabled) = match request {
            Request::Status => return Ok(self.status()),
            Request::Enable(target) => (target, true),
            Request::Disable(target) => (target, false),
        };
        for watched in self.0.iter_mut().filter(|other| other.target == chosen) {
            watched.set_enabled(enabled)?;
        }
        Ok(self.status())
    }

    /// Gives everything back to Windows, before the service stops.
    pub fn stop(&mut self) {
        for watched in &mut self.0 {
            if let Err(err) = watched.release() {
                tracing::error!(%err, target = %watched.target, "A DLL stays loaded");
            }
            // An ordinary stop is not an interrupted attempt.
            if watched.guard.succeed() {
                watched.save();
            }
        }
    }

    fn status(&self) -> Vec<TargetStatus> {
        self.0
            .iter()
            .map(|watched| TargetStatus {
                target: watched.target,
                enabled: watched.guard.enabled,
                processes: watched
                    .loaded
                    .iter()
                    .map(|other| other.process.id)
                    .collect(),
                searching: watched.guard.allows(&watched.versions)
                    && matches!(
                        watched.search,
                        Search::Waiting { .. } | Search::Running { .. }
                    ),
                blocked: watched.guard.blocked(&watched.versions).cloned(),
            })
            .collect()
    }
}

impl Watched {
    fn new(target: Target, system: &Path, own: &Path) -> Self {
        let (program, dll, parts): (_, _, &[&str]) = match target {
            Target::Dwm => (
                "dwm.exe",
                DWM_DLL_NAME,
                &["dwm.exe", "udwm.dll", "dwmcore.dll"],
            ),
            Target::Logon => (
                "LogonUI.exe",
                LOGON_DLL_NAME,
                &["LogonUI.exe", "LogonController.dll", "Windows.UI.Logon.dll"],
            ),
            Target::Lock => ("LockApp.exe", LOGON_DLL_NAME, &["LockApp.exe"]),
        };
        let dll = own.join(dll);
        // Applications of Windows are next to `System32`.
        let folder = match target {
            Target::Lock => system.with_file_name(LOCK_FOLDER),
            _ => system.to_path_buf(),
        };
        let mut versions: Vec<String> = parts
            .iter()
            .map(|part| {
                let version = file_build(&folder.join(part));
                format!("{part} {}", version.as_deref().unwrap_or("?"))
            })
            .collect();
        // Our DLL has no version resource: its size and date tell two builds apart.
        if let Ok(file) = std::fs::metadata(&dll) {
            let date = file
                .modified()
                .ok()
                .and_then(|date| date.duration_since(std::time::UNIX_EPOCH).ok())
                .unwrap_or_default();
            versions.push(format!("rexplorer {} {}", file.len(), date.as_secs()));
        }
        Self {
            target,
            program,
            image: folder.join(program),
            dll,
            versions: versions.join(", "),
            guard: Guard::load(target),
            search: match target {
                Target::Dwm => Search::Waiting {
                    until: Instant::now(),
                    pause: FIRST_RETRY,
                },
                Target::Logon | Target::Lock => Search::Useless,
            },
            loaded: Vec::new(),
            ignored: Vec::new(),
        }
    }

    fn save(&self) -> bool {
        self.guard
            .save(self.target)
            .inspect_err(|err| tracing::error!(%err, target = %self.target, "State not saved"))
            .is_ok()
    }

    fn set_enabled(&mut self, enabled: bool) -> Result<(), String> {
        if !enabled {
            self.release().map_err(|err| err.to_string())?;
        }
        self.guard.set_enabled(enabled);
        self.ignored.clear();
        if !self.save() {
            return Err("the choice could not be saved".to_owned());
        }
        tracing::info!(target = %self.target, enabled, "Choice changed");
        Ok(())
    }

    fn tick(&mut self) {
        self.check_loaded();
        if !self.guard.allows(&self.versions) || !self.ready() {
            return;
        }
        let running = match inject::processes_named(self.program) {
            Ok(running) => running,
            Err(err) => {
                tracing::warn!(%err, "Could not list the processes");
                return;
            }
        };
        self.ignored.retain(|id| running.contains(id));
        for id in running {
            let known = self.ignored.contains(&id)
                || self.loaded.iter().any(|other| other.process.id == id);
            if !known && self.guard.allows(&self.versions) {
                self.attach(id);
            }
        }
    }

    /// Moves the search forward. Returns whether the DLL has all it needs.
    fn ready(&mut self) -> bool {
        match &self.search {
            Search::Useless | Search::Found(_) => return true,
            Search::Waiting { until, pause } => {
                if Instant::now() >= *until {
                    let pause = *pause;
                    let (sender, answer) = mpsc::channel();
                    let library = self.image.with_file_name("udwm.dll");
                    thread::spawn(move || {
                        let _ = sender.send(symbols::find(&library));
                    });
                    self.search = Search::Running { answer, pause };
                }
            }
            Search::Running { answer, pause } => {
                let pause = *pause;
                match answer.try_recv() {
                    Err(TryRecvError::Empty) => {}
                    Ok(Ok(Some(symbols))) => {
                        self.search = Search::Found(symbols);
                        return true;
                    }
                    Ok(Ok(None)) => {
                        self.search = Search::Waiting {
                            until: Instant::now(),
                            pause: FIRST_RETRY,
                        };
                        self.give_up(BlockReason::UnsupportedWindows);
                    }
                    other => {
                        if let Ok(Err(err)) = other {
                            tracing::warn!(%err, "Functions of Windows not found yet");
                        }
                        self.search = Search::Waiting {
                            until: Instant::now() + pause,
                            pause: (pause * 2).min(LAST_RETRY),
                        };
                    }
                }
            }
        }
        false
    }

    /// Follows the processes that hold the DLL.
    fn check_loaded(&mut self) {
        let mut crashed = None;
        self.loaded.retain(|other| {
            let code = other.process.exit_code();
            crashed = crashed.or(code.filter(|code| is_crash(*code)));
            code.is_none()
        });
        if let Some(code) = crashed {
            tracing::error!(target = %self.target, code = format!("{code:#010x}"), "Crash");
            self.give_up(BlockReason::Crashed);
        } else if self
            .loaded
            .iter()
            .all(|other| other.since.elapsed() >= TRIAL)
            && self.guard.succeed()
        {
            self.save();
        }
    }

    fn attach(&mut self, id: u32) {
        let process = match Process::open(id, &self.image) {
            Ok(Some(process)) => process,
            other => {
                if let Err(err) = other {
                    tracing::warn!(%err, id, target = %self.target, "Process out of reach");
                }
                self.ignored.push(id);
                return;
            }
        };
        // Nothing runs in an application on hold: it is seen to when it comes back.
        if self.target == Target::Lock && process.is_frozen() {
            return;
        }
        self.guard.begin(&self.versions);
        if !self.save() {
            // Without a trace of the attempt, nothing would stop a crash from repeating.
            self.guard.succeed();
            return;
        }
        let symbols = match &self.search {
            Search::Found(symbols) => Some(symbols),
            _ => None,
        };
        match process.attach(&self.dll, symbols) {
            Ok(contract::DONE) => {
                tracing::info!(id, target = %self.target, "DLL in place");
                self.loaded.push(Loaded {
                    process,
                    since: Instant::now(),
                });
            }
            Ok(contract::UNSUPPORTED) => {
                tracing::warn!(target = %self.target, versions = self.versions, "Unknown Windows");
                self.give_up(BlockReason::UnsupportedWindows);
            }
            Ok(contract::FAILED) => {
                self.give_up(BlockReason::Failed(
                    "the hooks could not be placed".to_owned(),
                ));
            }
            Ok(code) => self.give_up(BlockReason::Failed(format!("code {code}"))),
            Err(err) => match process.exit_code() {
                Some(code) if is_crash(code) => self.give_up(BlockReason::Crashed),
                // It closed on its own in the meantime, as the sign-in screen often does.
                Some(_) => {
                    if self.guard.succeed() {
                        self.save();
                    }
                }
                // It was put on hold in the middle: the next one will do.
                None if close_if_frozen(self.target, &process) => {
                    if self.guard.succeed() {
                        self.save();
                    }
                }
                None => self.give_up(BlockReason::Failed(err.to_string())),
            },
        }
    }

    fn give_up(&mut self, reason: BlockReason) {
        tracing::warn!(target = %self.target, ?reason, "Left to Windows");
        self.guard.fail(&self.versions, reason);
        self.save();
        if let Err(err) = self.release() {
            tracing::error!(%err, target = %self.target, "A DLL stays loaded");
        }
    }

    /// Takes the DLL out of every process. Those that refuse stay listed.
    fn release(&mut self) -> rexplorer_core::Result<()> {
        let mut result = Ok(());
        let (dll, target) = (&self.dll, self.target);
        self.loaded.retain(|other| {
            if other.process.exit_code().is_some() || close_if_frozen(target, &other.process) {
                return false;
            }
            if let Some(code) = other.process.trouble(dll) {
                tracing::warn!(target = %self.target, "Some of the look was refused: {code:#x}");
            }
            match other.process.detach(dll) {
                Ok(()) => false,
                Err(err) => {
                    result = Err(err);
                    true
                }
            }
        });
        result
    }
}

/// Closes the lock screen while Windows keeps it on hold, unseen: our DLL cannot answer there.
/// Windows does the same when it needs memory, and starts a new one at the next lock.
fn close_if_frozen(target: Target, process: &Process) -> bool {
    target == Target::Lock && process.is_frozen() && process.close().is_ok()
}
