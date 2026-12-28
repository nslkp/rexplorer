//! Crisp monochrome vector SVG icon library for `rexplorer-ui` (zero emojis, zero font deps).
//!
//! All icons use a consistent 16×16 viewBox, `1.5 px` rounded stroke geometry, and pure white
//! paths so Iced's `Svg::color` tints them cleanly for any theme or interactive state.

use iced::widget::svg;
use rexplorer_core::context_menu::ActionId;

/// Built-in vector UI icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// Magnifying glass (Spotlight / search inputs).
    Search,
    /// Open item / launch.
    Open,
    /// Open in new tab.
    NewTab,
    /// Paste from clipboard.
    Paste,
    /// Run with elevated UAC privileges.
    Shield,
    /// Open terminal in directory.
    Terminal,
    /// Copy path / duplicate.
    Copy,
    /// Rename / edit label.
    Rename,
    /// Move to Recycle Bin / destructive delete.
    Trash,
    /// File or system properties.
    Properties,
    /// Refresh view or desktop.
    Refresh,
    /// Display settings.
    Display,
    /// Appearance & personalization.
    Palette,
    /// Fallback to classic Windows menu.
    ClassicMenu,
    /// Close window.
    Close,
    /// Minimize window.
    Minimize,
    /// Zoom / maximize window.
    Zoom,
    /// Sliders / adjustable controls.
    Sliders,
    /// Optical lens.
    Lens,
    /// Completed step.
    Check,
    /// Failure or caution.
    Alert,
    /// Network connection.
    Network,
    /// No network connection.
    Offline,
    /// Sound level.
    Volume,
    /// Sound off.
    Muted,
    /// Notifications.
    Bell,
    /// Notifications kept quiet.
    BellOff,
    /// Screen brightness.
    Brightness,
    /// Battery charge.
    Battery,
    /// Lock the session.
    Lock,
    /// Put the PC to sleep.
    Sleep,
    /// Shut down.
    Power,
    /// System activity.
    Activity,
    /// Keep in place.
    Pin,
    /// Go back.
    Back,
    /// Go forward.
    Forward,
    /// Parent folder.
    Up,
    /// Add.
    Plus,
    /// Personal folder.
    Home,
    /// Every drive.
    Computer,
    /// Text document.
    Document,
    /// Downloaded files.
    Download,
    /// Pictures.
    Picture,
    /// Music.
    Music,
    /// Videos.
    Film,
    /// Internal drive.
    Drive,
    /// Removable drive.
    Usb,
    /// Folder.
    Folder,
    /// Create a folder.
    NewFolder,
    /// List view.
    List,
    /// Icon view.
    Grid,
    /// Cut.
    Cut,
    /// Preview.
    Eye,
    /// Hidden files.
    Hidden,
    /// Put back.
    Undo,
    /// More actions.
    More,
    /// Sort order.
    Sort,
    /// Start playing.
    Play,
    /// Stop playing for a while.
    Pause,
    /// Compressed files.
    Archive,
}

