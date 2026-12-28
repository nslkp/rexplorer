//! The panel that shows what is inside a file: its state, and what it looks like.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use iced::widget::{
    Column, Row, button, column, container, image, markdown, mouse_area, opaque, pin, rich_text,
    row, scrollable, space, span, stack, svg, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding, Size, Theme,
    mouse,
};
use rexplorer_core::desktop::apps::IconImage;
use rexplorer_core::files;
use rexplorer_core::media::{Media, Player, State, Tags};
use rexplorer_ui::tokens::with_alpha;
use rexplorer_ui::{
    ButtonVariant, FilmFrame, GlassButton, Icon, RadiusTokens, Typography, film, fit,
    glass_elevated, scrollable_style, slider, to_iced_theme, waveform,
};

use crate::app::{App, Message};
use crate::archive::{self, Line, Tree};
use crate::code::Code;
use crate::folder::Entry;
use crate::icons;
use crate::office::Table;
use crate::preview::{self, Preview};
use crate::view::{glyph, picture, surface, tool, waiting};

pub const SCROLL_ID: &str = "files-quick-look";

/// Height of a line of code, of a table and of an archive.
const CODE_LINE: f32 = 18.0;
const TABLE_ROW: f32 = 26.0;
const ARCHIVE_ROW: f32 = 28.0;
/// Width of a character of code at its size.
const CODE_CHAR: f32 = 6.6;
const CODE_SIZE: f32 = 12.0;
/// Space between two pages of a document.
const PAGE_GAP: f32 = 14.0;
/// Pages are drawn finer than they are shown, for screens with small pixels.
const PAGE_SHARPNESS: f32 = 1.6;
/// Pages kept around the one on screen.
const PAGES_KEPT: usize = 5;
/// Largest picture of a video.
const VIDEO: u32 = 1280;
/// A stopped video still has to show where it was moved to.
const SETTLING: Duration = Duration::from_millis(900);
const CODE_FONT: Font = Font::with_name("Consolas");

/// What the user does in the panel.
#[derive(Debug, Clone)]
pub enum Action {
    Scrolled(f32),
    /// Opens or closes a folder of the archive.
    Fold(String),
    PlayPause,
    /// Part of the duration, from 0 to 1.
    Seek(f32),
    Volume(f32),
    Mute,
    Link(String),
    Tick,
}

/// What was made in the background for the file at this path.
#[derive(Debug, Clone)]
pub enum Made {
    Page(u32, Option<IconImage>),
    Wave(Vec<f32>),
}

/// Something to make in the background.
pub enum Wanted {
    Page {
        path: PathBuf,
        index: u32,
        width: u32,
    },
    Wave {
        path: PathBuf,
        duration: Duration,
        /// Dead once the panel shows something else.
        alive: Weak<()>,
    },
}

/// Loudness of a new player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sound {
    pub volume: f32,
    pub is_muted: bool,
}

impl Sound {
    fn level(self) -> f32 {
        // The ear hears the first half of a straight scale as nearly all of it.
        if self.is_muted {
            0.0
        } else {
            self.volume.powi(2)
        }
    }
}

pub struct QuickLook {
    pub entry: Entry,
    /// `None` while it is being read.
    pub content: Option<Content>,
    scroll: f32,
}

pub enum Content {
    Picture(image::Handle),
    Drawing(svg::Handle),
    Animation {
        frames: Vec<(FilmFrame, Duration)>,
        current: usize,
        since: Instant,
    },
    Text(String),
    Code(Code),
    Prose(Vec<markdown::Item>),
    Table(Table),
    Document(Document),
    Playing(Box<Playing>),
    Archive {
        tree: Tree,
        more: bool,
    },
    Locked,
    Folder {
        items: usize,
        size: Option<u64>,
    },
    Icon(Option<image::Handle>),
}

/// Pages of a document, drawn as they come on screen.
pub struct Document {
    pages: Vec<(f32, f32)>,
    /// `None` for a page that could not be drawn.
    drawn: HashMap<u32, Option<image::Handle>>,
    is_drawing: bool,
}

/// Sound or video.
pub struct Playing {
    player: Player,
    media: Media,
    tags: Tags,
    cover: Option<image::Handle>,
    wave: Vec<f32>,
    wave_since: Option<Instant>,
    state: State,
    frame: Option<FilmFrame>,
    moved: Instant,
    alive: Arc<()>,
}

impl QuickLook {
    pub fn new(entry: Entry) -> Self {
        Self {
            entry,
            content: None,
            scroll: 0.0,
        }
    }

