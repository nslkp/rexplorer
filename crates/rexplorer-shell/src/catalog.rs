//! Installed applications: search, and what the dock shows.

use std::path::PathBuf;

use rexplorer_core::desktop::apps::App;
use rexplorer_core::desktop::windows::{AppIdentity, OpenWindow};
use rexplorer_core::dwm::WindowHandle;
use rexplorer_core::i18n::fold;

/// Stands for the button of every application among the IDs kept in the dock.
pub const ALL_APPS: &str = "rexplorer:apps";

/// Dock of a new user, limited to what is installed.
const DEFAULT_DOCK: [&str; 7] = [
    "Microsoft.Windows.Explorer",
    "Chrome",
    "MSEdge",
    "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
    "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
    "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
    "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
];

/// Where an icon comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IconSource {
    /// Our own button that shows every application.
    AllApps,
    App(String),
    File(PathBuf),
}

#[derive(Debug, Default)]
pub struct Catalog(Vec<App>);

impl Catalog {
    pub fn new(apps: Vec<App>) -> Self {
        Self(apps)
    }

    fn by_id(&self, id: &str) -> Option<&App> {
        self.0.iter().find(|app| app.id.eq_ignore_ascii_case(id))
    }

    /// Application behind a window.
    pub fn owner(&self, identity: &AppIdentity) -> Option<&App> {
        let by_id = identity.app_id.as_deref().and_then(|id| self.by_id(id));
        by_id.or_else(|| {
            let program = identity.program.as_ref()?;
            self.0.iter().find(|app| {
                app.program
                    .as_ref()
                    .is_some_and(|path| path.as_os_str().eq_ignore_ascii_case(program))
            })
        })
    }

    /// Name and icon of the application behind `window`.
    pub fn describe(&self, window: &OpenWindow) -> (String, IconSource) {
        if let Some(app) = self.owner(&window.owner) {
            return (app.name.clone(), IconSource::App(app.id.clone()));
        }
        let program = window.owner.program.clone().unwrap_or_default();
        let name = program.file_stem().map_or_else(
            || window.title.clone(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        (name, IconSource::File(program))
    }

    pub fn apps(&self) -> &[App] {
        &self.0
    }

    pub fn name(&self, id: &str) -> &str {
        self.by_id(id).map_or("", |app| &app.name)
    }

    pub fn is_same(&self, apps: &[App]) -> bool {
        self.0 == apps
    }

    /// Best matches for `query`: names that start with it, then words, then anywhere.
    pub fn search(&self, query: &str, limit: usize) -> Vec<App> {
        let query = fold(query.trim());
        if query.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<_> = self
            .0
            .iter()
            .filter_map(|app| {
                let name = fold(&app.name);
                let at = name.find(&query)?;
                let starts_word = !name[..at].ends_with(char::is_alphanumeric);
                Some((at != 0, !starts_word, name.len(), app))
            })
            .collect();
        found.sort_by_key(|&(not_first, inside, len, _)| (not_first, inside, len));
        found
            .into_iter()
            .take(limit)
            .map(|(.., app)| app.clone())
            .collect()
    }

    /// What is kept in the dock, by ID, with [`ALL_APPS`] among the applications.
    pub fn pinned(&self, chosen: Option<&[String]>) -> Vec<String> {
        let mut pinned = chosen.map_or_else(
            || {
                DEFAULT_DOCK
                    .iter()
                    .filter_map(|id| self.by_id(id))
                    .map(|app| app.id.clone())
                    .collect()
            },
            <[String]>::to_vec,
        );
        if !pinned.iter().any(|id| id == ALL_APPS) {
            pinned.insert(pinned.len().min(1), ALL_APPS.to_owned());
        }
        pinned
    }

    /// Kept entries first, then the other running applications. `all_apps` names the button that
    /// shows every application.
    pub fn dock(
        &self,
        pinned: &[String],
        windows: &[OpenWindow],
        all_apps: Option<&str>,
    ) -> Vec<DockEntry> {
        let mut entries: Vec<_> = pinned
            .iter()
            .filter_map(|id| {
                let (label, icon) = if id == ALL_APPS {
                    (all_apps?.to_owned(), IconSource::AllApps)
                } else {
                    let app = self.by_id(id)?;
                    (app.name.clone(), IconSource::App(app.id.clone()))
                };
                Some(DockEntry {
                    label,
                    icon,
                    pinned: true,
                    windows: Vec::new(),
                })
            })
            .collect();
        let kept = entries.len();
        for window in windows {
            let (label, icon) = self.describe(window);
            if let Some(entry) = entries.iter_mut().find(|entry| entry.icon == icon) {
                entry.windows.push(window.handle);
            } else {
                entries.push(DockEntry {
                    label,
                    icon,
                    pinned: false,
                    windows: vec![window.handle],
                });
            }
        }
        // Windows come by last use: without this, icons would swap places at every click.
        entries[kept..].sort_by_cached_key(|entry| entry.label.to_lowercase());
        entries
    }
}

/// Icons of the applications that have windows in `now`, and had none in `before`.
pub fn just_opened<'a>(before: &'a [DockEntry], now: &'a [DockEntry]) -> Vec<&'a IconSource> {
    let is_open = |entry: &&DockEntry| !entry.windows.is_empty();
    now.iter()
        .filter(is_open)
        .map(|entry| &entry.icon)
        .filter(|icon| !before.iter().filter(is_open).any(|old| old.icon == **icon))
        .collect()
}

/// Kept IDs once `id` has moved to `slot` of the dock. `before` are those of before, `shown` those
/// among them that the dock shows, and `is_new` tells an application that comes from elsewhere.
///
/// Among the applications that are only running, nothing changes: their order is not kept.
pub fn moved(
    before: &[String],
    id: &str,
    slot: usize,
    is_new: bool,
    shown: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut kept: Vec<_> = before
        .iter()
        .filter(|other| *other != id)
        .cloned()
        .collect();
    let places: Vec<_> = (0..kept.len()).filter(|at| shown(&kept[*at])).collect();
    let was_kept = kept.len() < before.len();
    if !was_kept && !is_new && slot >= places.len() {
        return before.to_vec();
    }
    let at = places.get(slot).copied().unwrap_or(kept.len());
    kept.insert(at, id.to_owned());
    kept
}

/// Icon of the dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockEntry {
    pub label: String,
    /// Also identifies the entry.
    pub icon: IconSource,
    pub pinned: bool,
    /// Most recently used first.
    pub windows: Vec<WindowHandle>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let app = |id: &str, name: &str, program: Option<&str>| App {
            id: id.to_owned(),
            name: name.to_owned(),
            program: program.map(PathBuf::from),
        };
        Catalog::new(vec![
            app("notepad", "Bloc-notes", Some(r"C:\Windows\notepad.exe")),
            app("regedit", "Éditeur du Registre", None),
            app("video", "Un éditeur vidéo", None),
        ])
    }

