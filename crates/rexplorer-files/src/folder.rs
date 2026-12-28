//! Places the window can show, and the items found there.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io;
use std::os::windows::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rexplorer_core::files;
use rexplorer_core::i18n::Language;
use rexplorer_core::recycle_bin::{self, Trashed};
use trash::TrashItem;

use crate::drives::Drive;

/// What a tab shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    /// Every drive.
    Computer,
    Folder(PathBuf),
    Trash,
}

impl Location {
    pub fn parent(&self) -> Option<Self> {
        match self {
            Self::Computer | Self::Trash => None,
            Self::Folder(path) => Some(
                path.parent()
                    .map_or(Self::Computer, |parent| Self::Folder(parent.to_path_buf())),
            ),
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match self {
            Self::Folder(path) => Some(path),
            Self::Computer | Self::Trash => None,
        }
    }
}

/// File or folder, as shown in a list.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Where it really is. For an item of the Recycle Bin, that is inside the bin.
    pub path: PathBuf,
    pub name: String,
    /// Name Windows gives to this kind of file.
    pub kind: Arc<str>,
    pub is_dir: bool,
    pub hidden: bool,
    /// Kept online (`OneDrive`…): reading it would download it.
    pub online_only: bool,
    pub size: Option<u64>,
    /// Last change, or deletion for the Recycle Bin.
    pub date: Option<SystemTime>,
    /// Folder it was deleted from, or found in by a search.
    pub origin: Option<PathBuf>,
    pub trashed: Option<Arc<TrashItem>>,
    sort_key: Vec<u8>,
}

/// Why a place cannot be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Missing,
    Denied,
}

