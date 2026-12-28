//! Where the window can be, and the search among everything it holds.

use rexplorer_core::i18n::{Strings, fold};
use rexplorer_ui::Icon;

use crate::catalogue::{CATALOGUE, Page};
use crate::words::{Words, known};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Home,
    /// List of the pages of a tab of Windows.
    Tab(usize),
    /// Settings of a page of Windows.
    Page(usize),
    /// List of the pages of Rexplorer.
    Rexplorer,
    Own(Own),
}

/// Pages that Windows does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Own {
    Look,
    Desktop,
    Service,
    About,
}

impl Own {
    pub const ALL: [Self; 4] = [Self::Look, Self::Desktop, Self::Service, Self::About];

    pub const fn icon(self) -> Icon {
        match self {
            Self::Look => Icon::Palette,
            Self::Desktop => Icon::Sliders,
            Self::Service => Icon::Shield,
            Self::About => Icon::Properties,
        }
    }

    pub const fn title(self, text: &Strings) -> &'static str {
        match self {
            Self::Look => text.settings.appearance,
            Self::Desktop => text.settings.desktop,
            Self::Service => text.setup.service.title,
            Self::About => text.settings.about,
        }
    }

    /// What can be found on the page.
    fn contents(self, text: &'static Strings) -> Vec<&'static str> {
        let own = &text.settings;
        match self {
            Self::Look => vec![
                own.theme,
                own.accent,
                own.corners,
                own.glass.title,
                own.language,
            ],
            Self::Desktop => vec![
                own.top_bar,
                own.clock_seconds,
                own.dock,
                own.dock_hides,
                own.right_click,
                own.own_menu.title,
                own.full_menu.title,
                own.icon_view,
                own.hidden_files,
            ],
            Self::Service => vec![
                text.setup.windows.title,
                text.setup.logon.title,
                own.undo.title,
            ],
            Self::About => vec![own.version],
        }
    }
}

/// Lines of the side panel: home, the tabs of Windows, then Rexplorer.
pub fn sidebar() -> impl Iterator<Item = Place> {
    let tabs = 0..CATALOGUE.tabs.len();
    std::iter::once(Place::Home)
        .chain(tabs.map(Place::Tab))
        .chain([Place::Rexplorer])
}

impl Place {
    /// Reads the name given on the command line.
    pub fn from_name(name: &str) -> Option<Self> {
        let all = &*CATALOGUE;
        let own = match name {
            "home" => Some(Self::Home),
            "rexplorer" => Some(Self::Rexplorer),
            "display" => all.page("PCSystemDisplay").map(Self::Page),
            "power" => all.page("PowerAndBattery").map(Self::Page),
            "network" => all.tab("Network").map(Self::Tab),
            "appearance" => all.tab("Personalization").map(Self::Tab),
            _ => None,
        };
        own.or_else(|| all.tab(name).map(Self::Tab))
            .or_else(|| all.page(name).map(Self::Page))
            .map(Self::direct)
    }

    /// A tab with a single page has no list to show.
    pub fn direct(self) -> Self {
        match self {
            Self::Tab(tab) => match CATALOGUE.tabs[tab].pages[..] {
                [page] => Self::Page(page),
                _ => self,
            },
            _ => self,
        }
    }

    /// Line of the side panel that leads here.
    pub fn line(self) -> usize {
        let tabs = CATALOGUE.tabs.len();
        match self {
            Self::Home => 0,
            Self::Tab(tab) => tab + 1,
            Self::Page(page) => CATALOGUE.tab_of(page).map_or(0, |tab| tab + 1),
            Self::Rexplorer | Self::Own(_) => tabs + 1,
        }
    }

    pub fn title(self, words: &Words, text: &'static Strings) -> Option<String> {
        let title = match self {
            Self::Home => words.get(known::HOME)?,
            Self::Tab(tab) => words.get(CATALOGUE.tabs[tab].title)?,
            Self::Page(page) => words
                .get(CATALOGUE.pages[page].title)
                .or_else(|| {
                    // Known by the line that opens it.
                    let mut lines = CATALOGUE.pages.iter().flat_map(Page::entries);
                    lines.find_map(|line| {
                        let name = line.name.as_ref().filter(|_| line.opens == Some(page))?;
                        words.get(name)
                    })
                })
                .or_else(|| words.get(CATALOGUE.tabs[CATALOGUE.tab_of(page)?].title))?,
            Self::Rexplorer => rexplorer_core::APP_NAME,
            Self::Own(own) => own.title(text),
        };
        Some(title.to_owned())
    }
}

