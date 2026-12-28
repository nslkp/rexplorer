//! Interface languages and their texts.
//!
//! Every language fills the same [`Strings`] structure, so a missing translation does not compile.
//! To add one: write its file, then list it in [`Language`].

mod ar;
mod bn;
mod en;
mod es;
mod fr;
mod hi;
mod zh;

use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// Languages Rexplorer is translated into: the seven most spoken in the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::unsafe_derive_deserialize)] // Its only unsafe call reads the Windows language.
pub enum Language {
    English,
    Chinese,
    Hindi,
    Spanish,
    Arabic,
    French,
    Bengali,
}

impl Language {
    /// Every language, from the most to the least spoken.
    pub const ALL: [Self; 7] = [
        Self::English,
        Self::Chinese,
        Self::Hindi,
        Self::Spanish,
        Self::Arabic,
        Self::French,
        Self::Bengali,
    ];

    /// Language of the Windows interface, or English when it is not translated yet.
    #[must_use]
    pub fn system() -> Self {
        // SAFETY: Takes no argument and only reads a user setting.
        Self::from_windows_id(unsafe { GetUserDefaultUILanguage() })
    }

    /// The low 10 bits of a Windows language identifier hold the language, the rest its region.
    const fn from_windows_id(id: u16) -> Self {
        match id & 0x3FF {
            0x01 => Self::Arabic,
            0x04 => Self::Chinese,
            0x0A => Self::Spanish,
            0x0C => Self::French,
            0x39 => Self::Hindi,
            0x45 => Self::Bengali,
            _ => Self::English,
        }
    }

    /// Name of the language, written in that language.
    #[must_use]
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Chinese => "中文",
            Self::Hindi => "हिन्दी",
            Self::Spanish => "Español",
            Self::Arabic => "العربية",
            Self::French => "Français",
            Self::Bengali => "বাংলা",
        }
    }

    /// Windows locale used to write dates and times.
    #[must_use]
    pub const fn locale(self) -> &'static str {
        match self {
            Self::English => "en-US",
            Self::Chinese => "zh-CN",
            Self::Hindi => "hi-IN",
            Self::Spanish => "es-ES",
            // Egypt rather than Saudi Arabia, whose default calendar is the Hijri one.
            Self::Arabic => "ar-EG",
            Self::French => "fr-FR",
            Self::Bengali => "bn-BD",
        }
    }

    /// `true` when the interface has to be mirrored.
    #[must_use]
    pub const fn is_right_to_left(self) -> bool {
        matches!(self, Self::Arabic)
    }

    /// Texts in this language.
    #[must_use]
    pub const fn strings(self) -> &'static Strings {
        match self {
            Self::English => &en::STRINGS,
            Self::Chinese => &zh::STRINGS,
            Self::Hindi => &hi::STRINGS,
            Self::Spanish => &es::STRINGS,
            Self::Arabic => &ar::STRINGS,
            Self::French => &fr::STRINGS,
            Self::Bengali => &bn::STRINGS,
        }
    }
}

/// All texts of one language.
#[derive(Debug)]
pub struct Strings {
    pub menu: MenuStrings,
    pub setup: SetupStrings,
    pub shell: ShellStrings,
    pub files: FilesStrings,
    pub settings: SettingsStrings,
    pub tasks: TaskStrings,
    pub cli: CliStrings,
}

/// Right-click menus.
#[derive(Debug)]
pub struct MenuStrings {
    pub open: &'static str,
    pub open_in_new_tab: &'static str,
    pub run_as_admin: &'static str,
    pub open_terminal: &'static str,
    pub open_terminal_here: &'static str,
    pub copy_path: &'static str,
    pub rename: &'static str,
    pub move_to_trash: &'static str,
    pub properties: &'static str,
    pub refresh: &'static str,
    pub display_settings: &'static str,
    pub personalize: &'static str,
    pub classic_menu: &'static str,
}

/// A title and the sentence under it.
#[derive(Debug, Clone, Copy)]
pub struct Label {
    pub title: &'static str,
    pub detail: &'static str,
}

/// Installer window.
#[derive(Debug)]
pub struct SetupStrings {
    /// Title in the taskbar.
    pub window_title: &'static str,
    /// Badge shown when nothing is really installed.
    pub simulation: &'static str,

