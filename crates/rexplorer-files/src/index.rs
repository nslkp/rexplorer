//! Names of the drives `rexplorer-svc` does not look after: external and network drives, or all
//! of them when it is not installed.
//!
//! Folders are listed one by one in the background, the one being searched first, and kept in
//! memory for the next searches.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rexplorer_core::search::ntfs::{self, Journal, Listed};
use rexplorer_core::search::{Answer, Hit, Index, Node, Query, Request};

/// Folders listed at the same time.
const WORKERS: usize = 4;
/// A drive that cannot be followed is read again when it has not been for this long.
const STALE: Duration = Duration::from_secs(60);
/// Drives that can be unplugged are let go after this time without a search.
const IDLE: Duration = Duration::from_secs(30);

/// Number of the top folder of a drive.
const TOP: u32 = 0;

type Drives = HashMap<PathBuf, Arc<Drive>>;

static DRIVES: LazyLock<Mutex<Drives>> = LazyLock::new(Mutex::default);

/// Searches the drive `root`, reading it first if needed: the answer then says it is still being
/// read, and asking again gives more.
pub fn search(root: &Path, request: &Request) -> Answer {
    let mut answer = Answer {
        drives: vec![root.to_path_buf()],
        ..Answer::default()
    };
    let Some(query) = Query::parse(&request.text) else {
        return answer;
    };
    let drive = drive(root);
    drive.refresh();
    let mut state = drive.lock();
    state.used = Instant::now();
    let folder = request.folder.as_deref().unwrap_or(root);
    if state.prefer(folder) {
        answer.reading.push(root.to_path_buf());
        drive.start_workers(&mut state);
    }
    let index = &state.index;
    let Some(folder) = index.locate(folder) else {
        return answer;
    };
    let (found, count) = index.find(&query, Some(folder), request.hidden, request.limit);
    answer.more = count > request.limit;
    answer.hits = found
        .iter()
        .filter_map(|found| {
            Some(Hit {
                path: index.path(found.item)?,
                is_dir: index.is_dir(found.item),
                rank: found.rank,
            })
        })
        .collect();
    answer
}

fn drive(root: &Path) -> Arc<Drive> {
    let mut drives = DRIVES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(drive) = drives.get(root) {
        return Arc::clone(drive);
    }
    let is_ntfs = ntfs::drives().iter().any(|drive| drive == root);
    let drive = Arc::new(Drive {
        root: root.to_path_buf(),
        is_ntfs,
        state: Mutex::new(State::new(root, is_ntfs)),
        refreshing: Mutex::new(()),
    });
    drives.insert(root.to_path_buf(), Arc::clone(&drive));
    if !is_ntfs {
        let root = root.to_path_buf();
        thread::spawn(move || let_go_when_idle(&root));
    }
    drive
}

/// Watching a drive prevents it from being ejected.
fn let_go_when_idle(root: &Path) {
    loop {
        thread::sleep(IDLE / 4);
        let mut drives = DRIVES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(drive) = drives.get(root) else {
            return;
        };
        let mut state = drive.lock();
        if state.used.elapsed() > IDLE {
            state.waiting.clear();
            drop(state);
            drives.remove(root);
            return;
        }
    }
}

struct Drive {
    root: PathBuf,
    /// Folders are recognized by their place in the file table, and a journal tells what changes.
    is_ntfs: bool,
    state: Mutex<State>,
    /// Held while catching up with the changes.
    refreshing: Mutex<()>,
}

struct State {
    index: Index,
    /// Folders left to list, the most urgent last.
    waiting: Vec<(u32, PathBuf)>,
    /// Folders being listed.
    busy: Vec<(u32, PathBuf)>,
    /// Folders already listed.
    listed: HashSet<u32>,
    /// Folders by their place in the file table of the drive, on NTFS.
    folders: HashMap<u32, u32>,
    preferred: PathBuf,
    /// The preferred folder has been listed: no need to look for the way to it any more.
    reached: bool,
    workers: usize,
    /// Last number given.
    last: u32,
    changes: Changes,
    /// Folders whose content changed while they were being listed.
    changed: HashSet<u32>,
    started: Instant,
    used: Instant,
}

/// How a drive is followed.
enum Changes {
    Journal(Journal),
    Watcher {
        /// Stops when dropped.
        _running: RecommendedWatcher,
        events: Receiver<notify::Result<notify::Event>>,
    },
    /// It has to be read again now and then.
    Unknown,
}

