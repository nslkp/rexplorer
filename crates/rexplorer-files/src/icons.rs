//! Icons and thumbnails of the files on screen, loaded in the background.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use iced::Size;
use iced::widget::image::Handle;
use rexplorer_core::desktop::apps::{self, IconImage};
use rexplorer_core::files;

use crate::folder::Entry;
use crate::motion::APPEAR;

const SMALL: u32 = 40;
const LARGE: u32 = 144;
/// Loaded at a time, so that the first ones show up quickly.
const BATCH: usize = 8;
/// Beyond this, icons that left the screen are forgotten.
const CAPACITY: usize = 1200;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Subject {
    /// Every file with this extension looks the same.
    Extension(String),
    /// The date changes the picture of a file that was modified.
    File(PathBuf, Option<SystemTime>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    subject: Subject,
    large: bool,
}

impl Key {
    /// `None` for folders, which Rexplorer draws itself.
    pub fn of(entry: &Entry, large: bool) -> Option<Self> {
        if entry.is_dir {
            return None;
        }
        let extension = entry.extension();
        let own_icon = matches!(
            extension.as_str(),
            "exe" | "lnk" | "ico" | "url" | "scr" | "cpl" | "cur" | "ani" | "appref-ms"
        );
        let subject = if own_icon || (large && !entry.online_only) {
            Subject::File(entry.path.clone(), entry.date)
        } else {
            Subject::Extension(extension)
        };
        Some(Self { subject, large })
    }
}

/// Loaded icon; `None` when Windows has none for this file. A photo is told apart: it is shown like a
/// print, with a white edge.
pub type Loaded = (Key, Option<(IconImage, bool)>);

/// Icon ready to be drawn.
#[derive(Debug, Clone)]
pub struct Picture {
    pub handle: Handle,
    pub size: Size,
    pub is_photo: bool,
    since: Instant,
}

impl Picture {
    /// Goes up to 1 while it appears.
    pub fn opacity(&self) -> f32 {
        (self.since.elapsed().as_secs_f32() / APPEAR.as_secs_f32()).min(1.0)
    }
}

/// Icons to load: their key, a file to read them from, and whether its content is shown.
pub struct Request(Vec<(Key, PathBuf, bool)>);

impl Request {
    /// Slow: call it away from the interface.
    pub fn load(self) -> Vec<Loaded> {
        self.0
            .into_iter()
            .map(|(key, path, thumbnail)| {
                let size = if key.large { LARGE } else { SMALL };
                let picture = thumbnail
                    .then(|| files::thumbnail(&path, size).ok())
                    .flatten()
                    .map(|picture| {
                        let is_photo = fills_its_corners(&picture);
                        (picture, is_photo)
                    })
                    .or_else(|| Some((apps::file_icon(&path, size).ok()?, false)));
                (key, picture)
            })
            .collect()
    }
}

#[derive(Debug, Default)]
pub struct Icons {
    ready: HashMap<Key, Option<Picture>>,
    loading: bool,
}

impl Icons {
    pub fn get(&self, entry: &Entry, large: bool) -> Option<Picture> {
        self.ready.get(&Key::of(entry, large)?)?.clone()
    }

    /// Next icons to load among the `visible` items, or `None` when there is nothing to do.
    pub fn next<'a>(
        &mut self,
        visible: impl Iterator<Item = &'a Entry>,
        large: bool,
    ) -> Option<Request> {
        if self.loading {
            return None;
        }
        let mut wanted = HashSet::new();
        let mut batch = Vec::new();
        for entry in visible {
            let Some(key) = Key::of(entry, large) else {
                continue;
            };
            if !self.ready.contains_key(&key) && wanted.insert(key.clone()) {
                let thumbnail = large && !entry.online_only;
                batch.push((key, entry.path.clone(), thumbnail));
                if batch.len() == BATCH {
                    break;
                }
            }
        }
        if batch.is_empty() {
            return None;
        }
        self.loading = true;
        Some(Request(batch))
    }

    pub fn store(&mut self, loaded: Vec<Loaded>) {
        self.loading = false;
        if self.ready.len() > CAPACITY {
            // Those on screen come back at once.
            self.ready.clear();
        }
        self.ready.extend(loaded.into_iter().map(|(key, picture)| {
            (
                key,
                picture.map(|(picture, is_photo)| ready(picture, is_photo)),
            )
        }));
    }
}

#[allow(clippy::cast_precision_loss)] // A few hundred pixels.
fn ready(picture: IconImage, is_photo: bool) -> Picture {
    Picture {
        size: Size::new(picture.width as f32, picture.height as f32),
        handle: handle(picture),
        is_photo,
        since: Instant::now(),
    }
}

/// Icons have transparent corners, photos and pages do not.
fn fills_its_corners(picture: &IconImage) -> bool {
    let (width, height) = (picture.width as usize, picture.height as usize);
    if width == 0 || height == 0 {
        return false;
    }
    [0, width - 1, width * (height - 1), width * height - 1]
        .into_iter()
        .all(|pixel| {
            picture
                .rgba
                .get(pixel * 4 + 3)
                .is_some_and(|alpha| *alpha > 250)
        })
}

pub fn handle(picture: IconImage) -> Handle {
    Handle::from_rgba(picture.width, picture.height, picture.rgba)
}