impl Icon {
    /// Raw SVG bytes for this icon.
    #[must_use]
    pub const fn svg_bytes(self) -> &'static [u8] {
        match self {
            Self::Search => SEARCH_SVG,
            Self::Open => OPEN_SVG,
            Self::NewTab => NEW_TAB_SVG,
            Self::Paste => PASTE_SVG,
            Self::Shield => SHIELD_SVG,
            Self::Terminal => TERMINAL_SVG,
            Self::Copy => COPY_SVG,
            Self::Rename => RENAME_SVG,
            Self::Trash => TRASH_SVG,
            Self::Properties => PROPERTIES_SVG,
            Self::Refresh => REFRESH_SVG,
            Self::Display => DISPLAY_SVG,
            Self::Palette => PALETTE_SVG,
            Self::ClassicMenu => CLASSIC_MENU_SVG,
            Self::Close => CLOSE_SVG,
            Self::Minimize => MINIMIZE_SVG,
            Self::Zoom => ZOOM_SVG,
            Self::Sliders => SLIDERS_SVG,
            Self::Lens => LENS_SVG,
            Self::Check => CHECK_SVG,
            Self::Alert => ALERT_SVG,
            Self::Network => NETWORK_SVG,
            Self::Offline => OFFLINE_SVG,
            Self::Volume => VOLUME_SVG,
            Self::Muted => MUTED_SVG,
            Self::Bell => BELL_SVG,
            Self::BellOff => BELL_OFF_SVG,
            Self::Brightness => BRIGHTNESS_SVG,
            Self::Battery => BATTERY_SVG,
            Self::Lock => LOCK_SVG,
            Self::Sleep => SLEEP_SVG,
            Self::Power => POWER_SVG,
            Self::Activity => ACTIVITY_SVG,
            Self::Pin => PIN_SVG,
            Self::Back => BACK_SVG,
            Self::Forward => FORWARD_SVG,
            Self::Up => UP_SVG,
            Self::Plus => PLUS_SVG,
            Self::Home => HOME_SVG,
            Self::Computer => COMPUTER_SVG,
            Self::Document => DOCUMENT_SVG,
            Self::Play => PLAY_SVG,
            Self::Pause => PAUSE_SVG,
            Self::Archive => ARCHIVE_SVG,
            Self::Download => DOWNLOAD_SVG,
            Self::Picture => PICTURE_SVG,
            Self::Music => MUSIC_SVG,
            Self::Film => FILM_SVG,
            Self::Drive => DRIVE_SVG,
            Self::Usb => USB_SVG,
            Self::Folder => FOLDER_SVG,
            Self::NewFolder => NEW_FOLDER_SVG,
            Self::List => LIST_SVG,
            Self::Grid => GRID_SVG,
            Self::Cut => CUT_SVG,
            Self::Eye => EYE_SVG,
            Self::Hidden => HIDDEN_SVG,
            Self::Undo => UNDO_SVG,
            Self::More => MORE_SVG,
            Self::Sort => SORT_SVG,
        }
    }

    /// Builds an Iced [`svg::Handle`] backed by static memory.
    #[must_use]
    pub fn handle(self) -> svg::Handle {
        svg::Handle::from_memory(self.svg_bytes())
    }
}

/// Maps a `rexplorer-core` context menu [`ActionId`] to its matching crisp vector [`Icon`].
#[must_use]
pub fn icon_for_action(action: &ActionId) -> Icon {
    match action {
        ActionId::Open => Icon::Open,
        ActionId::OpenInNewTab => Icon::NewTab,
        ActionId::RunAsAdmin => Icon::Shield,
        ActionId::OpenTerminalHere => Icon::Terminal,
        ActionId::CopyPath => Icon::Copy,
        ActionId::Rename => Icon::Rename,
        ActionId::DeleteToTrash => Icon::Trash,
        ActionId::ShowProperties => Icon::Properties,
        ActionId::RefreshDesktop => Icon::Refresh,
        ActionId::DisplaySettings => Icon::Display,
        ActionId::Personalize => Icon::Palette,
        ActionId::OpenClassicMenu => Icon::ClassicMenu,
        ActionId::Custom(name) => match name.as_str() {
            "paste" => Icon::Paste,
            "copy" => Icon::Copy,
            "cut" => Icon::Cut,
            "new-folder" => Icon::NewFolder,
            "quick-look" => Icon::Eye,
            "restore" => Icon::Undo,
            "delete" | "empty-trash" => Icon::Trash,
            "hidden-files" => Icon::Hidden,
            "search" => Icon::Search,
            "settings" => Icon::Sliders,
            "task-manager" => Icon::Activity,
            "lock" => Icon::Lock,
            "sleep" => Icon::Sleep,
            "power" => Icon::Power,
            "pin" => Icon::Pin,
            "extract" | "compress" => Icon::Archive,
            "unpin" | "minimize" => Icon::Minimize,
            "close" | "close-all" | "quit" => Icon::Close,
            "maximize" => Icon::Zoom,
            name if name.starts_with("sorted-") => Icon::Check,
            name if name.starts_with("sort-") => Icon::Sort,
            _ => Icon::Open,
        },
    }
}