impl State {
    fn new(root: &Path, is_ntfs: bool) -> Self {
        let changes = if is_ntfs {
            Journal::open(root).map(Changes::Journal)
        } else {
            watch(root)
        };
        Self {
            index: Index::new(root.to_path_buf(), TOP),
            waiting: vec![(TOP, root.to_path_buf())],
            busy: Vec::new(),
            listed: HashSet::new(),
            folders: HashMap::from([(ntfs::TOP, TOP)]),
            preferred: root.to_path_buf(),
            reached: false,
            workers: 0,
            last: TOP,
            changes: changes.unwrap_or(Changes::Unknown),
            changed: HashSet::new(),
            started: Instant::now(),
            used: Instant::now(),
        }
    }

    fn is_read(&self) -> bool {
        self.waiting.is_empty() && self.busy.is_empty()
    }

    /// Has `folder` listed before the rest. `false` once everything in it is known.
    fn prefer(&mut self, folder: &Path) -> bool {
        if self.is_read() {
            return false;
        }
        if self.preferred != folder {
            folder.clone_into(&mut self.preferred);
            self.reached = false;
            // Stable: what is inside the folder goes last, which is where work is taken from.
            self.waiting
                .sort_by_key(|(_, path)| path.starts_with(folder));
        }
        // A folder above it that is still waiting means it has not been seen yet.
        let concerns = |path: &Path| path.starts_with(folder) || folder.starts_with(path);
        self.busy.iter().any(|(_, path)| concerns(path))
            || self.waiting.iter().any(|(_, path)| concerns(path))
    }

    /// Takes the next folder to list. The way to the preferred folder comes first.
    fn next(&mut self) -> Option<(u32, PathBuf)> {
        let last = self.waiting.last()?;
        self.reached |= last.1.starts_with(&self.preferred);
        let at = if self.reached {
            self.waiting.len() - 1
        } else {
            self.waiting
                .iter()
                .rposition(|(_, path)| self.preferred.starts_with(path))
                .unwrap_or(self.waiting.len() - 1)
        };
        Some(self.waiting.swap_remove(at))
    }

    /// Adds the content of a folder. `known` are the items it was known to hold; what is left of
    /// them is gone. New folders are listed in turn.
    fn add(
        &mut self,
        parent: u32,
        path: &Path,
        items: &[Listed],
        known: &HashMap<String, u32>,
    ) -> HashSet<u32> {
        let mut present = HashSet::new();
        let (mut first, mut later) = (Vec::new(), Vec::new());
        for item in items {
            let mut number = known
                .get(&item.name)
                .copied()
                .filter(|number| self.index.is_dir(*number) == item.is_dir);
            let mut is_new = false;
            if item.is_dir && !item.is_link {
                let place = (item.record != 0)
                    .then(|| self.folders.get(&item.record).copied())
                    .flatten();
                match place.and_then(|place| Some((place, self.index.path(place)?))) {
                    Some((place, _)) if number == Some(place) => {}
                    // Moved here: what it holds comes along.
                    Some((place, former)) if former.symlink_metadata().is_err() => {
                        number = Some(place);
                    }
                    // Seen from two places, for some applications: listed only once.
                    Some(_) => {}
                    None => {
                        // Without a file table, a folder of the same name is the same folder.
                        is_new = item.record != 0 || number.is_none();
                        if is_new {
                            number = None;
                        }
                    }
                }
            }
            let number = number.unwrap_or_else(|| {
                self.last += 1;
                self.last
            });
            present.insert(number);
            self.index.set(
                number,
                Node {
                    parent,
                    name: &item.name,
                    is_dir: item.is_dir,
                    hidden: item.hidden,
                },
            );
            if is_new {
                if item.record != 0 {
                    self.folders.insert(item.record, number);
                }
                let path = path.join(&item.name);
                if path.starts_with(&self.preferred) {
                    first.push((number, path));
                } else {
                    later.push((number, path));
                }
            }
        }
        self.listed.insert(parent);
        // Urgent folders stay at the end.
        if !later.is_empty() {
            let at = self
                .waiting
                .iter()
                .rposition(|(_, path)| !path.starts_with(&self.preferred))
                .map_or(0, |at| at + 1);
            self.waiting.splice(at..at, later);
        }
        self.waiting.extend(first);
        present
    }

