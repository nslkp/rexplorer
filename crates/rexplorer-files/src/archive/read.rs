//! Listing and extraction.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rexplorer_core::files;
use rexplorer_core::progress::Progress;
use sevenz_rust2::{ArchiveReader, Password};
use unrar::error::Code;
use zip::ZipArchive;
use zip::result::ZipError;

use super::{Contents, Draft, Failure, Item, Meter, Metered, free_path, stem};

/// A list stops there: this is a glance.
const MOST_ITEMS: usize = 50_000;
const LISTING: Duration = Duration::from_secs(4);
/// Data read at once.
const CHUNK: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Zip,
    SevenZip,
    Rar,
    Tar(Packing),
    /// One file, compressed alone.
    Single(Packing),
    /// Left to the tool that comes with Windows.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Packing {
    None,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
}

type Reader = Box<dyn Read>;

/// Recognizes an archive by its first bytes: names lie.
fn kind(path: &Path) -> io::Result<Kind> {
    let mut start = Vec::new();
    File::open(path)?.take(512).read_to_end(&mut start)?;
    let packing = match start.as_slice() {
        [b'P', b'K', 3 | 5 | 7, ..] => return Ok(Kind::Zip),
        [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, ..] => return Ok(Kind::SevenZip),
        [b'R', b'a', b'r', b'!', 0x1A, 7, ..] => return Ok(Kind::Rar),
        [0x1F, 0x8B, ..] => Packing::Gzip,
        [b'B', b'Z', b'h', ..] => Packing::Bzip2,
        [0xFD, b'7', b'z', b'X', b'Z', 0, ..] => Packing::Xz,
        [0x28, 0xB5, 0x2F, 0xFD, ..] => Packing::Zstd,
        _ => Packing::None,
    };
    let mut inside = Vec::new();
    // Damaged data is reported later, by whoever reads all of it.
    let _ = unpack(File::open(path)?, packing)?
        .take(512)
        .read_to_end(&mut inside);
    let is_tar = inside.get(257..262) == Some(b"ustar") || is_old_tar(&inside);
    Ok(match (is_tar, packing) {
        (true, _) => Kind::Tar(packing),
        (false, Packing::None) => Kind::Other,
        (false, _) => Kind::Single(packing),
    })
}

/// The first tar archives have no signature, only a checksum of their header.
fn is_old_tar(header: &[u8]) -> bool {
    header.len() == 512
        && header[0] != 0
        && std::str::from_utf8(&header[148..156])
            .ok()
            .map(|text| text.trim_matches(['\0', ' ']))
            .and_then(|text| u32::from_str_radix(text, 8).ok())
            .is_some_and(|written| {
                let sum = |range: std::ops::Range<usize>| {
                    header[range].iter().copied().map(u32::from).sum::<u32>()
                };
                written == sum(0..148) + 8 * u32::from(b' ') + sum(156..512)
            })
}

fn unpack(file: impl Read + 'static, packing: Packing) -> io::Result<Reader> {
    let file = BufReader::with_capacity(CHUNK, file);
    Ok(match packing {
        Packing::None => Box::new(file),
        Packing::Gzip => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        Packing::Bzip2 => Box::new(bzip2::bufread::MultiBzDecoder::new(file)),
        Packing::Xz => Box::new(liblzma::bufread::XzDecoder::new_multi_decoder(file)),
        Packing::Zstd => Box::new(zstd::Decoder::with_buffer(file)?),
    })
}

// Errors -----------------------------------------------------------------------------------------

fn from_zip(err: ZipError, had_password: bool) -> Failure {
    match err {
        ZipError::Io(err) if !had_password => Failure::Io(err),
        ZipError::InvalidPassword => Failure::Password,
        // Older ciphers only notice a wrong password once the data makes no sense.
        _ if had_password => Failure::Password,
        ZipError::UnsupportedArchive(reason) if reason.to_lowercase().contains("password") => {
            Failure::Password
        }
        err => Failure::Broken(err.to_string()),
    }
}

fn from_7z(err: sevenz_rust2::Error, had_password: bool) -> Failure {
    use sevenz_rust2::Error;
    match err {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => Failure::Password,
        _ if had_password => Failure::Password,
        Error::Io(err, _) | Error::FileOpen(err, _) => Failure::Io(err),
        err => Failure::Broken(err.to_string()),
    }
}

