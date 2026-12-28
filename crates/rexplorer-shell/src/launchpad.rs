//! Every application on the whole screen: pages, folders and dragging.
//!
//! Positions are logical pixels and read from left to right. Languages written the other way see
//! them mirrored: only [`Launchpad::flip`] knows about it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use iced::keyboard::key::Named;
use iced::{Point, Rectangle, Size, Vector};
use rexplorer_core::desktop::apps::App;
use rexplorer_core::desktop::launchpad::Entry;
use rexplorer_core::i18n::fold;
use rexplorer_ui::Spring;

/// Room under the grid for the dots of the pages, above the dock.
const DOTS_ROOM: f32 = 40.0;
const DOT_GAP: f32 = 20.0;
const FOLDER_PADDING: f32 = 26.0;
/// Icons shown on the tile of a folder.
pub const PREVIEW: usize = 9;

/// The pointer moves that far before it drags an icon.
const DRAG_START: f32 = 6.0;
/// The others make room once the icon stays between two of them. Passing over them does nothing, so
/// that it can reach the middle of one and make a folder.
const MAKE_ROOM: Duration = Duration::from_millis(180);
/// Time against the edge of the screen before the page turns.
const TURN_PAGE: Duration = Duration::from_millis(550);
const PAGE_EDGE: f32 = 48.0;
/// One page per gesture, even when the wheel goes on turning.
const WHEEL_REST: Duration = Duration::from_millis(260);

/// What the desktop does after a click or a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Launch(String),
    Close,
    /// The name of the open folder is being changed.
    Rename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Pages,
    Folder,
}

/// What lies under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Item(Place, usize),
    Dot(Place, usize),
    /// Name of the open folder.
    Title,
    /// Empty part of the open folder.
    Folder,
    Nothing,
}

#[derive(Debug, Clone, Copy)]
struct Grid {
    columns: usize,
    rows: usize,
    /// Place of one page.
    area: Rectangle,
    /// Distance between two pages.
    stride: f32,
}

#[allow(clippy::cast_precision_loss)] // Counts of icons and pages.
const fn count(value: usize) -> f32 {
    value as f32
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Counts of icons.
fn whole(value: f32, min: usize, max: usize) -> usize {
    (value.max(0.0) as usize).clamp(min, max)
}

impl Grid {
    const fn capacity(self) -> usize {
        self.columns * self.rows
    }

    fn pages(self, total: usize) -> usize {
        total.div_ceil(self.capacity()).max(1)
    }

    fn cell(self) -> Size {
        Size::new(
            self.area.width / count(self.columns),
            self.area.height / count(self.rows),
        )
    }

    /// Middle of `slot`, the pages being side by side.
    fn center(self, slot: usize) -> Point {
        let (page, slot) = (slot / self.capacity(), slot % self.capacity());
        let cell = self.cell();
        Point::new(
            count(page) * self.stride
                + self.area.x
                + (count(slot % self.columns) + 0.5) * cell.width,
            self.area.y + (count(slot / self.columns) + 0.5) * cell.height,
        )
    }

    /// Closest slot to `point` on `page`.
    fn slot_at(self, point: Point, page: usize) -> usize {
        let cell = self.cell();
        let column = whole((point.x - self.area.x) / cell.width, 0, self.columns - 1);
        let row = whole((point.y - self.area.y) / cell.height, 0, self.rows - 1);
        page * self.capacity() + row * self.columns + column
    }

    /// Where an arrow key goes from `slot`.
    fn next(self, slot: usize, total: usize, key: Named) -> usize {
        let page = slot / self.capacity();
        let (row, column) = (
            slot % self.capacity() / self.columns,
            slot % self.capacity() % self.columns,
        );
        let last = total.saturating_sub(1);
        let next = match key {
            Named::ArrowRight if column + 1 < self.columns && slot < last => slot + 1,
            Named::ArrowRight if page + 1 < self.pages(total) => {
                (page + 1) * self.capacity() + row * self.columns
            }
            Named::ArrowLeft if column > 0 => slot - 1,
            Named::ArrowLeft if page > 0 => {
                (page - 1) * self.capacity() + (row + 1) * self.columns - 1
            }
            Named::ArrowDown if row + 1 < self.rows => {
                let below = slot + self.columns;
                // The last row may be shorter.
                if below > last && slot / self.columns == last / self.columns {
                    slot
                } else {
                    below
                }
            }
            Named::ArrowUp if row > 0 => slot - self.columns,
            _ => slot,
        };
        next.min(last)
    }
}

#[derive(Debug)]
struct Pager {
    page: usize,
    /// Page in sight, in between while it slides.
    scroll: Spring,
}

impl Default for Pager {
    fn default() -> Self {
        Self {
            page: 0,
            scroll: Spring::new(0.0, 190.0, 27.0),
        }
    }
}

impl Pager {
    fn go(&mut self, page: usize, pages: usize) {
        self.page = page.min(pages - 1);
        self.scroll.set_target(count(self.page));
    }
}

/// Where the icons are on their way to their slots.
#[derive(Debug, Default)]
struct Places(HashMap<String, (Spring, Spring)>);

impl Places {
    /// Sends the icons to `targets`. The new ones are there at once.
    fn arrange<'a>(&mut self, targets: impl Iterator<Item = (&'a str, Point)>) {
        let mut kept = HashMap::with_capacity(self.0.len());
        for (key, target) in targets {
            let (mut x, mut y) = self
                .0
                .remove(key)
                .unwrap_or_else(|| (Spring::smooth(target.x), Spring::smooth(target.y)));
            x.set_target(target.x);
            y.set_target(target.y);
            kept.insert(key.to_owned(), (x, y));
        }
        self.0 = kept;
    }

    fn put(&mut self, key: &str, at: Point) {
        self.0
            .insert(key.to_owned(), (Spring::smooth(at.x), Spring::smooth(at.y)));
    }

    fn get(&self, key: &str) -> Option<Point> {
        self.0.get(key).map(|(x, y)| Point::new(x.value, y.value))
    }

    fn tick(&mut self, now: Instant) {
        for (x, y) in self.0.values_mut() {
            x.tick(now);
            y.tick(now);
        }
    }

    fn is_moving(&self) -> bool {
        self.0
            .values()
            .any(|(x, y)| x.is_animating() || y.is_animating())
    }
}

