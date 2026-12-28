//! One tab: where it is, what it lists, and what is selected in it.

use std::collections::HashSet;
use std::path::PathBuf;

use iced::task;

use crate::folder::{self, Entry, Location, Problem, Sort, SortKey};

#[derive(Debug)]
pub struct Tab {
    pub id: u64,
    pub location: Location,
    pub back: Vec<Location>,
    pub forward: Vec<Location>,
    pub entries: Vec<Entry>,
    pub sort: Sort,
    pub loading: bool,
    pub problem: Option<Problem>,
    /// Number of the last reading asked for: older ones are ignored when they arrive.
    pub reading: u64,
    pub selected: HashSet<PathBuf>,
    /// Item the keyboard moves from.
    pub cursor: Option<PathBuf>,
    /// Fixed end of a selection made with Shift.
    anchor: Option<PathBuf>,
    pub scroll: f32,
    pub query: String,
    /// Search under way, stopped when dropped.
    pub search: Option<task::Handle>,
    /// The search found more than the list holds.
    pub more: bool,
    /// Item to select once it shows up, and whether to rename it right away.
    pub reveal: Option<(PathBuf, bool)>,
}

impl Tab {
    pub fn new(id: u64, location: Location) -> Self {
        Self {
            id,
            location,
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            sort: Sort {
                key: SortKey::Name,
                descending: false,
            },
            loading: true,
            problem: None,
            reading: 0,
            selected: HashSet::new(),
            cursor: None,
            anchor: None,
            scroll: 0.0,
            query: String::new(),
            search: None,
            more: false,
            reveal: None,
        }
    }

    pub fn is_searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The list holds drives.
    pub fn shows_drives(&self) -> bool {
        self.location == Location::Computer && !self.is_searching()
    }

    /// The list holds files that can be renamed, copied and deleted.
    pub fn shows_files(&self) -> bool {
        !self.shows_drives() && self.location != Location::Trash
    }

    /// Changes place and forgets everything about the former one.
    pub fn show(&mut self, location: Location) {
        self.location = location;
        self.entries.clear();
        self.clear_selection();
        self.scroll = 0.0;
        self.query.clear();
        self.search = None;
        self.more = false;
        self.reveal = None;
    }

    /// Replaces the list, keeping what is still there selected.
    pub fn fill(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        folder::sort(&mut self.entries, self.sort);
        if !self.selected.is_empty() {
            let present: HashSet<&PathBuf> = self.entries.iter().map(|entry| &entry.path).collect();
            self.selected.retain(|path| present.contains(path));
        }
    }

    pub fn sort_by(&mut self, key: SortKey) {
        self.sort = Sort {
            key,
            descending: self.sort.key == key && !self.sort.descending,
        };
        folder::sort(&mut self.entries, self.sort);
    }

    pub fn index_of(&self, path: &PathBuf) -> Option<usize> {
        self.entries.iter().position(|entry| entry.path == *path)
    }

    pub fn cursor_index(&self) -> Option<usize> {
        self.cursor.as_ref().and_then(|path| self.index_of(path))
    }

    /// Selected items, in the order of the list.
    pub fn selection(&self) -> Vec<&Entry> {
        if self.selected.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .filter(|entry| self.selected.contains(&entry.path))
            .collect()
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
    }

    pub fn select_all(&mut self) {
        self.selected = self
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
    }

    pub fn select_only(&mut self, index: usize) {
        self.selected.clear();
        self.toggle(index);
    }

    pub fn toggle(&mut self, index: usize) {
        let Some(path) = self.entries.get(index).map(|entry| entry.path.clone()) else {
            return;
        };
        if !self.selected.remove(&path) {
            self.selected.insert(path.clone());
        }
        self.anchor = Some(path.clone());
        self.cursor = Some(path);
    }

    /// Selects everything between the last item chosen and this one.
    pub fn extend_to(&mut self, index: usize) {
        let Some(path) = self.entries.get(index).map(|entry| entry.path.clone()) else {
            return;
        };
        let anchor = self
            .anchor
            .as_ref()
            .and_then(|path| self.index_of(path))
            .unwrap_or(0);
        self.selected = self.entries[anchor.min(index)..=anchor.max(index)]
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        self.anchor = Some(self.entries[anchor].path.clone());
        self.cursor = Some(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::Sandbox;
    use rexplorer_core::i18n::Language;

    fn tab(sandbox: &Sandbox, names: &[&str]) -> Tab {
        for name in names {
            std::fs::write(sandbox.0.join(name), "").expect("write");
        }
        let mut tab = Tab::new(0, Location::Folder(sandbox.0.clone()));
        refresh(&mut tab);
        tab
    }

    fn refresh(tab: &mut Tab) {
        tab.fill(folder::read(&tab.location, false, Language::English).expect("read"));
    }

    fn names(tab: &Tab) -> Vec<&str> {
        tab.selection().iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn selects_like_windows() {
        let sandbox = Sandbox::new("select");
        let mut tab = tab(&sandbox, &["a", "b", "c", "d"]);
        tab.select_only(2);
        tab.extend_to(0);
        assert_eq!(names(&tab), ["a", "b", "c"]);
        // Shift starts again from the same end.
        tab.extend_to(3);
        assert_eq!(names(&tab), ["c", "d"]);
        tab.toggle(0);
        tab.toggle(3);
        assert_eq!(names(&tab), ["a", "c"]);
        tab.select_only(1);
        assert_eq!(names(&tab), ["b"]);
    }

    #[test]
    fn a_refresh_keeps_the_selection() {
        let sandbox = Sandbox::new("refresh");
        let mut tab = tab(&sandbox, &["a", "b", "c"]);
        tab.select_all();
        std::fs::remove_file(sandbox.0.join("b")).expect("remove");
        std::fs::write(sandbox.0.join("0"), "").expect("write");
        refresh(&mut tab);
        assert_eq!(names(&tab), ["a", "c"]);
        assert_eq!(tab.selected.len(), 2);
    }
}