fn from_rar(err: &unrar::error::UnrarError, had_password: bool) -> Failure {
    match err.code {
        Code::MissingPassword | Code::BadPassword => Failure::Password,
        Code::BadData if had_password => Failure::Password,
        _ => Failure::Broken(err.to_string()),
    }
}

// Listing ----------------------------------------------------------------------------------------

/// What `path` holds.
pub fn list(path: &Path, password: Option<&str>) -> Result<Contents, Failure> {
    let mut contents = Contents::default();
    let items = &mut contents.items;
    match kind(path)? {
        Kind::Zip => {
            let archive = open_zip(path)?;
            for index in 0..archive.len().min(MOST_ITEMS) {
                let entry = archive
                    .by_index_data(index)
                    .map_err(|err| from_zip(err, false))?;
                items.push(Item {
                    path: tidy(&zip_name(entry.name(), entry.name_raw())),
                    is_dir: entry.is_dir(),
                    size: entry.size(),
                    date: entry.last_modified().and_then(zip_date),
                });
            }
            contents.more = archive.len() > MOST_ITEMS;
        }
        Kind::SevenZip => {
            let key = password.map_or_else(Password::empty, Password::from);
            let archive = sevenz_rust2::Archive::open_with_password(path, &key)
                .map_err(|err| from_7z(err, password.is_some()))?;
            contents.more = archive.files.len() > MOST_ITEMS;
            items.extend(archive.files.iter().take(MOST_ITEMS).map(|entry| {
                Item {
                    path: tidy(&entry.name),
                    is_dir: entry.is_directory,
                    size: entry.size,
                    date: entry
                        .has_last_modified_date
                        .then(|| entry.last_modified_date.into()),
                }
            }));
        }
        Kind::Rar => {
            let archive = match password {
                Some(password) => unrar::Archive::with_password(path, password).as_first_part(),
                None => unrar::Archive::new(path).as_first_part(),
            };
            for entry in archive
                .open_for_listing()
                .map_err(|err| from_rar(&err, password.is_some()))?
            {
                let entry = entry.map_err(|err| from_rar(&err, password.is_some()))?;
                if items.len() == MOST_ITEMS {
                    contents.more = true;
                    break;
                }
                items.push(Item {
                    path: tidy(&entry.filename.to_string_lossy()),
                    is_dir: entry.is_directory(),
                    size: entry.unpacked_size,
                    date: rar_date(entry.file_time),
                });
            }
        }
        Kind::Tar(packing) => {
            // The items are spread along the file: all of it has to be read.
            let started = Instant::now();
            let mut archive = tar::Archive::new(unpack(File::open(path)?, packing)?);
            for entry in archive.entries()? {
                let entry = entry?;
                if items.len() == MOST_ITEMS || started.elapsed() > LISTING {
                    contents.more = true;
                    break;
                }
                items.push(Item {
                    path: tidy(&String::from_utf8_lossy(&entry.path_bytes())),
                    is_dir: entry.header().entry_type().is_dir(),
                    size: entry.size(),
                    date: tar_date(&entry),
                });
            }
        }
        Kind::Single(_) => items.push(Item {
            path: single_name(path),
            is_dir: false,
            size: 0,
            date: None,
        }),
        Kind::Other => list_with_windows(path, &mut contents)?,
    }
    Ok(contents)
}

/// Path with `/` between folders, and nothing around.
fn tidy(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").trim_matches('/').to_owned()
}

fn zip_name(name: Result<std::borrow::Cow<'_, str>, ZipError>, raw: &[u8]) -> String {
    name.map_or_else(
        |_| String::from_utf8_lossy(raw).into_owned(),
        std::borrow::Cow::into_owned,
    )
}

fn zip_date(date: zip::DateTime) -> Option<SystemTime> {
    files::from_clock_time([
        date.year(),
        date.month().into(),
        date.day().into(),
        date.hour().into(),
        date.minute().into(),
        date.second().into(),
    ])
}

/// Dates of RAR are written like the ones of DOS.
fn rar_date(packed: u32) -> Option<SystemTime> {
    let part = |shift: u32, bits: u32| {
        u16::try_from(packed >> shift & ((1 << bits) - 1)).unwrap_or_default()
    };
    files::from_clock_time([
        1980 + part(25, 7),
        part(21, 4),
        part(16, 5),
        part(11, 5),
        part(5, 6),
        part(0, 5) * 2,
    ])
}