    /// Folders to list again. `None` when some changes were missed.
    fn take_changes(&mut self) -> Option<Vec<(u32, PathBuf)>> {
        let changed: HashSet<u32> = match &mut self.changes {
            Changes::Journal(journal) => journal
                .changed_folders()
                .ok()?
                .iter()
                .filter_map(|record| self.folders.get(record).copied())
                .collect(),
            Changes::Watcher { events, .. } => changed_folders(events, &self.index)?,
            Changes::Unknown => {
                let is_fresh = !self.is_read() || self.started.elapsed() < STALE;
                is_fresh.then(HashSet::new)?
            }
        };
        self.changed.extend(changed);
        let busy: HashSet<u32> = self.busy.iter().map(|(number, _)| *number).collect();
        let (later, now): (HashSet<u32>, HashSet<u32>) = self
            .changed
            .drain()
            .partition(|number| busy.contains(number));
        self.changed = later;
        Some(
            now.into_iter()
                // The others will be listed in their turn.
                .filter(|number| self.listed.contains(number))
                .filter_map(|number| Some((number, self.index.path(number)?)))
                .collect(),
        )
    }
}

impl Drive {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start_workers(self: &Arc<Self>, state: &mut State) {
        while state.workers < WORKERS {
            state.workers += 1;
            let drive = Arc::clone(self);
            thread::spawn(move || {
                rexplorer_core::search::yield_to_interface();
                drive.work();
            });
        }
    }

    /// Lists folders until there are none left.
    fn work(&self) {
        let mut state = self.lock();
        loop {
            let Some((number, path)) = state.next() else {
                if state.busy.is_empty() {
                    break;
                }
                // Another worker is about to bring more folders.
                drop(state);
                thread::sleep(Duration::from_millis(2));
                state = self.lock();
                continue;
            };
            state.busy.push((number, path.clone()));
            let started = state.started;
            drop(state);
            // Folders without permission are skipped.
            let items = self.list(&path).unwrap_or_default();
            state = self.lock();
            // Otherwise the drive is being read again from the start.
            if state.started == started {
                state.busy.retain(|(busy, _)| *busy != number);
                state.add(number, &path, &items, &HashMap::new());
            }
        }
        state.workers -= 1;
        if state.workers == 0 {
            state.index.shrink();
            tracing::debug!(
                drive = %self.root.display(),
                names = state.index.len(),
                elapsed = ?state.started.elapsed(),
                "Drive read"
            );
        }
    }

    fn list(&self, folder: &Path) -> Option<Vec<Listed>> {
        if self.is_ntfs {
            return ntfs::list(folder).ok();
        }
        let items = std::fs::read_dir(folder).ok()?;
        Some(items.flatten().filter_map(|item| listed(&item)).collect())
    }

    /// Catches up with what changed on the drive since the last search.
    fn refresh(self: &Arc<Self>) {
        let _alone = self
            .refreshing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut state = self.lock();
        let Some(changed) = state.take_changes() else {
            tracing::debug!(drive = %self.root.display(), "Drive read again");
            *state = State {
                workers: state.workers,
                ..State::new(&self.root, self.is_ntfs)
            };
            return;
        };
        if changed.is_empty() {
            return;
        }
        drop(state);
        let lists: Vec<_> = changed
            .into_iter()
            // A folder that cannot be read now, or is gone, keeps what is known: the change of the
            // folder above removes it.
            .filter_map(|(number, path)| {
                let items = self.list(&path)?;
                Some((number, path, items))
            })
            .collect();

        let mut state = self.lock();
        let folders: HashSet<u32> = lists.iter().map(|(number, ..)| *number).collect();
        let mut known: HashMap<u32, HashMap<String, u32>> = HashMap::new();
        for (parent, child) in state.index.children(&folders) {
            if let Some(name) = state.index.name(child) {
                let name = name.to_owned();
                known.entry(parent).or_default().insert(name, child);
            }
        }
        let mut present = HashSet::new();
        for (parent, path, items) in lists {
            let known = known.entry(parent).or_default();
            present.extend(state.add(parent, &path, &items, known));
        }
        for gone in known.values().flat_map(HashMap::values) {
            if !present.contains(gone) {
                state.index.remove(*gone);
                state.listed.remove(gone);
            }
        }
        if !state.waiting.is_empty() {
            self.start_workers(&mut state);
        }
    }
}

fn listed(item: &std::fs::DirEntry) -> Option<Listed> {
    use std::os::windows::fs::{FileTypeExt, MetadataExt};
    const HIDDEN: u32 = 0x2;
    // Costs nothing: Windows gives these details along with the names.
    let metadata = item.metadata().ok()?;
    let kind = metadata.file_type();
    Some(Listed {
        record: 0,
        name: item.file_name().to_string_lossy().into_owned(),
        is_dir: kind.is_dir() || kind.is_symlink_dir(),
        hidden: metadata.file_attributes() & HIDDEN != 0,
        is_link: kind.is_symlink(),
    })
}

