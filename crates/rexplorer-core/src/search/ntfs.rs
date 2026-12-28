//! Reads the names of an NTFS drive from its file table, then follows its change journal.
//!
//! Nothing is ever written to the drive. Windows only opens the file table to administrators and to
//! `NT AUTHORITY\SYSTEM`; anyone else can list the folders one by one with [`list`], and follow the
//! same journal for the files they may see. The drive is never kept open between two calls, so that
//! it can still be ejected.

use std::collections::HashSet;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_HANDLE_EOF, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_TRAVERSE, FileIdBothDirectoryInfo,
    GetDriveTypeW, GetFileInformationByHandleEx, GetLogicalDrives, GetVolumeInformationW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_GET_NTFS_FILE_RECORD, FSCTL_GET_NTFS_VOLUME_DATA,
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL,
    MFT_ENUM_DATA_V0, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0, USN_REASON_BASIC_INFO_CHANGE,
    USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE, USN_REASON_HARD_LINK_CHANGE,
    USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
};
use windows::core::PCWSTR;

use super::index::{Index, Node};
use crate::desktop::to_wide_null;
use crate::error::{CoreError, Result};

/// Place of the top folder in every NTFS file table. Those before and just after it belong to the
/// file system itself.
const ROOT: u32 = 5;
const FIRST_FILE: u32 = 16;
const BUFFER: usize = 1024 * 1024;

/// Drives [`Volume`] can read: NTFS, and always there.
#[must_use]
pub fn drives() -> Vec<PathBuf> {
    const FIXED: u32 = 3;
    // SAFETY: Takes no argument.
    let present = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, _)| present >> bit & 1 == 1)
        .filter_map(|(_, letter)| {
            let root = format!("{letter}:\\");
            let name = to_wide_null(&root);
            let name = PCWSTR(name.as_ptr());
            let mut system = [0u16; 32];
            // SAFETY: `name` is NUL-terminated and `system` carries its own length.
            let readable = unsafe {
                GetDriveTypeW(name) == FIXED
                    && GetVolumeInformationW(name, None, None, None, None, Some(&mut system))
                        .is_ok()
            };
            (readable && system.starts_with(&"NTFS\0".encode_utf16().collect::<Vec<_>>()))
                .then(|| PathBuf::from(root))
        })
        .collect()
}

/// Follows what changes on an NTFS drive.
#[derive(Debug)]
pub struct Journal {
    root: PathBuf,
    /// Opened with administrator rights: Windows then tells the names too.
    privileged: bool,
    id: u64,
    next: i64,
}

impl Journal {
    /// Changes from now on, for a person without administrator rights. `None` when the drive has no
    /// journal.
    #[must_use]
    pub fn open(root: &Path) -> Option<Self> {
        Self::start(root, &open(root, false).ok()?, false)
    }

    fn start(root: &Path, drive: &File, privileged: bool) -> Option<Self> {
        let mut buffer = [0u64; 16];
        let answer = control(drive, FSCTL_QUERY_USN_JOURNAL, &(), &mut buffer).ok()??;
        if answer.len() < size_of::<USN_JOURNAL_DATA_V0>() {
            return None;
        }
        // SAFETY: Plain numbers, entirely inside `answer` as checked above.
        let data = unsafe {
            answer
                .as_ptr()
                .cast::<USN_JOURNAL_DATA_V0>()
                .read_unaligned()
        };
        Some(Self {
            root: root.to_path_buf(),
            privileged,
            id: data.UsnJournalID,
            next: data.NextUsn,
        })
    }

    /// Places in the file table of the folders whose content changed since the last call.
    ///
    /// # Errors
    /// Returns an error when the journal no longer tells everything: the drive has to be read
    /// again.
    pub fn changed_folders(&mut self) -> Result<HashSet<u32>> {
        let mut folders = HashSet::new();
        self.read(|_, record| {
            folders.insert(record.parent);
        })?;
        Ok(folders)
    }

