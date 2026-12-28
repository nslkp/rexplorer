//! Entries of the right-click menu.

use rexplorer_core::context_menu::{
    ActionId, ContextTarget, MenuAction, MenuItem, default_items_for_target,
};
use rexplorer_core::i18n::{FilesStrings, Strings};

use crate::archive;
use crate::folder::{Entry, Location, SortKey};
use crate::tab::Tab;

/// What the menu, or a keyboard shortcut, acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Selection,
    /// The place on screen, from its empty space.
    Background,
    /// A place of the sidebar.
    Place(Location),
}

/// What the menu needs to know about the window.
#[derive(Debug, Clone, Copy)]
pub struct Context {
    pub can_paste: bool,
    pub show_hidden: bool,
    /// Whether the folder concerned is pinned to the sidebar, or `None` if it cannot be.
    pub pinned: Option<bool>,
}

pub fn target(entry: &Entry) -> ContextTarget {
    if entry.is_dir {
        ContextTarget::Directory(entry.path.clone())
    } else {
        ContextTarget::File(entry.path.clone())
    }
}

/// Menu of the selected items. `location` is where they are.
pub fn for_selection(
    selection: &[&Entry],
    location: &Location,
    context: Context,
    text: &Strings,
) -> Vec<MenuItem> {
    let files = &text.files;
    if *location == Location::Trash {
        return vec![
            custom("restore", files.restore, None),
            custom("quick-look", files.quick_look, Some("Space")),
            MenuItem::Separator,
            destructive("delete", files.delete_forever, Some("Del")),
        ];
    }
    let Some(first) = selection.first() else {
        return Vec::new();
    };
    let is_drive = first.path.parent().is_none();
    let alone = selection.len() == 1;
    let mut items: Vec<MenuItem> = default_items_for_target(&target(first), &text.menu)
        .into_iter()
        .filter(|item| match item {
            MenuItem::Action(action) => match action.id {
                ActionId::Rename => alone && !is_drive,
                ActionId::DeleteToTrash => !is_drive,
                ActionId::RunAsAdmin | ActionId::OpenTerminalHere | ActionId::ShowProperties => {
                    alone
                }
                ActionId::OpenInNewTab => selection.iter().all(|entry| entry.is_dir),
                _ => true,
            },
            MenuItem::Separator => true,
        })
        .collect();
    // With the ways to open it.
    if let Some(pin) = pin(files, context.pinned) {
        let after = items.iter().position(|item| *item == MenuItem::Separator);
        items.insert(after.unwrap_or(items.len()), pin);
    }
    if !is_drive && let Some(divider) = items.iter().position(|item| *item == MenuItem::Separator) {
        let copy = custom("copy", files.copy, Some("Ctrl+C"));
        items.splice(
            divider..=divider,
            [
                custom("quick-look", files.quick_look, Some("Space")),
                MenuItem::Separator,
                custom("cut", files.cut, Some("Ctrl+X")),
                copy.clone(),
            ],
        );
        let can_extract = selection
            .iter()
            .all(|entry| !entry.is_dir && archive::can_extract(&entry.name));
        let after = items.iter().rposition(|item| *item == copy);
        let packing = [
            MenuItem::Separator,
            custom("extract", files.extract, None),
            custom("compress", files.compress_menu, None),
        ];
        let packing = packing
            .into_iter()
            .enumerate()
            .filter(|(index, _)| *index != 1 || can_extract)
            .map(|(_, item)| item);
        let at = after.map_or(items.len(), |index| index + 1);
        items.splice(at..at, packing);
    }
    items
}

/// Menu of the empty space.
pub fn for_background(location: &Location, context: Context, text: &Strings) -> Vec<MenuItem> {
    let files = &text.files;
    let refresh = action(ActionId::RefreshDesktop, text.menu.refresh, Some("F5"));
    match location {
        Location::Computer => vec![refresh],
        Location::Trash => vec![
            destructive("empty-trash", files.empty_trash, None),
            MenuItem::Separator,
            refresh,
        ],
        Location::Folder(_) => [
            custom("new-folder", files.new_folder, Some("Ctrl+Shift+N")),
            paste(files, context.can_paste),
        ]
        .into_iter()
        .chain(pin(files, context.pinned))
        .chain([
            MenuItem::Separator,
            refresh,
            custom(
                "hidden-files",
                if context.show_hidden {
                    files.hide_hidden
                } else {
                    files.show_hidden
                },
                None,
            ),
            action(
                ActionId::OpenTerminalHere,
                text.menu.open_terminal_here,
                None,
            ),
            MenuItem::Separator,
            action(ActionId::ShowProperties, text.menu.properties, None),
            action(ActionId::OpenClassicMenu, text.menu.classic_menu, None),
        ])
        .collect(),
    }
}

