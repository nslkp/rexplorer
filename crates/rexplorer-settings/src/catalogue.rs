//! Plan of the settings of Windows: tabs, their pages, and the settings of each.

use std::sync::LazyLock;

/// Identifiers only: names come from Windows, in its language.
const PLAN: &str = include_str!("../assets/pages.txt");

#[derive(Debug, Default)]
pub struct Catalogue {
    pub tabs: Vec<Tab>,
    pub pages: Vec<Page>,
}

#[derive(Debug)]
pub struct Tab {
    pub name: &'static str,
    /// Name of its title among the texts of Windows, as below.
    pub title: &'static str,
    /// Places in [`Catalogue::pages`].
    pub pages: Vec<usize>,
}

#[derive(Debug)]
pub struct Page {
    pub name: &'static str,
    /// Empty for a page known by the line that opens it.
    pub title: &'static str,
    pub icon: Option<Glyph>,
    pub groups: Vec<Group>,
}

/// Drawing in one of the fonts of Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub letter: char,
    /// In the font that only the settings use.
    pub is_from_settings: bool,
}

#[derive(Debug, Default)]
pub struct Group {
    pub title: Option<&'static str>,
    pub settings: Vec<Entry>,
}

#[derive(Debug)]
pub struct Entry {
    pub id: &'static str,
    /// `None` when only the module knows its name.
    pub name: Option<String>,
    /// Sentence under the name.
    pub detail: Option<String>,
    /// Page that it opens.
    pub opens: Option<usize>,
}

pub static CATALOGUE: LazyLock<Catalogue> = LazyLock::new(|| parse(PLAN));

fn parse(plan: &'static str) -> Catalogue {
    let lines = || {
        plan.lines()
            .filter_map(|line| line.split_once(' ').or(Some((line, ""))))
    };
    let names: Vec<&str> = lines()
        .filter(|(kind, _)| *kind == "P")
        .filter_map(|(_, rest)| rest.split('|').next())
        .collect();
    let place = |name: &str| names.iter().position(|one| *one == name);
    let mut all = Catalogue::default();
    for (kind, rest) in lines() {
        let mut fields = rest.split('|');
        let name = fields.next().unwrap_or_default();
        let mut next = || fields.next().filter(|field| !field.is_empty());
        match kind {
            "T" => all.tabs.push(Tab {
                name,
                title: next().unwrap_or_default(),
                pages: next()
                    .unwrap_or_default()
                    .split(' ')
                    .filter_map(place)
                    .collect(),
            }),
            "P" => all.pages.push(Page {
                name,
                title: next().unwrap_or_default(),
                icon: next().and_then(glyph),
                groups: vec![Group::default()],
            }),
            "G" => {
                if let Some(page) = all.pages.last_mut() {
                    page.groups.push(Group {
                        title: Some(name).filter(|name| !name.is_empty()),
                        settings: Vec::new(),
                    });
                }
            }
            "S" => {
                let own_name = match next() {
                    None => Some(format!("{name}/DisplayName")),
                    Some("-") => None,
                    Some(other) => Some(other.to_owned()),
                };
                let opens = next().and_then(place);
                let detail = next().map(|_| format!("{name}/AdditionalDescription"));
                if let Some(group) = all.pages.last_mut().and_then(|page| page.groups.last_mut()) {
                    group.settings.push(Entry {
                        id: name,
                        name: own_name,
                        detail,
                        opens,
                    });
                }
            }
            _ => {}
        }
    }
    all
}

fn glyph(code: &str) -> Option<Glyph> {
    let digits = code.trim_end_matches('s');
    Some(Glyph {
        letter: char::from_u32(u32::from_str_radix(digits, 16).ok()?)?,
        is_from_settings: digits != code,
    })
}

impl Catalogue {
    pub fn page(&self, name: &str) -> Option<usize> {
        self.pages.iter().position(|page| page.name == name)
    }

    pub fn tab(&self, name: &str) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.name == name)
    }

    /// Tab that lists `page`, or that lists a page leading to it.
    pub fn tab_of(&self, page: usize) -> Option<usize> {
        let listing = |page: usize| self.tabs.iter().position(|tab| tab.pages.contains(&page));
        listing(page).or_else(|| {
            self.pages
                .iter()
                .enumerate()
                .filter(|(_, other)| {
                    let mut entries = other.groups.iter().flat_map(|group| &group.settings);
                    entries.any(|entry| entry.opens == Some(page))
                })
                .find_map(|(other, _)| listing(other))
        })
    }
}