    fn read(&mut self, mut each: impl FnMut(&File, &Record)) -> Result<()> {
        let drive = open(&self.root, self.privileged)?;
        let (code, more_reasons) = if self.privileged {
            (FSCTL_READ_USN_JOURNAL, USN_REASON_BASIC_INFO_CHANGE)
        } else {
            (FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, 0)
        };
        let mut question = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: self.next,
            ReasonMask: USN_REASON_FILE_CREATE
                | USN_REASON_FILE_DELETE
                | USN_REASON_RENAME_OLD_NAME
                | USN_REASON_RENAME_NEW_NAME
                | USN_REASON_HARD_LINK_CHANGE
                | more_reasons,
            UsnJournalID: self.id,
            ..READ_USN_JOURNAL_DATA_V0::default()
        };
        let mut buffer = vec![0u64; 64 * 1024 / 8];
        while let Some(answer) = control(&drive, code, &question, &mut buffer)? {
            let Some((next, records)) = answer.split_first_chunk::<8>() else {
                break;
            };
            for record in Records(records) {
                each(&drive, &record);
            }
            let next = i64::from_le_bytes(*next);
            if next == question.StartUsn {
                break;
            }
            question.StartUsn = next;
        }
        self.next = question.StartUsn;
        Ok(())
    }
}

/// Index of a whole NTFS drive, read with administrator rights. Items have the number of their
/// place in the file table.
#[derive(Debug)]
pub struct Volume {
    index: Index,
    /// `None` when the drive has none.
    journal: Option<Journal>,
}

impl Volume {
    /// Reads every name of the drive `root` (`C:\`). Takes a few seconds.
    ///
    /// # Errors
    /// Returns [`CoreError::Io`] without administrator rights, or [`CoreError::Win32`] if the
    /// drive is not NTFS.
    pub fn read(root: &Path) -> Result<Self> {
        let drive = open(root, true)?;
        // Noted first: what changes while reading is read again from the journal.
        let journal = Journal::start(root, &drive, true);
        let mut index = Index::new(root.to_path_buf(), ROOT);
        let mut question = MFT_ENUM_DATA_V0 {
            HighUsn: i64::MAX,
            ..MFT_ENUM_DATA_V0::default()
        };
        let mut buffer = vec![0u64; BUFFER / 8];
        while let Some(answer) = control(&drive, FSCTL_ENUM_USN_DATA, &question, &mut buffer)? {
            let Some((next, records)) = answer.split_first_chunk::<8>() else {
                break;
            };
            question.StartFileReferenceNumber = u64::from_le_bytes(*next);
            for record in Records(records) {
                add(&mut index, &record);
            }
        }
        index.shrink();
        Ok(Self { index, journal })
    }

    #[must_use]
    pub const fn index(&self) -> &Index {
        &self.index
    }

    /// Adds the files found by [`links`].
    pub fn add_links(&mut self, links: &[(u32, Vec<Place>)]) {
        for (number, places) in links {
            set_places(&mut self.index, *number, places);
        }
    }

    /// Applies what changed on the drive since the last call. Immediate.
    ///
    /// # Errors
    /// Returns an error when the journal no longer tells everything, or does not exist: the drive
    /// has to be read again.
    pub fn update(&mut self) -> Result<()> {
        let index = &mut self.index;
        self.journal
            .as_mut()
            .ok_or(CoreError::InvalidArgument("drive without a journal"))?
            .read(|drive, record| {
                if record.reason & USN_REASON_FILE_DELETE != 0 {
                    index.remove(record.number);
                } else if record.reason & USN_REASON_HARD_LINK_CHANGE != 0
                    || index.has_links(record.number)
                {
                    // The journal tells about one place only. Gone since when there is no answer:
                    // its deletion follows.
                    if let Some(places) = places(drive, record.number) {
                        add(index, record);
                        set_places(index, record.number, &places);
                    }
                } else if record.reason & USN_REASON_RENAME_OLD_NAME == 0
                    || record.reason & USN_REASON_RENAME_NEW_NAME != 0
                {
                    add(index, record);
                }
            })
    }
}