    fn window(raw: isize, program: &str) -> OpenWindow {
        OpenWindow {
            handle: WindowHandle::from_raw(raw).expect("non-zero handle"),
            title: "Title".to_owned(),
            minimized: false,
            owner: AppIdentity {
                app_id: None,
                program: Some(PathBuf::from(program)),
            },
        }
    }

    #[test]
    fn search_ignores_accents_and_ranks_first_words() {
        let names: Vec<_> = catalog()
            .search("EDIT", 5)
            .into_iter()
            .map(|app| app.id)
            .collect();
        assert_eq!(names, ["regedit", "video"]);
        assert_eq!(catalog().search("  ", 5), []);
    }

    #[test]
    fn the_button_of_all_applications_is_always_there() {
        let pinned = ["notepad".to_owned(), "video".to_owned()];
        let icons = |pinned: &[String]| -> Vec<_> {
            let pinned = catalog().pinned(Some(pinned));
            let dock = catalog().dock(&pinned, &[], Some("Applications"));
            dock.into_iter().map(|entry| entry.icon).collect()
        };
        assert_eq!(icons(&pinned)[1], IconSource::AllApps);
        assert_eq!(icons(&[]), [IconSource::AllApps]);
        // Where the user put it.
        let moved = ["notepad", "video", ALL_APPS].map(str::to_owned);
        assert_eq!(icons(&moved)[2], IconSource::AllApps);
    }

    #[test]
    fn dock_groups_windows_by_application() {
        let windows = [
            window(1, r"c:\windows\NOTEPAD.EXE"),
            window(2, r"C:\Games\game.exe"),
            window(3, r"C:\Windows\notepad.exe"),
        ];
        let dock = catalog().dock(&["notepad".to_owned()], &windows, None);
        assert_eq!(dock.len(), 2);
        assert_eq!((dock[0].pinned, dock[0].windows.len()), (true, 2));
        assert_eq!((dock[1].label.as_str(), dock[1].pinned), ("game", false));
    }

    #[test]
    fn an_icon_moves_among_the_kept_ones() {
        let before = ["a", "gone", "b", "c"].map(str::to_owned);
        let to = |id: &str, slot, is_new| moved(&before, id, slot, is_new, |id| id != "gone");
        assert_eq!(to("a", 0, false), ["gone", "a", "b", "c"]);
        assert_eq!(to("a", 1, false), ["gone", "b", "a", "c"]);
        assert_eq!(to("c", 0, false), ["c", "a", "gone", "b"]);
        assert_eq!(to("a", 9, false), ["gone", "b", "c", "a"]);
        // Only running: kept once it goes among the others.
        assert_eq!(to("d", 3, false), before);
        assert_eq!(to("d", 1, false), ["a", "gone", "d", "b", "c"]);
        // Brought from the grid.
        assert_eq!(to("d", 9, true), ["a", "gone", "b", "c", "d"]);
    }

    #[test]
    fn an_application_opened_again_gets_its_icon_again() {
        let pinned = ["notepad".to_owned()];
        let (notepad, game) = (
            window(1, r"C:\Windows\notepad.exe"),
            window(2, r"C:\Games\game.exe"),
        );
        let closed = catalog().dock(&pinned, &[], None);
        let one = catalog().dock(&pinned, std::slice::from_ref(&notepad), None);
        let both = catalog().dock(&pinned, &[notepad, game], None);
        assert_eq!(just_opened(&closed, &one), [&one[0].icon]);
        assert_eq!(just_opened(&one, &both), [&both[1].icon]);
        assert_eq!(just_opened(&both, &both).len(), 0);
        assert_eq!(just_opened(&both, &closed).len(), 0);
    }
}
