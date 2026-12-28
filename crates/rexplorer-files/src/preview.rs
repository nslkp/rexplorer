//! Quick Look: content of a file, read without opening it.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::widget::markdown;
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, Frames};
use mime_guess::mime;
use rexplorer_core::desktop::apps::{self, IconImage};
use rexplorer_core::media::{self, Media, Tags};
use rexplorer_core::{files, pdf};
use rexplorer_ui::FilmFrame;
use walkdir::WalkDir;

use crate::archive::{self, Failure, Tree};
use crate::code::{self, Code};
use crate::office::{self, Table};

/// Largest side of a picture, in pixels.
const PICTURE: u32 = 1600;
const ICON: u32 = 256;
/// A longer text is cut: this is a glance, not an editor.
const TEXT_BYTES: u64 = 512 * 1024;
const TEXT_LINES: usize = 5_000;
/// Text whose lines are all laid out at once.
const PROSE_LINES: usize = 600;
const PROSE_BYTES: usize = 60_000;
/// Larger drawings would freeze the window.
const DRAWING_BYTES: u64 = 4 << 20;
/// Memory of an animation, once decoded.
const ANIMATION_BYTES: usize = 160 << 20;
/// Time spent measuring a folder before giving up on its size.
const MEASURING: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub enum Preview {
    Picture(IconImage),
    /// SVG file.
    Drawing(Vec<u8>),
    /// Pictures, and how long each one stays.
    Animation(Vec<(FilmFrame, Duration)>),
    Text(String),
    Code(Code),
    /// Text with titles, lists and tables.
    Prose(Vec<markdown::Item>),
    Table(Table),
    /// Size of every page.
    Document(Vec<(f32, f32)>),
    Media {
        media: Media,
        tags: Tags,
        /// Cover of a sound, or first picture of a video.
        cover: Option<IconImage>,
    },
    Archive {
        tree: Tree,
        /// There is more than what is listed.
        more: bool,
    },
    /// Archive that hides even the names of its files.
    Locked,
    Folder {
        items: usize,
        /// Size of everything inside, unless that takes too long.
        size: Option<u64>,
    },
    /// Nothing to show but the icon.
    Icon(Option<IconImage>),
}

/// Reads the preview of `path`. `name` tells the kind of file, since the Recycle Bin renames them.
pub fn load(path: &Path, name: &str, is_dir: bool, online_only: bool) -> Preview {
    if is_dir {
        return folder(path);
    }
    let icon = || Preview::Icon(apps::file_icon(path, ICON).ok());
    if online_only {
        return icon();
    }
    known(path, name)
        .or_else(|| files::thumbnail(path, PICTURE).ok().map(Preview::Picture))
        .or_else(|| picture(path, name))
        .or_else(|| text(path, name))
        .unwrap_or_else(icon)
}

/// Whether `name` is a sound, that needs less room than the rest.
pub fn is_sound(name: &str) -> bool {
    mime_guess::from_path(name)
        .first()
        .is_some_and(|guess| guess.type_() == mime::AUDIO)
        || matches!(extension(name).as_str(), "opus" | "wma" | "amr" | "ac3")
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map_or_default(|extension| extension.to_string_lossy().to_lowercase())
}