fn tar_date<R: Read>(entry: &tar::Entry<'_, R>) -> Option<SystemTime> {
    let seconds = entry.header().mtime().ok().filter(|time| *time > 0)?;
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

fn single_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    stem(&name).to_owned()
}

fn open_zip(path: &Path) -> Result<ZipArchive<BufReader<File>>, Failure> {
    ZipArchive::new(BufReader::with_capacity(CHUNK, File::open(path)?))
        .map_err(|err| from_zip(err, false))
}

// Extraction -------------------------------------------------------------------------------------

/// Extracts `archive` next to it, and returns what appeared: the only item it holds, or a folder
/// with its name. Nothing existing is replaced, and nothing is left when it fails.
pub fn extract(
    archive: &Path,
    password: Option<&str>,
    progress: &Arc<Progress>,
) -> Result<PathBuf, Failure> {
    let folder = archive.parent().unwrap_or(Path::new("."));
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let draft = free_path(folder, &format!("{}.extraction", stem(&name)), true);
    std::fs::create_dir(&draft)?;
    let draft = Draft(Some(draft));
    let target = Target {
        folder: draft.path(),
        // Files from the internet stay marked as such, so that Windows keeps warning.
        mark: std::fs::read(mark_of(archive)).ok(),
    };

    let result = match kind(archive)? {
        Kind::Zip => extract_zip(archive, password, &target, progress),
        Kind::SevenZip => extract_7z(archive, password, &target, progress),
        Kind::Rar => extract_rar(archive, password, &target, progress),
        Kind::Tar(packing) => extract_tar(archive, packing, &target, progress),
        Kind::Single(packing) => {
            let meter = RefCell::new(Meter::new(progress, archive.metadata()?.len()));
            let mut reader = unpack_metered(archive, packing, &meter)?;
            target.write(&single_name(archive), &mut reader, None)
        }
        Kind::Other => extract_with_windows(archive, &target, progress),
    };
    if progress.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    result?;
    progress.set(1, 1);

    let mut items = std::fs::read_dir(draft.path())?.flatten();
    let (first, second) = (items.next(), items.next());
    drop(items);
    if let (Some(only), None) = (first, second) {
        let is_dir = only.path().is_dir();
        let path = free_path(folder, &only.file_name().to_string_lossy(), is_dir);
        std::fs::rename(only.path(), &path)?;
        // Now empty, the draft goes.
        return Ok(path);
    }
    let path = free_path(folder, stem(&name), true);
    std::fs::rename(draft.path(), &path)?;
    draft.keep();
    Ok(path)
}

/// Where Windows notes that a file comes from the internet.
fn mark_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

/// Folder being filled.
struct Target<'a> {
    folder: &'a Path,
    mark: Option<Vec<u8>>,
}

impl Target<'_> {
    /// Place of an item inside the folder, whatever its name tries.
    fn place(&self, name: &str) -> Option<PathBuf> {
        let mut path = self.folder.to_path_buf();
        let mut parts = 0;
        for part in name.split(['/', '\\']) {
            // Neither the drive nor the way up.
            let is_drive = parts == 0 && part.len() == 2 && part.ends_with(':');
            if part.is_empty() || part == "." || part == ".." || is_drive {
                continue;
            }
            path.push(allowed(part));
            parts += 1;
        }
        (parts > 0).then_some(path)
    }

    fn folder(&self, name: &str) -> Result<(), Failure> {
        if let Some(path) = self.place(name) {
            std::fs::create_dir_all(path)?;
        }
        Ok(())
    }

    fn write(
        &self,
        name: &str,
        reader: &mut dyn Read,
        date: Option<SystemTime>,
    ) -> Result<(), Failure> {
        let Some(path) = self.place(name) else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = File::create(&path)?;
        let mut buffer = vec![0; CHUNK];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count])?;
        }
        self.finish(&path, Some(&file), date);
        Ok(())
    }

    /// Dates and marks a file, once written.
    fn finish(&self, path: &Path, file: Option<&File>, date: Option<SystemTime>) {
        if let Some(mark) = &self.mark
            && let Err(err) = std::fs::write(mark_of(path), mark)
        {
            // Disks without that notion exist.
            tracing::debug!(%err, "Origin not kept");
        }
        if let (Some(file), Some(date)) = (file, date) {
            let _ = file.set_modified(date);
        }
    }
}