    /// Shows what was read, and says what is left to make.
    pub fn show(&mut self, preview: Preview, sound: Sound, room: Size) -> Option<Wanted> {
        self.scroll = 0.0;
        self.content = Some(match preview {
            Preview::Picture(picture) => Content::Picture(icons::handle(picture)),
            Preview::Drawing(bytes) => Content::Drawing(svg::Handle::from_memory(bytes)),
            Preview::Animation(frames) => Content::Animation {
                frames,
                current: 0,
                since: Instant::now(),
            },
            Preview::Text(text) => Content::Text(text),
            Preview::Code(code) => Content::Code(code),
            Preview::Prose(items) => Content::Prose(items),
            Preview::Table(table) => Content::Table(table),
            Preview::Document(pages) => Content::Document(Document {
                pages,
                drawn: HashMap::new(),
                is_drawing: false,
            }),
            Preview::Media { media, tags, cover } => {
                let player = Player::new(&self.entry.path, media, sound.level(), VIDEO);
                player.play();
                Content::Playing(Box::new(Playing {
                    state: player.state(),
                    player,
                    media,
                    tags,
                    cover: cover.map(icons::handle),
                    wave: Vec::new(),
                    wave_since: None,
                    frame: None,
                    moved: Instant::now(),
                    alive: Arc::new(()),
                }))
            }
            Preview::Archive { tree, more } => Content::Archive { tree, more },
            Preview::Locked => Content::Locked,
            Preview::Folder { items, size } => Content::Folder { items, size },
            Preview::Icon(icon) => Content::Icon(icon.map(icons::handle)),
        });
        self.wanted(room)
    }

    /// Next thing to make in the background.
    fn wanted(&mut self, room: Size) -> Option<Wanted> {
        let path = self.entry.path.clone();
        match self.content.as_mut()? {
            Content::Document(document) => {
                let (index, width) = document.wanted(self.scroll, room)?;
                Some(Wanted::Page { path, index, width })
            }
            Content::Playing(playing)
                if playing.media.video.is_none() && playing.wave_since.is_none() =>
            {
                Some(Wanted::Wave {
                    path,
                    duration: playing.media.duration,
                    alive: Arc::downgrade(&playing.alive),
                })
            }
            _ => None,
        }
    }

    pub fn made(&mut self, made: Made, room: Size) -> Option<Wanted> {
        match (self.content.as_mut()?, made) {
            (Content::Document(document), Made::Page(index, page)) => {
                document.is_drawing = false;
                document.drawn.insert(index, page.map(icons::handle));
                self.wanted(room)
            }
            (Content::Playing(playing), Made::Wave(wave)) => {
                playing.wave = wave;
                playing.wave_since = Some(Instant::now());
                None
            }
            _ => None,
        }
    }

    pub fn act(&mut self, action: Action, sound: Sound, room: Size) -> Option<Wanted> {
        match (self.content.as_mut()?, action) {
            (_, Action::Scrolled(offset)) => {
                self.scroll = offset;
                return self.wanted(room);
            }
            (Content::Archive { tree, .. }, Action::Fold(path)) => tree.toggle(&path),
            (Content::Playing(playing), action) => playing.act(&action, sound),
            _ => {}
        }
        None
    }

    /// Follows the time.
    pub fn tick(&mut self, now: Instant) {
        match &mut self.content {
            Some(Content::Animation {
                frames,
                current,
                since,
            }) => {
                while now.saturating_duration_since(*since) >= frames[*current].1 {
                    *since += frames[*current].1;
                    *current = (*current + 1) % frames.len();
                    // After a long pause, there is nothing to catch up with.
                    if now.saturating_duration_since(*since) > Duration::from_secs(1) {
                        *since = now;
                    }
                }
            }
            Some(Content::Playing(playing)) => playing.refresh(),
            _ => {}
        }
    }

    /// Whether every frame of the screen may bring something new.
    pub fn is_moving(&self) -> bool {
        match &self.content {
            Some(Content::Animation { .. }) => true,
            Some(Content::Playing(playing)) => {
                playing.media.video.is_some()
                    && (playing.state.is_playing || playing.moved.elapsed() < SETTLING)
            }
            _ => false,
        }
    }

    /// Whether only a sound goes on, that needs fewer pictures.
    pub fn is_heard(&self) -> bool {
        match &self.content {
            Some(Content::Playing(playing)) => {
                playing.state.is_playing || playing.wave_growth() < 1.0 && !playing.wave.is_empty()
            }
            _ => false,
        }
    }

    /// Silence, while the panel leaves.
    pub fn stop(&mut self) {
        if let Some(Content::Playing(playing)) = &mut self.content {
            playing.player.pause();
            playing.refresh();
        }
    }