/// Folder that holds a file, and its name there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    parent: u32,
    name: String,
}

/// Files that are in several places at once (hard links, very common in the Windows folder).
/// [`Volume::read`] only sees one of their places.
///
/// Asks about files one by one, which takes longer: the volume can already be used meanwhile.
///
/// # Errors
/// Returns [`CoreError::Io`] without administrator rights.
pub fn links(root: &Path) -> Result<Vec<(u32, Vec<Place>)>> {
    let drive = open(root, true)?;
    let mut found = Vec::new();
    let mut buffer = [0u64; RECORD_WORDS];
    // Windows answers with the closest file that exists at or before the place asked for.
    let mut next = last_record(&drive)?;
    while let Some(record) = file_record(&drive, next, &mut buffer) {
        if let Ok(number) = u32::try_from(record.number)
            && number >= FIRST_FILE
            && record.is_base()
            && record.link_count() > 1
            && let Some(places) = record.places(&drive)
            && places.len() > 1
        {
            found.push((number, places));
        }
        let Some(before) = record.number.checked_sub(1).filter(|before| *before < next) else {
            break;
        };
        next = before;
    }
    Ok(found)
}

/// End of the file table.
fn last_record(drive: &File) -> Result<u64> {
    let mut buffer = [0u64; 16];
    let answer = control(drive, FSCTL_GET_NTFS_VOLUME_DATA, &(), &mut buffer)?.unwrap_or_default();
    // `NTFS_VOLUME_DATA_BUFFER`.
    u32_at(answer, 48)
        .zip(u64_at(answer, 56))
        .and_then(|(record, table)| table.checked_div(u64::from(record))?.checked_sub(1))
        .ok_or(CoreError::InvalidArgument("not an NTFS drive"))
}

fn set_places(index: &mut Index, number: u32, places: &[Place]) {
    let Some(hidden) = index.is_hidden(number) else {
        return;
    };
    if index.is_dir(number) {
        return;
    }
    let nodes: Vec<Node<'_>> = places
        .iter()
        .map(|place| Node {
            parent: place.parent,
            name: &place.name,
            is_dir: false,
            hidden,
        })
        .collect();
    index.set_places(number, &nodes);
}

fn places(drive: &File, number: u32) -> Option<Vec<Place>> {
    let mut buffer = [0u64; RECORD_WORDS];
    let record = file_record(drive, u64::from(number), &mut buffer)?;
    (record.number == u64::from(number)).then(|| record.places(drive))?
}

/// Room for one record of the file table, and what comes before it.
const RECORD_WORDS: usize = 4096 / 8 + 2;

/// Record of the file table, exactly as on the drive.
struct FileRecord<'a> {
    number: u64,
    bytes: &'a [u8],
}

fn file_record<'a>(
    drive: &File,
    number: u64,
    buffer: &'a mut [u64; RECORD_WORDS],
) -> Option<FileRecord<'a>> {
    let answer = control(drive, FSCTL_GET_NTFS_FILE_RECORD, &number, buffer).ok()??;
    FileRecord::read(answer)
}

impl<'a> FileRecord<'a> {
    /// Reads an `NTFS_FILE_RECORD_OUTPUT_BUFFER`.
    fn read(answer: &'a [u8]) -> Option<Self> {
        let length = u32_at(answer, 8)? as usize;
        let bytes = answer.get(12..)?;
        Some(Self {
            number: u64_at(answer, 0)? & 0xFFFF_FFFF_FFFF,
            bytes: bytes.get(..length).unwrap_or(bytes),
        })
        .filter(|record| record.bytes.starts_with(b"FILE"))
    }

