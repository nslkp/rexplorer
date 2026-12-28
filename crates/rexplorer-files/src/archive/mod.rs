//! Archives: what they hold, extraction and creation, without any other program.

mod create;
mod read;
mod tree;

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rexplorer_core::progress::Progress;

pub use create::{Format, create};
pub use read::{extract, list};
pub use tree::{Line, Tree};

/// Extensions extracted by a double-click.
const ARCHIVES: [&str; 25] = [
    "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst",
    "lzma", "cab", "lzh", "lha", "z", "taz", "cpio", "ar", "xar", "cbz", "cbr", "cb7",
];
/// Archives in disguise: they have their own program, but can be looked into and extracted.
const PACKAGES: [&str; 15] = [
    "iso", "jar", "war", "apk", "xpi", "whl", "nupkg", "vsix", "crx", "epub", "deb", "rpm", "appx",
    "msix", "mcpack",
];

/// Whether opening `name` should extract it.
pub fn is_archive(name: &str) -> bool {
    ARCHIVES.contains(&extension(name).as_str())
}

/// Whether `name` can be looked into and extracted.
pub fn can_extract(name: &str) -> bool {
    is_archive(name) || PACKAGES.contains(&extension(name).as_str())
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map_or_default(|extension| extension.to_string_lossy().to_lowercase())
}

/// Name without what tells the kind of archive: `photos.tar.gz` gives `photos`.
fn stem(name: &str) -> &str {
    let without = |name: &'_ str| name.rfind('.').filter(|at| *at > 0);
    let Some(at) = without(name) else {
        return name;
    };
    let short = &name[..at];
    match without(short) {
        Some(at) if short[at..].eq_ignore_ascii_case(".tar") => &short[..at],
        _ => short,
    }
}

/// File or folder of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Path inside the archive, with `/` between folders.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub date: Option<SystemTime>,
}

#[derive(Debug, Clone, Default)]
pub struct Contents {
    pub items: Vec<Item>,
    /// There are more: reading them all would take too long.
    pub more: bool,
}

#[derive(Debug)]
pub enum Failure {
    /// A password is needed, or the one given is wrong.
    Password,
    Cancelled,
    /// Damaged, or of an unknown kind.
    Broken(String),
    Io(io::Error),
}

impl From<io::Error> for Failure {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Bytes read or written so far, out of a known total.
struct Meter<'a> {
    progress: &'a Arc<Progress>,
    done: u64,
    total: u64,
}

impl<'a> Meter<'a> {
    fn new(progress: &'a Arc<Progress>, total: u64) -> Self {
        Self {
            progress,
            done: 0,
            total,
        }
    }

    /// Counts `bytes` more, unless the user stopped the operation.
    fn advance(&mut self, bytes: u64) -> io::Result<()> {
        const STEPS: u64 = 10_000;
        if self.progress.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into()).map_err(|_: io::Error| {
                // `Interrupted` would be retried by the standard library.
                io::Error::other("cancelled")
            });
        }
        self.done = self.done.saturating_add(bytes);
        if self.total > 0 {
            let share = u128::from(self.done) * u128::from(STEPS) / u128::from(self.total);
            let share = u32::try_from(share.min(u128::from(STEPS))).unwrap_or_default();
            self.progress.set(share, 10_000);
        }
        Ok(())
    }
}

/// Reader whose bytes are counted by a [`Meter`].
struct Metered<'m, 'p, R> {
    inner: R,
    meter: &'m std::cell::RefCell<Meter<'p>>,
}

impl<R: Read> Read for Metered<'_, '_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.meter.borrow_mut().advance(count as u64)?;
        Ok(count)
    }
}

/// Something half made, deleted unless [`Self::keep`] is called.
struct Draft(Option<PathBuf>);

impl Draft {
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }

    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let Some(path) = &self.0 else { return };
        let result = if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        if let Err(err) = result {
            tracing::debug!(%err, "Unfinished work left behind");
        }
    }
}

