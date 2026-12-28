//! Finds files by name while the person types, in a folder and everything below it, or on the
//! whole PC.
//!
//! Names come from the index of `rexplorer-svc`, or from [`crate::index`] for the drives it does
//! not look after. The disk is only touched for the size and the date of the files shown.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::{UnboundedReceiver, unbounded};
use rexplorer_core::i18n::Language;
use rexplorer_core::search::pipe::Client;
use rexplorer_core::search::{Answer, Hit, MAX_RESULTS, Request};

use crate::folder::{Entry, Kinds};
use crate::index;

/// How often results grow while a drive is being read.
const GROW: Duration = Duration::from_millis(300);
/// How often finished results follow the changes made on the PC.
const FOLLOW: Duration = Duration::from_secs(2);
/// How often a waiting search checks whether it is still needed.
const PATIENCE: Duration = Duration::from_millis(50);

/// Everything found so far, in place of the previous results.
#[derive(Debug, Clone)]
pub struct Results {
    pub entries: Vec<Entry>,
    /// There are more of them than can be shown.
    pub more: bool,
    /// Nothing is left to read.
    pub done: bool,
}

/// Searches `folder`, or every one of `drives` when there is none. Goes on following the changes
/// until the receiver is dropped.
pub fn start(
    folder: Option<PathBuf>,
    drives: Vec<PathBuf>,
    text: &str,
    show_hidden: bool,
    language: Language,
) -> UnboundedReceiver<Results> {
    let (sender, receiver) = unbounded();
    let text = text.to_owned();
    thread::spawn(move || {
        let place = folder.map(Place::new);
        let request = Request {
            text,
            folder: place.as_ref().map(|place| place.real.clone()),
            hidden: show_hidden,
            limit: MAX_RESULTS,
        };
        let mut kinds = Kinds::default();
        let mut shown: Option<(Vec<Hit>, bool)> = None;
        while !sender.is_closed() {
            let answer = ask(&request, &drives);
            let done = answer.reading.is_empty();
            if sender.is_closed() {
                return;
            }
            if shown
                .as_ref()
                .is_none_or(|(hits, was_done)| *hits != answer.hits || *was_done != done)
            {
                let results = Results {
                    entries: entries(&answer.hits, place.as_ref(), language, &mut kinds),
                    more: answer.more,
                    done,
                };
                if sender.unbounded_send(results).is_err() {
                    return;
                }
                shown = Some((answer.hits, done));
            }
            let asked = Instant::now();
            while asked.elapsed() < if done { FOLLOW } else { GROW } && !sender.is_closed() {
                thread::sleep(PATIENCE);
            }
        }
    });
    receiver
}

/// Folder searched. It may be reached through a link, which indexes do not follow.
struct Place {
    shown: PathBuf,
    real: PathBuf,
}

impl Place {
    fn new(shown: PathBuf) -> Self {
        let real = std::fs::canonicalize(&shown)
            .ok()
            .and_then(|path| {
                let path = path.to_string_lossy().into_owned();
                let path = path.strip_prefix(r"\\?\")?;
                Some(match path.strip_prefix(r"UNC\") {
                    Some(share) => PathBuf::from(format!(r"\\{share}")),
                    None => PathBuf::from(path),
                })
            })
            .unwrap_or_else(|| shown.clone());
        Self { shown, real }
    }

    /// Path as seen from the folder on screen.
    fn seen(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.real)
            .map_or_else(|_| path.to_path_buf(), |rest| self.shown.join(rest))
    }
}

/// Drive or network share that holds `path`.
fn root(path: &Path) -> PathBuf {
    path.components()
        .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        .collect()
}

fn ask(request: &Request, drives: &[PathBuf]) -> Answer {
    let mut answer = ask_service(request).unwrap_or_default();
    let wanted = match &request.folder {
        Some(folder) => vec![root(folder)],
        None => drives.to_vec(),
    };
    for root in wanted {
        if !answer.drives.contains(&root) {
            answer.merge(index::search(&root, request), request.limit);
        }
    }
    answer
}

/// Asks `rexplorer-svc`, if it is there.
fn ask_service(request: &Request) -> Option<Answer> {
    static CLIENT: Mutex<Option<Client>> = Mutex::new(None);
    let mut client = CLIENT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(answer) = client.as_mut().and_then(|client| client.ask(request).ok()) {
        return Some(answer);
    }
    // Never connected, or the service was restarted since.
    *client = Client::connect().ok();
    client.as_mut()?.ask(request).ok()
}

/// Reads the size and the date of the files found.
fn entries(
    hits: &[Hit],
    place: Option<&Place>,
    language: Language,
    kinds: &mut Kinds,
) -> Vec<Entry> {
    let read = |hits: &[Hit]| -> Vec<_> {
        hits.iter()
            .filter_map(|hit| {
                let path = place.map_or_else(|| hit.path.clone(), |place| place.seen(&hit.path));
                // Gone since: left out.
                let metadata = path.symlink_metadata().ok()?;
                Some((path, metadata))
            })
            .collect()
    };
    let found: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = hits
            .chunks(hits.len().div_ceil(8).max(100))
            .map(|hits| scope.spawn(move || read(hits)))
            .collect();
        threads
            .into_iter()
            .filter_map(|thread| thread.join().ok())
            .flatten()
            .collect()
    });
    found
        .into_iter()
        .map(|(path, metadata)| {
            let origin = path.parent().map(Path::to_path_buf);
            let mut entry = Entry::new(path, &metadata, language, kinds);
            entry.origin = origin;
            entry
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::Sandbox;
    use iced::futures::{StreamExt, executor::block_on};

    #[test]
    fn finds_files_in_subfolders() {
        let sandbox = Sandbox::new("search");
        let below = sandbox.0.join("a").join("b");
        std::fs::create_dir_all(&below).expect("create");
        std::fs::write(below.join("Holiday Photo.TXT"), "hello").expect("write");
        std::fs::write(sandbox.0.join("other.txt"), "").expect("write");
        let mut results = start(
            Some(sandbox.0.clone()),
            Vec::new(),
            "photo hol",
            false,
            Language::English,
        );
        let last = block_on(async {
            loop {
                let results = results.next().await.expect("results");
                if results.done {
                    return results;
                }
            }
        });
        assert_eq!(last.entries.len(), 1);
        assert_eq!(last.entries[0].origin.as_deref(), Some(below.as_path()));
        assert_eq!(last.entries[0].size, Some(5));
        assert!(!last.more);
    }

    #[test]
    fn knows_the_drive_of_a_path() {
        assert_eq!(root(Path::new(r"C:\a\b")), Path::new(r"C:\"));
        assert_eq!(
            root(Path::new(r"\\server\share\a")),
            Path::new(r"\\server\share\")
        );
    }
}
