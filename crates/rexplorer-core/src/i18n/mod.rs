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
}

/// Desktop: top bar, dock, control center, quick search and window switcher.
#[derive(Debug)]
pub struct ShellStrings {
    /// Shown in the top bar when no window is active.
    pub desktop: &'static str,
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
    /// Command line help.
    pub about: &'static str,
    pub help_only: &'static str,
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
                cli.window_failed,
                cli.restore_failed,
                cli.restored_shell,
                cli.restored_settings,
                cli.removed_files,
            ] {
                assert_eq!(text.matches("{}").count(), 1, "{language:?}: {text}");
            }
        }
    }
}
