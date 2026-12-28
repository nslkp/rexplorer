//! Index of every NTFS drive, behind the search of the file manager.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use rexplorer_core::Result;
use rexplorer_core::search::ntfs::{self, Volume};
use rexplorer_core::search::pipe::{self, Allowed};
use rexplorer_core::search::{Answer, Hit, MAX_RESULTS, Query, Request};

/// Pause between two looks at the journals. Each search also takes one, so this only keeps the
/// backlog short.
const FOLLOW: Duration = Duration::from_secs(5);
/// Pause before reading again a drive that could not be followed.
const READ_AGAIN: Duration = Duration::from_secs(300);
/// New drives are looked for this often.
const LOOK: Duration = Duration::from_secs(30);

struct Drive {
    root: PathBuf,
    /// `None` until it has been read.
    volume: Mutex<Option<Volume>>,
}

type Drives = Arc<RwLock<Vec<Arc<Drive>>>>;

/// Reads the drives in the background and answers searches, for as long as the process lives.
///
/// # Errors
/// Returns an error when the pipe cannot be created.
pub fn serve() -> Result<()> {
    let drives = Drives::default();
    let watched = Arc::clone(&drives);
    thread::spawn(move || watch_drives(&watched));
    pipe::serve(move |request, allowed| search(&drives, request, allowed))
}

fn watch_drives(drives: &Drives) {
    loop {
        let present = ntfs::drives();
        let mut known = drives.write().unwrap_or_else(PoisonError::into_inner);
        known.retain(|drive| present.contains(&drive.root));
        for root in present {
            if known.iter().all(|drive| drive.root != root) {
                let drive = Arc::new(Drive {
                    root,
                    volume: Mutex::new(None),
                });
                known.push(Arc::clone(&drive));
                thread::spawn(move || follow(&drive));
            }
        }
        drop(known);
        thread::sleep(LOOK);
    }
}

/// Keeps one drive up to date until it is unplugged.
fn follow(drive: &Arc<Drive>) {
    loop {
        // Only this thread is left holding it: the drive is gone.
        if Arc::strong_count(drive) == 1 {
            return;
        }
        let started = Instant::now();
        // Read apart, so that searches go on with the former index meanwhile.
        let pause = match Volume::read(&drive.root) {
            Ok(volume) => {
                tracing::info!(
                    drive = %drive.root.display(),
                    names = volume.index().len(),
                    elapsed = ?started.elapsed(),
                    "Drive ready for searches"
                );
                *lock(&drive.volume) = Some(volume);
                match ntfs::links(&drive.root) {
                    Ok(links) => {
                        tracing::info!(
                            drive = %drive.root.display(),
                            files = links.len(),
                            elapsed = ?started.elapsed(),
                            "Files in several places known"
                        );
                        if let Some(volume) = lock(&drive.volume).as_mut() {
                            volume.add_links(&links);
                        }
                    }
                    Err(err) => tracing::warn!(%err, "Files in several places unknown"),
                }
                loop {
                    thread::sleep(FOLLOW);
                    if Arc::strong_count(drive) == 1 {
                        return;
                    }
                    let mut volume = lock(&drive.volume);
                    if let Err(err) = volume.as_mut().map(Volume::update).transpose() {
                        tracing::info!(%err, "Drive has to be read again");
                        break;
                    }
                }
                // Without a journal, reading again and again would wear the drive.
                READ_AGAIN.saturating_sub(started.elapsed())
            }
            Err(err) => {
                tracing::warn!(%err, drive = %drive.root.display(), "Drive not readable");
                READ_AGAIN
            }
        };
        thread::sleep(pause);
    }
}

fn search(drives: &Drives, request: &Request, allowed: &mut Allowed<'_>) -> Answer {
    let limit = request.limit.min(MAX_RESULTS);
    let mut all = Answer::default();
    let drives = drives
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let query = Query::parse(&request.text);
    for drive in drives {
        let mut answer = Answer {
            drives: vec![drive.root.clone()],
            ..Answer::default()
        };
        let concerned = request
            .folder
            .as_ref()
            .is_none_or(|folder| folder.starts_with(&drive.root));
        if let Some(query) = query.as_ref().filter(|_| concerned) {
            match lock(&drive.volume).as_mut() {
                Some(volume) => {
                    // What was created a second ago is found too.
                    let _ = volume.update();
                    look_in(volume, query, request, limit, allowed, &mut answer);
                }
                None => answer.reading.push(drive.root.clone()),
            }
        }
        all.merge(answer, limit);
    }
    all
}

fn look_in(
    volume: &Volume,
    query: &Query,
    request: &Request,
    limit: usize,
    allowed: &mut Allowed<'_>,
    answer: &mut Answer,
) {
    let index = volume.index();
    let folder = match &request.folder {
        None => None,
        Some(folder) => match index.locate(folder) {
            Some(folder) => Some(folder),
            None => return,
        },
    };
    // Some may be refused to the person asking: with only the best ones, the list could end short.
    let (found, _) = index.find(query, folder, request.hidden, usize::MAX);
    for found in found {
        let Some(path) = index.path(found.item) else {
            continue;
        };
        if !path.parent().is_some_and(&mut *allowed) {
            continue;
        }
        if answer.hits.len() == limit {
            answer.more = true;
            return;
        }
        answer.hits.push(Hit {
            path,
            is_dir: index.is_dir(found.item),
            rank: found.rank,
        });
    }
}

fn lock(volume: &Mutex<Option<Volume>>) -> std::sync::MutexGuard<'_, Option<Volume>> {
    volume.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Checks the search from a terminal: `rexplorer-svc search`.
pub fn run_alone() -> Result<()> {
    if ntfs::drives().first().is_some_and(|drive| !can_read(drive)) {
        return Err(rexplorer_core::CoreError::InvalidArgument(
            "the search needs a terminal run as administrator",
        ));
    }
    println!("Search ready. Keep this window open; Ctrl+C stops it.");
    serve()
}

fn can_read(drive: &Path) -> bool {
    let root = drive.to_string_lossy();
    std::fs::File::open(format!(r"\\.\{}", root.trim_end_matches('\\'))).is_ok()
}
