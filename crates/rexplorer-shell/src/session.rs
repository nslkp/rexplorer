//! Guardian of the session, when Rexplorer replaces `explorer.exe`.
//!
//! It starts `explorer.exe` as a hidden engine, then the interface, and watches both. When one keeps
//! failing, the guardian gives the session back to `explorer.exe`, now and for the next sign-ins.
//! Quitting only does it now.

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::thread;
use std::time::{Duration, Instant};

use rexplorer_core::desktop::engine::{self, Engine};
use rexplorer_core::process::ChildGroup;
use rexplorer_core::{session, takeover};

/// Argument of the interface when `explorer.exe` is hidden.
pub const REPLACE_ARGUMENT: &str = "--replace";
const TICK: Duration = Duration::from_millis(200);

/// Why the desktop stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The user chose to quit, or is signing out.
    Wanted,
    Failures,
}

/// Remembers the last failures.
#[derive(Debug, Default)]
struct Failures(VecDeque<Instant>);

impl Failures {
    const LIMIT: usize = 3;
    const PERIOD: Duration = Duration::from_secs(60);

    /// Adds one, and tells whether it is one too many.
    fn add(&mut self, now: Instant) -> bool {
        self.0.push_back(now);
        while self
            .0
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) > Self::PERIOD)
        {
            self.0.pop_front();
        }
        self.0.len() >= Self::LIMIT
    }
}

/// Watches over the session until it ends, or until `explorer.exe` takes it back.
pub fn guard() -> ExitCode {
    if engine::is_desktop_taken() {
        tracing::error!("Windows already has a desktop: nothing was started");
        return ExitCode::FAILURE;
    }
    let result = std::env::current_exe().and_then(|exe| watch(&exe));
    if session::is_ending() {
        return ExitCode::SUCCESS;
    }
    tracing::warn!(?result, "Giving the desktop back to Windows");
    // After a mere "quit", Rexplorer comes back at the next sign-in.
    if !matches!(result, Ok(End::Wanted))
        && let Err(err) = takeover::unregister()
    {
        tracing::error!(%err, "The next sign-in will try Rexplorer again");
    }
    if let Err(err) = engine::give_back() {
        tracing::error!(%err, "Some settings of the task bar were not put back");
    }
    if engine::is_desktop_taken() {
        return ExitCode::SUCCESS;
    }
    match engine::start_explorer() {
        Ok(()) => ExitCode::SUCCESS,
        // Windows starts the desktop of the session again after a failure.
        Err(err) => {
            tracing::error!(%err, "Could not start explorer.exe");
            ExitCode::FAILURE
        }
    }
}

/// Runs the desktop until it ends. The interface is gone by then.
fn watch(exe: &Path) -> io::Result<End> {
    let mut engine = Engine::start().map_err(io::Error::other)?;
    // Dies with the guardian, unlike the applications that the user starts.
    let group = ChildGroup::new().map_err(io::Error::other)?;
    let start = || {
        let child = Command::new(exe).arg(REPLACE_ARGUMENT).spawn()?;
        group.add(&child).map_err(io::Error::other)?;
        io::Result::Ok(child)
    };

    let mut failures = Failures::default();
    let mut interface = start()?;
    loop {
        thread::sleep(TICK);
        let status = interface.try_wait()?;
        // Everything stops at sign-out: not a failure.
        if session::is_ending() || status.is_some_and(|status| status.success()) {
            return Ok(End::Wanted);
        }
        let is_new_engine = status.is_none() && engine.check().map_err(io::Error::other)?;
        if is_new_engine {
            // The new one knows nothing of the edges kept for the bars, nor of the icons.
            interface.kill()?;
            interface.wait()?;
        }
        if is_new_engine || status.is_some() {
            tracing::warn!(?status, is_new_engine, "A part of the desktop stopped");
            if failures.add(Instant::now()) {
                return Ok(End::Failures);
            }
            interface = start()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_close_failures_give_up() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut rare = Failures::default();
        for index in 0..10 {
            assert!(!rare.add(after(index * 40)));
        }
        let mut often = Failures::default();
        assert!(!often.add(after(0)));
        assert!(!often.add(after(5)));
        assert!(often.add(after(10)));
    }
}