    pub fn size(&self, window: Size) -> Size {
        let is_small = preview::is_sound(&self.entry.name)
            && match &self.content {
                None => true,
                Some(Content::Playing(playing)) => playing.media.video.is_none(),
                Some(_) => false,
            };
        if is_small {
            Size::new(440.0, 520.0_f32.min(window.height * 0.9))
        } else {
            Size::new(
                (window.width * 0.72).min(1080.0),
                (window.height * 0.84).min(860.0),
            )
        }
    }
}

/// Room for the content in a panel of this size.
pub fn room(panel: Size) -> Size {
    Size::new(panel.width - 40.0, panel.height - 100.0)
}

impl Document {
    fn page_width(room: Size) -> f32 {
        (room.width - 24.0).clamp(100.0, 780.0)
    }

    fn page_height(&self, index: usize, width: f32) -> f32 {
        let (page_width, height) = self.pages[index];
        width * height / page_width.max(1.0)
    }

    /// First page on screen, and those after it until the bottom.
    fn visible(&self, scroll: f32, room: Size) -> (std::ops::Range<usize>, f32) {
        let width = Self::page_width(room);
        let mut top = 0.0;
        let mut start = None;
        for index in 0..self.pages.len() {
            let bottom = top + self.page_height(index, width) + PAGE_GAP;
            if start.is_none() && bottom > scroll {
                start = Some((index, top));
            }
            if top > scroll + room.height {
                let (first, before) = start.unwrap_or((index, top));
                return (first..index, before);
            }
            top = bottom;
        }
        let (first, before) = start.unwrap_or((self.pages.len(), top));
        (first..self.pages.len(), before)
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // A few thousand pixels.
    fn wanted(&mut self, scroll: f32, room: Size) -> Option<(u32, u32)> {
        let (visible, _) = self.visible(scroll, room);
        self.drawn.retain(|index, _| {
            let index = *index as usize;
            index + PAGES_KEPT >= visible.start && index <= visible.end + PAGES_KEPT
        });
        if self.is_drawing {
            return None;
        }
        // The next one gets ready before it is needed.
        let last = (visible.end + 1).min(self.pages.len());
        let index = (visible.start..last)
            .filter_map(|index| u32::try_from(index).ok())
            .find(|index| !self.drawn.contains_key(index))?;
        self.is_drawing = true;
        Some((index, (Self::page_width(room) * PAGE_SHARPNESS) as u32))
    }
}

impl Playing {
    fn act(&mut self, action: &Action, sound: Sound) {
        match action {
            Action::PlayPause if self.state.is_playing => self.player.pause(),
            Action::PlayPause => self.player.play(),
            Action::Seek(place) => {
                let to = self.state.duration.mul_f32(place.clamp(0.0, 1.0));
                self.player.seek(to);
            }
            Action::Volume(_) | Action::Mute => self.player.set_volume(sound.level()),
            _ => {}
        }
        self.moved = Instant::now();
        self.refresh();
    }

    fn refresh(&mut self) {
        self.state = self.player.state();
        if let Some(frame) = self.player.frame()
            && self.frame.as_ref().is_none_or(|shown| shown.id != frame.id)
        {
            self.frame = Some(FilmFrame {
                id: frame.id,
                width: frame.width,
                height: frame.height,
                bgrx: frame.bgrx,
            });
        }
    }

    fn progress(&self) -> f32 {
        let duration = self.state.duration.as_secs_f32();
        if duration > 0.0 {
            self.state.position.as_secs_f32() / duration
        } else {
            0.0
        }
    }