/// Answer of a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub place: Place,
    pub label: String,
    /// Where it is.
    pub parent: String,
}

/// Settings and pages whose name has every word of `query`, names that begin with it first.
pub fn search(query: &str, words: &Words, text: &'static Strings) -> Vec<Found> {
    /// Nobody reads further.
    const MOST: usize = 40;
    let query = fold(query.trim());
    let parts: Vec<&str> = query.split_whitespace().collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, Found)> = Vec::new();
    let mut add = |place: Place, label: &str, parent: &str, is_page: bool| {
        let name = fold(label);
        if !parts.iter().all(|part| name.contains(part)) {
            return;
        }
        if found
            .iter()
            .any(|(_, one)| one.label == label && one.parent == parent)
        {
            return;
        }
        let rank = u8::from(!name.starts_with(&query)) * 2 + u8::from(!is_page);
        let (label, parent) = (label.to_owned(), parent.to_owned());
        found.push((
            rank,
            Found {
                place,
                label,
                parent,
            },
        ));
    };
    for (index, tab) in CATALOGUE.tabs.iter().enumerate() {
        let tab_title = words.get(tab.title).unwrap_or_default();
        add(Place::Tab(index).direct(), tab_title, "Windows", true);
        for &page in &tab.pages {
            let title = words.get(CATALOGUE.pages[page].title).unwrap_or_default();
            add(Place::Page(page), title, tab_title, true);
        }
    }
    for own in Own::ALL {
        let title = own.title(text);
        add(Place::Own(own), title, rexplorer_core::APP_NAME, true);
        for label in own.contents(text) {
            add(Place::Own(own), label, title, false);
        }
    }
    for (index, page) in CATALOGUE.pages.iter().enumerate() {
        // Inner pages carry the name of the tab they belong to.
        let parent = words.get(page.title).or_else(|| {
            let tab = CATALOGUE.tab_of(index)?;
            words.get(CATALOGUE.tabs[tab].title)
        });
        let Some(parent) = parent else { continue };
        for entry in page.entries() {
            if let Some(label) = entry.name.as_ref().and_then(|name| words.get(name))
                && label.chars().count() < 90
            {
                add(Place::Page(index), label, parent, false);
            }
        }
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.truncate(MOST);
    found.into_iter().map(|(_, found)| found).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexplorer_core::i18n::Language;

    #[test]
    fn search_finds_settings_of_windows_and_of_rexplorer() {
        let text = Language::French.strings();
        let mut words = Words::default();
        let mouse = CATALOGUE.page("PCSystemDeviceSettings").unwrap();
        let speed = CATALOGUE.pages[mouse]
            .entries()
            .find(|entry| entry.id.ends_with("Mouse_Acceleration"))
            .unwrap();
        words.add(vec![
            (CATALOGUE.pages[mouse].title.to_owned(), "Souris".to_owned()),
            (
                speed.name.clone().unwrap(),
                "Améliorer la précision du pointeur".to_owned(),
            ),
        ]);
        let found = search("precision", &words, text);
        assert_eq!(found[0].place, Place::Page(mouse));
        assert_eq!(found[0].parent, "Souris");
        // Its page comes before the settings that only mention it.
        assert_eq!(search("souris", &words, text)[0].label, "Souris");
        assert_eq!(
            search("horloge", &words, text)[0].place,
            Place::Own(Own::Desktop)
        );
        assert_eq!(search("  ", &words, text), []);
    }

    #[test]
    fn the_side_panel_leads_everywhere() {
        for (index, place) in sidebar().enumerate() {
            assert_eq!(place.line(), index);
            assert_eq!(place.direct().line(), index);
        }
        // Names that the desktop uses.
        for name in ["display", "power", "network", "appearance", "home"] {
            assert!(Place::from_name(name).is_some(), "{name}");
        }
    }
}