#[derive(Debug)]
struct OpenFolder {
    index: usize,
    pager: Pager,
    places: Places,
    /// 0 on its tile, 1 open.
    reveal: Spring,
    is_named: bool,
}

impl OpenFolder {
    fn is_closing(&self) -> bool {
        self.reveal.target < 0.5
    }
}

#[derive(Debug)]
struct Drag {
    /// Taken out of its list meanwhile.
    entry: Entry,
    place: Place,
    /// Slot left for it.
    gap: usize,
    /// Item it would join in a folder.
    over: Option<usize>,
    center: Point,
    /// From the pointer to the middle of the icon.
    grip: Vector,
    /// Slot it is waiting on.
    waiting: Option<(usize, Instant)>,
    at_edge: Option<(bool, Instant)>,
    /// Folder it comes from, if any, and its place there.
    home: (Option<usize>, usize),
}

/// An icon or a folder to draw.
#[derive(Debug, Clone, Copy)]
pub enum Shown<'a> {
    App(&'a str),
    Folder { name: &'a str, apps: &'a [String] },
}

impl<'a> From<&'a Entry> for Shown<'a> {
    fn from(entry: &'a Entry) -> Self {
        match entry {
            Entry::App(id) => Self::App(id),
            Entry::Folder { name, apps } => Self::Folder { name, apps },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Drawn<'a> {
    pub shown: Shown<'a>,
    pub center: Point,
    /// Side of the icon.
    pub size: f32,
    pub opacity: f32,
    pub label_opacity: f32,
    /// Characters that fit under the icon.
    pub label_length: usize,
    pub is_selected: bool,
    pub is_pressed: bool,
    /// The dragged icon would join it.
    pub is_joined: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Dot {
    pub center: Point,
    pub is_current: bool,
    pub opacity: f32,
}

/// The folder that is open, over the pages.
#[derive(Debug)]
pub struct FolderScene<'a> {
    pub panel: Rectangle,
    pub reveal: f32,
    pub name: &'a str,
    /// Middle of the name.
    pub title: Point,
    pub is_named: bool,
    pub items: Vec<Drawn<'a>>,
    pub dots: Vec<Dot>,
}

#[derive(Debug)]
pub struct Launchpad {
    entries: Vec<Entry>,
    /// Name given to new folders.
    folder_name: &'static str,
    /// What the search shows in place of the pages.
    found: Option<Vec<Entry>>,
    found_pager: Pager,
    size: Size,
    is_mirrored: bool,
    pager: Pager,
    places: Places,
    folder: Option<OpenFolder>,
    selected: Option<usize>,
    pressed: Option<(Hit, Point)>,
    drag: Option<Drag>,
    wheel: (f32, Option<Instant>),
    is_changed: bool,
}

impl Launchpad {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            folder_name: "",
            found: None,
            found_pager: Pager::default(),
            size: Size::ZERO,
            is_mirrored: false,
            pager: Pager::default(),
            places: Places::default(),
            folder: None,
            selected: None,
            pressed: None,
            drag: None,
            wheel: (0.0, None),
            is_changed: false,
        }
    }

    // ---- Content ----

    pub fn set_entries(&mut self, entries: Vec<Entry>, folder_name: &'static str) {
        self.drag = None;
        self.folder = None;
        self.folder_name = folder_name;
        self.entries = entries;
        self.arrange();
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The arrangement, when the user changed it since the last call.
    pub fn take_changes(&mut self) -> Option<Vec<Entry>> {
        std::mem::take(&mut self.is_changed).then(|| self.entries.clone())
    }

    /// Gets ready to be shown on a screen of `size`.
    pub fn open(&mut self, size: Size, is_mirrored: bool) {
        if self.size != size {
            self.places = Places::default();
        }
        self.size = size;
        self.is_mirrored = is_mirrored;
        self.found = None;
        self.folder = None;
        self.selected = None;
        self.pressed = None;
        self.pager.scroll.snap_to(count(self.pager.page));
        self.arrange();
    }

    /// Puts down what is being dragged before the screen closes.
    pub fn close(&mut self) {
        self.pressed = None;
        self.drop_entry();
        self.end_naming();
    }

    /// Shows these applications only, or all of them again.
    pub fn find(&mut self, found: Option<Vec<App>>) {
        self.drop_entry();
        self.end_naming();
        self.close_folder();
        // Enter opens the best match.
        self.selected = found.as_ref().map(|_| 0);
        self.found = found.map(|apps| apps.into_iter().map(|app| Entry::App(app.id)).collect());
        self.found_pager = Pager::default();
        self.arrange();
    }

    pub fn is_naming(&self) -> bool {
        self.folder.as_ref().is_some_and(|folder| folder.is_named)
    }

    pub fn is_searching(&self) -> bool {
        self.found.is_some()
    }

    fn shown(&self) -> &[Entry] {
        self.found.as_deref().unwrap_or(&self.entries)
    }

    pub const fn size(&self) -> Size {
        self.size
    }

    pub fn middle(&self) -> Point {
        Point::new(self.size.width / 2.0, self.size.height / 2.0)
    }

    pub fn is_empty(&self) -> bool {
        self.shown().is_empty()
    }

    fn folder_apps(&self) -> &[String] {
        match self
            .folder
            .as_ref()
            .and_then(|folder| self.entries.get(folder.index))
        {
            Some(Entry::Folder { apps, .. }) => apps,
            _ => &[],
        }
    }

    /// Slots in use, with the one left for what is dragged.
    fn total(&self, place: Place) -> usize {
        let items = match place {
            Place::Pages => self.shown().len(),
            Place::Folder => self.folder_apps().len(),
        };
        items + usize::from(self.gap(place).is_some())
    }

    fn gap(&self, place: Place) -> Option<usize> {
        self.drag
            .as_ref()
            .filter(|drag| drag.place == place)
            .map(|drag| drag.gap)
    }

    const fn is_folder_open(&self) -> bool {
        matches!(&self.folder, Some(folder) if folder.reveal.target > 0.5)
    }

    const fn active_place(&self) -> Place {
        if self.is_folder_open() {
            Place::Folder
        } else {
            Place::Pages
        }
    }

    // ---- Geometry ----

    /// Side of the icons.
    fn icon(&self) -> f32 {
        // The icons are loaded on 96 pixels, their size here on a screen of 1440 lines.
        (self.size.height / 15.0).clamp(52.0, 112.0).round()
    }

    /// Middle of the search field.
    pub fn search_center(&self) -> f32 {
        self.size.height * 0.062
    }

    fn grid(&self, place: Place) -> Grid {
        let Size { width, height } = self.size;
        let icon = self.icon();
        match place {
            Place::Pages => {
                let top = height * 0.105;
                let bottom = crate::view::DOCK_STRIP + DOTS_ROOM;
                let side = width * 0.09;
                let area = Rectangle::new(
                    Point::new(side, top),
                    Size::new(width - 2.0 * side, height - top - bottom),
                );
                Grid {
                    columns: whole(area.width / (icon + 46.0), 3, 7),
                    rows: whole(area.height / (icon + 46.0), 2, 5),
                    area,
                    stride: width,
                }
            }
            Place::Folder => {
                let total = self.total(place);
                let columns = total.clamp(3, 5);
                let rows = total.div_ceil(columns).clamp(1, 3);
                let inner = Size::new(count(columns) * (icon + 64.0), count(rows) * (icon + 58.0));
                Grid {
                    columns,
                    rows,
                    area: Rectangle::new(
                        Point::new((width - inner.width) / 2.0, (height - inner.height) / 2.0),
                        inner,
                    ),
                    stride: inner.width + 2.0 * FOLDER_PADDING,
                }
            }
        }
    }

    /// The open folder, once in place.
    fn folder_panel(&self) -> Rectangle {
        let area = self.grid(Place::Folder).area;
        let dots = if self.pages(Place::Folder) > 1 {
            DOT_GAP
        } else {
            0.0
        };
        Rectangle {
            x: area.x - FOLDER_PADDING,
            y: area.y - FOLDER_PADDING,
            width: area.width + 2.0 * FOLDER_PADDING,
            height: area.height + 2.0 * FOLDER_PADDING + dots,
        }
    }

    fn pages(&self, place: Place) -> usize {
        self.grid(place).pages(self.total(place))
    }

    fn pager(&self, place: Place) -> &Pager {
        match (&self.folder, place) {
            (Some(folder), Place::Folder) => &folder.pager,
            _ if self.found.is_some() => &self.found_pager,
            _ => &self.pager,
        }
    }

    fn go(&mut self, place: Place, page: usize) {
        let total = self.pages(place);
        let pager = match (&mut self.folder, place) {
            (Some(folder), Place::Folder) => &mut folder.pager,
            _ if self.found.is_some() => &mut self.found_pager,
            _ => &mut self.pager,
        };
        pager.go(page, total);
    }

    fn dot(&self, place: Place, page: usize) -> Point {
        let (middle, y) = match place {
            Place::Pages => {
                let bottom = crate::view::DOCK_STRIP + DOTS_ROOM / 2.0;
                (self.size.width / 2.0, self.size.height - bottom)
            }
            Place::Folder => {
                let panel = self.folder_panel();
                (panel.center_x(), panel.y + panel.height - DOT_GAP)
            }
        };
        let offset = count(page) - (count(self.pages(place)) - 1.0) / 2.0;
        Point::new(middle + offset * DOT_GAP, y)
    }

    fn title(&self) -> Point {
        let panel = self.folder_panel();
        Point::new(panel.center_x(), panel.y - 34.0)
    }

    /// From the screen to the reading direction, and back.
    fn flip(&self, point: Point) -> Point {
        if self.is_mirrored {
            Point::new(self.size.width - point.x, point.y)
        } else {
            point
        }
    }

    fn hit(&self, point: Point) -> Hit {
        let place = self.active_place();
        let pages = self.pages(place);
        if pages > 1 {
            let near = |page: &usize| {
                let dot = self.dot(place, *page);
                (point.x - dot.x).abs() <= DOT_GAP / 2.0 && (point.y - dot.y).abs() <= 12.0
            };
            if let Some(page) = (0..pages).find(near) {
                return Hit::Dot(place, page);
            }
        }
        let grid = self.grid(place);
        let slot = grid.slot_at(point, self.pager(place).page);
        let center = grid.center(slot);
        let x = point.x + count(self.pager(place).page) * grid.stride - center.x;
        let y = point.y - center.y;
        let icon = self.icon();
        // The icon and its name.
        if slot < self.total(place)
            && x.abs() <= icon * 0.66
            && (-icon * 0.7..icon * 0.8).contains(&y)
        {
            return Hit::Item(place, slot);
        }
        if place == Place::Folder {
            let title = self.title();
            if (point.x - title.x).abs() <= 150.0 && (point.y - title.y).abs() <= 20.0 {
                return Hit::Title;
            }
            if self.folder_panel().contains(point) {
                return Hit::Folder;
            }
        }
        Hit::Nothing
    }

    /// Sends every icon to its slot.
    fn arrange(&mut self) {
        let slot = |index: usize, gap: Option<usize>| {
            index + usize::from(gap.is_some_and(|gap| index >= gap))
        };
        let (grid, gap) = (self.grid(Place::Pages), self.gap(Place::Pages));
        let mut places = std::mem::take(&mut self.places);
        places.arrange(
            self.shown()
                .iter()
                .enumerate()
                .map(|(index, entry)| (key(entry), grid.center(slot(index, gap)))),
        );
        self.places = places;
        let page = self.pager(Place::Pages).page;
        self.go(Place::Pages, page);

        if self.folder.is_none() {
            return;
        }
        let (grid, gap) = (self.grid(Place::Folder), self.gap(Place::Folder));
        let mut places = self
            .folder
            .as_mut()
            .map_or_else(Places::default, |folder| std::mem::take(&mut folder.places));
        places.arrange(
            self.folder_apps()
                .iter()
                .enumerate()
                .map(|(index, id)| (id.as_str(), grid.center(slot(index, gap)))),
        );
        let page = self.pager(Place::Folder).page;
        if let Some(folder) = &mut self.folder {
            folder.places = places;
        }
        self.go(Place::Folder, page);
    }

    // ---- Pointer ----

    pub fn press(&mut self, point: Point) {
        let point = self.flip(point);
        self.end_naming();
        self.selected = None;
        self.pressed = Some((self.hit(point), point));
    }

    pub fn release(&mut self) -> Action {
        if self.drag.is_some() {
            self.pressed = None;
            self.drop_entry();
            return Action::None;
        }
        let Some((hit, _)) = self.pressed.take() else {
            return Action::None;
        };
        match hit {
            Hit::Item(place, index) => self.activate(place, index),
            Hit::Dot(place, page) => {
                self.go(place, page);
                Action::None
            }
            Hit::Title => {
                if let Some(folder) = &mut self.folder {
                    folder.is_named = true;
                }
                Action::Rename
            }
            Hit::Folder => Action::None,
            Hit::Nothing if self.is_folder_open() => {
                self.close_folder();
                Action::None
            }
            Hit::Nothing => Action::Close,
        }
    }

    /// Opens an application or a folder.
    fn activate(&mut self, place: Place, index: usize) -> Action {
        let entry = match place {
            Place::Folder => self.folder_apps().get(index).cloned().map(Entry::App),
            Place::Pages => self.shown().get(index).cloned(),
        };
        match entry {
            Some(Entry::App(id)) => Action::Launch(id),
            Some(Entry::Folder { .. }) => {
                self.folder = Some(OpenFolder {
                    index,
                    pager: Pager::default(),
                    places: Places::default(),
                    reveal: Spring::new(0.0, 260.0, 30.0),
                    is_named: false,
                });
                if let Some(folder) = &mut self.folder {
                    folder.reveal.set_target(1.0);
                }
                self.selected = None;
                self.arrange();
                Action::None
            }
            None => Action::None,
        }
    }

    fn close_folder(&mut self) {
        self.end_naming();
        if let Some(folder) = &mut self.folder {
            folder.reveal.set_target(0.0);
            self.selected = None;
        }
    }

    /// Turns the pages with the wheel: positive goes on.
    pub fn wheel(&mut self, amount: f32, now: Instant) {
        let (sum, turned) = &mut self.wheel;
        if turned.is_some_and(|at| now.saturating_duration_since(at) < WHEEL_REST) {
            *sum = 0.0;
            return;
        }
        // A touchpad sends small pieces.
        *sum = if *sum * amount < 0.0 {
            amount
        } else {
            *sum + amount
        };
        if sum.abs() < 1.0 {
            return;
        }
        let is_next = *sum > 0.0;
        self.wheel = (0.0, Some(now));
        self.turn(is_next);
    }

    fn turn(&mut self, is_next: bool) {
        let place = self.active_place();
        let page = self.pager(place).page;
        self.selected = None;
        self.go(
            place,
            if is_next {
                page + 1
            } else {
                page.saturating_sub(1)
            },
        );
    }

    /// Follows the pointer while a button is down.
    fn follow(&mut self, point: Point, now: Instant) {
        if self.drag.is_none() {
            self.start_drag(point);
        }
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.center = point + drag.grip;
        if drag.place == Place::Folder {
            if self.folder_panel().contains(point) {
                self.make_room(Place::Folder, now);
                return;
            }
            // Out of the folder: it goes on with the pages.
            self.close_folder();
            let gap = self.grid(Place::Pages).slot_at(point, self.pager.page);
            let gap = gap.min(self.entries.len());
            if let Some(drag) = &mut self.drag {
                drag.place = Place::Pages;
                drag.gap = gap;
                drag.waiting = None;
            }
            self.arrange();
        }
        self.follow_edge(point, now);
        self.make_room(Place::Pages, now);
    }

    fn start_drag(&mut self, point: Point) {
        let Some((Hit::Item(place, index), from)) = self.pressed else {
            return;
        };
        // Results of a search keep their order.
        if point.distance(from) < DRAG_START || self.found.is_some() {
            return;
        }
        let grid = self.grid(place);
        let scrolled = count(self.pager(place).page) * grid.stride;
        let center = grid.center(index) - Vector::new(scrolled, 0.0);
        let folder = self.folder.as_ref().map(|folder| folder.index);
        let home = (folder.filter(|_| place == Place::Folder), index);
        let entry = match (place, &self.folder) {
            (Place::Pages, _) if index < self.entries.len() => self.entries.remove(index),
            (Place::Folder, Some(folder)) => match self.entries.get_mut(folder.index) {
                Some(Entry::Folder { apps, .. }) if index < apps.len() => {
                    Entry::App(apps.remove(index))
                }
                _ => return,
            },
            _ => return,
        };
        // A folder still closing would point to another one now.
        if place == Place::Pages {
            self.folder = None;
        }
        self.drag = Some(Drag {
            entry,
            place,
            gap: index,
            over: None,
            center,
            grip: center - from,
            waiting: None,
            at_edge: None,
            home,
        });
        self.arrange();
    }

    /// Turns the page when the icon stays against the edge of the screen.
    fn follow_edge(&mut self, point: Point, now: Instant) {
        let edge = if point.x > self.size.width - PAGE_EDGE {
            Some(true)
        } else if point.x < PAGE_EDGE {
            Some(false)
        } else {
            None
        };
        let Some(drag) = &mut self.drag else {
            return;
        };
        let since = match (edge, drag.at_edge) {
            (None, _) => {
                drag.at_edge = None;
                return;
            }
            (Some(edge), Some((former, since))) if edge == former => since,
            (Some(edge), _) => {
                drag.at_edge = Some((edge, now));
                return;
            }
        };
        if now.saturating_duration_since(since) >= TURN_PAGE {
            let is_next = edge == Some(true);
            drag.at_edge = Some((is_next, now));
            let page = self.pager.page;
            self.go(
                Place::Pages,
                if is_next {
                    page + 1
                } else {
                    page.saturating_sub(1)
                },
            );
        }
    }

    /// Moves the gap under the dragged icon, or gets ready to make a folder.
    fn make_room(&mut self, place: Place, now: Instant) {
        let (grid, icon) = (self.grid(place), self.icon());
        let page = self.pager(place).page;
        let items = self.total(place) - 1;
        let Some(drag) = &mut self.drag else {
            return;
        };
        let slot = grid.slot_at(drag.center, page).min(items);
        drag.over = None;
        if slot == drag.gap {
            drag.waiting = None;
            return;
        }
        let middle = grid.center(slot) - Vector::new(count(page) * grid.stride, 0.0);
        let is_over = middle.distance(drag.center) < icon * 0.42;
        if is_over && place == Place::Pages && matches!(drag.entry, Entry::App(_)) {
            drag.over = Some(slot - usize::from(slot > drag.gap)).filter(|item| *item < items);
            drag.waiting = None;
            return;
        }
        match drag.waiting {
            Some((waiting, since)) if waiting == slot => {
                if now.saturating_duration_since(since) >= MAKE_ROOM {
                    drag.gap = slot;
                    drag.waiting = None;
                    self.arrange();
                }
            }
            _ => drag.waiting = Some((slot, now)),
        }
    }

    /// Puts the dragged icon in its new place.
    fn drop_entry(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.is_changed = true;
        let grid = self.grid(drag.place);
        let scrolled = self.pager(drag.place).scroll.value * grid.stride;
        let from = drag.center + Vector::new(scrolled, 0.0);
        let key = key(&drag.entry).to_owned();
        match (drag.place, drag.over, drag.entry) {
            (Place::Folder, _, Entry::App(id)) => {
                if let Some(folder) = &mut self.folder {
                    folder.places.put(&key, from);
                    if let Some(Entry::Folder { apps, .. }) = self.entries.get_mut(folder.index) {
                        apps.insert(drag.gap.min(apps.len()), id);
                    }
                }
            }
            (_, Some(over), Entry::App(id)) => match self.entries.get_mut(over) {
                Some(Entry::Folder { apps, .. }) => apps.push(id),
                Some(entry @ Entry::App(_)) => {
                    let Entry::App(first) = std::mem::replace(entry, Entry::App(String::new()))
                    else {
                        unreachable!("matched just above");
                    };
                    *entry = Entry::Folder {
                        name: self.folder_name.to_owned(),
                        apps: vec![first, id],
                    };
                }
                None => self.entries.push(Entry::App(id)),
            },
            (_, _, entry) => {
                self.places.put(&key, from);
                self.entries.insert(drag.gap.min(self.entries.len()), entry);
            }
        }
        if drag.place == Place::Pages {
            self.folder = None;
            tidy(&mut self.entries);
        }
        self.arrange();
    }

    /// Application being dragged.
    pub fn dragged_app(&self) -> Option<&str> {
        match &self.drag.as_ref()?.entry {
            Entry::App(id) => Some(id),
            Entry::Folder { .. } => None,
        }
    }

    /// Puts the dragged icon back where it was.
    pub fn cancel_drag(&mut self) {
        self.pressed = None;
        let Some(drag) = self.drag.take() else {
            return;
        };
        let (folder, index) = drag.home;
        match (folder.and_then(|at| self.entries.get_mut(at)), drag.entry) {
            (Some(Entry::Folder { apps, .. }), Entry::App(id)) => {
                apps.insert(index.min(apps.len()), id);
            }
            (_, entry) => self.entries.insert(index.min(self.entries.len()), entry),
        }
        self.arrange();
    }

    // ---- Keyboard ----

    pub fn key(&mut self, key: Named) -> Action {
        if self.is_naming() {
            if matches!(key, Named::Escape | Named::Enter) {
                self.end_naming();
            }
            return Action::None;
        }
        let place = self.active_place();
        match key {
            Named::Escape if self.is_folder_open() => self.close_folder(),
            Named::Escape => return Action::Close,
            Named::Enter => {
                if let Some(index) = self.selected {
                    return self.activate(place, index);
                }
            }
            _ => {
                let total = self.total(place);
                if total == 0 {
                    return Action::None;
                }
                let key = match key {
                    Named::ArrowLeft if self.is_mirrored => Named::ArrowRight,
                    Named::ArrowRight if self.is_mirrored => Named::ArrowLeft,
                    key => key,
                };
                let grid = self.grid(place);
                let slot = self.selected.map_or_else(
                    || self.pager(place).page * grid.capacity(),
                    |slot| grid.next(slot, total, key),
                );
                self.selected = Some(slot.min(total - 1));
                self.go(place, slot / grid.capacity());
            }
        }
        Action::None
    }

    pub fn name_folder(&mut self, new: String) {
        let index = self.folder.as_ref().map(|folder| folder.index);
        if let Some(Entry::Folder { name, .. }) =
            index.and_then(|index| self.entries.get_mut(index))
        {
            *name = new;
            self.is_changed = true;
        }
    }

    pub fn end_naming(&mut self) {
        let Some(folder) = self.folder.as_mut().filter(|folder| folder.is_named) else {
            return;
        };
        folder.is_named = false;
        if let Some(Entry::Folder { name, .. }) = self.entries.get_mut(folder.index)
            && name.trim().is_empty()
        {
            self.folder_name.clone_into(name);
        }
    }

    // ---- Animation ----

    pub fn is_moving(&self) -> bool {
        self.pressed.is_some()
            || self.pager.scroll.is_animating()
            || self.found_pager.scroll.is_animating()
            || self.places.is_moving()
            || self.folder.as_ref().is_some_and(|folder| {
                folder.is_closing()
                    || folder.reveal.is_animating()
                    || folder.pager.scroll.is_animating()
                    || folder.places.is_moving()
            })
    }

    pub fn tick(&mut self, now: Instant, pointer: Option<Point>) {
        if self.pressed.is_some()
            && let Some(point) = pointer
        {
            self.follow(self.flip(point), now);
        }
        self.pager.scroll.tick(now);
        self.found_pager.scroll.tick(now);
        self.places.tick(now);
        if let Some(folder) = &mut self.folder {
            folder.reveal.tick(now);
            folder.pager.scroll.tick(now);
            folder.places.tick(now);
            if folder.is_closing() && folder.reveal.value < 0.02 {
                self.folder = None;
            }
        }
    }

    /// Applications of the pages in sight and around.
    pub fn first_icons(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .entries
            .iter()
            .flat_map(|entry| {
                match entry {
                    Entry::App(id) => std::slice::from_ref(id),
                    Entry::Folder { apps, .. } => &apps[..apps.len().min(PREVIEW)],
                }
                .iter()
                .cloned()
            })
            .collect();
        // Then what only shows once a folder is open.
        ids.extend(self.entries.iter().flat_map(|entry| {
            match entry {
                Entry::App(_) => &[],
                Entry::Folder { apps, .. } => &apps[apps.len().min(PREVIEW)..],
            }
            .iter()
            .cloned()
        }));
        ids
    }

    /// The pages, while the screen is open by `reveal`.
    pub fn pages_scene(&self, reveal: f32) -> (Vec<Drawn<'_>>, Vec<Dot>) {
        let grid = self.grid(Place::Pages);
        let scrolled = self.pager(Place::Pages).scroll.value * grid.stride;
        let icon = self.icon();
        let opened = self.folder.as_ref().map(|folder| folder.reveal.value);
        let veil = 1.0 - 0.8 * opened.unwrap_or_default().clamp(0.0, 1.0);
        // The icons come from a little closer.
        let zoom = 1.0 + 0.12 * (1.0 - reveal);
        let middle = self.middle();
        let over = self.drag.as_ref().and_then(|drag| drag.over);
        let is_active = self.active_place() == Place::Pages;
        let items = self
            .shown()
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let place = self.places.get(key(entry))?;
                let x = place.x - scrolled;
                // The next pages are drawn as well, out of sight: their icons are then ready when
                // the page turns.
                if x < -grid.stride || x > 2.0 * grid.stride {
                    return None;
                }
                let is_in_sight = (-2.0 * icon..self.size.width + 2.0 * icon).contains(&x);
                let center = Point::new(
                    middle.x + (x - middle.x) * zoom,
                    middle.y + (place.y - middle.y) * zoom,
                );
                // The open folder is drawn on its own.
                let is_open = self
                    .folder
                    .as_ref()
                    .is_some_and(|folder| folder.index == index);
                let opacity = if is_open { 0.0 } else { reveal * veil };
                Some(Drawn {
                    shown: entry.into(),
                    center: self.flip(center),
                    size: icon * zoom,
                    opacity,
                    label_opacity: if is_in_sight { opacity } else { 0.0 },
                    label_length: 24,
                    is_selected: is_active && self.selected == Some(index),
                    is_pressed: self.is_pressed(Place::Pages, index),
                    is_joined: over == Some(index),
                })
            })
            .collect();
        (items, self.dots(Place::Pages, reveal * veil))
    }

    fn is_pressed(&self, place: Place, index: usize) -> bool {
        self.drag.is_none()
            && matches!(self.pressed, Some((hit, _)) if hit == Hit::Item(place, index))
    }

    fn dots(&self, place: Place, opacity: f32) -> Vec<Dot> {
        let pages = self.pages(place);
        if pages < 2 {
            return Vec::new();
        }
        (0..pages)
            .map(|page| Dot {
                center: self.flip(self.dot(place, page)),
                is_current: page == self.pager(place).page,
                opacity,
            })
            .collect()
    }

    pub fn folder_scene(&self) -> Option<FolderScene<'_>> {
        let folder = self.folder.as_ref()?;
        let Entry::Folder { name, apps } = self.entries.get(folder.index)? else {
            return None;
        };
        let t = folder.reveal.value.clamp(0.0, 1.0);
        let mix = |from: f32, to: f32| from + (to - from) * t;
        let icon = self.icon();
        // It grows out of its tile.
        let stride = self.grid(Place::Pages).stride;
        let tile = self
            .places
            .get(key(&self.entries[folder.index]))
            .unwrap_or(Point::ORIGIN)
            - Vector::new(self.pager.scroll.value * stride, 0.0);
        let full = self.folder_panel();
        let mut panel = Rectangle {
            x: mix(tile.x - icon / 2.0, full.x),
            y: mix(tile.y - icon / 2.0, full.y),
            width: mix(icon, full.width),
            height: mix(icon, full.height),
        };
        let grid = self.grid(Place::Folder);
        let scrolled = folder.pager.scroll.value * grid.stride;
        let items = apps
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let place = folder.places.get(id)?;
                let x = place.x - scrolled;
                if x < full.x - icon || x > full.x + full.width + icon {
                    return None;
                }
                let from = tile + preview_offset(index.min(PREVIEW - 1), icon);
                let center = Point::new(mix(from.x, x), mix(from.y, place.y));
                Some(Drawn {
                    shown: Shown::App(id),
                    center: self.flip(center),
                    size: mix(preview_size(icon), icon),
                    opacity: if index < PREVIEW { 1.0 } else { t },
                    label_opacity: ((t - 0.5) * 2.0).max(0.0),
                    label_length: 18,
                    is_selected: self.selected == Some(index) && self.is_folder_open(),
                    is_pressed: self.is_pressed(Place::Folder, index),
                    is_joined: false,
                })
            })
            .collect();
        if self.is_mirrored {
            panel.x = self.size.width - panel.x - panel.width;
        }
        Some(FolderScene {
            panel,
            reveal: t,
            name,
            title: self.title(),
            is_named: folder.is_named,
            items,
            dots: self.dots(Place::Folder, t),
        })
    }

    /// The icon that follows the pointer.
    pub fn dragged(&self) -> Option<Drawn<'_>> {
        let drag = self.drag.as_ref()?;
        Some(Drawn {
            shown: (&drag.entry).into(),
            center: self.flip(drag.center),
            size: self.icon() * if drag.over.is_some() { 0.8 } else { 1.12 },
            opacity: 0.92,
            label_opacity: 0.0,
            label_length: 0,
            is_selected: false,
            is_pressed: false,
            is_joined: false,
        })
    }
}