/// Name Windows accepts for `part`.
fn allowed(part: &str) -> String {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let mut name: String = part
        .chars()
        .map(|c| {
            if c.is_control() || r#":*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if name.ends_with(['.', ' ']) {
        name.push('_');
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_uppercase();
    let is_port = base.len() == 4
        && (base.starts_with("COM") || base.starts_with("LPT"))
        && base.ends_with(|c: char| c.is_ascii_digit());
    if RESERVED.contains(&base.as_str()) || is_port {
        name.insert(0, '_');
    }
    name
}

fn extract_zip(
    path: &Path,
    password: Option<&str>,
    target: &Target<'_>,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    let mut archive = open_zip(path)?;
    let total = archive
        .decompressed_size()
        .and_then(|size| u64::try_from(size).ok())
        .unwrap_or_default();
    let meter = RefCell::new(Meter::new(progress, total));
    for index in 0..archive.len() {
        let entry = archive
            .by_index_data(index)
            .map_err(|err| from_zip(err, false))?;
        let name = zip_name(entry.name(), entry.name_raw());
        let is_encrypted = entry.encrypted();
        if entry.is_dir() {
            target.folder(&name)?;
            continue;
        }
        // A link could lead anywhere.
        if entry.is_symlink() {
            continue;
        }
        let date = entry.last_modified().and_then(zip_date);
        let file = match password.filter(|_| is_encrypted) {
            Some(password) => archive.by_index_decrypt(index, password.as_bytes()),
            None if is_encrypted => return Err(Failure::Password),
            None => archive.by_index(index),
        }
        .map_err(|err| from_zip(err, is_encrypted))?;
        let mut reader = Metered {
            inner: file,
            meter: &meter,
        };
        target
            .write(&name, &mut reader, date)
            .map_err(|err| match err {
                Failure::Io(err)
                    if is_encrypted
                        && matches!(
                            err.kind(),
                            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput
                        ) =>
                {
                    Failure::Password
                }
                err => err,
            })?;
    }
    Ok(())
}

fn extract_7z(
    path: &Path,
    password: Option<&str>,
    target: &Target<'_>,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    let key = password.map_or_else(Password::empty, Password::from);
    let failed = |err| from_7z(err, password.is_some());
    let mut archive = ArchiveReader::open(path, key).map_err(failed)?;
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
    archive.set_thread_count(u32::try_from(threads).unwrap_or(1));
    let total = archive.archive().files.iter().map(|entry| entry.size).sum();
    let meter = RefCell::new(Meter::new(progress, total));
    let mut stopped = None;
    let result = archive.for_each_entries(|entry, reader| {
        let mut reader = Metered {
            inner: reader,
            meter: &meter,
        };
        let done = if entry.is_directory {
            target.folder(&entry.name)
        } else if entry.is_anti_item {
            Ok(())
        } else {
            let date = entry
                .has_last_modified_date
                .then(|| entry.last_modified_date.into());
            target.write(&entry.name, &mut reader, date)
        };
        done.map(|()| true).map_err(|err| {
            // Kept aside: the library only knows its own errors.
            stopped = Some(err);
            sevenz_rust2::Error::Other("stopped".into())
        })
    });
    match (result, stopped) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(Failure::Io(err))) if password.is_some() && err.raw_os_error().is_none() => {
            Err(Failure::Password)
        }
        (Err(_), Some(err)) => Err(err),
        (Err(err), None) => Err(failed(err)),
    }
}

fn extract_rar(
    path: &Path,
    password: Option<&str>,
    target: &Target<'_>,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    const LINK: u32 = 0x400;
    let failed = |err: unrar::error::UnrarError| from_rar(&err, password.is_some());
    let open = || match password {
        Some(password) => unrar::Archive::with_password(path, password).as_first_part(),
        None => unrar::Archive::new(path).as_first_part(),
    };
    let mut total = 0;
    for entry in open().open_for_listing().map_err(failed)? {
        total += entry.map_err(failed)?.unpacked_size;
    }
    let mut meter = Meter::new(progress, total);
    let mut archive = open().open_for_processing().map_err(failed)?;
    while let Some(entry) = archive.read_header().map_err(failed)? {
        let header = entry.entry();
        let name = header.filename.to_string_lossy().into_owned();
        let (size, date) = (header.unpacked_size, rar_date(header.file_time));
        let is_link = header.file_attr & LINK != 0;
        let place = target.place(&name).filter(|_| !is_link);
        archive = if header.is_directory() {
            target.folder(&name)?;
            entry.skip().map_err(failed)?
        } else if let Some(place) = place {
            if let Some(parent) = place.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let next = entry.extract_to(&place).map_err(failed)?;
            let file = File::options().write(true).open(&place).ok();
            target.finish(&place, file.as_ref(), date);
            next
        } else {
            entry.skip().map_err(failed)?
        };
        meter.advance(size)?;
    }
    Ok(())
}