const PLAY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M5 3.3v9.4a.6.6 0 0 0 .9.5l7.6-4.7a.6.6 0 0 0 0-1L5.9 2.8a.6.6 0 0 0-.9.5Z" fill="#FFF"/></svg>"##;

const PAUSE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="4" y="2.8" width="2.9" height="10.4" rx="1" fill="#FFF"/><rect x="9.1" y="2.8" width="2.9" height="10.4" rx="1" fill="#FFF"/></svg>"##;

const ARCHIVE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2" y="2.6" width="12" height="3.4" rx="1.2" stroke="#FFF" stroke-width="1.4"/><path d="M3 6v5.8a1.6 1.6 0 0 0 1.6 1.6h6.8a1.6 1.6 0 0 0 1.6-1.6V6M6.6 8.7h2.8" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/></svg>"##;

const NETWORK_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M1.8 6.2a9 9 0 0 1 12.4 0M4 8.7a5.8 5.8 0 0 1 8 0M6.2 11.1a2.6 2.6 0 0 1 3.6 0" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/><circle cx="8" cy="13.2" r="0.95" fill="#FFF"/></svg>"##;

const OFFLINE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M1.8 6.2a9 9 0 0 1 3-2M8 3.7a9 9 0 0 1 6.2 2.5M4 8.7a5.8 5.8 0 0 1 2.6-1.5M6.2 11.1a2.6 2.6 0 0 1 3.6 0M2.8 2.2l10.6 11.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/></svg>"##;

const VOLUME_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2.2 6.2h2.2L7.6 3.4v9.2L4.4 9.8H2.2Z" stroke="#FFF" stroke-width="1.4" stroke-linejoin="round"/><path d="M10 6.2a2.6 2.6 0 0 1 0 3.6M12 4.4a5.2 5.2 0 0 1 0 7.2" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/></svg>"##;

const MUTED_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2.2 6.2h2.2L7.6 3.4v9.2L4.4 9.8H2.2Z" stroke="#FFF" stroke-width="1.4" stroke-linejoin="round"/><path d="m10.4 6.3 3.4 3.4M13.8 6.3l-3.4 3.4" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/></svg>"##;

const BELL_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2.2a3.9 3.9 0 0 0-3.9 3.9c0 2.9-1.3 3.9-1.3 5h10.4c0-1.1-1.3-2.1-1.3-5A3.9 3.9 0 0 0 8 2.2Z" stroke="#FFF" stroke-width="1.4" stroke-linejoin="round"/><path d="M6.6 13.4a1.5 1.5 0 0 0 2.8 0" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/></svg>"##;

const BELL_OFF_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M5.6 3a3.9 3.9 0 0 1 6.3 3.1c0 1.2.2 2 .5 2.7M10.6 11.1H2.8c0-1.1 1.3-2.1 1.3-5" stroke="#FFF" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.6 13.4a1.5 1.5 0 0 0 2.8 0M2.4 2.4l11.2 11.2" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/></svg>"##;

const BRIGHTNESS_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="2.7" stroke="#FFF" stroke-width="1.45"/><path d="M8 1.9v1.3M8 12.8v1.3M1.9 8h1.3M12.8 8h1.3M3.7 3.7l.9.9M11.4 11.4l.9.9M12.3 3.7l-.9.9M4.6 11.4l-.9.9" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/></svg>"##;

const BATTERY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="1.6" y="4.8" width="11" height="6.4" rx="1.8" stroke="#FFF" stroke-width="1.35"/><path d="M14.4 7v2" stroke="#FFF" stroke-width="1.4" stroke-linecap="round"/><rect x="3.4" y="6.6" width="5.6" height="2.8" rx=".7" fill="#FFF"/></svg>"##;