/// Ways to sort the files, the current one ticked.
pub fn for_sort(tab: &Tab, text: &FilesStrings) -> Vec<MenuItem> {
    let has_origin = tab.is_searching() || tab.location == Location::Trash;
    let date = if tab.location == Location::Trash {
        text.deleted
    } else {
        text.modified
    };
    [
        (SortKey::Name, "name", text.name),
        (SortKey::Date, "date", date),
        (
            SortKey::Kind,
            "kind",
            if has_origin { text.location } else { text.kind },
        ),
        (SortKey::Size, "size", text.size),
    ]
    .into_iter()
    .map(|(key, name, label)| {
        let state = if tab.sort.key == key {
            "sorted"
        } else {
            "sort"
        };
        custom(&format!("{state}-{name}"), label, None)
    })
    .collect()
}

/// Column chosen in [`for_sort`].
pub fn sort_key(action: &str) -> Option<SortKey> {
    match action
        .strip_prefix("sorted-")
        .or_else(|| action.strip_prefix("sort-"))?
    {
        "name" => Some(SortKey::Name),
        "date" => Some(SortKey::Date),
        "kind" => Some(SortKey::Kind),
        "size" => Some(SortKey::Size),
        _ => None,
    }
}

/// Menu of a place of the sidebar.
pub fn for_place(location: &Location, context: Context, text: &Strings) -> Vec<MenuItem> {
    let mut items = vec![
        action(ActionId::Open, text.menu.open, None),
        action(ActionId::OpenInNewTab, text.menu.open_in_new_tab, None),
    ];
    items.extend(pin(&text.files, context.pinned));
    match location {
        Location::Computer => {}
        Location::Folder(_) => items.extend([
            MenuItem::Separator,
            action(ActionId::CopyPath, text.menu.copy_path, None),
            action(ActionId::ShowProperties, text.menu.properties, None),
        ]),
        Location::Trash => items.extend([
            MenuItem::Separator,
            destructive("empty-trash", text.files.empty_trash, None),
        ]),
    }
    items
}

fn action(id: ActionId, label: &str, shortcut: Option<&str>) -> MenuItem {
    MenuItem::Action(MenuAction::new(id, label, shortcut))
}

fn custom(name: &str, label: &str, shortcut: Option<&str>) -> MenuItem {
    action(ActionId::Custom(name.to_owned()), label, shortcut)
}

fn destructive(name: &str, label: &str, shortcut: Option<&str>) -> MenuItem {
    MenuItem::Action(
        MenuAction::new(ActionId::Custom(name.to_owned()), label, shortcut).destructive(),
    )
}

/// Adds the folder to the sidebar, or takes it away.
fn pin(text: &FilesStrings, pinned: Option<bool>) -> Option<MenuItem> {
    Some(if pinned? {
        custom("unpin", text.unpin, None)
    } else {
        custom("pin", text.pin, None)
    })
}

fn paste(text: &FilesStrings, enabled: bool) -> MenuItem {
    let id = ActionId::Custom("paste".to_owned());
    MenuItem::Action(MenuAction {
        enabled,
        ..MenuAction::new(id, text.paste, Some("Ctrl+V"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexplorer_core::i18n::Language;

    #[test]
    fn every_way_to_sort_is_understood() {
        let tab = Tab::new(0, Location::Trash);
        let items = for_sort(&tab, &Language::French.strings().files);
        let names: Vec<&str> = items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action(MenuAction {
                    id: ActionId::Custom(name),
                    ..
                }) => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            ["sorted-name", "sort-date", "sort-kind", "sort-size"]
        );
        assert!(names.iter().all(|name| sort_key(name).is_some()));
        assert_eq!(sort_key("copy"), None);
    }
}
