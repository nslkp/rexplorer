//! Icons of the applications kept on the disk. Asking Windows for all of them takes several seconds,
//! reading them back a few milliseconds.

use std::fs;
use std::path::PathBuf;

use crate::desktop::apps::IconImage;
use crate::error::Result;
use crate::paths;

/// Changes with the format, so that an older file is left aside.
const HEADER: &[u8] = b"rexplorer icons 1\n";

fn default_path() -> Result<PathBuf> {
    Ok(paths::data_dir()?.join("icons.cache"))
}

/// Icons by application, or nothing if there is no usable file.
#[must_use]
pub fn load() -> Vec<(String, IconImage)> {
    default_path()
        .ok()
        .and_then(|path| fs::read(path).ok())
        .map_or_else(Vec::new, |raw| decode(&raw))
}

/// Replaces the icons kept on the disk.
///
/// # Errors
/// Returns an error if the file cannot be written.
pub fn save<'a>(icons: impl Iterator<Item = (&'a str, u32, u32, &'a [u8])>) -> Result<()> {
    let path = default_path()?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let partial = path.with_extension("tmp");
    fs::write(&partial, encode(icons))?;
    fs::rename(&partial, &path)?;
    Ok(())
}

fn encode<'a>(icons: impl Iterator<Item = (&'a str, u32, u32, &'a [u8])>) -> Vec<u8> {
    let mut raw = HEADER.to_vec();
    for (id, width, height, rgba) in icons {
        let Ok(length) = u32::try_from(id.len()) else {
            continue;
        };
        for number in [length, width, height] {
            raw.extend(number.to_le_bytes());
        }
        raw.extend(id.as_bytes());
        raw.extend(rgba);
    }
    raw
}

fn decode(raw: &[u8]) -> Vec<(String, IconImage)> {
    let mut icons = Vec::new();
    let mut rest = raw.strip_prefix(HEADER).unwrap_or_default();
    // A damaged end is left out.
    while let Some((id, icon, next)) = decode_one(rest) {
        icons.push((id, icon));
        rest = next;
    }
    icons
}

fn decode_one(raw: &[u8]) -> Option<(String, IconImage, &[u8])> {
    let number = |at: usize| Some(u32::from_le_bytes(*raw.get(at..)?.first_chunk()?));
    let (length, width, height) = (number(0)?, number(4)?, number(8)?);
    let (id, raw) = raw
        .get(12..)?
        .split_at_checked(usize::try_from(length).ok()?)?;
    let pixels = width.checked_mul(height)?.checked_mul(4)?;
    let (rgba, rest) = raw.split_at_checked(usize::try_from(pixels).ok()?)?;
    let icon = IconImage {
        width,
        height,
        rgba: rgba.to_vec(),
    };
    Some((String::from_utf8(id.to_vec()).ok()?, icon, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_come_back_and_a_damaged_file_is_harmless() {
        let (a, b) = ([1, 2, 3, 4], [5; 8]);
        let raw = encode([("a", 1, 1, &a[..]), ("éb", 2, 1, &b[..])].into_iter());
        let icons = decode(&raw);
        assert_eq!(icons.len(), 2);
        assert_eq!((icons[1].0.as_str(), icons[1].1.width), ("éb", 2));
        assert_eq!(icons[1].1.rgba, b);
        assert_eq!(decode(&raw[..raw.len() - 1]).len(), 1);
        assert_eq!(decode(b"something else").len(), 0);
    }
}
