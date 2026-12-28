//! Recycle Bin of the user, read and emptied straight from the drives.
//!
//! Windows only describes its items one property at a time, which takes seconds for a full bin.
//! Each deleted `$R…` file has next to it a small `$I…` file that tells where it comes from.

use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

use crate::desktop::to_wide_null;
use crate::error::{CoreError, Result};
use crate::files;
use crate::progress::Progress;

const FOLDER: &str = "$Recycle.Bin";
/// Files deleted at the same time.
const WORKERS: usize = 8;

/// Deleted file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    /// Where it is now, inside the bin.
    pub path: PathBuf,
    /// Where it was.
    pub origin: PathBuf,
    pub deleted: SystemTime,
}

/// Every item of the bin, on all the drives of the PC, in no particular order.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows does not tell who the user is.
pub fn list() -> Result<Vec<Trashed>> {
    let user = user_id()?;
    // A sleeping drive does not delay the others.
    let readers: Vec<_> = drives()
        .into_iter()
        .map(|drive| {
            let folder = Path::new(&drive).join(FOLDER).join(&user);
            thread::spawn(move || read_folder(&folder))
        })
        .collect();
    Ok(readers
        .into_iter()
        .filter_map(|reader| reader.join().ok())
        .flatten()
        .collect())
}

fn read_folder(folder: &Path) -> Vec<Trashed> {
    let Ok(files) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name();
            let rest = name.to_str()?.strip_prefix("$I")?;
            let (origin, deleted) = describe(&std::fs::read(file.path()).ok()?)?;
            Some(Trashed {
                path: folder.join(format!("$R{rest}")),
                origin,
                deleted,
            })
        })
        .collect()
}

/// Reads a `$I…` file: a version, the size, the date, then the original path.
fn describe(bytes: &[u8]) -> Option<(PathBuf, SystemTime)> {
    /// From 1601, where Windows starts counting, to 1970.
    const EPOCH: Duration = Duration::from_hours(3_234_576);
    let number = |at: usize| {
        let bytes = bytes.get(at..at + 8)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?))
    };
    let path = match number(0)? {
        1 => bytes.get(24..)?,
        2 => bytes.get(28..)?,
        _ => return None,
    };
    let path: Vec<u16> = path
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|unit| *unit != 0)
        .collect();
    let elapsed = Duration::from_micros(number(16)? / 10);
    let deleted = UNIX_EPOCH + elapsed.saturating_sub(EPOCH);
    (!path.is_empty()).then(|| (PathBuf::from(OsString::from_wide(&path)), deleted))
}

/// Deletes for good the items of the bin found at `paths`. Stopping through `progress` is not an
/// error.
///
/// # Errors
/// Returns an error if something could not be deleted, or is not in the bin.
pub fn purge(paths: &[PathBuf], progress: &Arc<Progress>) -> Result<()> {
    if !paths.iter().all(|path| is_inside(path)) {
        return Err(CoreError::InvalidArgument("not in the Recycle Bin"));
    }
    let total = u32::try_from(paths.len()).unwrap_or(u32::MAX);
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let work = || {
        let mut refused = Vec::new();
        while !progress.is_cancelled()
            && let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed))
        {
            if let Err(err) = remove(path) {
                tracing::debug!(%err, "Left to Windows");
                refused.push(path.clone().into_os_string());
            }
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            // A single item has no share to show.
            if total > 1 {
                progress.set(u32::try_from(done).unwrap_or(total), total);
            }
        }
        refused
    };
    let refused: Vec<OsString> = thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS.min(paths.len()))
            .map(|_| scope.spawn(work))
            .collect();
        workers
            .into_iter()
            .filter_map(|worker| worker.join().ok())
            .flatten()
            .collect()
    });
    update_icon();
    if progress.is_cancelled() {
        return Ok(());
    }
    // Windows knows more ways to delete, and has the right words when it cannot.
    files::delete_forever(&refused, progress)
}

/// Whether `path` is an item of a bin: `X:\$Recycle.Bin\user\$R…`.
fn is_inside(path: &Path) -> bool {
    let is_item = path
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.starts_with("$R"));
    let bin = path.ancestors().nth(2);
    is_item
        && bin.and_then(Path::file_name) == Some(OsStr::new(FOLDER))
        && bin
            .and_then(Path::parent)
            .is_some_and(|drive| drive.parent().is_none())
}