    /// Goes to 1 while the bars of the sound grow.
    fn wave_growth(&self) -> f32 {
        let since = self
            .wave_since
            .map_or(0.0, |since| since.elapsed().as_secs_f32());
        let t = (since / 0.45).min(1.0);
        1.0 - (1.0 - t).powi(3)
    }
}

// View -------------------------------------------------------------------------------------------

pub fn view<'a>(app: &'a App, look: &'a QuickLook, openness: f32) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let p = t.palette;
    let entry = &look.entry;
    let window = app.window_size();
    let size = look.size(window);
    let room = room(size);
    let body: Element<'_, Message> = match &look.content {
        None => waiting(app),
        Some(Content::Picture(handle)) => image(handle.clone())
            .content_fit(ContentFit::ScaleDown)
            .opacity(openness)
            .into(),
        Some(Content::Drawing(handle)) => container(
            svg(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Contain)
                .opacity(openness),
        )
        .padding(16.0)
        // Most drawings are meant for a page.
        .style(move |_: &Theme| surface(Color::from_rgba(1.0, 1.0, 1.0, openness), 10.0))
        .into(),
        Some(Content::Animation {
            frames, current, ..
        }) => screen(&frames[*current].0, room, 8.0, openness, true),
        Some(Content::Text(content)) => scroll(
            app,
            text(content)
                .size(Typography::BODY)
                .color(with_alpha(p.text_primary, p.text_primary.a * openness))
                .width(Length::Fill),
            false,
        ),
        Some(Content::Code(code)) => code_view(app, code, look.scroll, room, openness),
        Some(Content::Prose(items)) => prose_view(app, items),
        Some(Content::Table(table)) => table_view(app, table, look.scroll, room),
        Some(Content::Document(document)) => document_view(app, document, look.scroll, room),
        Some(Content::Playing(playing)) if playing.media.video.is_some() => {
            video_view(app, playing, room, openness)
        }
        Some(Content::Playing(playing)) => sound_view(app, playing, &entry.name, room, openness),
        Some(Content::Archive { tree, more }) => archive_view(app, tree, *more, look.scroll, room),
        Some(Content::Locked) => centered(
            glyph(Icon::Lock, 72.0, p.text_muted),
            text(app.text().protected)
                .size(Typography::BODY)
                .color(p.text_secondary),
        ),
        Some(Content::Folder { items, size }) => {
            let mut details = app.count_text(*items);
            if let Some(size) = size {
                details = format!("{details}  ·  {}", app.size_text(*size));
            }
            centered(
                picture(app, entry, 128.0, openness),
                text(details).size(Typography::BODY).color(p.text_secondary),
            )
        }
        Some(Content::Icon(icon)) => centered(
            match icon {
                Some(handle) => image(handle.clone())
                    .width(128.0)
                    .height(128.0)
                    .content_fit(ContentFit::Contain)
                    .opacity(openness)
                    .into(),
                None => glyph(Icon::Document, 96.0, p.text_muted),
            },
            text(app.text().no_preview)
                .size(Typography::BODY)
                .color(p.text_secondary),
        ),
    };
    let panel = glass_elevated(
        t,
        column![
            title_bar(app, look, size),
            container(body).center(Length::Fill),
            text(details(app, look))
                .size(Typography::MICRO)
                .color(p.text_muted),
        ]
        .spacing(10.0),
    )
    .padding([16.0, 20.0])
    .width(size.width)
    .height(size.height)
    .reveal(openness, 0.5);
    pin(opaque(panel))
        .x((window.width - size.width) * 0.5)
        .y((window.height - size.height) * 0.5)
        .into()
}

fn title_bar<'a>(app: &'a App, look: &'a QuickLook, size: Size) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let p = t.palette;
    let can_extract = look.entry.trashed.is_none()
        && match &look.content {
            Some(Content::Archive { .. } | Content::Locked) => true,
            Some(_) => false,
            None => archive::can_extract(&look.entry.name),
        };
    let left = size.width - if can_extract { 240.0 } else { 110.0 };
    let mut pieces = vec![
        text(fit(&look.entry.name, Typography::HEADING, left))
            .size(Typography::HEADING)
            .font(Typography::FONT_STRONG)
            .color(p.text_primary)
            .width(Length::Fill)
            .into(),
    ];
    if can_extract {
        pieces.push(
            GlassButton::new(
                &app.on_panel,
                text(app.text().extract).size(Typography::BODY),
                ButtonVariant::Primary,
            )
            .padding([6.0, 14.0])
            .on_press(Message::Extract(look.entry.path.clone()))
            .into(),
        );
    }
    pieces.push(tool(app, Icon::Close, Some(Message::CloseOverlay)));
    app.line(pieces).spacing(8.0).into()
}

/// Line under the content.
fn details(app: &App, look: &QuickLook) -> String {
    let entry = &look.entry;
    let mut details = vec![entry.kind.to_string()];
    match &look.content {
        Some(Content::Document(document)) => {
            let window = app.window_size();
            let (visible, _) = document.visible(look.scroll, room(look.size(window)));
            let current = (visible.start + 1).min(document.pages.len());
            details.push(format!("{current} / {}", document.pages.len()));
        }
        Some(Content::Archive { tree, more }) => {
            let more = if *more { "+" } else { "" };
            details.push(format!("{}{more}", app.count_text(tree.files)));
            details.push(format!("{}{more}", app.size_text(tree.size)));
        }
        Some(Content::Playing(playing)) => {
            details.extend(playing.media.video.map(|(w, h)| format!("{w} × {h}")));
        }
        _ => {}
    }
    if !matches!(&look.content, Some(Content::Archive { .. })) {
        details.extend(entry.size.map(|size| app.size_text(size)));
    }
    details.extend(entry.date.map(|date| files::file_date(date, app.language)));
    details.retain(|detail| !detail.is_empty());
    details.join("  ·  ")
}

