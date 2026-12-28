//! Applications started with the session.
//!
//! Turning one off leaves its own entry in place: like the Task Manager, this only writes the
//! switch that Windows reads next to it.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::Result;
use crate::registry::{self, Hive, RegistryValue};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// Where Windows finds the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    CommonFolder,
}

impl Source {
    pub const ALL: [Self; 5] = [
        Self::UserRun,
        Self::MachineRun,
        Self::MachineRun32,
        Self::UserFolder,
        Self::CommonFolder,
    ];

    /// Short name, for the command line.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::UserRun => "user",
            Self::MachineRun => "machine",
            Self::MachineRun32 => "machine-32",
            Self::UserFolder => "user-folder",
            Self::CommonFolder => "common-folder",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.key() == key)
    }

    /// Applies to every user, so only an administrator can change it.
    #[must_use]
    pub const fn needs_admin(self) -> bool {
        matches!(
            self,
            Self::MachineRun | Self::MachineRun32 | Self::CommonFolder
        )
    }

    const fn hive(self) -> Hive {
        if self.needs_admin() {
            Hive::Hklm
        } else {
            Hive::Hkcu
        }
    }

    fn switches(self) -> String {
        let kind = match self {
            Self::UserRun | Self::MachineRun => "Run",
            Self::MachineRun32 => "Run32",
            Self::UserFolder | Self::CommonFolder => "StartupFolder",
        };
        format!(r"{APPROVED}\{kind}")
    }

    fn folder(self) -> Option<PathBuf> {
        let base = match self {
            Self::UserFolder => std::env::var_os("APPDATA")?,
            Self::CommonFolder => std::env::var_os("ProgramData")?,
            _ => return None,
        };
        Some(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupApp {
    pub source: Source,
    /// Name of the entry in Windows.
    pub entry: String,
    /// The same, for the user.
    pub name: String,
    /// Program or shortcut, when it still exists.
    pub path: Option<PathBuf>,
    pub is_enabled: bool,
}

/// Lists the applications started with the session, by name.
///
/// # Errors
/// Returns [`crate::CoreError::Win32`] if the registry cannot be read.
pub fn list() -> Result<Vec<StartupApp>> {
    let mut apps = Vec::new();
    for source in Source::ALL {
        let mut found = match source {
            Source::UserRun | Source::MachineRun => in_registry(source, RUN)?,
            Source::MachineRun32 => in_registry(source, RUN_32)?,
            Source::UserFolder | Source::CommonFolder => in_folder(source),
        };
        let switches = source.switches();
        for app in &mut found {
            let switch = registry::read_value(source.hive(), &switches, &app.entry)?;
            app.is_enabled = is_enabled(switch.as_ref());
        }
        apps.append(&mut found);
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    Ok(apps)
}

/// Lets an application start with the session, or not.
///
/// # Errors
/// Returns [`crate::CoreError::Win32`] if Windows refuses, for instance without the rights that
/// [`Source::needs_admin`] announces.
pub fn set_enabled(source: Source, entry: &str, enabled: bool) -> Result<()> {
    registry::write_value(
        source.hive(),
        &source.switches(),
        entry,
        &RegistryValue::Binary(switch(enabled, SystemTime::now())),
    )
}

fn in_registry(source: Source, key: &str) -> Result<Vec<StartupApp>> {
    let mut apps = Vec::new();
    for entry in registry::value_names(source.hive(), key)? {
        let Some(RegistryValue::Sz(command) | RegistryValue::ExpandSz(command)) =
            registry::read_value(source.hive(), key, &entry)?
        else {
            continue;
        };
        // The unnamed value and emptied ones start nothing.
        if entry.is_empty() || command.trim().is_empty() {
            continue;
        }
        apps.push(StartupApp {
            source,
            name: entry.clone(),
            entry,
            path: program_of(&command),
            is_enabled: true,
        });
    }
    Ok(apps)
}

fn in_folder(source: Source) -> Vec<StartupApp> {
    let Some(entries) = source.folder().and_then(|folder| folder.read_dir().ok()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let entry = file.file_name().to_string_lossy().into_owned();
            if entry.eq_ignore_ascii_case("desktop.ini") || path.is_dir() {
                return None;
            }
            Some(StartupApp {
                source,
                name: path.file_stem()?.to_string_lossy().into_owned(),
                entry,
                path: Some(path),
                is_enabled: true,
            })
        })
        .collect()
}

/// Program of a command line, quoted or not, with its variables replaced.
fn program_of(command: &str) -> Option<PathBuf> {
    let command = expand(command.trim());
    if let Some(quoted) = command.strip_prefix('"') {
        return existing(quoted.split('"').next()?);
    }
    // Without quotes, a space may belong to the path: takes the shortest one that exists.
    command
        .match_indices(' ')
        .map(|(end, _)| &command[..end])
        .chain(std::iter::once(command.as_str()))
        .find_map(existing)
}

fn existing(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    [path.to_path_buf(), path.with_extension("exe")]
        .into_iter()
        .find(|path| path.is_file())
}

fn expand(command: &str) -> String {
    let mut parts = command.split('%');
    let mut expanded = parts.next().unwrap_or_default().to_owned();
    let mut rest: Vec<&str> = parts.collect();
    rest.reverse();
    while let Some(name) = rest.pop() {
        match (std::env::var(name), rest.last()) {
            (Ok(value), Some(_)) if !name.is_empty() => {
                expanded.push_str(&value);
                expanded.push_str(rest.pop().unwrap_or_default());
            }
            _ => {
                expanded.push('%');
                expanded.push_str(name);
            }
        }
    }
    expanded
}

/// Windows starts what has no switch. Otherwise the lowest bit of the first byte says no.
fn is_enabled(switch: Option<&RegistryValue>) -> bool {
    match switch {
        Some(RegistryValue::Binary(bytes)) => bytes.first().is_none_or(|first| first & 1 == 0),
        _ => true,
    }
}

/// Switch as Windows writes it: the state, then the date when it was turned off.
fn switch(enabled: bool, now: SystemTime) -> Vec<u8> {
    /// Between the origins of dates of Windows and of Unix, in tenths of microseconds.
    const EPOCH: u128 = 116_444_736_000_000_000;
    if enabled {
        return [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].to_vec();
    }
    let elapsed = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let date = u64::try_from(EPOCH + elapsed.as_nanos() / 100).unwrap_or_default();
    [&[3, 0, 0, 0][..], &date.to_le_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_read_back() {
        let now = SystemTime::now();
        for enabled in [true, false] {
            let bytes = switch(enabled, now);
            assert_eq!(bytes.len(), 12);
            assert_eq!(is_enabled(Some(&RegistryValue::Binary(bytes))), enabled);
        }
        assert!(is_enabled(None));
        // Written by some versions of Windows.
        assert!(is_enabled(Some(&RegistryValue::Binary(vec![6, 0]))));
        assert!(!is_enabled(Some(&RegistryValue::Binary(vec![7, 0]))));
    }

    #[test]
    fn programs_are_found_in_their_command() {
        let root = std::env::var("SystemRoot").unwrap();
        let notepad = PathBuf::from(&root).join(r"System32\notepad.exe");
        for command in [
            format!(r#""{root}\System32\notepad.exe" --quiet "a b""#),
            format!(r"{root}\System32\notepad.exe -x"),
            r"%SystemRoot%\System32\notepad.exe".to_owned(),
            format!(r"{root}\System32\notepad /tray"),
        ] {
            assert_eq!(program_of(&command), Some(notepad.clone()), "{command}");
        }
        assert_eq!(program_of(r"C:\nowhere\100%.exe"), None);
        assert_eq!(expand("100% of %"), "100% of %");
    }

    #[test]
    fn sources_have_a_name() {
        for source in Source::ALL {
            assert_eq!(Source::from_key(source.key()), Some(source));
        }
        assert!(list().is_ok());
    }
}