const LOCK_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="3.2" y="7" width="9.6" height="6.8" rx="1.8" stroke="#FFF" stroke-width="1.45"/><path d="M5.4 7V5a2.6 2.6 0 0 1 5.2 0v2" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/></svg>"##;

const SLEEP_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M13.3 9.6A5.8 5.8 0 0 1 6.4 2.7a5.8 5.8 0 1 0 6.9 6.9Z" stroke="#FFF" stroke-width="1.45" stroke-linejoin="round"/></svg>"##;

const POWER_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2v5.4M4.7 4.2a5.4 5.4 0 1 0 6.6 0" stroke="#FFF" stroke-width="1.5" stroke-linecap="round"/></svg>"##;

const ACTIVITY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M1.8 8.4h2.8l2-5 2.8 9.2 1.8-4.2h3" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const PIN_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M5.6 2.4h4.8l-.6 4 2 2.4H4.2l2-2.4-.6-4ZM8 8.8v4.8" stroke="#FFF" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const SEARCH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="7" cy="7" r="4.6" stroke="#FFF" stroke-width="1.5"/><path d="M10.5 10.5L13.8 13.8" stroke="#FFF" stroke-width="1.5" stroke-linecap="round"/></svg>"##;

const OPEN_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M6.2 3.2H3.8A1.3 1.3 0 0 0 2.5 4.5v7.7a1.3 1.3 0 0 0 1.3 1.3h7.7a1.3 1.3 0 0 0 1.3-1.3V9.8" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/><path d="M9.2 2.5h4.3v4.3M13.3 2.7 7.6 8.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const NEW_TAB_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2.2" y="2.2" width="11.6" height="11.6" rx="2.6" stroke="#FFF" stroke-width="1.45"/><path d="M8 5.2v5.6M5.2 8h5.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/></svg>"##;

const PASTE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="5.4" y="1.8" width="5.2" height="2.4" rx="1" stroke="#FFF" stroke-width="1.35"/><path d="M5.4 3H4a1.3 1.3 0 0 0-1.3 1.3v8.4A1.3 1.3 0 0 0 4 14h8a1.3 1.3 0 0 0 1.3-1.3V4.3A1.3 1.3 0 0 0 12 3h-1.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/><path d="M5.5 8h5M5.5 10.6h3.4" stroke="#FFF" stroke-width="1.35" stroke-linecap="round"/></svg>"##;

const SHIELD_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2 13.2 4v3.8c0 3.2-2.2 5.6-5.2 6.6-3-1-5.2-3.4-5.2-6.6V4L8 2Z" stroke="#FFF" stroke-width="1.45" stroke-linejoin="round"/><path d="M6.1 8.1 7.4 9.4 10.1 6.5" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const TERMINAL_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="1.8" y="2.6" width="12.4" height="10.8" rx="2.3" stroke="#FFF" stroke-width="1.45"/><path d="m4.8 6.4 2.3 1.8-2.3 1.8M8.5 10h2.7" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const COPY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="5.4" y="5.4" width="8.2" height="8.2" rx="1.8" stroke="#FFF" stroke-width="1.45"/><path d="M10.4 5.4V3.8A1.4 1.4 0 0 0 9 2.4H3.8A1.4 1.4 0 0 0 2.4 3.8V9a1.4 1.4 0 0 0 1.4 1.4h1.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/></svg>"##;

const RENAME_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="m10.9 2.7 2.4 2.4-7.4 7.4-3.1.7.7-3.1 7.4-7.4Z" stroke="#FFF" stroke-width="1.4" stroke-linejoin="round"/><path d="m9.4 4.2 2.4 2.4" stroke="#FFF" stroke-width="1.35"/></svg>"##;

const TRASH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2.6 4.4h10.8M6 4.4V3.1a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.3M4.1 4.4l.6 8.3a1.4 1.4 0 0 0 1.4 1.3h3.8a1.4 1.4 0 0 0 1.4-1.3l.6-8.3" stroke="#FFF" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.6 7.2v4.1M9.4 7.2v4.1" stroke="#FFF" stroke-width="1.35" stroke-linecap="round"/></svg>"##;