fn remove(path: &Path) -> std::io::Result<()> {
    // Links are deleted themselves, never what they point to.
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path)?,
        Ok(_) => std::fs::remove_file(path)?,
        // Already gone: only its description was left behind.
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    // The description goes last: without it, the item would be lost inside the bin.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    std::fs::remove_file(path.with_file_name(name.replacen("$R", "$I", 1)))
}

/// Drives of the PC, as `C:\`. Network drives have no bin.
fn drives() -> Vec<String> {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    // SAFETY: Takes no argument.
    let mask = unsafe { GetLogicalDrives() };
    (0..26_u8)
        .filter(|index| mask & (1 << index) != 0)
        .map(|index| format!("{}:\\", char::from(b'A' + index)))
        .filter(|drive| {
            let name = to_wide_null(drive);
            // SAFETY: `name` is NUL-terminated and outlives the call.
            let kind = unsafe { GetDriveTypeW(PCWSTR(name.as_ptr())) };
            matches!(kind, REMOVABLE | FIXED)
        })
        .collect()
}

/// Identifier of the user, such as `S-1-5-21-…-1001`: the name of their folder in the bin.
pub(crate) fn user_id() -> Result<String> {
    let mut token = HANDLE::default();
    // Aligned for the structure Windows writes at the start.
    let mut buffer = [0_u64; 32];
    let mut length = 0;
    // SAFETY: The token is closed right after its only use, and the size matches the buffer.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token)
            .map_err(|err| CoreError::from_windows("OpenProcessToken", &err))?;
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            u32::try_from(size_of_val(&buffer)).unwrap_or_default(),
            &raw mut length,
        );
        let _ = CloseHandle(token);
        read.map_err(|err| CoreError::from_windows("GetTokenInformation(TokenUser)", &err))?;
    }
    // SAFETY: Windows filled the buffer with this structure, whose pointer leads further into the
    // same buffer, to an identifier of 8 bytes plus 4 for each part counted by its second byte.
    let bytes = unsafe {
        let id = (*buffer.as_ptr().cast::<TOKEN_USER>())
            .User
            .Sid
            .0
            .cast::<u8>();
        std::slice::from_raw_parts(id, 8 + 4 * usize::from(*id.add(1)))
    };
    let authority = bytes[2..8]
        .iter()
        .fold(0_u64, |value, byte| value << 8 | u64::from(*byte));
    let mut id = format!("S-{}-{authority}", bytes[0]);
    for part in bytes[8..].as_chunks::<4>().0 {
        id = format!("{id}-{}", u32::from_le_bytes(*part));
    }
    Ok(id)
}

/// Has the desktop draw the bin full or empty again.
fn update_icon() {
    windows_core::link!("shell32.dll" "system" fn SHUpdateRecycleBinIcon());
    // SAFETY: Takes no argument.
    unsafe { SHUpdateRecycleBinIcon() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_kinds_of_descriptions() {
        let path: Vec<u8> = r"C:\Été\note.txt"
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        let date = (11_644_473_600_u64 + 1_700_000_000) * 10_000_000;
        for version in [1_u64, 2] {
            let mut file = Vec::new();
            for number in [version, 5, date] {
                file.extend(number.to_le_bytes());
            }
            if version == 2 {
                file.extend(16_u32.to_le_bytes());
            }
            file.extend(&path);
            let (origin, deleted) = describe(&file).expect("valid");
            assert_eq!(origin, Path::new(r"C:\Été\note.txt"));
            assert_eq!(deleted, UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        }
        assert!(describe(b"").is_none() && describe(&[9; 40]).is_none());
    }

    #[test]
    fn only_touches_the_bin() {
        assert!(is_inside(Path::new(r"C:\$Recycle.Bin\S-1-5-21\$RAB12.txt")));
        for path in [
            r"C:\Users\me\note.txt",
            r"C:\$Recycle.Bin\S-1-5-21\$IAB12.txt",
            r"C:\$Recycle.Bin\S-1-5-21",
            r"C:\other\$Recycle.Bin\S-1-5-21\$RAB12.txt",
            r"C:\$Recycle.Bin\S-1-5-21\$RAB12\inside.txt",
        ] {
            assert!(!is_inside(Path::new(path)), "{path}");
        }
        let progress = Arc::new(Progress::default());
        assert!(purge(&[PathBuf::from(r"C:\Users\me\note.txt")], &progress).is_err());
    }

    #[test]
    fn knows_the_user() {
        assert!(user_id().is_ok_and(|id| id.starts_with("S-1-")));
        assert!(drives().contains(&"C:\\".to_owned()));
    }
}