impl From<io::Error> for Problem {
    fn from(err: io::Error) -> Self {
        tracing::debug!(%err, "Folder not readable");
        match err.kind() {
            io::ErrorKind::PermissionDenied => Self::Denied,
            _ => Self::Missing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Date,
    /// Kind, or original folder where that column takes its place.
    Kind,
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

/// Names of kinds of files, asked once per extension.
#[derive(Debug, Default)]
pub struct Kinds(HashMap<Option<OsString>, Arc<str>>);

impl Kinds {
    fn of(&mut self, path: &Path, is_dir: bool) -> Arc<str> {
        let extension =
            (!is_dir).then(|| path.extension().unwrap_or_default().to_ascii_lowercase());
        Arc::clone(self.0.entry(extension).or_insert_with_key(|extension| {
            let mut name = OsString::from("x");
            if let Some(extension) = extension.as_ref().filter(|text| !text.is_empty()) {
                name.push(".");
                name.push(extension);
            }
            files::type_name(&name, is_dir).into()
        }))
    }
}

impl Entry {
    pub fn new(path: PathBuf, metadata: &Metadata, language: Language, kinds: &mut Kinds) -> Self {
        const HIDDEN: u32 = 0x2;
        // `OFFLINE`, `RECALL_ON_OPEN` and `RECALL_ON_DATA_ACCESS`.
        const ONLINE_ONLY: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
        let attributes = metadata.file_attributes();
        let is_dir = metadata.is_dir() || metadata.file_type().is_symlink_dir();
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Self {
            kind: kinds.of(&path, is_dir),
            sort_key: files::sort_key(&name, language),
            is_dir,
            hidden: attributes & HIDDEN != 0,
            online_only: attributes & ONLINE_ONLY != 0,
            size: (!is_dir).then(|| metadata.file_size()),
            date: metadata.modified().ok(),
            origin: None,
            trashed: None,
            name,
            path,
        }
    }

    /// Drive, listed with the others in [`Location::Computer`].
    pub fn drive(drive: &Drive, unnamed: &str) -> Self {
        Self {
            path: drive.root.clone(),
            name: drive.label(unnamed),
            kind: "".into(),
            is_dir: true,
            hidden: false,
            online_only: false,
            size: None,
            date: None,
            origin: None,
            trashed: None,
            // In the order of their letters.
            sort_key: drive.root.to_string_lossy().into_owned().into_bytes(),
        }
    }

    pub fn extension(&self) -> String {
        Path::new(&self.name)
            .extension()
            .map_or_default(OsStr::to_ascii_lowercase)
            .to_string_lossy()
            .into_owned()
    }

    /// Name without the extension Windows never shows for shortcuts.
    pub fn label(&self) -> &str {
        match self.extension().as_str() {
            "lnk" | "url" if !self.is_dir => &self.name[..self.name.len() - 4],
            _ => &self.name,
        }
    }
}

/// Lists a folder or the Recycle Bin. Drives are listed by [`crate::drives`].
pub fn read(
    location: &Location,
    show_hidden: bool,
    language: Language,
) -> Result<Vec<Entry>, Problem> {
    let mut kinds = Kinds::default();
    match location {
        Location::Computer => Ok(Vec::new()),
        Location::Folder(folder) => Ok(std::fs::read_dir(folder)?
            .flatten()
            // Costs nothing: Windows gives these details along with the names.
            .filter_map(|item| Some((item.path(), item.metadata().ok()?)))
            .map(|(path, metadata)| Entry::new(path, &metadata, language, &mut kinds))
            .filter(|entry| show_hidden || !entry.hidden)
            .collect()),
        Location::Trash => {
            let items = recycle_bin::list().map_err(|err| {
                tracing::warn!(%err, "Recycle Bin not readable");
                Problem::Denied
            })?;
            Ok(items
                .into_iter()
                .filter_map(|item| trashed(item, language, &mut kinds))
                .collect())
        }
    }
}

fn trashed(item: Trashed, language: Language, kinds: &mut Kinds) -> Option<Entry> {
    let metadata = std::fs::symlink_metadata(&item.path).ok()?;
    let mut entry = Entry::new(item.path.clone(), &metadata, language, kinds);
    let name = item.origin.file_name().unwrap_or(item.origin.as_os_str());
    entry.name = name.to_string_lossy().into_owned();
    entry.sort_key = files::sort_key(&entry.name, language);
    entry.date = Some(item.deleted);
    let folder = item.origin.parent().unwrap_or(&item.origin).to_path_buf();
    entry.origin = Some(folder.clone());
    entry.trashed = Some(Arc::new(TrashItem {
        id: item.path.into_os_string(),
        name: name.to_owned(),
        original_parent: folder,
        time_deleted: item
            .deleted
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
            .unwrap_or_default(),
    }));
    Some(entry)
}

/// Sorts folders first, then by the chosen column, then by name.
pub fn sort(entries: &mut [Entry], sort: Sort) {
    entries.sort_by(|a, b| {
        let by_column = match sort.key {
            SortKey::Name => std::cmp::Ordering::Equal,
            SortKey::Date => a.date.cmp(&b.date),
            SortKey::Kind => a.origin.cmp(&b.origin).then_with(|| a.kind.cmp(&b.kind)),
            SortKey::Size => a.size.cmp(&b.size),
        };
        let order = by_column
            .then_with(|| a.sort_key.cmp(&b.sort_key))
            .then_with(|| a.path.cmp(&b.path));
        let order = if sort.descending {
            order.reverse()
        } else {
            order
        };
        b.is_dir.cmp(&a.is_dir).then(order)
    });
}

/// First name not taken in `folder`: "New Folder", then "New Folder (2)"…
pub fn free_name(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    (2u32..10_000)
        .map(|number| folder.join(format!("{name} ({number})")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

/// Understands what a person types or pastes as a path: quotes, `~` and `%VARIABLES%`.
pub fn parse_path(typed: &str) -> PathBuf {
    let mut text = typed.trim().trim_matches('"').to_owned();
    let mut from = 0;
    while let Some(start) = text[from..].find('%').map(|at| at + from) {
        let Some(end) = text[start + 1..].find('%').map(|at| at + start + 1) else {
            break;
        };
        if let Ok(value) = std::env::var(&text[start + 1..end]) {
            text.replace_range(start..=end, &value);
            from = start + value.len();
        } else {
            from = end;
        }
    }
    if let Some(rest) = text.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with(['\\', '/']))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest.trim_start_matches(['\\', '/']));
    }
    // `C:` alone means "wherever the program stands on C:", never what is meant here.
    if text.len() == 2 && text.ends_with(':') {
        text.push('\\');
    }
    PathBuf::from(text.replace('/', "\\"))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Folder of its own for a test, removed at the end.
    pub struct Sandbox(pub PathBuf);

    impl Sandbox {
        pub fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("rexplorer-files-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).expect("create the test folder");
            Self(path)
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_folders_first_in_human_order() {
        let sandbox = Sandbox::new("list");
        for name in ["b10.txt", "b2.txt", "A.txt"] {
            std::fs::write(sandbox.0.join(name), name).expect("write");
        }
        std::fs::create_dir(sandbox.0.join("zz")).expect("create");
        let location = Location::Folder(sandbox.0.clone());
        let mut entries = read(&location, false, Language::French).expect("read");
        let by_name = Sort {
            key: SortKey::Name,
            descending: false,
        };
        sort(&mut entries, by_name);
        let names = |entries: &[Entry]| entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&entries), ["zz", "A.txt", "b2.txt", "b10.txt"]);
        sort(
            &mut entries,
            Sort {
                descending: true,
                ..by_name
            },
        );
        assert_eq!(names(&entries), ["zz", "b10.txt", "b2.txt", "A.txt"]);
        assert_eq!(entries[1].size, Some(7));
        assert_eq!(
            read(
                &Location::Folder(sandbox.0.join("none")),
                false,
                Language::French
            )
            .err(),
            Some(Problem::Missing)
        );
    }

    #[test]
    fn new_names_never_collide() {
        let sandbox = Sandbox::new("names");
        assert_eq!(free_name(&sandbox.0, "New"), sandbox.0.join("New"));
        std::fs::create_dir(sandbox.0.join("New")).expect("create");
        assert_eq!(free_name(&sandbox.0, "New"), sandbox.0.join("New (2)"));
    }

    #[test]
    fn understands_typed_paths() {
        assert_eq!(parse_path(" \"C:/Windows\" "), Path::new(r"C:\Windows"));
        assert_eq!(parse_path("c:"), Path::new(r"c:\"));
        assert_eq!(parse_path("100% sure"), Path::new("100% sure"));
        let root = std::env::var("SystemRoot").expect("set by Windows");
        assert_eq!(
            parse_path(r"%SystemRoot%\System32"),
            Path::new(&root).join("System32")
        );
        assert_eq!(parse_path("~"), dirs::home_dir().expect("home"));
    }

    #[test]
    fn climbs_up_to_the_drives() {
        let root = Location::Folder(PathBuf::from(r"C:\"));
        assert_eq!(
            Location::Folder(PathBuf::from(r"C:\a")).parent(),
            Some(root.clone())
        );
        assert_eq!(root.parent(), Some(Location::Computer));
        assert_eq!(Location::Computer.parent(), None);
    }

    /// Uses the real Recycle Bin, with a single file of its own. Run it with `--ignored`.
    #[test]
    #[ignore = "goes through the real Recycle Bin"]
    fn a_deleted_file_comes_back() {
        let sandbox = Sandbox::new("trash");
        let file = sandbox.0.join("rexplorer test.txt");
        std::fs::write(&file, "hello").expect("write");
        let deleted = || {
            read(&Location::Trash, true, Language::English)
                .expect("read the Recycle Bin")
                .into_iter()
                .find(|entry| entry.origin.as_ref() == Some(&sandbox.0))
        };

        trash::delete(&file).expect("delete");
        assert!(!file.exists());
        let entry = deleted().expect("listed in the Recycle Bin");
        assert_eq!(
            (entry.name.as_str(), entry.size),
            ("rexplorer test.txt", Some(5))
        );
        let item = entry.trashed.as_deref().cloned().expect("item");
        trash::os_limited::restore_all([item]).expect("restore");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "hello");

        trash::delete(&file).expect("delete");
        let item = deleted().and_then(|entry| entry.trashed).expect("item");
        let path = PathBuf::from(&item.id);
        recycle_bin::purge(&[path], &Arc::default()).expect("purge");
        assert!(deleted().is_none() && !file.exists());
    }
}
