//! Installed applications: search, and what the dock shows.

use std::path::PathBuf;

use rexplorer_core::desktop::apps::App;
use rexplorer_core::desktop::windows::{AppIdentity, OpenWindow};
use rexplorer_core::dwm::WindowHandle;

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

    /// Applications kept in the dock, by ID.
    pub fn pinned(&self, chosen: Option<&[String]>) -> Vec<String> {
        chosen.map_or_else(
            || {
                DEFAULT_DOCK
                    .iter()
                    .filter_map(|id| self.by_id(id))
                    .map(|app| app.id.clone())
                    .collect()
            },
            <[String]>::to_vec,
        )
    }

    /// Kept applications first, then the other running ones.
    pub fn dock(&self, pinned: &[String], windows: &[OpenWindow]) -> Vec<DockEntry> {
        let mut entries: Vec<_> = pinned
            .iter()
            .filter_map(|id| self.by_id(id))
            .map(|app| DockEntry {
                label: app.name.clone(),
                icon: IconSource::App(app.id.clone()),
                pinned: true,
                windows: Vec::new(),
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

/// Lowercase without the accents of Latin letters, so that "editeur" finds "Éditeur".
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            other => other,
        })
        .collect()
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
    fn dock_groups_windows_by_application() {
        let windows = [
            window(1, r"c:\windows\NOTEPAD.EXE"),
            window(2, r"C:\Games\game.exe"),
            window(3, r"C:\Windows\notepad.exe"),
        ];
        let dock = catalog().dock(&["notepad".to_owned()], &windows);
        assert_eq!(dock.len(), 2);
        assert_eq!((dock[0].pinned, dock[0].windows.len()), (true, 2));
        assert_eq!((dock[1].label.as_str(), dock[1].pinned), ("game", false));
    }
}
