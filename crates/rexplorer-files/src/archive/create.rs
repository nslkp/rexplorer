//! Compression.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rexplorer_core::files;
use rexplorer_core::progress::Progress;
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, NtTime, SourceReader};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

use super::{Draft, Failure, Meter, Metered, free_path};

/// Format of a new archive. RAR is missing: only its owner may write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZip,
    TarGz,
    TarXz,
    TarZst,
}

impl Format {
    pub const ALL: [Self; 5] = [
        Self::Zip,
        Self::SevenZip,
        Self::TarGz,
        Self::TarXz,
        Self::TarZst,
    ];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZip => "7z",
            Self::TarGz => "tar.gz",
            Self::TarXz => "tar.xz",
            Self::TarZst => "tar.zst",
        }
    }

    pub const fn has_password(self) -> bool {
        matches!(self, Self::Zip | Self::SevenZip)
    }
}

/// File or folder to put in the archive.
struct Source {
    path: PathBuf,
    /// Path inside the archive.
    name: String,
    is_dir: bool,
    size: u64,
    date: Option<SystemTime>,
}

/// Compresses `sources` into `folder`, as `name` followed by the extension of the format, and
/// returns the new file. Nothing existing is replaced, and nothing is left when it fails.
pub fn create(
    sources: &[PathBuf],
    folder: &Path,
    name: &str,
    format: Format,
    password: Option<&str>,
    progress: &Arc<Progress>,
) -> Result<PathBuf, Failure> {
    let sources = gather(sources, progress)?;
    let total = sources.iter().map(|source| source.size).sum();
    let meter = RefCell::new(Meter::new(progress, total));
    let draft = free_path(folder, &format!("{name}.compression"), false);
    let file = BufWriter::with_capacity(1 << 20, File::create_new(&draft)?);
    let draft = Draft(Some(draft));

    let password = password.filter(|password| !password.is_empty());
    let result = match format {
        Format::Zip => write_zip(&sources, file, password, &meter),
        Format::SevenZip => write_7z(&sources, file, password, &meter),
        Format::TarGz | Format::TarXz | Format::TarZst => write_tar(&sources, file, format, &meter),
    };
    if progress.is_cancelled() {
        // The file has to be closed before it can go.
        drop(result);
        return Err(Failure::Cancelled);
    }
    result?.flush()?;
    progress.set(1, 1);
    let target = free_path(folder, &format!("{name}.{}", format.extension()), false);
    std::fs::rename(draft.path(), &target)?;
    draft.keep();
    Ok(target)
}

/// Everything below `roots`. Links are left out: they could lead back to a parent.
fn gather(roots: &[PathBuf], progress: &Progress) -> Result<Vec<Source>, Failure> {
    let mut sources = Vec::new();
    for root in roots {
        let base = root.parent().unwrap_or(root);
        for item in WalkDir::new(root).sort_by_file_name() {
            if progress.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            let item = item.map_err(io::Error::other)?;
            let kind = item.file_type();
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            let metadata = item.metadata().map_err(io::Error::other)?;
            let name = item.path().strip_prefix(base).unwrap_or(item.path());
            sources.push(Source {
                name: name.to_string_lossy().replace('\\', "/"),
                is_dir: kind.is_dir(),
                size: if kind.is_dir() { 0 } else { metadata.len() },
                date: metadata.modified().ok(),
                path: item.into_path(),
            });
        }
    }
    Ok(sources)
}

type Output = BufWriter<File>;

fn write_zip(
    sources: &[Source],
    file: Output,
    password: Option<&str>,
    meter: &RefCell<Meter<'_>>,
) -> Result<Output, Failure> {
    /// Beyond, sizes need the longer fields.
    const LARGE: u64 = 0xF000_0000;
    let failed = |err: zip::result::ZipError| match err {
        zip::result::ZipError::Io(err) => Failure::Io(err),
        err => Failure::Broken(err.to_string()),
    };
    let mut archive = ZipWriter::new(file);
    for source in sources {
        let mut options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(source.size > LARGE);
        if let Some(date) = source.date.and_then(zip_date) {
            options = options.last_modified_time(date);
        }
        if source.is_dir {
            archive
                .add_directory(source.name.as_str(), options)
                .map_err(failed)?;
            continue;
        }
        if let Some(password) = password {
            options = options.with_aes_encryption(AesMode::Aes256, password);
        }
        archive
            .start_file(source.name.as_str(), options)
            .map_err(failed)?;
        io::copy(&mut open(source, meter)?, &mut archive)?;
    }
    archive.finish().map_err(failed)
}

fn zip_date(date: SystemTime) -> Option<zip::DateTime> {
    let [year, month, day, hour, minute, second] = files::clock_time(date)?;
    let small = |value: u16| u8::try_from(value).ok();
    zip::DateTime::from_date_and_time(
        year,
        small(month)?,
        small(day)?,
        small(hour)?,
        small(minute)?,
        small(second)?,
    )
    .ok()
}

fn open<'m, 'p>(
    source: &Source,
    meter: &'m RefCell<Meter<'p>>,
) -> io::Result<Metered<'m, 'p, File>> {
    Ok(Metered {
        inner: File::open(&source.path)?,
        meter,
    })
}