const PROPERTIES_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="5.8" stroke="#FFF" stroke-width="1.45"/><path d="M8 7.3v3.5" stroke="#FFF" stroke-width="1.5" stroke-linecap="round"/><circle cx="8" cy="5" r="0.85" fill="#FFF"/></svg>"##;

const REFRESH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M13 8a5 5 0 1 1-1.35-3.42L13 6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 2.8V6H9.8" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const DISPLAY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="1.8" y="2.6" width="12.4" height="8.4" rx="1.8" stroke="#FFF" stroke-width="1.45"/><path d="M5.4 13.6h5.2M8 11v2.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/></svg>"##;

const PALETTE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2.2a5.8 5.8 0 1 0 0 11.6h.8a1.5 1.5 0 0 0 1.2-2.4 1.3 1.3 0 0 1 1-2.1h1.2A1.6 1.6 0 0 0 13.8 7.7 5.8 5.8 0 0 0 8 2.2Z" stroke="#FFF" stroke-width="1.4" stroke-linejoin="round"/><circle cx="5.4" cy="6.6" r="0.9" fill="#FFF"/><circle cx="7.8" cy="4.9" r="0.9" fill="#FFF"/><circle cx="10.4" cy="6.4" r="0.9" fill="#FFF"/></svg>"##;

const CLASSIC_MENU_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2.2" y="2.2" width="11.6" height="11.6" rx="2.2" stroke="#FFF" stroke-width="1.4"/><path d="M5 5.8h6M5 8.2h6M5 10.6h4" stroke="#FFF" stroke-width="1.35" stroke-linecap="round"/></svg>"##;

const CLOSE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8" fill="none" stroke="#000" stroke-width="1.4" stroke-linecap="round"><path d="M1.6 1.6l4.8 4.8M6.4 1.6L1.6 6.4"/></svg>"##;

const MINIMIZE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8" fill="none" stroke="#000" stroke-width="1.4" stroke-linecap="round"><path d="M1.2 4h5.6"/></svg>"##;

const ZOOM_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8" fill="none" stroke="#000" stroke-width="1.4" stroke-linecap="round"><path d="M1.2 4h5.6M4 1.2v5.6"/></svg>"##;

const SLIDERS_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8h9M18 8h3M3 16h3M12 16h9"/><circle cx="15" cy="8" r="3"/><circle cx="9" cy="16" r="3"/></svg>"##;

const LENS_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M7.5 12A4.5 4.5 0 0 1 12 7.5"/></svg>"##;

const CHECK_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M3.4 8.5l3 3 6.2-6.6" stroke="#FFF" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const ALERT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 3.4v5.4" stroke="#FFF" stroke-width="1.7" stroke-linecap="round"/><circle cx="8" cy="12" r="1.05" fill="#FFF"/></svg>"##;

const BACK_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M9.8 3.4 5.2 8l4.6 4.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const FORWARD_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M6.2 3.4 10.8 8l-4.6 4.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const UP_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 13V3.4M4 7.2l4-4 4 4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const MORE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="6.2" stroke="#FFF" stroke-width="1.3"/><circle cx="5.2" cy="8" r=".9" fill="#FFF"/><circle cx="8" cy="8" r=".9" fill="#FFF"/><circle cx="10.8" cy="8" r=".9" fill="#FFF"/></svg>"##;

const SORT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2.6 4.4h10.8M4.6 8h6.8M6.6 11.6h2.8" stroke="#FFF" stroke-width="1.45" stroke-linecap="round"/></svg>"##;