fn centered<'a>(
    top: impl Into<Element<'a, Message>>,
    bottom: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![top.into(), bottom.into()]
        .spacing(14.0)
        .align_x(Alignment::Center)
        .into()
}

/// Content that scrolls, sideways as well if it `is_wide`.
fn scroll<'a>(
    app: &'a App,
    content: impl Into<Element<'a, Message>>,
    is_wide: bool,
) -> Element<'a, Message> {
    let bar = || {
        scrollable::Scrollbar::new()
            .width(6.0)
            .scroller_width(6.0)
            .margin(2.0)
    };
    scrollable(content)
        .id(SCROLL_ID)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(if is_wide {
            scrollable::Direction::Both {
                vertical: bar(),
                horizontal: bar(),
            }
        } else {
            scrollable::Direction::Vertical(bar())
        })
        .on_scroll(|viewport| Message::Look(Action::Scrolled(viewport.absolute_offset().y)))
        .style(|_, status| scrollable_style(&app.reading_glass, status))
        .into()
}

/// Lines on screen among `count` of this `height`, with a few more around.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // A few thousand lines.
fn lines(count: usize, height: f32, scroll: f32, room: Size) -> (std::ops::Range<usize>, f32, f32) {
    let start = ((scroll / height).floor().max(0.0) as usize)
        .saturating_sub(2)
        .min(count);
    let end = (start + (room.height / height).ceil() as usize + 6).min(count);
    (
        start..end,
        start as f32 * height,
        (count - end) as f32 * height,
    )
}

#[allow(clippy::cast_precision_loss)] // Lengths of lines.
fn code_view<'a>(
    app: &'a App,
    code: &'a Code,
    offset: f32,
    room: Size,
    openness: f32,
) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let p = t.palette;
    let (visible, before, after) = lines(code.lines.len(), CODE_LINE, offset, room);
    let digits = code.lines.len().to_string().len();
    let gutter = digits as f32 * CODE_CHAR + 18.0;
    let first = visible.start;
    let rows = code.lines[visible].iter().enumerate().map(|(index, line)| {
        let number = text((first + index + 1).to_string())
            .size(CODE_SIZE)
            .font(CODE_FONT)
            .color(with_alpha(p.text_muted, 0.55 * openness))
            .width(gutter - 18.0)
            .align_x(Alignment::End);
        let pieces: Vec<_> = line
            .iter()
            .map(|(piece, token)| {
                let color = token.color(t.is_dark()).unwrap_or(p.text_primary);
                span::<(), Font>(piece.as_str()).color(with_alpha(color, color.a * openness))
            })
            .collect();
        let line = rich_text(pieces)
            .size(CODE_SIZE)
            .font(CODE_FONT)
            .wrapping(text::Wrapping::None);
        row![number, space().width(18.0), line]
            .height(CODE_LINE)
            .align_y(Alignment::Center)
            .into()
    });
    let width = (gutter + code.widest as f32 * CODE_CHAR + 24.0).max(room.width);
    let content = column![
        space().height(before),
        Column::with_children(rows),
        space().height(after + 12.0),
    ]
    .width(width);
    scroll(app, content, true)
}

fn prose_view<'a>(app: &'a App, items: &'a [markdown::Item]) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let p = t.palette;
    let mut style = markdown::Style::from_palette(to_iced_theme(t).palette());
    style.font = Typography::FONT;
    style.link_color = p.accent;
    // Another font would leave out the letters stuck to a parenthesis.
    style.inline_code_font = Typography::FONT;
    style.code_block_font = CODE_FONT;
    style.inline_code_color = p.text_primary;
    style.inline_code_highlight = markdown::Highlight {
        background: Background::Color(with_alpha(p.text_muted, 0.14)),
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
    };
    let settings = markdown::Settings::with_text_size(Typography::BODY + 1.0, style);
    let content = markdown::view(items, settings).map(|link| Message::Look(Action::Link(link)));
    scroll(
        app,
        container(container(content).max_width(720.0))
            .center_x(Length::Fill)
            .padding(Padding::from([4.0, 16.0]).bottom(20.0)),
        false,
    )
}