impl Entry {
    /// Whether only the settings of Windows get an answer. The applications of a permission are
    /// read another way.
    pub fn is_reserved(&self) -> bool {
        const LISTS: [&str; 3] = ["AppList", "Unverified", "RecentActivity"];
        // They open a panel inside that application, and do nothing from another one.
        const INSIDE: [&str; 9] = [
            "SystemSettings_Personalize_Color_CustomColors",
            "SystemSettings_AdvancedGraphics_CombinedAddApp",
            "SystemSettings_Users_ConnectMSAccount",
            "SystemSettings_Display_ColorProfileSettingsAddColorProfile",
            "SystemSettings_Video_HDRCalibrateButton",
            "SystemSettings_Video_CalibrationWarningText",
            "SystemSettings_Video_CalibrationRecommendText",
            "SystemSettings_Video_CalibrateNoHDRInfoText",
            "SystemSettings_Video_CalibrateOnBatteryInfoText",
        ];
        if INSIDE.contains(&self.id) {
            return true;
        }
        self.id.contains("_CapabilityAccess_") && LISTS.iter().any(|list| self.id.contains(list))
    }
}

impl Page {
    /// Permission that the page is about, as Windows names it for applications.
    pub fn permission(&self) -> Option<&'static str> {
        let subject = self.entries().find_map(|entry| {
            let rest = entry.id.strip_prefix("SystemSettings_CapabilityAccess_")?;
            rest.strip_suffix("_AppList")
        })?;
        Some(match subject {
            "AccountInfo" => "userAccountInformation",
            "AppDiagnostics" => "appDiagnostics",
            "BluetoothSync" => "bluetoothSync",
            "Calendar" => "appointments",
            "Camera" => "webcam",
            "Contacts" => "contacts",
            "Documents" => "documentsLibrary",
            "DownloadsFolder" => "downloadsFolder",
            "Email" => "email",
            "FileSystem" => "broadFileSystemAccess",
            "Gaze" => "gazeInput",
            "GraphicsCaptureProgrammatic" => "graphicsCaptureProgrammatic",
            "GraphicsCaptureWithoutBorder" => "graphicsCaptureWithoutBorder",
            "HumanPresence" => "humanPresence",
            "Location" => "location",
            "Messaging" => "chat",
            "Microphone" => "microphone",
            "Motion" => "activity",
            "MusicLibrary" => "musicLibrary",
            "Notifications" => "userNotificationListener",
            "PhoneCall" => "phoneCall",
            "PhoneCallHistory" => "phoneCallHistory",
            "Pictures" => "picturesLibrary",
            "Radios" => "radios",
            "SystemAIModels" => "systemAIModels",
            "Tasks" => "userDataTasks",
            "Videos" => "videosLibrary",
            _ => return None,
        })
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.groups.iter().flat_map(|group| &group.settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_is_whole() {
        let all = &*CATALOGUE;
        assert_eq!(all.tabs.len(), 11);
        // A misspelled page would silently disappear from its tab.
        for (tab, line) in all
            .tabs
            .iter()
            .zip(PLAN.lines().filter(|line| line.starts_with("T ")))
        {
            let pages = line.rsplit('|').next().unwrap_or_default();
            assert_eq!(tab.pages.len(), pages.split(' ').count(), "{}", tab.name);
        }
        let settings = all.pages.iter().flat_map(Page::entries).count();
        assert!(settings > 1500, "{settings}");
    }

    #[test]
    fn every_page_of_a_tab_has_a_name() {
        for page in CATALOGUE.tabs.iter().flat_map(|tab| &tab.pages) {
            let page = &CATALOGUE.pages[*page];
            assert!(!page.title.is_empty(), "{}", page.name);
        }
    }

    #[test]
    fn privacy_pages_know_their_permission() {
        let permission = |name| CATALOGUE.pages[CATALOGUE.page(name).unwrap()].permission();
        assert_eq!(permission("PrivacyMicrophone"), Some("microphone"));
        assert_eq!(permission("PrivacyWebcam"), Some("webcam"));
        assert_eq!(permission("PCSystemDisplay"), None);
    }

    #[test]
    fn a_page_knows_its_tab() {
        let all = &*CATALOGUE;
        let mouse = all.page("PCSystemDeviceSettings").unwrap();
        assert_eq!(all.tab_of(mouse), all.tab("Devices"));
        let night = all.page("PCSystemDisplayBlueLight").unwrap();
        assert_eq!(all.tab_of(night), all.tab("System"));
    }
}
