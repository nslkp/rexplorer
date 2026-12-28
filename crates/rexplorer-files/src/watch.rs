//! Notices changes made to the folder on screen by any program.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use notify::{EventKind, RecursiveMode, Watcher};

/// Changes arriving within this delay are reported once.
const CALM: Duration = Duration::from_millis(200);
/// How often an idle watcher checks whether it is still needed.
const PATIENCE: Duration = Duration::from_millis(500);

#[allow(clippy::ptr_arg)] // Signature expected by `Subscription::run_with`.
/// Reports `folder` each time something changes directly inside it, until the receiver is dropped.
pub fn changes(folder: &PathBuf) -> UnboundedReceiver<PathBuf> {
    let (sender, receiver) = unbounded();
    let folder = folder.clone();
    thread::spawn(move || {
        if let Err(err) = watch(&folder, &sender) {
            // The list still refreshes with F5 and after each action.
            tracing::debug!(%err, "Folder cannot be watched");
        }
    });
    receiver
}

fn watch(folder: &Path, changed: &UnboundedSender<PathBuf>) -> notify::Result<()> {
    let (events, received) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(events)?;
    watcher.watch(folder, RecursiveMode::NonRecursive)?;
    while !changed.is_closed() {
        match received.recv_timeout(PATIENCE) {
            Ok(Ok(event)) if matches!(event.kind, EventKind::Access(_)) => {}
            Ok(_) => {
                thread::sleep(CALM);
                while received.try_recv().is_ok() {}
                let _ = changed.unbounded_send(folder.to_path_buf());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::Sandbox;
    use iced::futures::{StreamExt, executor::block_on};

    #[test]
    fn reports_a_new_file() {
        let sandbox = Sandbox::new("watch");
        let mut changes = changes(&sandbox.0);
        let file = sandbox.0.join("new.txt");
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            std::fs::write(file, "hello").expect("write");
        });
        assert_eq!(block_on(changes.next()), Some(sandbox.0.clone()));
    }
}