    /// Welcome screen; its title is the product name.
    pub tagline: &'static str,
    pub start: &'static str,

    /// Options screen.
    pub choose: &'static str,
    pub group_before: &'static str,
    pub group_desktop: &'static str,
    pub group_appearance: &'static str,
    pub restore_point: Label,
    pub debloat: Label,
    pub shell: Label,
    pub context_menu: Label,
    pub task_manager: Label,
    pub service: Label,
    pub windows: Label,
    pub logon: Label,
    /// Badge of an option that cannot be installed yet.
    pub soon: &'static str,
    pub back: &'static str,
    pub install: &'static str,
    pub elevation_refused: &'static str,

    /// Installation steps.
    pub step_restore_point: &'static str,
    pub step_backup: &'static str,
    pub step_deploy: &'static str,
    pub step_debloat: &'static str,
    pub step_context_menu: &'static str,
    pub step_task_manager: &'static str,
    pub step_service: &'static str,
    pub step_shell: &'static str,
    pub step_welcome: &'static str,

    /// Progress and result screens.
    pub running: Label,
    pub simulated: Label,
    pub installed: Label,
    /// Stopped after changing Windows.
    pub failed_modified: Label,
    /// Stopped before changing anything.
    pub failed_untouched: Label,
    pub rolling_back: Label,
    pub rolled_back: Label,
    pub rolled_back_partly: Label,
    pub later: &'static str,
    pub restart: &'static str,
    pub restart_refused: &'static str,
    pub close: &'static str,
    pub undo_all: &'static str,
    pub back_to_options: &'static str,

    /// Welcome screen shown after the restart.
    pub after_restart: Label,
    pub lets_go: &'static str,

    /// Name of the restore point in Windows.
    pub restore_point_name: &'static str,
    pub needs_admin: &'static str,
    /// `{}` is an option title.
    pub not_ready: &'static str,
    /// Windows refuses restore points; `{}` is the title of that option.
    pub restore_disabled: &'static str,
}

/// Desktop: top bar, dock, control center, quick search and window switcher.
#[derive(Debug)]
pub struct ShellStrings {
    /// Shown in the top bar when no window is active.
    pub desktop: &'static str,
    /// Every installed application, from the dock.
    pub apps: &'static str,
    /// Folder of the tools of Windows, among the applications.
    pub utilities: &'static str,
    /// Name of a new folder of applications.
    pub folder: &'static str,
    /// Placeholder of the quick search field.
    pub search: &'static str,
    pub no_results: &'static str,
    /// Network state when connected without a known name.
    pub connected: &'static str,
    pub offline: &'static str,
    /// Network tile of the control center (Wi-Fi or cable).
    pub network: &'static str,
    pub volume: &'static str,
    pub brightness: &'static str,
    pub battery: &'static str,
    pub charging: &'static str,
    pub settings: &'static str,
    pub task_manager: &'static str,
    /// Lock the session.
    pub lock: &'static str,
    /// Put the PC to sleep.
    pub sleep: &'static str,
    /// Opens a dialog offering to shut down or restart; hence the ellipsis.
    pub shut_down: &'static str,
    /// Stops Rexplorer itself.
    pub quit: &'static str,
    pub keep_in_dock: &'static str,
    pub remove_from_dock: &'static str,
    /// Closes the windows of one application.
    pub close_app: &'static str,
    pub minimize: &'static str,
    pub maximize: &'static str,
    /// Gives a maximized window its former size back.
    pub restore: &'static str,
    /// Closes every window of the active application.
    pub close_all: &'static str,
    pub notices: &'static str,
    pub clear_all: &'static str,
    pub no_notices: &'static str,
    pub do_not_disturb: &'static str,
    /// Command line help.
    pub about: &'static str,
    pub help_only: &'static str,
}

