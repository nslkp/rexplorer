//! Texts of the settings of Windows, in the language of Windows.
//!
//! Windows takes a few milliseconds for each, and there are thousands: they are read once for a
//! version of Windows, then kept in a file.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash as _, Hasher as _};
use std::path::PathBuf;

use iced::futures::Stream;
use iced::futures::channel::mpsc;
use rexplorer_core::windows_settings;
use rexplorer_core::{paths, registry};

use crate::catalogue::CATALOGUE;

/// Texts used outside of the pages.
pub mod known {
    pub const HOME: &str = "SettingsPageGroupHome/DisplayName";
    pub const MANAGED: &str = "SystemSettings_A9_Storage_IsPolicyManaged";
    pub const UNINSTALL: &str = "UninstallDialog/PrimaryButtonText";
    pub const MODIFY: &str = "SettingsEdit/Content";
    pub const MOVE: &str = "SystemSettings_StorageSense_AppSizesList_MoveButton2/Text";
    pub const MANAGE: &str = "AdvancedOptionsButton/Content";
    pub const REMOVE: &str = "PrinterRemoveButton";
    pub const CONNECT: &str = "SettingsDevicesPageConnectButton";
    pub const DISCONNECT: &str = "SettingsDevicesPageDisconnectButton";
    pub const QUEUE: &str = "PrintQueueButtonTitle";
    pub const BLUETOOTH: &str = "SettingsPageBluetooth/DisplayName";

    pub const PICK_SCREEN: &str = "SystemSettings_Display_MonitorSelection2/DisplayName";
    pub const IDENTIFY: &str = "SystemSettings_Display_MonitorAction_Identify/Content";
    pub const APPLY: &str = "SystemSettings_Display_MonitorAction_Apply/Content";
    pub const CANCEL: &str = "SystemSettings_Display_MonitorAction_Cancel/Content";
    pub const SCREENS: &str = "SettingsGroupDisplayMultiDisplaySettings/DisplayName";
    pub const SCREENS_DETAIL: &str =
        "SettingsGroupDisplayMultiDisplaySettings/AdditionalDescription";
    pub const LIGHT: &str = "SettingsGroupDisplayBrightnessColorSettings/DisplayName";
    pub const BRIGHTNESS_DETAIL: &str =
        "SystemSettings_Display_BrightnessSlice/AdditionalDescription";
    pub const LAYOUT: &str = "SettingsGroupDisplayScaleAndLayoutSettings/DisplayName";
    pub const HDR: &str = "SystemSettings_Display_AdvancedColorSupport2/DisplayName";
    pub const LOCAL_ACCOUNT: &str = "SystemSettings_Users_LocalAccount";
    pub const TASKBAR_PLACE_DETAIL: &str = "SystemSettings_DesktopTaskbar_Lo_Description";

    /// Places of the taskbar, as its module counts them.
    pub const TASKBAR_PLACES: [&str; 4] = [
        "SystemSettings_DesktopTaskbar_Lo_4",
        "SystemSettings_DesktopTaskbar_Lo_2",
        "SystemSettings_DesktopTaskbar_Lo_1",
        "SystemSettings_DesktopTaskbar_Lo_3",
    ];
    pub const START_LAYOUTS: [&str; 3] = [
        "SystemSettings_Start_DefaultLayout/Content",
        "SystemSettings_Start_MorePinnedLayout/Content",
        "SystemSettings_Start_MoreRecommendedLayout/Content",
    ];
    pub const START_SIZES: [&str; 3] = [
        "SystemSettings_Start_StartMenuSize_Automatic",
        "SystemSettings_Start_StartMenuSize_Small",
        "SystemSettings_Start_StartMenuSize_Large",
    ];

    /// Names of the choices of a setting whose module only knows places.
    pub fn choices(setting: &str) -> &'static [&'static str] {
        match setting {
            "SystemSettings_DesktopTaskbar_Lo" => &TASKBAR_PLACES,
            "SystemSettings_Start_ChooseLayout" => &START_LAYOUTS,
            "SystemSettings_Start_StartMenuSize" => &START_SIZES,
            _ => &[],
        }
    }

    pub const ALL: [&str; 23] = [
        HOME,
        MANAGED,
        UNINSTALL,
        MODIFY,
        MOVE,
        MANAGE,
        REMOVE,
        CONNECT,
        DISCONNECT,
        QUEUE,
        BLUETOOTH,
        PICK_SCREEN,
        IDENTIFY,
        APPLY,
        CANCEL,
        SCREENS,
        SCREENS_DETAIL,
        LIGHT,
        BRIGHTNESS_DETAIL,
        LAYOUT,
        HDR,
        LOCAL_ACCOUNT,
        TASKBAR_PLACE_DETAIL,
    ];
}

/// Choices that Windows tells in English, whatever its language.
const CHOICES: [(&str, &str); 4] = [
    (
        "White",
        "SystemSettings_Accessibility_MouseCursorWhiteColorLabel",
    ),
    (
        "Black",
        "SystemSettings_Accessibility_MouseCursorBlackColorLabel",
    ),
    (
        "Inverted",
        "SystemSettings_Accessibility_MouseCursorInvertedColorLabel",
    ),
    (
        "Custom",
        "SystemSettings_Accessibility_MouseCursorCustomColorLabel",
    ),
];