const PLUS_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 3.2v9.6M3.2 8h9.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const HOME_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2.4 7.6 8 2.6l5.6 5M4 6.6v6a1 1 0 0 0 1 1h6a1 1 0 0 0 1-1v-6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const COMPUTER_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="3" y="3" width="10" height="7" rx="1.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="M1.6 12.8h12.8" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const DOCUMENT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M9.2 2H4.8a1.3 1.3 0 0 0-1.3 1.3v9.4A1.3 1.3 0 0 0 4.8 14h6.4a1.3 1.3 0 0 0 1.3-1.3V5.3L9.2 2Z" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="M9 2.2v3.2h3.2M5.9 8.6h4.2M5.9 11h2.8" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const DOWNLOAD_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2.6v7M5 6.9l3 3 3-3M2.8 11.4v1a1.3 1.3 0 0 0 1.3 1.3h7.8a1.3 1.3 0 0 0 1.3-1.3v-1" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const PICTURE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2" y="2.8" width="12" height="10.4" rx="2" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><circle cx="5.6" cy="6.2" r="1.1" fill="#FFF"/><path d="m2.6 11.4 3-2.7 2.1 1.8 2.9-3 3 3.1" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const MUSIC_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M6 11.6V3.8l6.6-1.4v7.8" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><circle cx="4.3" cy="11.7" r="1.75" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><circle cx="10.9" cy="10.4" r="1.75" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const FILM_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="1.8" y="3.4" width="12.4" height="9.2" rx="2" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="m6.7 6 3.2 2-3.2 2Z" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const DRIVE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2 9.4 3.7 4a1.3 1.3 0 0 1 1.2-.9h6.2a1.3 1.3 0 0 1 1.2.9L14 9.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><rect x="2" y="8.8" width="12" height="4.4" rx="1.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><circle cx="11.4" cy="11" r=".85" fill="#FFF"/></svg>"##;

const USB_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="4.2" y="6.2" width="7.6" height="7.8" rx="1.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="M5.8 6.2V2.4h4.4v3.8M7.3 4.2h.01M8.7 4.2h.01" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const FOLDER_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2 11.7V4.3A1.3 1.3 0 0 1 3.3 3h2.9l1.5 1.7h5A1.3 1.3 0 0 1 14 6v5.7a1.3 1.3 0 0 1-1.3 1.3H3.3A1.3 1.3 0 0 1 2 11.7Z" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const NEW_FOLDER_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M2 11.7V4.3A1.3 1.3 0 0 1 3.3 3h2.9l1.5 1.7h5A1.3 1.3 0 0 1 14 6v5.7a1.3 1.3 0 0 1-1.3 1.3H3.3A1.3 1.3 0 0 1 2 11.7ZM8 7v3.6M6.2 8.8h3.6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const LIST_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M5.6 4h8M5.6 8h8M5.6 12h8M2.6 4h.01M2.6 8h.01M2.6 12h.01" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const GRID_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2.4" y="2.4" width="4.5" height="4.5" rx="1.1" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><rect x="9.1" y="2.4" width="4.5" height="4.5" rx="1.1" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><rect x="2.4" y="9.1" width="4.5" height="4.5" rx="1.1" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><rect x="9.1" y="9.1" width="4.5" height="4.5" rx="1.1" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const CUT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="4.2" cy="11.8" r="1.9" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><circle cx="11.8" cy="11.8" r="1.9" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="M5.3 10.2 11.2 2.4M10.7 10.2 4.8 2.4" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const EYE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M1.6 8S4 3.8 8 3.8 14.4 8 14.4 8 12 12.2 8 12.2 1.6 8 1.6 8Z" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><circle cx="8" cy="8" r="1.9" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const HIDDEN_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M6.4 4a6 6 0 0 1 1.6-.2c4 0 6.4 4.2 6.4 4.2a11 11 0 0 1-1.8 2.2M4 5.2A10.400 10.400 0 0 0 1.6 8S4 12.200 8 12.200a6 6 0 0 0 2.500-.500M2.800 2.800l10.400 10.400" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const UNDO_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M5.4 3 2.600 5.800l2.800 2.800M2.800 5.800h6.400a3.900 3.900 0 0 1 0 7.800H6" stroke="#FFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