/// File manager.
#[derive(Debug)]
pub struct FilesStrings {
    /// Page listing the drives.
    pub computer: &'static str,
    /// Sidebar section of the usual folders.
    pub favorites: &'static str,
    /// Sidebar section of the drives.
    pub drives: &'static str,
    pub home: &'static str,
    pub desktop: &'static str,
    pub documents: &'static str,
    pub downloads: &'static str,
    pub pictures: &'static str,
    pub music: &'static str,
    pub videos: &'static str,
    pub trash: &'static str,
    /// Drive without a name.
    pub local_disk: &'static str,
    /// Placeholder of the search field.
    pub search: &'static str,
    pub no_results: &'static str,
    pub empty_folder: &'static str,
    /// Shown when the Recycle Bin holds nothing.
    pub empty_trash_state: &'static str,
    /// Column titles.
    pub name: &'static str,
    pub modified: &'static str,
    pub kind: &'static str,
    pub size: &'static str,
    pub location: &'static str,
    /// Date of deletion.
    pub deleted: &'static str,
    pub new_tab: &'static str,
    /// Also the name of a folder just created.
    pub new_folder: &'static str,
    pub copy: &'static str,
    pub cut: &'static str,
    pub paste: &'static str,
    pub quick_look: &'static str,
    pub restore: &'static str,
    pub delete_forever: &'static str,
    pub empty_trash: &'static str,
    pub show_hidden: &'static str,
    pub hide_hidden: &'static str,
    pub cancel: &'static str,
    /// Adds a folder to the sidebar, under [`Self::favorites`].
    pub pin: &'static str,
    pub unpin: &'static str,
    /// Operations under way.
    pub copying: &'static str,
    pub moving: &'static str,
    pub trashing: &'static str,
    pub deleting: &'static str,
    pub emptying: &'static str,
    pub restoring: &'static str,
    pub extract: &'static str,
    /// Opens the choice of a name and a format.
    pub compress_menu: &'static str,
    pub compress: &'static str,
    pub extracting: &'static str,
    pub compressing: &'static str,
    pub password: &'static str,
    pub password_optional: &'static str,
    /// Asks for the password of an archive.
    pub protected: &'static str,
    pub wrong_password: &'static str,
    pub archive_unreadable: &'static str,
    pub one_item: &'static str,
    /// `{}` is a number.
    pub items: &'static str,
    /// `{}` is a number.
    pub selected: &'static str,
    /// `{}` is a size.
    pub free: &'static str,
    /// `{1}` is the free space, `{2}` the total.
    pub free_of: &'static str,
    pub confirm_delete: Label,
    pub confirm_empty: Label,
    /// The folder shown was removed or its drive unplugged.
    pub missing: &'static str,
    /// Windows refuses access to the folder.
    pub denied: &'static str,
    /// `{}` is a file name.
    pub open_failed: &'static str,
    pub name_taken: &'static str,
    pub name_refused: &'static str,
    /// Copy, move or creation.
    pub operation_failed: &'static str,
    pub trash_failed: &'static str,
    /// Something took the place of a restored item.
    pub restore_taken: &'static str,
    pub restore_failed: &'static str,
    /// The file is only online, or cannot be previewed.
    pub no_preview: &'static str,
    /// Units of size, from the byte to the terabyte.
    pub units: [&'static str; 5],
    /// Decimal separator.
    pub decimal: char,
}

/// Task manager. Texts already in the other groups are not repeated.
#[derive(Debug)]
pub struct TaskStrings {
    /// Page listing the programs.
    pub processes: &'static str,
    pub processor: &'static str,
    pub memory: &'static str,
    pub disk: &'static str,
    /// Graphics card, in one short word.
    pub gpu: &'static str,
    /// Programs without a window.
    pub background: &'static str,
    /// Ends a program at once.
    pub end: &'static str,
    /// Freezes a program where it is.
    pub suspend: &'static str,
    pub resume: &'static str,
    pub suspended: &'static str,
    /// Opens the folder of a program.
    pub show_file: &'static str,
    /// Durations of the charts: a minute, an hour, a day, a week and a month.
    pub ranges: [&'static str; 5],
    pub in_use: &'static str,
    pub available: &'static str,
    /// Memory with files kept at hand.
    pub cached: &'static str,
    /// Memory promised to the programs.
    pub committed: &'static str,
    pub read: &'static str,
    pub written: &'static str,
    /// Share of the time the disk works.
    pub active_time: &'static str,
    pub received: &'static str,
    pub sent: &'static str,
    /// Memory of the graphics card.
    pub gpu_memory: &'static str,
    /// Highest value of the chart.
    pub peak: &'static str,
    /// Title of the programs that use the most of something.
    pub most: &'static str,
    /// `{}` is a size, for each second.
    pub per_second: &'static str,
    /// Nothing was measured in this duration yet.
    pub no_history: &'static str,
    /// Before the end of a part of Windows. `{}` in the title is its name.
    pub confirm: Label,
    /// Windows would stop without this program.
    pub vital: &'static str,
    pub failed: &'static str,
}

/// Settings window. Texts already in [`ShellStrings`], [`FilesStrings`] or [`SetupStrings`] are not repeated.
#[derive(Debug)]
pub struct SettingsStrings {
    // Pages of the sidebar.
    pub display: &'static str,
    pub sound: &'static str,
    pub network: &'static str,
    pub appearance: &'static str,
    /// Top bar and right-click menus.
    pub desktop: &'static str,
    /// Applications started with the session.
    pub startup: &'static str,
    /// Pages left to Windows.
    pub windows: &'static str,
    pub about: &'static str,