/// How many readers work together: Windows answers several as fast as one.
const READERS: usize = 4;

#[derive(Debug, Default)]
pub struct Words(HashMap<String, String>);

impl Words {
    /// `None` until it is read, or when this version of Windows has no such text.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// Name of a choice, for the few that need another one.
    pub fn choice<'a>(&'a self, choice: &'a str) -> &'a str {
        CHOICES
            .iter()
            .find(|(name, _)| *name == choice)
            .and_then(|(_, text)| self.get(text))
            .unwrap_or(choice)
    }

    pub fn add(&mut self, more: Vec<(String, String)>) {
        self.0.extend(more);
    }
}

/// Every text of the catalogue, the ones seen first before the others.
pub fn read() -> impl Stream<Item = Vec<(String, String)>> {
    let (sender, receiver) = mpsc::unbounded();
    std::thread::spawn(move || {
        let file = cache();
        if let Some(words) = file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, String>>(&bytes).ok())
        {
            let _ = sender.unbounded_send(words.into_iter().collect());
            return;
        }
        let mut all = BTreeMap::new();
        for names in [first(), rest()] {
            for names in names.chunks(READERS * 16) {
                let words = resolve(names);
                all.extend(words.iter().cloned());
                if sender.unbounded_send(words).is_err() {
                    return;
                }
            }
        }
        if let Some(file) = file {
            keep(&file, &all);
        }
    });
    receiver
}

fn resolve(names: &[String]) -> Vec<(String, String)> {
    std::thread::scope(|scope| {
        let readers: Vec<_> = names
            .chunks(names.len().div_ceil(READERS).max(1))
            .map(|names| {
                scope.spawn(move || {
                    let read = |name: &String| Some((name.clone(), windows_settings::text(name)?));
                    names.iter().filter_map(read).collect::<Vec<_>>()
                })
            })
            .collect();
        readers
            .into_iter()
            .flat_map(|reader| reader.join().unwrap_or_default())
            .collect()
    })
}

/// Titles of the tabs and of their lines.
fn first() -> Vec<String> {
    let tabs = CATALOGUE.tabs.iter().map(|tab| tab.title.to_owned());
    let lines = CATALOGUE.tabs.iter().flat_map(|tab| &tab.pages);
    let lines = lines.flat_map(|page| {
        let title = CATALOGUE.pages[*page].title;
        [
            title.to_owned(),
            beside(title, "Description"),
            beside(title, "GroupName"),
        ]
    });
    let lists = [
        &known::TASKBAR_PLACES[..],
        &known::START_LAYOUTS,
        &known::START_SIZES,
    ];
    let known = known::ALL.iter().chain(lists.into_iter().flatten());
    let known = known.map(|&name| name.to_owned());
    let choices = CHOICES.iter().map(|(_, name)| (*name).to_owned());
    known.chain(choices).chain(tabs).chain(lines).collect()
}

fn rest() -> Vec<String> {
    let groups = CATALOGUE.pages.iter().flat_map(|page| &page.groups);
    let mut names: Vec<String> = groups
        .flat_map(|group| {
            let title = group.title.map(ToOwned::to_owned);
            let entries = group.settings.iter();
            title.into_iter().chain(entries.flat_map(|entry| {
                [entry.name.clone(), entry.detail.clone()]
                    .into_iter()
                    .flatten()
            }))
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Text of the same page as `title`, under another name.
pub fn beside(title: &str, name: &str) -> String {
    let page = title.split('/').next().unwrap_or_default();
    format!("{page}/{name}")
}

/// File for this version of Windows, in its current language.
fn cache() -> Option<PathBuf> {
    const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let text = |hive, key: &str, name: &str| match registry::read_value(hive, key, name) {
        Ok(Some(registry::RegistryValue::Sz(text))) => Some(text),
        Ok(Some(registry::RegistryValue::Dword(number))) => Some(number.to_string()),
        Ok(Some(registry::RegistryValue::MultiSz(texts))) => texts.into_iter().next(),
        _ => None,
    };
    let build = text(registry::Hive::Hklm, VERSION, "CurrentBuildNumber")?;
    let revision = text(registry::Hive::Hklm, VERSION, "UBR").unwrap_or_default();
    let languages = r"Control Panel\Desktop";
    let language = text(registry::Hive::Hkcu, languages, "PreferredUILanguages")
        .or_else(|| {
            text(
                registry::Hive::Hkcu,
                r"Control Panel\International",
                "LocaleName",
            )
        })
        .unwrap_or_default();
    // Another plan needs other texts.
    let mut plan = std::hash::DefaultHasher::new();
    [first(), rest()].hash(&mut plan);
    let plan = plan.finish();
    let name = format!("windows-texts-{build}.{revision}-{language}-{plan:x}.json");
    Some(paths::data_dir().ok()?.join("cache").join(name))
}

fn keep(file: &std::path::Path, words: &BTreeMap<String, String>) {
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, serde_json::to_vec(words)?));
    if let Err(err) = written {
        tracing::warn!(%err, "Could not keep the texts of Windows");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_its_texts_under_one_name() {
        assert_eq!(
            beside("SettingsPageAudio/DisplayName", "Description"),
            "SettingsPageAudio/Description"
        );
        assert!(first().len() > 200);
        assert!(rest().len() > 1000);
    }
}