/// Decompressed data of `path`, whose progress is the part of the file already read.
fn unpack_metered(
    path: &Path,
    packing: Packing,
    meter: &RefCell<Meter<'_>>,
) -> Result<Reader, Failure> {
    /// The decoders own their input: they count here, and stop here.
    struct Counted {
        file: File,
        size: u64,
        progress: Arc<Progress>,
        done: u64,
    }

    impl Read for Counted {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.file.read(buffer)?;
            let mut meter = Meter::new(&self.progress, self.size);
            meter.done = self.done;
            meter.advance(count as u64)?;
            self.done = meter.done;
            Ok(count)
        }
    }

    let meter = meter.borrow();
    let counted = Counted {
        file: File::open(path)?,
        size: meter.total,
        progress: Arc::clone(meter.progress),
        done: 0,
    };
    Ok(unpack(counted, packing)?)
}

fn extract_tar(
    path: &Path,
    packing: Packing,
    target: &Target<'_>,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    let meter = RefCell::new(Meter::new(progress, path.metadata()?.len()));
    let mut archive = tar::Archive::new(unpack_metered(path, packing, &meter)?);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            target.folder(&name)?;
        } else if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
            let date = tar_date(&entry);
            target.write(&name, &mut entry, date)?;
        } else if kind.is_hard_link()
            && let Some(link) = entry.link_name_bytes()
            && let Some(source) = target.place(&String::from_utf8_lossy(&link))
            && let Ok(mut source) = File::open(source)
        {
            // Same content as a file already there.
            target.write(&name, &mut source, tar_date(&entry))?;
        }
    }
    Ok(())
}

// Other formats ----------------------------------------------------------------------------------

/// `tar.exe`, present in Windows since 2018, which reads far more than its name says.
pub(super) fn windows_tar() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join(r"System32\tar.exe")
}

fn tar_command() -> Command {
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(windows_tar());
    command
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn list_with_windows(path: &Path, contents: &mut Contents) -> Result<(), Failure> {
    let mut child = tar_command()
        .arg("-tvf")
        .arg(path)
        .stdout(Stdio::piped())
        .spawn()?;
    let started = Instant::now();
    if let Some(output) = child.stdout.take() {
        for line in BufReader::new(output).split(b'\n') {
            let line = line?;
            // `-rw-r--r--  0 owner group  5 Dec 27 01:42 name`
            let line: String = match std::str::from_utf8(&line) {
                Ok(line) => line.to_owned(),
                Err(_) => line.iter().copied().map(char::from).collect(),
            };
            let mut rest = line.trim_end();
            let mut size = 0;
            for column in 0..8 {
                let (value, next) = rest.split_once(' ').unwrap_or((rest, ""));
                if column == 4 {
                    size = value.parse().unwrap_or_default();
                }
                // The name keeps its own spaces.
                rest = if column < 7 { next.trim_start() } else { next };
            }
            let name = tidy(rest.split(" -> ").next().unwrap_or(rest));
            if !name.is_empty() && name != "." {
                contents.items.push(Item {
                    path: name,
                    is_dir: line.starts_with('d'),
                    size,
                    date: None,
                });
            }
            if contents.items.len() == MOST_ITEMS || started.elapsed() > LISTING {
                contents.more = true;
                let _ = child.kill();
                break;
            }
        }
    }
    let status = child.wait()?;
    if contents.items.is_empty() && !status.success() {
        return Err(Failure::Broken("unknown format".to_owned()));
    }
    Ok(())
}

fn extract_with_windows(
    path: &Path,
    target: &Target<'_>,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    // It refuses by itself to write outside of the folder.
    let mut child = tar_command()
        .arg("-xf")
        .arg(path)
        .arg("-C")
        .arg(target.folder)
        .stdout(Stdio::null())
        .spawn()?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if progress.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        return Err(Failure::Broken("unknown or damaged format".to_owned()));
    }
    if target.mark.is_some() {
        for item in walkdir::WalkDir::new(target.folder).into_iter().flatten() {
            if item.file_type().is_file() {
                target.finish(item.path(), None, None);
            }
        }
    }
    Ok(())
}