#[allow(clippy::cast_precision_loss)] // Lengths of cells.
fn table_view<'a>(app: &'a App, table: &'a Table, offset: f32, room: Size) -> Element<'a, Message> {
    let p = app.reading_glass.palette;
    let widths: Vec<f32> = table
        .widths
        .iter()
        .map(|chars| (*chars as f32 * 7.4 + 24.0).clamp(56.0, 340.0))
        .collect();
    let (visible, before, after) = lines(table.rows.len(), TABLE_ROW, offset, room);
    let first = visible.start;
    let rows = table.rows[visible]
        .iter()
        .enumerate()
        .map(|(index, cells)| {
            let index = first + index;
            let cells = cells
                .iter()
                .zip(&widths)
                .enumerate()
                .map(|(column, (cell, width))| {
                    // A title stands above its numbers.
                    let sample = match table.rows.get(1) {
                        Some(row) if index == 0 => &row[column],
                        _ => cell,
                    };
                    let is_number = is_number(sample);
                    let content = text(fit(cell, Typography::CAPTION, width - 20.0))
                        .size(Typography::CAPTION)
                        .font(if index == 0 {
                            Typography::FONT_STRONG
                        } else {
                            Typography::FONT
                        })
                        .color(p.text_primary)
                        .wrapping(text::Wrapping::None);
                    container(content)
                        .width(*width)
                        .padding([0.0, 10.0])
                        .align_x(if is_number {
                            Alignment::End
                        } else {
                            Alignment::Start
                        })
                        .into()
                });
            let shade = match index {
                0 => 0.16,
                index if index % 2 == 0 => 0.06,
                _ => 0.0,
            };
            container(Row::with_children(cells).align_y(Alignment::Center))
                .height(TABLE_ROW)
                .align_y(Alignment::Center)
                .style(move |_: &Theme| surface(with_alpha(p.text_muted, shade), 6.0))
                .into()
        });
    let content = column![
        space().height(before),
        Column::with_children(rows),
        space().height(after + 12.0),
    ]
    .width(widths.iter().sum::<f32>());
    scroll(app, content, true)
}

/// Amounts line up on their right. Dates do not count as numbers.
fn is_number(cell: &str) -> bool {
    let cell = cell.trim_end_matches(['%', '€', '$', '£']).trim_end();
    let digits = cell.strip_prefix(['-', '+']).unwrap_or(cell);
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\u{a0}' | '\u{202f}'))
}

fn document_view<'a>(
    app: &'a App,
    document: &'a Document,
    offset: f32,
    room: Size,
) -> Element<'a, Message> {
    let width = Document::page_width(room);
    let (visible, before) = document.visible(offset, room);
    let height = |index: usize| document.page_height(index, width) + PAGE_GAP;
    let after: f32 = (visible.end..document.pages.len()).map(height).sum();
    let pages = visible.map(|index| {
        let drawn = u32::try_from(index)
            .ok()
            .and_then(|index| document.drawn.get(&index)?.clone());
        let page: Element<'_, Message> = match drawn {
            Some(handle) => image(handle)
                .width(width)
                .height(height(index) - PAGE_GAP)
                .into(),
            None => space().into(),
        };
        container(page)
            .width(width)
            .height(height(index) - PAGE_GAP)
            .style(|_: &Theme| surface(Color::WHITE, 4.0))
            .into()
    });
    let content = column![
        space().height(before),
        Column::with_children(pages).spacing(PAGE_GAP),
        space().height(after),
    ]
    .width(Length::Fill)
    .align_x(Alignment::Center);
    scroll(app, content, false)
}

fn archive_view<'a>(
    app: &'a App,
    tree: &'a Tree,
    more: bool,
    offset: f32,
    room: Size,
) -> Element<'a, Message> {
    if tree.lines.is_empty() {
        let p = app.reading_glass.palette;
        return centered(
            glyph(Icon::Archive, 72.0, p.text_muted),
            text(app.text().empty_folder)
                .size(Typography::BODY)
                .color(p.text_secondary),
        );
    }
    let (visible, before, after) = lines(tree.lines.len(), ARCHIVE_ROW, offset, room);
    let rows = tree.lines[visible]
        .iter()
        .map(|line| archive_row(app, line, room.width));
    let mut content = column![
        space().height(before),
        Column::with_children(rows),
        space().height(after),
    ]
    .width(Length::Fill);
    if more {
        content = content.push(text("…").color(app.reading_glass.palette.text_muted));
    }
    scroll(app, content, false)
}