/// Preview of the formats that have their own.
fn known(path: &Path, name: &str) -> Option<Preview> {
    let extension = extension(name);
    match extension.as_str() {
        "svg" => {
            let is_small = path.metadata().ok()?.len() <= DRAWING_BYTES;
            is_small
                .then(|| std::fs::read(path).ok().map(Preview::Drawing))
                .flatten()
        }
        "gif" | "webp" => animation(path, &extension).map(Preview::Animation),
        "pdf" => pdf::pages(path)
            .ok()
            .filter(|pages| !pages.is_empty())
            .map(Preview::Document),
        "docx" | "docm" | "dotx" | "pptx" | "pptm" | "ppsx" | "odt" | "odp" => {
            office::document(path, &extension).map(|text| prose(&text))
        }
        "xlsx" | "xlsm" | "ods" => office::sheet(path, &extension).map(Preview::Table),
        "csv" | "tsv" => office::separated(&read(path)?).map(Preview::Table),
        "md" | "markdown" => read(path).map(|text| prose(&text)),
        _ if archive::can_extract(name) => match archive::list(path, None) {
            Ok(contents) => {
                let more = contents.more;
                let tree = Tree::new(contents);
                Some(Preview::Archive { tree, more })
            }
            Err(Failure::Password) => Some(Preview::Locked),
            Err(err) => {
                tracing::debug!(?err, "Archive not readable");
                None
            }
        },
        _ => {
            let guess = mime_guess::from_path(name).first_or_octet_stream();
            let is_video = guess.type_() == mime::VIDEO
                || matches!(extension.as_str(), "mkv" | "m2ts" | "mts" | "ts" | "vob");
            if is_video || is_sound(name) {
                return playable(path);
            }
            let is_text = guess.type_() == mime::TEXT
                || matches!(
                    guess.subtype().as_str(),
                    "json" | "javascript" | "xml" | "x-sh"
                );
            is_text.then(|| text(path, name)).flatten()
        }
    }
}

fn playable(path: &Path) -> Option<Preview> {
    let media = media::probe(path)?;
    Some(Preview::Media {
        media,
        tags: media::tags(path),
        cover: files::thumbnail(path, 960).ok(),
    })
}

/// Formats Windows does not know.
fn picture(path: &Path, name: &str) -> Option<Preview> {
    image::ImageFormat::from_path(name).ok()?;
    let picture = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let picture = if picture.width().max(picture.height()) > PICTURE {
        picture.thumbnail(PICTURE, PICTURE)
    } else {
        picture
    };
    let rgba = picture.into_rgba8();
    Some(Preview::Picture(IconImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    }))
}

/// Pictures of an animation, or `None` when there is only one.
fn animation(path: &Path, extension: &str) -> Option<Vec<(FilmFrame, Duration)>> {
    let file = BufReader::new(File::open(path).ok()?);
    let frames: Frames<'_> = if extension == "gif" {
        GifDecoder::new(file).ok()?.into_frames()
    } else {
        let decoder = WebPDecoder::new(file).ok()?;
        if !decoder.has_animation() {
            return None;
        }
        decoder.into_frames()
    };
    let mut pictures = Vec::new();
    let mut memory = 0;
    for (id, frame) in (1..).zip(frames) {
        let Ok(frame) = frame else { break };
        let (count, unit) = frame.delay().numer_denom_ms();
        // Browsers slow down the ones that ask for no pause at all.
        let delay = match u64::from(count) / u64::from(unit.max(1)) {
            0..=10 => 100,
            delay => delay,
        };
        let buffer = frame.into_buffer();
        let (width, height) = buffer.dimensions();
        let mut pixels = buffer.into_raw();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            // On white, as in a page.
            let [red, green, blue, alpha] = *pixel;
            let over = |color: u8| {
                let sum = u32::from(color) * u32::from(alpha) + 255 * (255 - u32::from(alpha));
                u8::try_from(sum / 255).unwrap_or(255)
            };
            *pixel = [over(blue), over(green), over(red), 255];
        }
        memory += pixels.len();
        let frame = FilmFrame {
            id,
            width,
            height,
            bgrx: Arc::new(pixels),
        };
        pictures.push((frame, Duration::from_millis(delay)));
        if memory > ANIMATION_BYTES {
            break;
        }
    }
    (pictures.len() > 1).then_some(pictures)
}

fn folder(path: &Path) -> Preview {
    let started = Instant::now();
    let items = std::fs::read_dir(path).map_or(0, Iterator::count);
    let mut size = Some(0);
    for item in WalkDir::new(path).into_iter().flatten() {
        if started.elapsed() > MEASURING {
            size = None;
            break;
        }
        if item.file_type().is_file()
            && let Ok(metadata) = item.metadata()
        {
            size = size.map(|size| size + metadata.len());
        }
    }
    Preview::Folder { items, size }
}

