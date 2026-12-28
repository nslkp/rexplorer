//! How the user arranged the applications: their order and folders.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::error::Result;

/// One place of the grid of applications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Entry {
    /// ID of an application.
    App(String),
    Folder {
        name: String,
        apps: Vec<String>,
    },
}

fn default_path() -> Result<PathBuf> {
    Ok(config::default_path()?.with_file_name("launchpad.json"))
}

/// Reads the arrangement, `None` until the user makes one.
///
/// # Errors
/// Returns an error if the file exists but cannot be read.
pub fn load() -> Result<Option<Vec<Entry>>> {
    load_from(&default_path()?)
}

fn load_from(path: &Path) -> Result<Option<Vec<Entry>>> {
    match fs::read(path) {
        Ok(raw) => Ok(Some(serde_json::from_slice(&raw)?)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Keeps the arrangement for the next sessions.
///
/// # Errors
/// Returns an error if the file cannot be written.
pub fn save(entries: &[Entry]) -> Result<()> {
    save_to(entries, &default_path()?)
}

fn save_to(entries: &[Entry], path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("json.tmp");
    fs::write(&partial, serde_json::to_vec_pretty(entries)?)?;
    fs::rename(&partial, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrangement_is_kept() {
        let dir = std::env::temp_dir().join(format!("rexplorer_launchpad_{}", std::process::id()));
        let path = dir.join("launchpad.json");
        assert_eq!(load_from(&path).expect("no file yet"), None);
        let entries = vec![
            Entry::App("notepad".to_owned()),
            Entry::Folder {
                name: "Jeux".to_owned(),
                apps: vec!["a".to_owned(), "b".to_owned()],
            },
        ];
        save_to(&entries, &path).expect("save");
        assert_eq!(load_from(&path).expect("load"), Some(entries));
        let _ = fs::remove_dir_all(&dir);
    }
}