    // Display.
    /// Heading of a screen without a name.
    pub screen: &'static str,
    pub main_screen: &'static str,
    pub resolution: &'static str,
    pub refresh_rate: &'static str,
    /// Size of text and applications on a screen.
    pub scale: &'static str,
    /// Follows a value: `150 % (recommended)`.
    pub recommended: &'static str,
    /// `{}` is a number of seconds.
    pub keep_mode: Label,
    pub keep: &'static str,
    pub go_back: &'static str,

    // Sound.
    pub output: &'static str,
    pub input: &'static str,
    pub no_output: &'static str,
    pub no_input: &'static str,

    // Network.
    pub wifi: &'static str,
    pub no_wifi: &'static str,
    pub wifi_is_off: &'static str,
    /// Windows hides the networks from applications without access to the location.
    pub wifi_hidden: Label,
    /// Opens the page of Windows that allows it.
    pub allow: &'static str,
    pub networks: &'static str,
    pub no_networks: &'static str,
    /// Without a password.
    pub open_network: &'static str,
    pub secured: &'static str,
    /// Windows remembers this network.
    pub known: &'static str,
    /// Shown for networks that ask for more than a password.
    pub company_network: Label,
    pub connect: &'static str,
    pub disconnect: &'static str,
    /// Forgets a network and its password.
    pub forget: &'static str,
    pub connecting: &'static str,
    pub join_failed: &'static str,
    pub connection: &'static str,
    pub address: &'static str,

    // Appearance.
    pub theme: &'static str,
    pub theme_windows: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub accent: &'static str,
    pub corners: &'static str,
    pub corners_round: &'static str,
    pub corners_small: &'static str,
    pub corners_square: &'static str,
    pub glass: Label,
    pub windows_dark: Label,
    pub windows_transparent: Label,
    pub language: &'static str,
    pub wallpaper: &'static str,
    /// Opens a file dialog.
    pub choose_picture: &'static str,
    /// Kind of files, in this dialog.
    pub pictures: &'static str,

    // Desktop and menus.
    /// Heading of the settings of the bar at the top of the screen.
    pub top_bar: &'static str,
    pub bar_height: &'static str,
    pub clock_seconds: &'static str,
    /// Heading.
    pub dock: &'static str,
    pub dock_hides: &'static str,
    /// Heading.
    pub right_click: &'static str,
    pub own_menu: Label,
    pub own_menu_desktop: &'static str,
    pub own_menu_files: &'static str,
    /// Windows 11 hides part of its own menu behind “Show more options”.
    pub full_menu: Label,
    /// Heading of the settings of the file manager.
    pub explorer: &'static str,
    pub icon_view: &'static str,
    pub hidden_files: &'static str,

    // Startup.
    pub startup_intro: &'static str,
    pub program_missing: &'static str,
    /// Changing it takes an administrator.
    pub for_everyone: &'static str,
    pub no_startup: &'static str,
    /// A page of Windows without anything for this PC.
    pub nothing_here: &'static str,
    /// A switch of Windows Update, whose name Windows does not share.
    pub early_updates: &'static str,
    pub report_bug: &'static str,
    pub store_apps: Label,

    // Rexplorer: its service, and the way back to Windows.
    pub service_running: &'static str,
    pub service_stopped: &'static str,
    pub service_missing: &'static str,
    pub service_needed: &'static str,
    /// The service gave up on this part to keep Windows working.
    pub blocked: &'static str,
    pub undo: Label,
    /// Opens a confirmation.
    pub undo_action: &'static str,
    pub undo_confirm: Label,
    pub undo_nothing: &'static str,
    /// `{}` is a number.
    pub more_changes: &'static str,