/// Opened at the first byte: thousands of files cannot all be open together.
struct Lazy<'s, 'm, 'p> {
    source: &'s Source,
    meter: &'m RefCell<Meter<'p>>,
    file: Option<Metered<'m, 'p, File>>,
    is_over: bool,
}

impl Read for Lazy<'_, '_, '_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.is_over {
            return Ok(0);
        }
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(open(self.source, self.meter)?),
        };
        let count = file.read(buffer)?;
        if count == 0 && !buffer.is_empty() {
            self.file = None;
            self.is_over = true;
        }
        Ok(count)
    }
}

fn write_7z(
    sources: &[Source],
    file: Output,
    password: Option<&str>,
    meter: &RefCell<Meter<'_>>,
) -> Result<Output, Failure> {
    /// Files compressed together: better, but all of them are read to reach the last one.
    const TOGETHER: u64 = 256 << 20;
    const LEVEL: u32 = 5;
    let failed = |err: sevenz_rust2::Error| match err {
        sevenz_rust2::Error::Io(err, _) => Failure::Io(err),
        err => Failure::Broken(err.to_string()),
    };
    let mut archive = ArchiveWriter::new(file).map_err(failed)?;
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let compression =
        Lzma2Options::from_level_mt(LEVEL, u32::try_from(threads).unwrap_or(1), 32 << 20);
    let mut methods = Vec::new();
    if let Some(password) = password {
        methods.push(AesEncoderOptions::new(password.into()).into());
        archive.set_encrypt_header(true);
    }
    methods.push(compression.into());
    archive.set_content_methods(methods);

    let entry = |source: &Source| {
        let mut entry = if source.is_dir {
            ArchiveEntry::new_directory(&source.name)
        } else {
            ArchiveEntry::new_file(&source.name)
        };
        if let Some(date) = source.date.and_then(|date| NtTime::try_from(date).ok()) {
            entry.last_modified_date = date;
            entry.has_last_modified_date = true;
        }
        entry
    };
    // Those without content have no place among compressed data.
    for source in sources.iter().filter(|source| source.size == 0) {
        archive
            .push_archive_entry::<&[u8]>(entry(source), None)
            .map_err(failed)?;
    }
    let mut rest: &[Source] = sources;
    while !rest.is_empty() {
        let mut size = 0;
        let count = rest
            .iter()
            .take_while(|source| {
                let fits = size == 0 || size + source.size <= TOGETHER;
                size += source.size;
                fits
            })
            .count();
        let (group, next) = rest.split_at(count);
        rest = next;
        let group: Vec<&Source> = group.iter().filter(|source| source.size > 0).collect();
        if group.is_empty() {
            continue;
        }
        let readers = group
            .iter()
            .map(|source| {
                SourceReader::new(Lazy {
                    source,
                    meter,
                    file: None,
                    is_over: false,
                })
            })
            .collect();
        archive
            .push_archive_entries(group.iter().map(|source| entry(source)).collect(), readers)
            .map_err(failed)?;
    }
    Ok(archive.finish()?)
}

fn write_tar(
    sources: &[Source],
    file: Output,
    format: Format,
    meter: &RefCell<Meter<'_>>,
) -> Result<Output, Failure> {
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let threads = u32::try_from(threads).unwrap_or(1);
    Ok(match format {
        Format::TarXz => {
            let stream = liblzma::stream::MtStreamBuilder::new()
                .threads(threads)
                .preset(6)
                .check(liblzma::stream::Check::Crc64)
                .encoder()
                .map_err(io::Error::other)?;
            let encoder = liblzma::write::XzEncoder::new_stream(file, stream);
            pack(sources, encoder, meter)?.finish()?
        }
        Format::TarZst => {
            let encoder = zstd::Encoder::new(file, 9)?;
            pack(sources, encoder, meter)?.finish()?
        }
        _ => {
            let level = flate2::Compression::default();
            let encoder = flate2::write::GzEncoder::new(file, level);
            pack(sources, encoder, meter)?.finish()?
        }
    })
}

fn pack<W: Write>(sources: &[Source], output: W, meter: &RefCell<Meter<'_>>) -> io::Result<W> {
    let mut archive = tar::Builder::new(output);
    for source in sources {
        let mut header = tar::Header::new_gnu();
        header.set_size(source.size);
        header.set_mode(if source.is_dir { 0o755 } else { 0o644 });
        header.set_entry_type(if source.is_dir {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        let since = source
            .date
            .and_then(|date| date.duration_since(UNIX_EPOCH).ok());
        header.set_mtime(since.map_or(0, |since| since.as_secs()));
        if source.is_dir {
            archive.append_data(&mut header, format!("{}/", source.name), io::empty())?;
        } else {
            // A file that grows meanwhile must not shift the next ones.
            let mut content = open(source, meter)?.take(source.size);
            archive.append_data(&mut header, &source.name, &mut content)?;
            if content.limit() > 0 {
                return Err(io::Error::other("a file became shorter"));
            }
        }
    }
    archive.into_inner()
}