/// Side of the icons on the tile of a folder.
pub fn preview_size(icon: f32) -> f32 {
    icon * 0.24
}

/// From the middle of a tile to its icon at `index`.
pub fn preview_offset(index: usize, icon: f32) -> Vector {
    let step = icon * 0.29;
    Vector::new(
        (count(index % 3) - 1.0) * step,
        (count(index / 3) - 1.0) * step,
    )
}

/// Identifies an entry on the pages: an application is there only once, folders included.
fn key(entry: &Entry) -> &str {
    match entry {
        Entry::App(id) => id,
        Entry::Folder { apps, .. } => apps.first().map_or("", String::as_str),
    }
}

/// A folder needs two applications.
fn tidy(entries: &mut Vec<Entry>) {
    for entry in entries.iter_mut() {
        if let Entry::Folder { apps, .. } = entry
            && apps.len() == 1
        {
            *entry = Entry::App(apps.remove(0));
        }
    }
    entries.retain(|entry| !matches!(entry, Entry::Folder { apps, .. } if apps.is_empty()));
}

/// Fits the arrangement of the user to what is installed. Without one, everything comes by name,
/// with the tools of Windows in a folder called `tools`.
pub fn arranged(saved: Option<Vec<Entry>>, installed: &[App], tools: &str) -> Vec<Entry> {
    let Some(mut entries) = saved else {
        let (inside, outside): (Vec<_>, Vec<_>) =
            installed.iter().partition(|app| app.is_windows_tool());
        let mut entries: Vec<_> = outside
            .iter()
            .map(|app| Entry::App(app.id.clone()))
            .collect();
        let at = outside
            .iter()
            .position(|app| fold(&app.name) > fold(tools))
            .unwrap_or(entries.len());
        entries.insert(
            at,
            Entry::Folder {
                name: tools.to_owned(),
                apps: inside.iter().map(|app| app.id.clone()).collect(),
            },
        );
        tidy(&mut entries);
        return entries;
    };
    let mut missing: HashSet<&str> = installed.iter().map(|app| app.id.as_str()).collect();
    // Also leaves out what would be there twice.
    entries.retain_mut(|entry| match entry {
        Entry::App(id) => missing.remove(id.as_str()),
        Entry::Folder { apps, .. } => {
            apps.retain(|id| missing.remove(id.as_str()));
            true
        }
    });
    tidy(&mut entries);
    entries.extend(
        installed
            .iter()
            .filter(|app| missing.contains(app.id.as_str()))
            .map(|app| Entry::App(app.id.clone())),
    );
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, program: Option<&str>) -> App {
        App {
            id: id.to_owned(),
            name: id.to_owned(),
            program: program.map(Into::into),
        }
    }

    fn entry(id: i32) -> Entry {
        Entry::App(id.to_string())
    }

    fn folder(name: &str, apps: &[&str]) -> Entry {
        Entry::Folder {
            name: name.to_owned(),
            apps: apps.iter().map(ToString::to_string).collect(),
        }
    }

    /// Two pages of applications called by their number.
    fn launchpad() -> Launchpad {
        let mut launchpad = Launchpad::new();
        launchpad.set_entries((0..40).map(entry).collect(), "New");
        launchpad.open(Size::new(2560.0, 1440.0), false);
        launchpad
    }

    fn at(launchpad: &Launchpad, slot: usize) -> Point {
        launchpad.grid(Place::Pages).center(slot)
    }

    /// Takes the icon at `from` and holds it at `to` for a while.
    fn drag(launchpad: &mut Launchpad, from: Point, to: Point) {
        launchpad.press(from);
        let start = Instant::now();
        for step in 0..60 {
            launchpad.tick(start + Duration::from_millis(step * 10), Some(to));
        }
    }

    #[test]
    fn arrows_go_through_the_pages() {
        let grid = launchpad().grid(Place::Pages);
        assert_eq!((grid.columns, grid.rows), (7, 5));
        assert_eq!(grid.next(0, 40, Named::ArrowRight), 1);
        assert_eq!(grid.next(6, 40, Named::ArrowRight), 35);
        assert_eq!(grid.next(35, 40, Named::ArrowLeft), 6);
        assert_eq!(grid.next(39, 40, Named::ArrowRight), 39);
        assert_eq!(grid.next(28, 40, Named::ArrowDown), 28);
        assert_eq!(grid.next(3, 40, Named::ArrowUp), 3);
        // Nothing right below: the last one is the closest.
        assert_eq!(grid.next(5, 10, Named::ArrowDown), 9);
        assert_eq!(grid.next(8, 10, Named::ArrowDown), 8);
    }

    #[test]
    fn a_click_opens_and_a_click_elsewhere_closes() {
        let mut launchpad = launchpad();
        launchpad.press(at(&launchpad, 3));
        assert_eq!(launchpad.release(), Action::Launch("3".to_owned()));
        launchpad.press(Point::new(5.0, 700.0));
        assert_eq!(launchpad.release(), Action::Close);
        launchpad.press(launchpad.dot(Place::Pages, 1));
        assert_eq!(launchpad.release(), Action::None);
        assert_eq!(launchpad.pager.page, 1);
        assert_eq!(launchpad.take_changes(), None);
    }

    #[test]
    fn an_icon_moves_between_two_others() {
        let mut launchpad = launchpad();
        let side = Vector::new(launchpad.icon() * 0.8, 0.0);
        let (from, to) = (at(&launchpad, 0), at(&launchpad, 2) + side);
        drag(&mut launchpad, from, to);
        assert_eq!(launchpad.release(), Action::None);
        let entries = launchpad.take_changes().expect("a change");
        assert_eq!(entries[..4], [entry(1), entry(2), entry(0), entry(3)]);
        assert_eq!(launchpad.take_changes(), None);
    }

    #[test]
    fn an_icon_over_another_makes_a_folder_and_leaves_it() {
        let mut launchpad = launchpad();
        let (from, to) = (at(&launchpad, 0), at(&launchpad, 2));
        drag(&mut launchpad, from, to);
        launchpad.release();
        assert_eq!(launchpad.entries[1], folder("New", &["2", "0"]));
        assert_eq!(launchpad.entries.len(), 39);

        launchpad.press(at(&launchpad, 1));
        assert_eq!(launchpad.release(), Action::None);
        assert!(launchpad.is_folder_open());
        launchpad.name_folder("  ".to_owned());
        let from = launchpad.grid(Place::Folder).center(0);
        let to = at(&launchpad, 4) + Vector::new(launchpad.icon() * 0.8, 0.0);
        drag(&mut launchpad, from, to);
        launchpad.release();
        assert!(launchpad.entries.contains(&entry(0)));
        assert!(launchpad.entries.contains(&entry(2)));
        assert_eq!(launchpad.entries.len(), 40);
    }

    #[test]
    fn an_icon_given_to_the_dock_stays_in_its_place() {
        let mut launchpad = launchpad();
        let (from, to) = (at(&launchpad, 3), at(&launchpad, 9));
        drag(&mut launchpad, from, to);
        assert_eq!(launchpad.dragged_app(), Some("3"));
        launchpad.cancel_drag();
        assert_eq!(launchpad.dragged_app(), None);
        assert_eq!(launchpad.entries, (0..40).map(entry).collect::<Vec<_>>());
        assert_eq!(launchpad.take_changes(), None);
    }

    #[test]
    fn an_icon_goes_to_the_next_page_by_the_edge() {
        let mut launchpad = launchpad();
        let from = at(&launchpad, 0);
        drag(&mut launchpad, from, Point::new(2555.0, 700.0));
        assert_eq!(launchpad.pager.page, 1);
        launchpad.close();
        assert_eq!(launchpad.entries.len(), 40);
    }

    #[test]
    fn a_search_shows_only_its_results() {
        let mut launchpad = launchpad();
        launchpad.find(Some(vec![app("7", None)]));
        assert_eq!(launchpad.key(Named::Enter), Action::Launch("7".to_owned()));
        launchpad.find(None);
        assert_eq!(launchpad.key(Named::Enter), Action::None);
        assert_eq!(launchpad.key(Named::Escape), Action::Close);
    }

    #[test]
    fn languages_read_from_the_right_are_mirrored() {
        let mut launchpad = launchpad();
        launchpad.open(launchpad.size, true);
        let first = at(&launchpad, 0);
        launchpad.press(Point::new(launchpad.size.width - first.x, first.y));
        assert_eq!(launchpad.release(), Action::Launch("0".to_owned()));
        launchpad.key(Named::ArrowLeft);
        launchpad.key(Named::ArrowLeft);
        assert_eq!(launchpad.selected, Some(1));
    }

    #[test]
    fn the_wheel_turns_one_page_at_a_time() {
        let mut launchpad = launchpad();
        let now = Instant::now();
        launchpad.wheel(0.5, now);
        assert_eq!(launchpad.pager.page, 0);
        launchpad.wheel(0.5, now);
        assert_eq!(launchpad.pager.page, 1);
        launchpad.wheel(-3.0, now);
        assert_eq!(launchpad.pager.page, 1);
        launchpad.wheel(-3.0, now + WHEEL_REST);
        assert_eq!(launchpad.pager.page, 0);
    }

    #[test]
    fn the_arrangement_follows_what_is_installed() {
        let windows = std::env::var("SystemRoot").expect("Windows folder");
        let tool = |id: &str| app(id, Some(&format!(r"{windows}\System32\{id}.exe")));
        let installed = [app("a", None), tool("cmd"), tool("mmc"), app("z", None)];
        assert_eq!(
            arranged(None, &installed, "Tools"),
            [
                Entry::App("a".to_owned()),
                folder("Tools", &["cmd", "mmc"]),
                Entry::App("z".to_owned())
            ]
        );
        // "gone" was removed, "z" is new, and a folder left with one application goes away.
        let saved = vec![
            folder("F", &["mmc", "gone"]),
            Entry::App("cmd".to_owned()),
            Entry::App("a".to_owned()),
        ];
        assert_eq!(
            arranged(Some(saved), &installed, "Tools"),
            [
                Entry::App("mmc".to_owned()),
                Entry::App("cmd".to_owned()),
                Entry::App("a".to_owned()),
                Entry::App("z".to_owned())
            ]
        );
    }
}