fn watch(root: &Path) -> Option<Changes> {
    let (sender, events) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(sender).ok()?;
    watcher.watch(root, RecursiveMode::Recursive).ok()?;
    Some(Changes::Watcher {
        _running: watcher,
        events,
    })
}

/// Folders where something appeared, disappeared or was renamed. `None` when some changes were
/// missed.
fn changed_folders(
    events: &Receiver<notify::Result<notify::Event>>,
    index: &Index,
) -> Option<HashSet<u32>> {
    let mut folders = HashSet::new();
    for event in events.try_iter() {
        let event = event.ok().filter(|event| !event.need_rescan())?;
        if !matches!(
            event.kind,
            EventKind::Access(_) | EventKind::Modify(notify::event::ModifyKind::Data(_))
        ) {
            folders.extend(
                event
                    .paths
                    .iter()
                    .filter_map(|path| path.parent())
                    .map(Path::to_path_buf),
            );
        }
    }
    Some(
        folders
            .iter()
            .filter_map(|folder| index.locate(folder))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::Sandbox;

    /// Reads only the sandbox, as if it were a drive.
    fn names(root: &Path, text: &str, folder: Option<&Path>) -> Vec<String> {
        let request = Request {
            text: text.to_owned(),
            folder: folder.map(Path::to_path_buf),
            hidden: true,
            limit: 100,
        };
        for _ in 0..30_000 {
            let answer = search(root, &request);
            if answer.reading.is_empty() {
                return answer
                    .hits
                    .iter()
                    .filter_map(|hit| Some(hit.path.strip_prefix(root).ok()?.display().to_string()))
                    .collect();
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("the folder is never read");
    }

    #[test]
    fn reads_then_follows_a_drive_without_a_journal() {
        let sandbox = Sandbox::new("index");
        let root = &sandbox.0;
        std::fs::create_dir_all(root.join("a").join("b")).expect("create");
        std::fs::write(root.join("a").join("b").join("deep photo.txt"), "").expect("write");
        std::fs::write(root.join("photo.txt"), "").expect("write");
        assert_eq!(
            names(root, "photo", None),
            ["photo.txt", r"a\b\deep photo.txt"]
        );
        assert_eq!(
            names(root, "photo", Some(&root.join("a"))),
            [r"a\b\deep photo.txt"]
        );

        std::fs::rename(root.join("a"), root.join("c")).expect("rename");
        std::fs::remove_file(root.join("photo.txt")).expect("remove");
        std::fs::write(root.join("new photo.txt"), "").expect("write");
        // Windows reports changes shortly after they happen.
        thread::sleep(Duration::from_millis(500));
        assert_eq!(
            names(root, "photo", None),
            ["new photo.txt", r"c\b\deep photo.txt"]
        );
    }

    /// Reads the names of a whole drive. Run it with `--ignored --nocapture`.
    #[test]
    #[ignore = "reads the whole system drive"]
    fn measures_the_system_drive() {
        let root = PathBuf::from(std::env::var("SystemDrive").expect("set by Windows") + "\\");
        let started = Instant::now();
        names(&root, "explorer", Some(&root.join("Users")));
        println!("Users read in {:?}", started.elapsed());
        names(&root, "explorer", None);
        println!(
            "{} names read in {:?}",
            drive(&root).lock().index.len(),
            started.elapsed()
        );
        for text in ["e", "ex", "explorer", "*.dll", "rexplorer lib rs"] {
            let started = Instant::now();
            let found = names(&root, text, None).len();
            println!("{text:?}: {found} in {:?}", started.elapsed());
        }
        let sandbox = Sandbox::new("journal");
        std::fs::write(sandbox.0.join("rexplorer-journal-check.txt"), "").expect("write");
        assert_eq!(names(&root, "rexplorer-journal-check", None).len(), 1);
        std::fs::rename(
            sandbox.0.join("rexplorer-journal-check.txt"),
            sandbox.0.join("rexplorer-journal-moved.txt"),
        )
        .expect("rename");
        assert_eq!(names(&root, "rexplorer-journal-check", None).len(), 0);
        assert_eq!(names(&root, "rexplorer-journal-moved", None).len(), 1);
    }
}