/// `name` in `folder`, or `name (2)`… before the extension when it is taken.
fn free_path(folder: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    let base = if is_dir { name } else { stem(name) };
    let rest = &name[base.len()..];
    (2_u32..10_000)
        .map(|number| folder.join(format!("{base} ({number}){rest}")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::Sandbox;

    #[test]
    fn knows_names() {
        assert_eq!(stem("photos.tar.gz"), "photos");
        assert_eq!(stem("a.b.zip"), "a.b");
        assert_eq!(stem(".zip"), ".zip");
        assert!(is_archive("A.ZIP") && !is_archive("setup.iso") && can_extract("setup.iso"));
        assert!(!can_extract("note.txt"));
    }

    fn make_folder(sandbox: &Sandbox) -> PathBuf {
        let folder = sandbox.0.join("Été 2024");
        std::fs::create_dir_all(folder.join("vide")).expect("create");
        std::fs::create_dir_all(folder.join("sous")).expect("create");
        std::fs::write(folder.join("note.txt"), "bonjour ".repeat(5_000)).expect("write");
        std::fs::write(folder.join("sous").join("日本.bin"), [7_u8; 3_000]).expect("write");
        std::fs::write(folder.join("rien"), "").expect("write");
        folder
    }

    #[test]
    fn every_format_comes_back_the_same() {
        let sandbox = Sandbox::new("archive");
        let folder = make_folder(&sandbox);
        for format in Format::ALL {
            let passwords: &[Option<&str>] = if format.has_password() {
                &[None, Some("clé")]
            } else {
                &[None]
            };
            for password in passwords {
                let progress = Arc::new(Progress::default());
                let made = create(
                    std::slice::from_ref(&folder),
                    &sandbox.0,
                    "essai",
                    format,
                    *password,
                    &progress,
                )
                .unwrap_or_else(|err| panic!("create {format:?}: {err:?}"));
                assert!(made.metadata().expect("made").len() < 30_000, "{format:?}");

                if password.is_some() {
                    for wrong in [None, Some("non")] {
                        let result = extract(&made, wrong, &progress);
                        assert!(
                            matches!(result, Err(Failure::Password)),
                            "{format:?} {result:?}"
                        );
                    }
                }
                let contents = list(&made, *password).expect("list");
                let files: Vec<_> = contents.items.iter().filter(|item| !item.is_dir).collect();
                assert_eq!(files.len(), 3, "{format:?} {contents:?}");
                assert_eq!(files.iter().map(|item| item.size).sum::<u64>(), 43_000);

                let out = extract(&made, *password, &progress)
                    .unwrap_or_else(|err| panic!("extract {format:?}: {err:?}"));
                // A single folder comes out as itself, next to the original.
                assert_eq!(out.file_name().unwrap(), "Été 2024 (2)");
                for name in ["note.txt", "sous/日本.bin", "rien"] {
                    let (before, after) = (folder.join(name), out.join(name));
                    assert_eq!(
                        std::fs::read(&before).unwrap(),
                        std::fs::read(&after).unwrap()
                    );
                    let date = |path: &Path| path.metadata().unwrap().modified().unwrap();
                    let gap = date(&before)
                        .duration_since(date(&after))
                        .unwrap_or_else(|err| err.duration());
                    assert!(gap.as_secs() <= 2, "{format:?} {gap:?}");
                }
                assert!(out.join("vide").is_dir(), "{format:?}");
                assert_eq!(progress.fraction(), Some(1.0));
                std::fs::remove_dir_all(out).unwrap();
                std::fs::remove_file(made).unwrap();
            }
        }
        // Nothing half made is left behind.
        assert_eq!(std::fs::read_dir(&sandbox.0).unwrap().count(), 1);
    }

    #[test]
    fn stopping_leaves_nothing() {
        let sandbox = Sandbox::new("archive-stop");
        let folder = make_folder(&sandbox);
        let progress = Arc::new(Progress::default());
        let sources = std::slice::from_ref(&folder);
        let made = create(sources, &sandbox.0, "a", Format::Zip, None, &progress).unwrap();
        progress.cancel();
        let again = create(sources, &sandbox.0, "b", Format::SevenZip, None, &progress);
        assert!(matches!(again, Err(Failure::Cancelled)), "{again:?}");
        let out = extract(&made, None, &progress);
        assert!(matches!(out, Err(Failure::Cancelled)), "{out:?}");
        assert_eq!(std::fs::read_dir(&sandbox.0).unwrap().count(), 2);
    }

    #[test]
    fn nothing_escapes_the_folder() {
        let sandbox = Sandbox::new("archive-escape");
        let path = sandbox.0.join("piege.tar");
        let mut builder = tar::Builder::new(std::fs::File::create(&path).unwrap());
        for name in [
            "../dehors.txt",
            "C:/dehors.txt",
            "a:flux.txt",
            "CON",
            "ok.txt",
        ] {
            let mut header = tar::Header::new_gnu();
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(2);
            header.set_cksum();
            builder.append(&header, &b"ok"[..]).unwrap();
        }
        builder.finish().unwrap();
        let out = extract(&path, None, &Arc::default()).unwrap();
        assert_eq!(out, sandbox.0.join("piege"));
        let mut names: Vec<String> = walkdir::WalkDir::new(&out)
            .into_iter()
            .flatten()
            .filter(|item| item.file_type().is_file())
            .map(|item| item.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["_CON", "a_flux.txt", "dehors.txt", "ok.txt"]);
        assert_eq!(std::fs::read_dir(&sandbox.0).unwrap().count(), 2);
    }

    #[test]
    fn a_single_file_and_other_formats() {
        let sandbox = Sandbox::new("archive-other");
        let note = sandbox.0.join("note.txt");
        std::fs::write(&note, "hello").unwrap();
        let mut file = std::fs::File::create(sandbox.0.join("texte.txt.gz")).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(&mut file, flate2::Compression::fast());
        io::Write::write_all(&mut encoder, b"hello").unwrap();
        encoder.finish().unwrap();
        let out = extract(&sandbox.0.join("texte.txt.gz"), None, &Arc::default()).unwrap();
        assert_eq!(out, sandbox.0.join("texte.txt"));
        assert_eq!(std::fs::read(out).unwrap(), b"hello");

        // Made by Windows itself.
        let iso = sandbox.0.join("disque.iso");
        let made = std::process::Command::new(read::windows_tar())
            .arg("-cf")
            .args([&iso, Path::new("--format=iso9660")])
            .arg("-C")
            .args([&sandbox.0, Path::new("note.txt")])
            .status()
            .unwrap();
        assert!(made.success());
        let contents = list(&iso, None).unwrap();
        assert!(
            contents
                .items
                .iter()
                .any(|item| item.path == "note.txt" && item.size == 5),
            "{contents:?}"
        );
        let out = extract(&iso, None, &Arc::default()).unwrap();
        assert_eq!(std::fs::read(out).unwrap(), b"hello");
        std::fs::write(sandbox.0.join("faux.zip"), "rien").unwrap();
        assert!(list(&sandbox.0.join("faux.zip"), None).is_err());
    }

    /// Extracts a copy of the archive in `RX_ARCHIVE`, with the password in `RX_PASSWORD`.
    #[test]
    #[ignore = "needs a file"]
    fn extracts_a_real_archive() {
        let source = PathBuf::from(std::env::var_os("RX_ARCHIVE").expect("RX_ARCHIVE"));
        let password = std::env::var("RX_PASSWORD").ok();
        let sandbox = Sandbox::new("archive-real");
        let archive = sandbox.0.join(source.file_name().unwrap());
        std::fs::copy(&source, &archive).unwrap();
        println!("{:?}", list(&archive, password.as_deref()));
        let result = extract(&archive, password.as_deref(), &Arc::default());
        println!("{result:?}");
        for item in walkdir::WalkDir::new(&sandbox.0).into_iter().flatten() {
            println!(
                "{} {}",
                item.path().display(),
                item.metadata().unwrap().len()
            );
        }
    }
}