fn archive_row<'a>(app: &'a App, line: &'a Line, width: f32) -> Element<'a, Message> {
    let p = app.reading_glass.palette;
    let indent = f32::from(line.depth.min(12)) * 18.0;
    let icon = if line.is_dir {
        glyph(Icon::Folder, 16.0, p.accent)
    } else {
        glyph(icon_of(&line.name), 16.0, p.text_secondary)
    };
    let arrow: Element<'_, Message> = if line.is_dir {
        svg(Icon::Forward.handle())
            .width(10.0)
            .height(10.0)
            .rotation(if line.is_open {
                std::f32::consts::FRAC_PI_2
            } else {
                0.0
            })
            .style(move |_: &Theme, _| svg::Style {
                color: Some(p.text_muted),
            })
            .into()
    } else {
        space().width(10.0).into()
    };
    let content = row![
        space().width(indent),
        arrow,
        icon,
        text(fit(&line.name, Typography::BODY, width - indent - 170.0))
            .size(Typography::BODY)
            .color(p.text_primary)
            .width(Length::Fill),
        text(app.size_text(line.size))
            .size(Typography::CAPTION)
            .color(p.text_muted),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);
    let row = button(content)
        .width(Length::Fill)
        .height(ARCHIVE_ROW)
        .padding(Padding::from([0.0, 10.0]).right(16.0))
        .style(move |_: &Theme, status| {
            let shade = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                0.14
            } else {
                0.0
            };
            crate::view::flat(with_alpha(p.text_muted, shade), 7.0)
        });
    if line.is_dir {
        row.on_press(Message::Look(Action::Fold(line.path.clone())))
            .into()
    } else {
        row.into()
    }
}

/// Icon of a file that only exists inside an archive.
fn icon_of(name: &str) -> Icon {
    let guess = mime_guess::from_path(name).first_or_octet_stream();
    match guess.type_().as_str() {
        "image" => Icon::Picture,
        "audio" => Icon::Music,
        "video" => Icon::Film,
        _ if archive::can_extract(name) => Icon::Archive,
        _ => Icon::Document,
    }
}

// Sounds and videos ------------------------------------------------------------------------------

/// Largest size of a picture that fits in `room`.
#[allow(clippy::cast_precision_loss)] // Sizes of pictures.
fn fitted(width: u32, height: u32, room: Size, is_enlarged: bool) -> Size {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (room.width / width).min(room.height / height);
    let scale = if is_enlarged { scale } else { scale.min(1.0) };
    Size::new(width * scale, height * scale)
}

fn screen<'a>(
    frame: &FilmFrame,
    room: Size,
    radius: f32,
    openness: f32,
    is_small: bool,
) -> Element<'a, Message> {
    let size = fitted(frame.width, frame.height, room, !is_small);
    container(film(frame.clone(), radius, openness))
        .width(size.width)
        .height(size.height)
        .into()
}

fn video_view<'a>(
    app: &'a App,
    playing: &'a Playing,
    room: Size,
    openness: f32,
) -> Element<'a, Message> {
    const CONTROLS: f32 = 40.0;
    let area = Size::new(room.width, room.height - CONTROLS - 10.0);
    let picture: Element<'_, Message> = if let Some(frame) = &playing.frame {
        screen(frame, area, 10.0, openness, false)
    } else {
        let (width, height) = playing.media.video.unwrap_or((16, 9));
        let size = fitted(width, height, area, true);
        // The picture Windows has of it, while the video opens.
        let cover: Element<'_, Message> = match &playing.cover {
            Some(cover) => image(cover.clone())
                .width(size.width)
                .height(size.height)
                .content_fit(ContentFit::Cover)
                .opacity(openness)
                .into(),
            None => space().width(size.width).height(size.height).into(),
        };
        cover
    };
    let controls = row![
        play_button(app, playing, 16.0),
        time(app, playing.state.position),
        slider(&app.on_panel, 0.0..=1.0, playing.progress(), |place| {
            Message::Look(Action::Seek(place))
        })
        .width(Length::Fill),
        time(app, playing.state.duration),
        volume(app, playing),
    ]
    .spacing(12.0)
    .height(CONTROLS)
    .align_y(Alignment::Center);
    column![
        container(
            mouse_area(picture)
                .on_press(Message::Look(Action::PlayPause))
                .interaction(mouse::Interaction::Pointer)
        )
        .center(Length::Fill),
        controls
    ]
    .spacing(10.0)
    .into()
}