    /// Files with many attributes have several records; the others point to this one.
    fn is_base(&self) -> bool {
        u64_at(self.bytes, 0x20) == Some(0)
    }

    fn link_count(&self) -> u16 {
        u16_at(self.bytes, 0x12).unwrap_or_default()
    }

    /// Attributes kept in the record itself: their kind and their content.
    fn attributes(&self) -> impl Iterator<Item = (u32, &'a [u8])> {
        let bytes = self.bytes;
        let mut at = usize::from(u16_at(bytes, 0x14).unwrap_or(u16::MAX));
        std::iter::from_fn(move || {
            loop {
                let kind = u32_at(bytes, at).filter(|kind| *kind != u32::MAX)?;
                let length = u32_at(bytes, at + 4).filter(|length| *length >= 16)? as usize;
                let attribute = bytes.get(at..at + length)?;
                at += length;
                if attribute[8] != 0 {
                    continue;
                }
                let start = usize::from(u16_at(attribute, 0x14)?);
                let size = u32_at(attribute, 0x10)? as usize;
                return Some((kind, attribute.get(start..start + size)?));
            }
        })
    }

    fn own_places(&self) -> Vec<Place> {
        const FILE_NAME: u32 = 0x30;
        /// Short name kept for old programs, next to the real one.
        const DOS: u8 = 2;
        self.attributes()
            .filter(|(kind, _)| *kind == FILE_NAME)
            .filter_map(|(_, content)| {
                let length = usize::from(*content.get(0x40)?) * 2;
                if *content.get(0x41)? == DOS {
                    return None;
                }
                Some(Place {
                    parent: record_number(u64_at(content, 0)?)?,
                    name: utf16(content.get(0x42..0x42 + length)?),
                })
            })
            .collect()
    }

    /// Every place of the file, or `None` when some cannot be read.
    fn places(&self, drive: &File) -> Option<Vec<Place>> {
        let mut places = self.own_places();
        for number in self.other_records()? {
            let mut buffer = [0u64; RECORD_WORDS];
            let other = file_record(drive, number, &mut buffer)?;
            if other.number != number {
                return None;
            }
            places.extend(other.own_places());
        }
        Some(places).filter(|places| !places.is_empty())
    }

    /// Other records of this file that hold names.
    fn other_records(&self) -> Option<Vec<u64>> {
        const ATTRIBUTE_LIST: u32 = 0x20;
        const FILE_NAME: u32 = 0x30;
        let Some((_, list)) = self.attributes().find(|(kind, _)| *kind == ATTRIBUTE_LIST) else {
            return Some(Vec::new());
        };
        let mut records = Vec::new();
        let mut at = 0;
        while at < list.len() {
            let length = usize::from(u16_at(list, at + 4)?);
            let record = u64_at(list, at + 0x10)? & 0xFFFF_FFFF_FFFF;
            if u32_at(list, at)? == FILE_NAME && record != self.number && !records.contains(&record)
            {
                records.push(record);
            }
            if length == 0 {
                return None;
            }
            at += length;
        }
        Some(records)
    }
}

fn add(index: &mut Index, record: &Record) {
    if record.number >= FIRST_FILE && (record.parent == ROOT || record.parent >= FIRST_FILE) {
        index.set(
            record.number,
            Node {
                parent: record.parent,
                name: &record.name,
                is_dir: record.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                hidden: record.attributes & FILE_ATTRIBUTE_HIDDEN.0 != 0,
            },
        );
    }
}

/// File or folder found by [`list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Place in the file table of the drive.
    pub record: u32,
    pub name: String,
    pub is_dir: bool,
    pub hidden: bool,
    /// Points somewhere else: what is behind it is listed over there.
    pub is_link: bool,
}

/// Place of the top folder of a drive in its file table.
pub const TOP: u32 = ROOT;