    // Pages of Windows.
    pub windows_intro: &'static str,
    pub updates: &'static str,
    pub bluetooth: &'static str,
    pub printers: &'static str,
    pub mouse: &'static str,
    pub keyboard: &'static str,
    pub power: &'static str,
    pub storage: &'static str,
    pub apps: &'static str,
    pub default_apps: &'static str,
    pub accounts: &'static str,
    pub date: &'static str,
    pub notifications: &'static str,
    pub privacy: &'static str,
    pub security: &'static str,
    pub accessibility: &'static str,
    pub vpn: &'static str,
    pub control_panel: &'static str,

    // About.
    pub pc_name: &'static str,
    pub version: &'static str,
    pub processor: &'static str,
    pub memory: &'static str,

    // Problems.
    pub refused: &'static str,
    pub not_saved: &'static str,
    /// The user refused the elevation prompt.
    pub needs_admin: &'static str,
}

/// Command line of the installer. `{}` stands for a value.
#[derive(Debug)]
pub struct CliStrings {
    pub about: &'static str,
    pub help_dry_run: &'static str,
    pub help_restore: &'static str,
    pub help_welcome: &'static str,
    pub press_enter: &'static str,
    pub window_failed: &'static str,
    pub restore_failed: &'static str,
    pub nothing_to_restore: &'static str,
    pub preview_header: &'static str,
    pub continues_as_admin: &'static str,
    pub restoring: &'static str,
    pub no_backup: &'static str,
    pub restored_shell: &'static str,
    pub restored_settings: &'static str,
    pub removed_files: &'static str,
    pub restore_done: &'static str,
    pub restore_partial: &'static str,
}

/// Lowercase without the accents of Latin letters, so that "editeur" finds "Éditeur".
#[must_use]
pub fn fold(text: &str) -> String {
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

/// Size in the units of the interface, such as `12,4 Mo`.
#[must_use]
pub fn format_size(bytes: u64, units: &[&str; 5], decimal: char) -> String {
    let mut unit = 0;
    let mut divisor = 1u64;
    while bytes / divisor >= 1024 && unit + 1 < units.len() {
        divisor *= 1024;
        unit += 1;
    }
    let tenths = u128::from(bytes) * 10 / u128::from(divisor);
    // One digit after the point is only useful for small numbers.
    if unit == 0 || tenths >= 1000 || tenths.is_multiple_of(10) {
        format!("{} {}", tenths / 10, units[unit])
    } else {
        format!("{}{decimal}{} {}", tenths / 10, tenths % 10, units[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_language_ids_ignore_the_region() {
        assert_eq!(Language::from_windows_id(0x040C), Language::French);
        assert_eq!(Language::from_windows_id(0x0C0C), Language::French);
        assert_eq!(Language::from_windows_id(0x0804), Language::Chinese);
        assert_eq!(Language::from_windows_id(0x0411), Language::English);
    }

    #[test]
    fn placeholders_survive_translation() {
        for language in Language::ALL {
            let strings = language.strings();
            let cli = &strings.cli;
            for text in [
                strings.setup.not_ready,
                strings.files.items,
                strings.files.selected,
                strings.files.free,
                strings.files.open_failed,
                strings.settings.keep_mode.detail,
                strings.settings.more_changes,
                cli.window_failed,
                cli.restore_failed,
                cli.restored_shell,
                cli.restored_settings,
                cli.removed_files,
            ] {
                assert_eq!(text.matches("{}").count(), 1, "{language:?}: {text}");
            }
            let space = strings.files.free_of;
            assert!(space.contains("{1}") && space.contains("{2}"), "{space}");
        }
    }

    #[test]
    fn sizes_are_short() {
        let units = ["o", "Ko", "Mo", "Go", "To"];
        assert_eq!(format_size(0, &units, ','), "0 o");
        assert_eq!(format_size(1023, &units, ','), "1023 o");
        assert_eq!(format_size(1536, &units, ','), "1,5 Ko");
        assert_eq!(
            format_size(500 * 1024 * 1024 + 300_000, &units, ','),
            "500 Mo"
        );
    }
}
