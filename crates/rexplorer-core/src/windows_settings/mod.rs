//! Every setting of Windows, read and changed through the modules of Windows itself.

mod client;
mod host;

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::PCWSTR;

pub use client::{Client, Event, client};
pub use host::run as run_host;

/// Argument that makes the program the process of [`run_host`].
pub const HOST_ARGUMENT: &str = "--windows-settings-host";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Kind {
    /// Windows draws it by hand.
    #[default]
    Custom,
    /// A sentence.
    Text,
    /// A name and its value.
    Info,
    Switch,
    Range,
    /// Text the user types.
    Input,
    List,
    /// Opens or does something.
    Action,
    /// Settings that come and go: devices, applications.
    Collection,
}

impl Kind {
    const fn from_windows(kind: i32) -> Self {
        match kind {
            1 => Self::Text,
            2 => Self::Info,
            3 => Self::Switch,
            4 => Self::Range,
            5 => Self::Input,
            6 => Self::List,
            7 => Self::Action,
            8 => Self::Collection,
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum Value {
    #[default]
    None,
    Bool(bool),
    /// For a list, the place of the choice.
    Number(f64),
    Text(String),
}

/// State of one setting that this PC has a use for.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Setting {
    pub id: String,
    /// Names this setting in [`Client::set`] and [`Client::invoke`].
    pub handle: u64,
    pub kind: Kind,
    /// Name or sentence given by the module, often empty.
    pub label: String,
    /// More about it: state of a device, publisher of an application.
    pub detail: String,
    pub is_enabled: bool,
    /// Decided by the organization that manages this PC.
    pub is_locked: bool,
    /// Windows is still working on it.
    pub is_updating: bool,
    pub value: Value,
    pub range: Option<(f64, f64)>,
    pub choices: Vec<String>,
    pub selected: Option<usize>,
    pub children: Vec<Self>,
    /// What can be done with this device or application.
    pub acts: Vec<Act>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Act {
    pub kind: ActKind,
    /// For [`Client::invoke`].
    pub handle: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActKind {
    Uninstall,
    Modify,
    Move,
    Manage,
    Remove,
    Connect,
    Disconnect,
    Queue,
}

#[derive(Debug, Serialize, Deserialize)]
enum Order {
    /// Replaces the settings on screen.
    Show {
        page: u64,
        settings: Vec<String>,
        /// Place, among the screens, of the one that the page is about.
        screen: usize,
    },
    Set {
        handle: u64,
        value: Value,
    },
    Invoke {
        handle: u64,
        /// Window that what opens belongs to, 0 for none.
        window: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
enum Reply {
    /// About to touch this setting, whose module may crash.
    Working(String),
    Page {
        page: u64,
        settings: Vec<Setting>,
        is_complete: bool,
    },
    Done {
        handle: u64,
        error: Option<String>,
    },
}

/// Text that the settings of Windows use under this name, in the language of Windows.
#[must_use]
pub fn text(name: &str) -> Option<String> {
    let source: Vec<u16> = format!(
        "@{{windows?ms-resource://Windows.UI.SettingsAppThreshold/SystemSettings/Resources/{name}}}"
    )
    .encode_utf16()
    .chain([0])
    .collect();
    let mut buffer = [0_u16; 1024];
    // SAFETY: NUL-terminated source and a buffer of the announced size.
    unsafe { SHLoadIndirectString(PCWSTR(source.as_ptr()), &mut buffer, None) }.ok()?;
    let length = buffer.iter().position(|unit| *unit == 0)?;
    let text = String::from_utf16_lossy(&buffer[..length]);
    (!text.is_empty() && !text.starts_with("@{")).then_some(text)
}