fn text(path: &Path, name: &str) -> Option<Preview> {
    let text = read(path)?;
    Some(code::color(name, &text).map_or_else(
        || {
            // Tabs have no fixed width in the interface.
            let lines: Vec<String> = text
                .lines()
                .take(PROSE_LINES)
                .map(|line| line.replace('\t', "    "))
                .collect();
            Preview::Text(lines.join("\n"))
        },
        Preview::Code,
    ))
}

fn prose(text: &str) -> Preview {
    let end = text.floor_char_boundary(PROSE_BYTES);
    Preview::Prose(markdown::parse(&text[..end]).collect())
}

/// Beginning of a text file, or `None` when it holds something else.
fn read(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(TEXT_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut text = decode(&bytes)?;
    if let Some((end, _)) = text.match_indices('\n').nth(TEXT_LINES) {
        text.truncate(end);
    }
    Some(text)
}

fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks().0.iter().map(|pair| read(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => return Some(utf16(rest, u16::from_le_bytes)),
        [0xFE, 0xFF, rest @ ..] => return Some(utf16(rest, u16::from_be_bytes)),
        _ => {}
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    // No text holds a zero byte, and nearly every other format does.
    if bytes.contains(&0) {
        return None;
    }
    Some(match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // Cut in the middle of a character.
        Err(err) if err.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..err.valid_up_to()]).into_owned()
        }
        // Older files of Windows: Latin-1 reads nearly all of them.
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::Sandbox;

    #[test]
    fn reads_every_common_encoding() {
        assert_eq!(decode("été".as_bytes()).as_deref(), Some("été"));
        assert_eq!(decode(&[0xE9, b't', 0xE9]).as_deref(), Some("été"));
        assert_eq!(decode(&[0xFF, 0xFE, 0xE9, 0]).as_deref(), Some("é"));
        assert_eq!(decode(&"été".as_bytes()[..4]).as_deref(), Some("ét"));
        assert_eq!(decode(&[b'M', b'Z', 0, 1]), None);
    }

    #[test]
    fn previews_each_kind_of_item() {
        let sandbox = Sandbox::new("preview");
        let write = |name: &str, content: &[u8]| {
            let path = sandbox.0.join(name);
            std::fs::write(&path, content).expect("write");
            load(&path, name, false, false)
        };
        assert!(matches!(
            write("note.txt", b"# Title\n\tline"),
            Preview::Text(text) if text == "# Title\n    line"
        ));
        assert!(
            matches!(write("a.md", b"# Title\n\nline"), Preview::Prose(items) if items.len() == 2)
        );
        assert!(matches!(write("a.json", b"{\"a\": 1}"), Preview::Code(_)));
        // The same extension as a video.
        assert!(matches!(write("a.ts", b"const a = 1;"), Preview::Code(_)));
        assert!(matches!(write("a.csv", b"a,b\n1,2"), Preview::Table(_)));
        assert!(matches!(write("a.svg", b"<svg/>"), Preview::Drawing(_)));
        assert!(matches!(write("faux.zip", b"plain text"), Preview::Text(_)));
        assert!(matches!(write("faux.pdf", &[0; 64]), Preview::Icon(_)));
        assert!(matches!(
            write("data.bin", &[0; 64]),
            Preview::Icon(Some(_))
        ));
        assert!(matches!(
            load(&sandbox.0, "preview", true, false),
            Preview::Folder {
                items: 9,
                size: Some(_)
            }
        ));
    }

    #[test]
    fn plays_animations() {
        let sandbox = Sandbox::new("preview-gif");
        let path = sandbox.0.join("a.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(File::create(&path).unwrap());
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            let picture = image::RgbaImage::from_pixel(4, 2, image::Rgba(color));
            let delay = image::Delay::from_numer_denom_ms(50, 1);
            encoder
                .encode_frame(image::Frame::from_parts(picture, 0, 0, delay))
                .unwrap();
        }
        drop(encoder);
        let Preview::Animation(pictures) = load(&path, "a.gif", false, false) else {
            panic!("not an animation");
        };
        assert_eq!(pictures.len(), 2);
        assert_eq!(pictures[0].1, Duration::from_millis(50));
        assert_eq!(pictures[0].0.bgrx[..3], [0, 0, 255]);
    }
}