fn sound_view<'a>(
    app: &'a App,
    playing: &'a Playing,
    name: &str,
    room: Size,
    openness: f32,
) -> Element<'a, Message> {
    let p = app.reading_glass.palette;
    let edge = (room.height - 200.0).clamp(80.0, 220.0);
    let cover: Element<'_, Message> = match &playing.cover {
        Some(cover) => image(cover.clone())
            .width(edge)
            .height(edge)
            .content_fit(ContentFit::Contain)
            .border_radius(14.0)
            .opacity(openness)
            .into(),
        None => container(glyph(Icon::Music, edge * 0.42, p.text_secondary))
            .center(edge)
            .style(move |_: &Theme| surface(with_alpha(p.text_muted, 0.16 * openness), 22.0))
            .into(),
    };
    let tags = &playing.tags;
    let title = if tags.title.is_empty() {
        name
    } else {
        &tags.title
    };
    let author: Vec<&str> = [tags.artist.as_str(), tags.album.as_str()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect();
    let mut names = column![
        text(fit(title, 16.0, room.width - 20.0))
            .size(16.0)
            .font(Typography::FONT_STRONG)
            .color(p.text_primary)
    ]
    .spacing(3.0)
    .align_x(Alignment::Center);
    if !author.is_empty() {
        names = names.push(
            text(fit(
                &author.join(" — "),
                Typography::BODY,
                room.width - 20.0,
            ))
            .size(Typography::BODY)
            .color(p.text_secondary),
        );
    }
    let wave = waveform(
        &app.on_panel,
        &playing.wave,
        playing.progress(),
        playing.wave_growth(),
        46.0,
        |place| Message::Look(Action::Seek(place)),
    );
    let controls = stack![
        row![
            time(app, playing.state.position),
            space::horizontal(),
            time(app, playing.state.duration),
        ]
        .height(44.0),
        container(play_button(app, playing, 20.0)).center_x(Length::Fill),
    ];
    column![
        cover,
        names,
        wave,
        controls,
        container(volume(app, playing)).center_x(Length::Fill)
    ]
    .spacing(12.0)
    .align_x(Alignment::Center)
    .into()
}

fn play_button<'a>(app: &'a App, playing: &Playing, size: f32) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let icon = if playing.state.is_playing {
        Icon::Pause
    } else {
        Icon::Play
    };
    GlassButton::new(
        &app.on_panel,
        glyph(icon, size, t.palette.text_primary),
        ButtonVariant::Secondary,
    )
    .padding(size * 0.55)
    .radius(RadiusTokens::pill())
    .on_press(Message::Look(Action::PlayPause))
    .into()
}

fn volume<'a>(app: &'a App, playing: &Playing) -> Element<'a, Message> {
    if !playing.media.has_sound {
        return space().into();
    }
    let sound = app.sound;
    let icon = if sound.is_muted || sound.volume <= 0.0 {
        Icon::Muted
    } else {
        Icon::Volume
    };
    let level = if sound.is_muted { 0.0 } else { sound.volume };
    row![
        tool(app, icon, Some(Message::Look(Action::Mute))),
        slider(&app.on_panel, 0.0..=1.0, level, |level| {
            Message::Look(Action::Volume(level))
        })
        .width(96.0),
    ]
    .spacing(4.0)
    .align_y(Alignment::Center)
    .into()
}

fn time<'a>(app: &App, time: Duration) -> Element<'a, Message> {
    text(clock(time))
        .size(Typography::CAPTION)
        .color(app.reading_glass.palette.text_secondary)
        .into()
}

/// `1:05`, or `2:01:05` past an hour.
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_no_numbers() {
        for cell in ["12", "-3,5", "1 200.50 €", "40%"] {
            assert!(is_number(cell), "{cell}");
        }
        for cell in ["2024-01-02", "12/03/2024", "", "-", "3 pommes"] {
            assert!(!is_number(cell), "{cell}");
        }
    }

    #[test]
    fn times_are_short() {
        assert_eq!(clock(Duration::from_secs(65)), "1:05");
        assert_eq!(clock(Duration::from_secs(7_265)), "2:01:05");
    }

    #[test]
    fn only_lines_on_screen_are_drawn() {
        let room = Size::new(100.0, 180.0);
        let (visible, before, after) = lines(1_000, 18.0, 1_800.0, room);
        assert_eq!(visible, 98..114);
        assert!((before - 98.0 * 18.0).abs() < 0.1);
        assert!((before + after - 984.0 * 18.0).abs() < 0.1);
        assert_eq!(lines(3, 18.0, 0.0, room).0, 0..3);
    }

    #[test]
    fn pages_are_drawn_one_at_a_time() {
        let room = Size::new(824.0, 1000.0);
        let mut document = Document {
            pages: vec![(100.0, 100.0); 20],
            drawn: HashMap::new(),
            is_drawing: false,
        };
        assert_eq!(document.wanted(0.0, room).map(|page| page.0), Some(0));
        assert_eq!(document.wanted(0.0, room), None);
        document.is_drawing = false;
        document.drawn.insert(0, None);
        // Moved far away: the first pages are forgotten.
        assert_eq!(document.wanted(8_000.0, room).map(|page| page.0), Some(10));
        assert!(document.drawn.is_empty());
    }

    #[test]
    fn pictures_keep_their_shape() {
        let room = Size::new(400.0, 400.0);
        assert_eq!(fitted(1920, 1080, room, true), Size::new(400.0, 225.0));
        assert_eq!(fitted(100, 50, room, false), Size::new(100.0, 50.0));
    }
}