/// Lists a folder of an NTFS drive.
///
/// # Errors
/// Returns [`CoreError::Io`] if the folder is gone or refused.
pub fn list(folder: &Path) -> Result<Vec<Listed>> {
    // Tags of folders that lead elsewhere: junctions and symbolic links.
    const MOUNT_POINT: u32 = 0xA000_0003;
    const SYMLINK: u32 = 0xA000_000C;
    let folder = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(folder)?;
    let mut items = Vec::new();
    let mut buffer = vec![0u64; 64 * 1024 / 8];
    loop {
        // SAFETY: The buffer is announced with its own size and outlives the call.
        let read = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(folder.as_raw_handle()),
                FileIdBothDirectoryInfo,
                buffer.as_mut_ptr().cast::<c_void>(),
                u32::try_from(size_of_val(buffer.as_slice())).unwrap_or_default(),
            )
        };
        match read {
            Ok(()) => {}
            Err(err) if err.code() == ERROR_NO_MORE_FILES.to_hresult() => {
                return Ok(items);
            }
            Err(err) => {
                return Err(CoreError::from_windows(
                    "GetFileInformationByHandleEx",
                    &err,
                ));
            }
        }
        let bytes: &[u8] =
            // SAFETY: Every byte of the buffer is initialized.
            unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), size_of_val(&*buffer)) };
        let mut at = 0;
        while let Some(entry) = bytes.get(at..) {
            // `FILE_ID_BOTH_DIR_INFO`.
            let field = |at| u32_at(entry, at).unwrap_or_default();
            let (attributes, length, tag) = (field(56), field(60) as usize, field(64));
            let name = utf16(entry.get(104..104 + length).unwrap_or_default());
            if let Some(record) = u64_at(entry, 96).and_then(record_number)
                && !matches!(name.as_str(), "." | "..")
                && record >= FIRST_FILE
            {
                items.push(Listed {
                    record,
                    name,
                    is_dir: attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                    hidden: attributes & FILE_ATTRIBUTE_HIDDEN.0 != 0,
                    is_link: attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                        && matches!(tag, MOUNT_POINT | SYMLINK),
                });
            }
            let next = field(0) as usize;
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

fn open(root: &Path, privileged: bool) -> Result<File> {
    let root = root.to_string_lossy();
    let mut options = OpenOptions::new();
    let drive = if privileged {
        options.read(true);
        format!(r"\\.\{}", root.trim_end_matches('\\'))
    } else {
        options
            .access_mode(FILE_TRAVERSE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0);
        format!(r"\\.\{root}")
    };
    Ok(options.open(drive)?)
}

/// Asks the file system a question. `None` when there is nothing left to read.
fn control<'a, T>(
    drive: &File,
    code: u32,
    question: &T,
    buffer: &'a mut [u64],
) -> Result<Option<&'a [u8]>> {
    let size = u32::try_from(size_of_val(buffer)).unwrap_or(u32::MAX);
    let mut written = 0;
    // SAFETY: Both buffers are announced with their own size and outlive the call.
    let result = unsafe {
        DeviceIoControl(
            HANDLE(drive.as_raw_handle()),
            code,
            Some((&raw const *question).cast::<c_void>()),
            u32::try_from(size_of::<T>()).unwrap_or_default(),
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            size,
            Some(&raw mut written),
            None,
        )
    };
    match result {
        Ok(()) => {
            // SAFETY: Windows wrote `written` bytes at the start of `buffer`, never more than its
            // size.
            Ok(Some(unsafe {
                std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), written.min(size) as usize)
            }))
        }
        Err(err) if err.code() == ERROR_HANDLE_EOF.to_hresult() => Ok(None),
        Err(err) => Err(CoreError::from_windows("DeviceIoControl", &err)),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Record {
    number: u32,
    parent: u32,
    reason: u32,
    attributes: u32,
    name: String,
}

/// Records of a buffer (`USN_RECORD_V2`). Stops at the first one that makes no sense.
struct Records<'a>(&'a [u8]);

impl Iterator for Records<'_> {
    type Item = Record;

    fn next(&mut self) -> Option<Record> {
        loop {
            let length = u32::from_le_bytes(*self.0.first_chunk()?) as usize;
            let record = self.0.get(..length).filter(|record| record.len() >= 60)?;
            self.0 = &self.0[length..];
            // Another version, never used on NTFS unless asked for, is skipped.
            if let Some(record) = parse(record) {
                return Some(record);
            }
        }
    }
}

fn parse(record: &[u8]) -> Option<Record> {
    if u16_at(record, 4)? != 2 {
        return None;
    }
    let length = usize::from(u16_at(record, 56)?);
    let start = usize::from(u16_at(record, 58)?);
    Some(Record {
        number: record_number(u64_at(record, 8)?)?,
        parent: record_number(u64_at(record, 16)?)?,
        reason: u32_at(record, 40)?,
        attributes: u32_at(record, 52)?,
        name: utf16(record.get(start..start + length)?),
    })
}

/// Place in the file table: the first 48 bits. The others count how many times it was used.
fn record_number(reference: u64) -> Option<u32> {
    u32::try_from(reference & 0xFFFF_FFFF_FFFF).ok()
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..)?
        .first_chunk()
        .copied()
        .map(u16::from_le_bytes)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..)?
        .first_chunk()
        .copied()
        .map(u32::from_le_bytes)
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    bytes
        .get(at..)?
        .first_chunk()
        .copied()
        .map(u64::from_le_bytes)
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(number: u64, parent: u64, name: &str) -> Vec<u8> {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let length = (60 + name.len()).next_multiple_of(8);
        let mut bytes = vec![0; length];
        bytes[0..4].copy_from_slice(&u32::try_from(length).unwrap().to_le_bytes());
        bytes[4] = 2;
        bytes[8..16].copy_from_slice(&number.to_le_bytes());
        bytes[16..24].copy_from_slice(&parent.to_le_bytes());
        bytes[52] = 0x12;
        bytes[56..58].copy_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        bytes[58] = 60;
        bytes[60..60 + name.len()].copy_from_slice(&name);
        bytes
    }

    #[test]
    fn reads_records_and_refuses_damaged_ones() {
        let mut bytes = record((7 << 48) + 1234, (3 << 48) + 5, "Été");
        bytes.extend(record(1235, 1234, "b.txt"));
        let records: Vec<_> = Records(&bytes).collect();
        assert_eq!(records.len(), 2);
        assert_eq!((records[0].number, records[0].parent), (1234, 5));
        assert_eq!(
            (records[0].name.as_str(), records[0].attributes),
            ("Été", 0x12)
        );
        for cut in 0..bytes.len() {
            let _ = Records(&bytes[..cut]).count();
        }
        bytes[56] = 0xFF;
        assert_eq!(Records(&bytes).count(), 1);
        assert_eq!(Records(&[0; 64]).count(), 0);
    }

    #[test]
    fn finds_the_system_drive() {
        let system = std::env::var("SystemDrive").unwrap() + "\\";
        assert!(drives().contains(&PathBuf::from(system)));
    }

    #[test]
    fn follows_the_drive_without_any_right() {
        let folder = std::env::temp_dir().join(format!("rexplorer-usn-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("inside")).unwrap();
        let root: PathBuf = folder.components().take(2).collect();
        let record = |path: &Path| {
            let items = list(path.parent().unwrap()).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            items.iter().find(|item| item.name == name).unwrap().record
        };
        let (folder_record, inside) = (record(&folder), record(&folder.join("inside")));

        let mut journal = Journal::open(&root).expect("a journal without rights");
        std::fs::write(folder.join("inside").join("new.txt"), "").unwrap();
        assert!(journal.changed_folders().unwrap().contains(&inside));
        std::fs::rename(folder.join("inside"), folder.join("moved")).unwrap();
        assert!(journal.changed_folders().unwrap().contains(&folder_record));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// File record with these names: folder, kind of name, name.
    fn file_with(names: &[(u32, u8, &str)]) -> Vec<u8> {
        let mut record = vec![0u8; 0x38];
        record[..4].copy_from_slice(b"FILE");
        record[0x12] = u8::try_from(names.len()).unwrap();
        record[0x14] = 0x38;
        for (parent, kind, name) in names {
            let mut content = vec![0u8; 0x42];
            content[..4].copy_from_slice(&parent.to_le_bytes());
            content[0x40] = u8::try_from(name.encode_utf16().count()).unwrap();
            content[0x41] = *kind;
            content.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
            let length = (24 + content.len()).next_multiple_of(8);
            let mut attribute = vec![0u8; length];
            attribute[0] = 0x30;
            attribute[4..8].copy_from_slice(&u32::try_from(length).unwrap().to_le_bytes());
            attribute[16..20].copy_from_slice(&u32::try_from(content.len()).unwrap().to_le_bytes());
            attribute[20] = 24;
            attribute[24..24 + content.len()].copy_from_slice(&content);
            record.extend(attribute);
        }
        record.extend(u32::MAX.to_le_bytes());
        let mut answer = 77u64.to_le_bytes().to_vec();
        answer.extend(u32::try_from(record.len()).unwrap().to_le_bytes());
        answer.extend(record);
        answer
    }

    #[test]
    fn reads_every_place_of_a_file() {
        let answer = file_with(&[
            (40, 1, "notepad.exe"),
            (41, 2, "BLOCNO~1.EXE"),
            (41, 1, "Bloc-notes été.exe"),
        ]);
        let record = FileRecord::read(&answer).unwrap();
        assert_eq!(
            (record.number, record.is_base(), record.link_count()),
            (77, true, 3)
        );
        let places = record.own_places();
        let places: Vec<_> = places
            .iter()
            .map(|place| (place.parent, place.name.as_str()))
            .collect();
        assert_eq!(places, [(40, "notepad.exe"), (41, "Bloc-notes été.exe")]);
        assert_eq!(record.other_records(), Some(Vec::new()));
        for cut in 0..answer.len() {
            if let Some(record) = FileRecord::read(&answer[..cut]) {
                let _ = (record.own_places(), record.other_records());
            }
        }
    }

    /// Needs administrator rights, and only reads. Run it with `--ignored --nocapture`.
    #[test]
    #[ignore = "needs administrator rights"]
    fn reads_and_follows_the_system_drive() {
        let root = PathBuf::from(std::env::var("SystemDrive").unwrap() + "\\");
        let started = std::time::Instant::now();
        let mut volume = Volume::read(&root).expect("read the drive");
        println!("{} names in {:?}", volume.index().len(), started.elapsed());

        let name = format!("rexplorer-ntfs-{}.txt", std::process::id());
        let file = std::env::temp_dir().join(&name);
        std::fs::write(&file, "").unwrap();
        volume.update().expect("follow");
        assert!(volume.index().locate(&file).is_some());
        std::fs::remove_file(&file).unwrap();
        volume.update().expect("follow");
        assert_eq!(volume.index().locate(&file), None);

        let started = std::time::Instant::now();
        let links = links(&root).expect("read the links");
        println!(
            "{} files in several places in {:?}",
            links.len(),
            started.elapsed()
        );
        volume.add_links(&links);
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        assert!(volume.index().locate(&system.join("notepad.exe")).is_some());

        for text in ["e", "explorer", "*.dll", "rexplorer lib rs"] {
            let query = super::super::Query::parse(text).unwrap();
            let started = std::time::Instant::now();
            let found = volume.index().find(&query, None, true, 2000).1;
            println!("{text:?}: {found} in {:?}", started.elapsed());
        }
    }
}
