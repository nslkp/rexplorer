//! What the window looks like.

use std::f32::consts::PI;
use std::ops::Range;

use iced::widget::{
    Column, Row, Stack, button, column, container, image, mouse_area, opaque, pin, responsive, row,
    scrollable, space, stack, svg, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Length, Padding, Point, Radians,
    Shadow, Size, Theme, Vector, mouse,
};
use rexplorer_core::context_menu::MenuItem;
use rexplorer_core::files;
use rexplorer_ui::tokens::{mix, with_alpha};
use rexplorer_ui::{
    ButtonVariant, GlassButton, GlassSurfaceSpec, Icon, RadiusTokens, Typography, context_menu,
    context_menu_size, fit, glass_elevated, glass_surface, inline_input, progress_bar,
    resize_frame, scrollable_style, search_input, separator, shift, text_width, window_controls,
};

use crate::app::{
    ADDRESS_ID, App, Confirm, LIST_ID, Message, Overlay, OverlayKind, RENAME_ID, fill,
};
use crate::dialogs;
use crate::folder::{Entry, Location, Problem, SortKey};
use crate::icons::Picture;
use crate::quick_look;
use crate::tab::Tab;

const SPINNER_SVG: &[u8] = include_bytes!("../assets/spinner.svg");
const FOLDER_SVG: &[u8] = include_bytes!("../assets/folder.svg");

const SIDEBAR: f32 = 218.0;
/// Between the edge of the window and its side panel.
const MARGIN: f32 = 8.0;
const TOOLBAR: f32 = 54.0;
const TABS: f32 = 38.0;
const HEADER: f32 = 28.0;
const STATUS: f32 = 32.0;
/// Lines of the sidebar.
const SECTION: f32 = 24.0;
const PLACE: f32 = 30.0;
const SECTION_GAP: f32 = 14.0;
/// Margin around the items.
const PAD: f32 = 10.0;

const ROW: f32 = 30.0;
const CELL: Size = Size::new(138.0, 146.0);
/// Room for the picture of an item, and its size.
const PICTURE_BOX: f32 = 86.0;
const PICTURE: f32 = 74.0;
const CARD: Size = Size::new(280.0, 92.0);

const DATE_COLUMN: f32 = 132.0;
const KIND_COLUMN: f32 = 168.0;
const SIZE_COLUMN: f32 = 84.0;
/// Below this width, the list leaves the kind out.
const WIDE_LIST: f32 = 620.0;

/// Where the items are drawn. Only those on screen are, so that a folder of fifty thousand files
/// scrolls like one of ten.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub columns: usize,
    cell: Size,
    width: f32,
    height: f32,
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // Counts of rows on a screen, always positive.
impl Geometry {
    pub fn new(window: Size, tab_bar: f32, drives: bool, icon_view: bool) -> Self {
        let width = (window.width - SIDEBAR - PAD * 2.0).max(CELL.width);
        // One pixel goes to the line under the toolbar.
        let mut height = window.height - TOOLBAR - STATUS - tab_bar - 1.0;
        let ideal = if drives {
            CARD
        } else if icon_view {
            CELL
        } else {
            height -= HEADER;
            Size::new(width, ROW)
        };
        let columns = (width / ideal.width).floor().max(1.0);
        Self {
            columns: columns as usize,
            cell: Size::new(width / columns, ideal.height),
            width,
            height: height.max(ROW),
        }
    }

    /// Items at least partly on screen, with a margin that hides the loading.
    pub fn visible(&self, tab: &Tab) -> Range<usize> {
        const MARGIN: usize = 2;
        let count = tab.entries.len();
        let first = ((tab.scroll - PAD).max(0.0) / self.cell.height) as usize;
        let shown = (self.height / self.cell.height).ceil() as usize + 1;
        let start = first.saturating_sub(MARGIN) * self.columns;
        let end = (first + shown + MARGIN) * self.columns;
        start.min(count)..end.min(count)
    }

    pub fn items_per_page(&self) -> usize {
        ((self.height / self.cell.height) as usize).max(1) * self.columns
    }

    /// Scroll position that shows the item `index`, or `None` when it already is on screen.
    pub fn scroll_showing(&self, index: usize, scroll: f32) -> Option<f32> {
        let top = PAD + (index / self.columns) as f32 * self.cell.height;
        let bottom = top + self.cell.height;
        if top - PAD < scroll {
            Some(top - PAD)
        } else if bottom + PAD > scroll + self.height {
            Some(bottom + PAD - self.height)
        } else {
            None
        }
    }

    fn rows_above(&self, range: &Range<usize>) -> f32 {
        (range.start / self.columns) as f32 * self.cell.height
    }

    fn rows_below(&self, range: &Range<usize>, count: usize) -> f32 {
        let rows = count.div_ceil(self.columns) - range.end.div_ceil(self.columns);
        rows as f32 * self.cell.height
    }
}

/// Keeps a menu opened at the pointer inside the window.
pub fn menu_position(pointer: Point, items: &[MenuItem], window: Size) -> Point {
    let menu = context_menu_size(items);
    let fit = |at: f32, length: f32, limit: f32| {
        // Opens upwards, or to the left, when there is no room on the other side.
        let at = if at + length > limit { at - length } else { at };
        at.clamp(0.0, (limit - length).max(0.0))
    };
    Point::new(
        fit(pointer.x, menu.width, window.width),
        fit(pointer.y, menu.height, window.height),
    )
}

pub fn view(app: &App) -> Element<'_, Message> {
    let mut main = column![toolbar(app)];
    if tab_bar_height(app) > 0.5 {
        main = main.push(tabs(app));
    }
    main = main.push(content(app)).push(path_bar(app));
    let window = app.line(vec![
        sidebar(app),
        main.width(Length::Fill).height(Length::Fill).into(),
    ]);

    let mut layers = stack![paper(app), window]
        .width(Length::Fill)
        .height(Length::Fill);
    if !app.maximized {
        layers = layers.push(resize_frame(Message::Resize));
    }
    if app.jobs.shown().next().is_some() {
        layers = layers.push(jobs(app));
    }
    if let Some(overlay) = &app.overlay {
        layers = overlay_view(app, overlay, layers);
    }
    layers.into()
}

/// The window itself: a sheet of glass with its own corners, dense enough to read on.
fn paper(app: &App) -> Element<'_, Message> {
    let t = &app.paper;
    let radius = app.window_radius();
    let (color, density) = if t.is_dark() {
        (t.palette.window_solid, 0.78)
    } else {
        (Color::WHITE, 0.87)
    };
    if t.backdrop.is_none() {
        return container(space())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_: &Theme| surface(color, radius))
            .into();
    }
    let arrived = app.motion.glass.value.clamp(0.0, 1.0);
    let mut spec = GlassSurfaceSpec::convex(t);
    spec.tint = with_alpha(color, 1.0 - (1.0 - density) * arrived);
    spec.corner_radius = radius;
    spec.blur = 1.0;
    spec.inset = 0.0;
    glass_surface(spec)
}

/// Small piece of glass that holds the buttons of a group.
fn capsule<'a>(app: &App, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    glass_elevated(&app.glass, content)
        .padding(3.0)
        .inset(1.5)
        .radius(RadiusTokens::pill())
        .into()
}

/// Drop of glass dense enough for the text over it, whatever lies behind the window.
fn drop_spec(app: &App) -> GlassSurfaceSpec {
    let mut spec = GlassSurfaceSpec::droplet(&app.glass);
    if app.tokens.is_dark() {
        spec.tint = Color::from_rgba(0.30, 0.30, 0.32, 0.72);
    }
    spec
}

/// Drop of glass that slides below what is selected.
fn droplet<'a>(app: &App, size: Size, radius: f32, shown: f32) -> Element<'a, Message> {
    let mut spec = drop_spec(app);
    spec.corner_radius = radius;
    spec.inset = 1.5;
    spec.opacity = shown.clamp(0.0, 1.0);
    container(glass_surface(spec))
        .width(size.width)
        .height(size.height)
        .into()
}

impl App {
    /// Lays out `items` in reading order: right to left in Arabic.
    pub fn line<'a>(&self, mut items: Vec<Element<'a, Message>>) -> Row<'a, Message> {
        if self.language.is_right_to_left() {
            items.reverse();
        }
        row(items).align_y(Alignment::Center)
    }

    /// Side where lines of text begin.
    pub fn leading(&self) -> Alignment {
        if self.language.is_right_to_left() {
            Alignment::End
        } else {
            Alignment::Start
        }
    }

    pub fn size_text(&self, bytes: u64) -> String {
        format_size(bytes, &self.text().units, self.text().decimal)
    }

    pub fn count_text(&self, count: usize) -> String {
        if count == 1 {
            self.text().one_item.to_owned()
        } else {
            fill(self.text().items, &count.to_string())
        }
    }

    fn free_text(&self, free: u64, total: u64) -> String {
        self.text()
            .free_of
            .replace("{1}", &self.size_text(free))
            .replace("{2}", &self.size_text(total))
    }
}

// Sidebar ----------------------------------------------------------------------------------------

fn sidebar(app: &App) -> Element<'_, Message> {
    let t = &app.tokens;
    let labels = app.text();
    let controls = mouse_area(
        container(window_controls(
            t,
            Message::Close,
            Message::Minimize,
            Some(Message::Zoom),
        ))
        .width(Length::Fill)
        .padding(Padding::from([6.0, 6.0]).bottom(14.0)),
    )
    .on_press(Message::Drag)
    .on_double_click(Message::Zoom);

    let mut list = column![section(app, labels.favorites)];
    for place in &app.places {
        list = list.push(place_row(app, place.icon, place.label, &place.location));
    }
    for path in &app.pinned {
        let location = Location::Folder(path.clone());
        list = list.push(place_row(
            app,
            Icon::Folder,
            &app.name_of(&location),
            &location,
        ));
    }
    list = list
        .push(space().height(SECTION_GAP))
        .push(section(app, labels.drives))
        .push(place_row(
            app,
            Icon::Computer,
            labels.computer,
            &Location::Computer,
        ));
    for drive in &app.drives {
        let icon = if drive.removable {
            Icon::Usb
        } else {
            Icon::Drive
        };
        let location = Location::Folder(drive.root.clone());
        list = list.push(place_row(
            app,
            icon,
            &drive.label(labels.local_disk),
            &location,
        ));
    }
    let lines = app.places.len() + app.pinned.len() + 1 + app.drives.len();
    #[allow(clippy::cast_precision_loss)] // A few lines.
    let height = SECTION * 2.0 + SECTION_GAP + lines as f32 * PLACE;
    let list = stack![
        space().width(Length::Fill).height(height),
        pin(highlight(app, app.motion.place_shown.value)).y(app.motion.place.value),
        list,
    ];
    let list = scrollable(list)
        .height(Length::Fill)
        .direction(thin_scrollbar())
        .style(|_, status| scrollable_style(t, status));
    let trash = stack![
        highlight(app, app.motion.trash_shown.value),
        place_row(app, Icon::Trash, labels.trash, &Location::Trash),
    ];

    container(
        glass_elevated(
            &app.glass,
            column![controls, list, separator(t), trash].spacing(6.0),
        )
        .inset(MARGIN * 0.5)
        .radius((app.window_radius() - MARGIN).max(app.tokens.radius.card))
        .padding([12.0, 10.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(SIDEBAR)
    .height(Length::Fill)
    .padding(MARGIN * 0.5)
    .into()
}

/// Where the current place is in the sidebar, if it is there. The Recycle Bin has its own line.
#[allow(clippy::cast_precision_loss)] // A few lines.
pub fn place_offset(app: &App) -> Option<f32> {
    let current = &app.tab().location;
    if let Some(index) = app
        .places
        .iter()
        .position(|place| place.location == *current)
    {
        return Some(SECTION + index as f32 * PLACE);
    }
    let pin = |path| app.pinned.iter().position(|pinned| pinned == path);
    if let Some(index) = current.folder().and_then(pin) {
        return Some(SECTION + (app.places.len() + index) as f32 * PLACE);
    }
    let index = match current {
        Location::Computer => 0,
        Location::Folder(path) => 1 + app.drives.iter().position(|drive| drive.root == *path)?,
        Location::Trash => return None,
    };
    let lines = app.places.len() + app.pinned.len() + index;
    Some(SECTION * 2.0 + SECTION_GAP + lines as f32 * PLACE)
}

/// Background of the current place, that glides from one to the other.
fn highlight(app: &App, shown: f32) -> Element<'_, Message> {
    let mut spec = drop_spec(app);
    spec.corner_radius = app.tokens.radius.control() + 2.0;
    spec.inset = 1.0;
    spec.opacity = shown.clamp(0.0, 1.0);
    container(glass_surface(spec))
        .width(Length::Fill)
        .height(PLACE)
        .into()
}

fn section<'a>(app: &App, title: &'a str) -> Element<'a, Message> {
    container(
        text(title)
            .size(Typography::MICRO)
            .font(Typography::FONT_STRONG)
            .color(app.tokens.palette.text_muted),
    )
    .width(Length::Fill)
    .height(SECTION)
    .align_x(app.leading())
    .padding([2.0, 10.0])
    .into()
}

fn place_row<'a>(app: &App, icon: Icon, label: &str, location: &Location) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let selected = app.tab().location == *location;
    let radius = app.tokens.radius.control();
    let row = app
        .line(vec![
            glyph(icon, 16.0, p.accent_top),
            text(fit(label, Typography::BODY, SIDEBAR - 82.0))
                .size(Typography::BODY)
                .color(p.text_primary)
                .into(),
        ])
        .spacing(9.0);
    let button = button(
        container(row)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(app.leading())
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(PLACE)
    .padding([0.0, 10.0])
    .on_press(Message::Go(location.clone()))
    .style(move |_: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let fill = if hovered && !selected {
            p.surface_hover
        } else {
            Color::TRANSPARENT
        };
        flat(fill, radius)
    });
    mouse_area(button)
        .on_right_press(Message::PlaceMenu(location.clone()))
        .on_middle_press(Message::OpenTab(location.clone()))
        .into()
}

// Toolbar and tabs -------------------------------------------------------------------------------

fn toolbar(app: &App) -> Element<'_, Message> {
    let t = &app.tokens;
    let tab = app.tab();
    let history = app.line(vec![
        tool(
            app,
            Icon::Back,
            (!tab.back.is_empty()).then_some(Message::Back),
        ),
        tool(
            app,
            Icon::Forward,
            (!tab.forward.is_empty()).then_some(Message::Forward),
        ),
    ]);
    let mut items = vec![
        capsule(app, history),
        container(title_or_address(app))
            .width(Length::Fill)
            .align_x(app.leading())
            .padding([0.0, 6.0])
            .into(),
    ];
    if tab.location == Location::Trash && !tab.entries.is_empty() {
        items.push(
            GlassButton::new(
                t,
                text(app.text().empty_trash).size(Typography::CAPTION),
                ButtonVariant::Secondary,
            )
            .padding([6.0, 14.0])
            .on_press(Message::MenuShortcut("empty-trash"))
            .into(),
        );
    }
    let mut actions = Vec::new();
    if !tab.shows_drives() {
        items.push(capsule(app, view_switch(app)));
        actions.push(tool(app, Icon::Sort, Some(Message::SortMenu)));
    }
    actions.push(tool(app, Icon::More, Some(Message::MoreMenu)));
    actions.push(tool(
        app,
        Icon::Plus,
        Some(Message::OpenTab(tab.location.clone())),
    ));
    items.push(capsule(app, app.line(actions)));
    if tab.location != Location::Trash {
        items.push(search_field(app));
    }
    mouse_area(
        container(app.line(items).spacing(8.0))
            .height(TOOLBAR)
            .align_y(Alignment::Center)
            .padding([0.0, 14.0]),
    )
    .on_press(Message::Drag)
    .on_double_click(Message::Zoom)
    .into()
}

/// Button that opens into a field.
fn search_field(app: &App) -> Element<'_, Message> {
    const CLOSED: f32 = 36.0;
    const OPEN: f32 = 210.0;
    let open = app.motion.search;
    if open.target == 0.0 && open.value < 0.03 {
        return capsule(app, tool(app, Icon::Search, Some(Message::OpenSearch)));
    }
    container(search_input(
        &app.glass,
        app.text().search,
        &app.tab().query,
        Message::Search,
    ))
    .width(CLOSED + (OPEN - CLOSED) * open.value.clamp(0.0, 1.1))
    .clip(true)
    .into()
}

/// Icons or list, with a handle that slides from one to the other.
fn view_switch(app: &App) -> Element<'_, Message> {
    const HALF: Size = Size::new(36.0, 30.0);
    let p = app.tokens.palette;
    let is_reversed = app.language.is_right_to_left();
    let half = |icon, icon_view: bool| {
        let color = if app.icon_view == icon_view {
            p.text_primary
        } else {
            p.text_muted
        };
        mouse_area(container(glyph(icon, 15.0, color)).center(Length::Fill))
            .on_press(Message::ShowIcons(icon_view))
            .interaction(mouse::Interaction::Pointer)
            .into()
    };
    let halves = app
        .line(vec![half(Icon::Grid, true), half(Icon::List, false)])
        .width(HALF.width * 2.0)
        .height(HALF.height);
    let at = app.motion.view.value.clamp(-0.05, 1.05);
    let at = if is_reversed { 1.0 - at } else { at };
    let handle = droplet(app, HALF, RadiusTokens::pill(), 1.0);
    stack![
        space().width(HALF.width * 2.0).height(HALF.height),
        pin(handle).x((at * HALF.width).max(0.0)),
        halves,
    ]
    .into()
}

pub fn tool<'a>(app: &App, icon: Icon, message: Option<Message>) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let color = if message.is_some() {
        p.text_primary
    } else {
        p.text_muted
    };
    GlassButton::new(&app.tokens, glyph(icon, 16.0, color), ButtonVariant::Ghost)
        .padding(7.0)
        .radius(RadiusTokens::pill())
        .on_press_maybe(message)
        .into()
}

/// Name of the current place, or a field to type the path of another one.
fn title_or_address(app: &App) -> Element<'_, Message> {
    if let Some(typed) = &app.address {
        return inline_input(
            &app.tokens,
            ADDRESS_ID,
            typed,
            Message::AddressInput,
            Message::AddressSubmit,
        )
        .into();
    }
    responsive(move |available| {
        const SIZE: f32 = 16.0;
        let p = app.tokens.palette;
        let radius = app.tokens.radius.sm();
        let name = app.name_of(&app.tab().location);
        let title = button(
            // Measured as regular text, a little narrower than the bold one.
            text(fit(&name, SIZE, (available.width - 24.0) * 0.92))
                .size(SIZE)
                .font(Typography::FONT_STRONG)
                .wrapping(text::Wrapping::None),
        )
        .padding([4.0, 7.0])
        .on_press(Message::EditAddress)
        .style(move |_: &Theme, status| button::Style {
            text_color: p.text_primary,
            ..flat(
                if status == button::Status::Active {
                    Color::TRANSPARENT
                } else {
                    p.surface_hover
                },
                radius,
            )
        });
        container(title)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(app.leading())
            .align_y(Alignment::Center)
            .into()
    })
    .into()
}

/// Folders that lead to the current one, one button each.
fn crumbs(app: &App, available: f32) -> Element<'_, Message> {
    const SIZE: f32 = Typography::MICRO;
    /// Icon, arrow and margins of a folder.
    const GAP: f32 = 46.0;
    let p = app.tokens.palette;
    let mut places = vec![app.tab().location.clone()];
    while let Some(parent) = places.last().and_then(Location::parent) {
        places.push(parent);
    }

    // As many folders as fit, starting from the current one.
    let mut width = 0.0;
    let mut items: Vec<Element<'_, Message>> = Vec::new();
    for (depth, location) in places.iter().enumerate() {
        let label = fit(&app.name_of(location), SIZE, 160.0_f32.min(available - GAP));
        width += text_width(&label, SIZE) + GAP;
        if depth > 0 && width > available {
            break;
        }
        if depth > 0 {
            let arrow = if app.language.is_right_to_left() {
                Icon::Back
            } else {
                Icon::Forward
            };
            items.push(glyph(arrow, 8.0, p.text_muted));
        }
        let picture = match location {
            Location::Computer => glyph(Icon::Computer, 13.0, p.accent_top),
            Location::Trash => glyph(Icon::Trash, 13.0, p.accent_top),
            Location::Folder(path) if path.parent().is_none() => {
                glyph(Icon::Drive, 13.0, p.accent_top)
            }
            Location::Folder(_) => svg(svg::Handle::from_memory(FOLDER_SVG))
                .width(14.0)
                .height(14.0)
                .into(),
        };
        let radius = app.tokens.radius.sm();
        items.push(
            button(
                app.line(vec![picture, text(label).size(SIZE).into()])
                    .spacing(5.0),
            )
            .padding([3.0, 6.0])
            .on_press(if depth == 0 {
                Message::EditAddress
            } else {
                Message::Go(location.clone())
            })
            .style(move |_: &Theme, status| {
                let hovered = status != button::Status::Active;
                button::Style {
                    text_color: if hovered {
                        p.text_primary
                    } else {
                        p.text_secondary
                    },
                    ..flat(
                        if hovered {
                            p.surface_hover
                        } else {
                            Color::TRANSPARENT
                        },
                        radius,
                    )
                }
            })
            .into(),
        );
    }
    items.reverse();
    container(app.line(items).spacing(1.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(app.leading())
        .align_y(Alignment::Center)
        .clip(true)
        .into()
}

pub fn tab_bar_height(app: &App) -> f32 {
    TABS * app.motion.tab_bar.value.clamp(0.0, 1.1)
}

/// Row of tabs. They grow when they open, shrink when they close, and the highlight slides to the
/// active one.
fn tabs(app: &App) -> Element<'_, Message> {
    const MARGIN: f32 = 14.0;
    const HEIGHT: f32 = TABS - 8.0;
    let p = app.tokens.palette;
    let width = (app.window_size().width - SIDEBAR - MARGIN * 2.0).max(1.0);
    let (places, (left, highlight)) = app.motion.tab_places(width);
    let is_reversed = app.language.is_right_to_left();
    let edge = move |left: f32, own: f32| {
        if is_reversed {
            width - left - own
        } else {
            left
        }
        .max(0.0)
    };
    let active = app.tab().id;
    let shown = app.motion.tab_bar.value.clamp(0.0, 1.0);
    let mut track = GlassSurfaceSpec::recessed(&app.glass);
    track.corner_radius = RadiusTokens::pill();
    track.opacity = shown;
    let handle = Size::new((highlight - 4.0).max(0.0), HEIGHT - 4.0);
    let handle = droplet(app, handle, RadiusTokens::pill(), shown);
    let mut layers = stack![
        container(glass_surface(track)).width(width).height(HEIGHT),
        pin(handle).x(edge(left, highlight) + 2.0).y(2.0),
    ];
    for (slot, (left, own)) in app.motion.slots.iter().zip(places) {
        let presence = slot.presence.value.clamp(0.0, 1.0);
        let color = if slot.id == active {
            p.text_primary
        } else {
            p.text_muted
        };
        let index = app.tabs.iter().position(|tab| tab.id == slot.id);
        let mut content = vec![
            container(
                text(fit(&slot.name, Typography::CAPTION, (own - 52.0).max(0.0)))
                    .size(Typography::CAPTION)
                    .wrapping(text::Wrapping::None)
                    .color(with_alpha(color, color.a * presence)),
            )
            .center_x(Length::Fill)
            .into(),
        ];
        if let Some(index) = index.filter(|_| own > 50.0) {
            content.push(
                button(glyph(
                    Icon::Close,
                    8.0,
                    with_alpha(p.text_muted, p.text_muted.a * presence),
                ))
                .padding(5.0)
                .on_press(Message::CloseTab(index))
                .style(move |_: &Theme, status| {
                    let hovered = status != button::Status::Active;
                    flat(
                        if hovered {
                            p.surface_pressed
                        } else {
                            Color::TRANSPARENT
                        },
                        9.0,
                    )
                })
                .into(),
            );
        }
        let tab = container(app.line(content))
            .width(own)
            .height(HEIGHT)
            .align_y(Alignment::Center)
            .padding([0.0, 8.0_f32.min(own * 0.5)])
            .clip(true);
        // One that is closing no longer answers.
        let tab: Element<'_, Message> = match index {
            Some(index) => mouse_area(tab)
                .on_press(Message::SelectTab(index))
                .on_middle_press(Message::CloseTab(index))
                .into(),
            None => tab.into(),
        };
        layers = layers.push(pin(tab).x(edge(left, own)));
    }
    container(layers)
        .width(Length::Fill)
        .height(tab_bar_height(app))
        .padding([0.0, MARGIN])
        .clip(true)
        .into()
}

// Files ------------------------------------------------------------------------------------------

/// Which optional columns the list shows.
#[derive(Clone, Copy)]
struct Columns {
    /// Original folder, for search results and the Recycle Bin.
    origin: bool,
    /// Kind or original folder.
    third: bool,
}

impl Columns {
    fn of(tab: &Tab, width: f32) -> Self {
        let origin = tab.is_searching() || tab.location == Location::Trash;
        Self {
            origin,
            third: origin || width >= WIDE_LIST,
        }
    }

    /// Room left for the name.
    fn name(self, width: f32) -> f32 {
        let third = if self.third { KIND_COLUMN } else { 0.0 };
        width - DATE_COLUMN - SIZE_COLUMN - third - 20.0
    }
}

fn content(app: &App) -> Element<'_, Message> {
    let t = &app.tokens;
    let tab = app.tab();
    let geometry = app.geometry();
    let visible = geometry.visible(tab);
    let is_list = geometry.columns == 1 && geometry.cell.height <= ROW;
    let columns = Columns::of(tab, geometry.width);

    let body: Element<'_, Message> = if tab.entries.is_empty() {
        container(empty(app))
            .center_x(Length::Fill)
            .center_y(geometry.height)
            .into()
    } else {
        let mut rows = Column::new()
            .push(space().height(PAD + geometry.rows_above(&visible)))
            .padding([0.0, PAD]);
        let first = visible.start;
        for (step, entries) in tab.entries[visible.clone()]
            .chunks(geometry.columns)
            .enumerate()
        {
            let start = first + step * geometry.columns;
            let cells = entries.iter().enumerate().map(|(offset, entry)| {
                let index = start + offset;
                let content = if tab.shows_drives() {
                    drive_card(app, entry, geometry.cell)
                } else if is_list {
                    list_row(app, entry, index, columns, geometry.width)
                } else {
                    icon_cell(app, entry, geometry.cell)
                };
                mouse_area(content)
                    .on_enter(Message::Hover(index))
                    .on_exit(Message::Unhover(index))
                    .on_press(Message::Press(index))
                    .on_double_click(Message::Open(index))
                    .on_right_press(Message::ItemMenu(index))
                    .into()
            });
            let mut line = app.line(cells.collect());
            // The last row of icons may be shorter than the others.
            if !is_list && app.language.is_right_to_left() {
                line = row![space::horizontal(), line];
            }
            rows = rows.push(line);
        }
        rows.push(space().height(PAD + geometry.rows_below(&visible, tab.entries.len())))
            .into()
    };

    let side = if app.language.is_right_to_left() {
        -1.0
    } else {
        1.0
    };
    let body = shift(
        container(body).width(Length::Fill),
        Vector::new(app.motion.offset() * side, 0.0),
    );
    let list = scrollable(body)
        .id(LIST_ID)
        .width(Length::Fill)
        .height(Length::Fill)
        .on_scroll(|viewport| Message::Scrolled(viewport.absolute_offset().y))
        .direction(thin_scrollbar())
        .style(|_, status| scrollable_style(t, status));
    let list = mouse_area(list)
        .on_press(Message::Background)
        .on_right_press(Message::BackgroundMenu);
    // The line under the toolbar only shows once files slide below it.
    let covered = (tab.scroll / 24.0).clamp(0.0, 1.0);
    if is_list {
        column![header(app, columns), hairline(app, 1.0), list].into()
    } else {
        column![hairline(app, covered), list].into()
    }
}

fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .scroller_width(6.0)
            .margin(2.0),
    )
}

fn hairline(app: &App, shown: f32) -> Element<'_, Message> {
    let color = app.tokens.palette.divider;
    container(space())
        .width(Length::Fill)
        .height(1.0)
        .style(move |_: &Theme| surface(with_alpha(color, color.a * shown), 0.0))
        .into()
}

/// Message in the middle of an empty list.
fn empty(app: &App) -> Element<'_, Message> {
    let labels = app.text();
    let tab = app.tab();
    if tab.loading {
        return waiting(app);
    }
    let (icon, message) = match (tab.problem, &tab.location) {
        (Some(Problem::Missing), _) => (Icon::Alert, labels.missing),
        (Some(Problem::Denied), _) => (Icon::Lock, labels.denied),
        (None, _) if tab.is_searching() => (Icon::Search, labels.no_results),
        (None, Location::Trash) => (Icon::Trash, labels.empty_trash_state),
        (None, _) => (Icon::Folder, labels.empty_folder),
    };
    let color = app.tokens.palette.text_muted;
    let color = with_alpha(color, color.a * app.motion.opacity());
    column![
        glyph(icon, 40.0, color),
        text(message).size(Typography::HEADING).color(color)
    ]
    .spacing(12.0)
    .align_x(Alignment::Center)
    .into()
}

fn header(app: &App, columns: Columns) -> Element<'_, Message> {
    let labels = app.text();
    let trash = app.tab().location == Location::Trash;
    let mut items = vec![
        title(app, labels.name, SortKey::Name, Length::Fill),
        title(
            app,
            if trash {
                labels.deleted
            } else {
                labels.modified
            },
            SortKey::Date,
            Length::Fixed(DATE_COLUMN),
        ),
    ];
    if columns.third {
        items.push(title(
            app,
            if columns.origin {
                labels.location
            } else {
                labels.kind
            },
            SortKey::Kind,
            Length::Fixed(KIND_COLUMN),
        ));
    }
    items.push(title(
        app,
        labels.size,
        SortKey::Size,
        Length::Fixed(SIZE_COLUMN),
    ));
    container(app.line(items).padding([0.0, PAD + 10.0]))
        .height(HEADER)
        .width(Length::Fill)
        .into()
}

fn title<'a>(app: &App, label: &'a str, key: SortKey, width: Length) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let sort = app.tab().sort;
    let mut items = vec![
        text(label)
            .size(Typography::MICRO)
            .color(if sort.key == key {
                p.text_primary
            } else {
                p.text_muted
            })
            .into(),
    ];
    if sort.key == key {
        let turn = if sort.descending { PI } else { 0.0 };
        items.push(
            svg(Icon::Up.handle())
                .width(9.0)
                .height(9.0)
                .rotation(Radians(turn))
                .style(move |_: &Theme, _| svg::Style {
                    color: Some(p.text_secondary),
                })
                .into(),
        );
    }
    mouse_area(
        container(app.line(items).spacing(5.0))
            .width(width)
            .height(Length::Fill)
            .align_x(app.leading())
            .align_y(Alignment::Center),
    )
    .interaction(mouse::Interaction::Pointer)
    .on_press(Message::SortBy(key))
    .into()
}

/// How an item is drawn.
struct Look {
    /// Light of the pointer, and of the selection.
    hover: f32,
    selected: f32,
    primary: Color,
    secondary: Color,
    opacity: f32,
}

fn look(app: &App, entry: &Entry) -> Look {
    let p = app.tokens.palette;
    let (hover, selected) = app.motion.glow(&entry.path);
    let faded = entry.hidden || app.cut.contains(&entry.path);
    let opacity = if faded { 0.5 } else { 1.0 } * app.motion.opacity();
    let dim = |color: Color| with_alpha(color, color.a * opacity);
    let on_accent = with_alpha(p.on_accent, 0.8);
    Look {
        hover: hover * app.motion.opacity(),
        selected: selected * app.motion.opacity(),
        primary: dim(mix(p.text_primary, p.on_accent, selected)),
        secondary: dim(mix(p.text_muted, on_accent, selected)),
        opacity,
    }
}

fn list_row<'a>(
    app: &'a App,
    entry: &'a Entry,
    index: usize,
    columns: Columns,
    width: f32,
) -> Element<'a, Message> {
    let look = look(app, entry);
    let cell = |content: String, width: f32| {
        container(
            text(fit(&content, Typography::CAPTION, width - 10.0))
                .size(Typography::CAPTION)
                .wrapping(text::Wrapping::None)
                .color(look.secondary),
        )
        .width(width)
        .align_x(app.leading())
        .into()
    };
    let name = name_or_field(app, entry, |label| {
        text(fit(label, Typography::BODY, columns.name(width) - 38.0))
            .size(Typography::BODY)
            .wrapping(text::Wrapping::None)
            .color(look.primary)
            .into()
    });
    let mut items = vec![
        container(
            app.line(vec![picture(app, entry, 18.0, look.opacity), name])
                .spacing(9.0),
        )
        .width(Length::Fill)
        .align_x(app.leading())
        .into(),
        cell(
            entry
                .date
                .map_or_default(|date| files::file_date(date, app.language)),
            DATE_COLUMN,
        ),
    ];
    if columns.third {
        let content = match &entry.origin {
            Some(origin) if columns.origin => origin.to_string_lossy().into_owned(),
            _ => entry.kind.to_string(),
        };
        items.push(cell(content, KIND_COLUMN));
    }
    items.push(cell(
        entry.size.map_or_default(|size| app.size_text(size)),
        SIZE_COLUMN,
    ));
    let radius = app.tokens.radius.sm();
    let p = app.tokens.palette;
    // Every other row is a little lighter: the eye follows it to the last column.
    let stripe = if index % 2 == 1 { 0.45 } else { 0.0 };
    let rest = p.surface_hover;
    let rest = with_alpha(
        rest,
        rest.a * (stripe * app.motion.opacity() + 0.7 * look.hover),
    );
    let fill = mix(rest, p.accent, look.selected);
    container(app.line(items))
        .width(Length::Fill)
        .height(ROW)
        .align_y(Alignment::Center)
        .padding([0.0, 10.0])
        .style(move |_: &Theme| surface(fill, radius))
        .into()
}

/// Like on a Mac: a grey square behind the picture, and the name in color.
fn icon_cell<'a>(app: &'a App, entry: &'a Entry, size: Size) -> Element<'a, Message> {
    let look = look(app, entry);
    let p = app.tokens.palette;
    let width = size.width - 14.0;
    let label = with_alpha(p.accent, look.selected);
    let radius = app.tokens.radius;
    let name = name_or_field(app, entry, |content| {
        container(
            // Two lines at most.
            text(fit(content, Typography::CAPTION, (width - 12.0) * 1.7))
                .size(Typography::CAPTION)
                .align_x(Alignment::Center)
                .wrapping(text::Wrapping::WordOrGlyph)
                .color(look.primary),
        )
        .padding([1.0, 6.0])
        .style(move |_: &Theme| surface(label, 5.0))
        .into()
    });
    let back = p.surface_pressed;
    let back = with_alpha(back, back.a * (look.selected + 0.45 * look.hover).min(1.1));
    let picture = container(picture(app, entry, PICTURE, look.opacity))
        .center(PICTURE_BOX)
        .style(move |_: &Theme| surface(back, radius.control()));
    container(
        column![picture, name]
            .spacing(5.0)
            .align_x(Alignment::Center)
            .width(Length::Fill),
    )
    .width(size.width)
    .height(size.height)
    .padding([6.0, 7.0])
    .clip(true)
    .into()
}

fn drive_card<'a>(app: &'a App, entry: &'a Entry, size: Size) -> Element<'a, Message> {
    let look = look(app, entry);
    let t = &app.tokens;
    let p = t.palette;
    let shown = app.motion.opacity();
    let dim = |color: Color| with_alpha(color, color.a * shown);
    let drive = app.drives.iter().find(|drive| drive.root == entry.path);
    let (icon, fill_level, free) = drive.map_or((Icon::Drive, 0.0, String::new()), |drive| {
        let icon = if drive.removable {
            Icon::Usb
        } else {
            Icon::Drive
        };
        (icon, drive.fill(), app.free_text(drive.free, drive.total))
    });
    let radius = t.radius.control();
    let details = column![
        text(fit(&entry.name, Typography::HEADING, size.width - 90.0))
            .size(Typography::HEADING)
            .font(Typography::FONT_STRONG)
            .color(dim(p.text_primary)),
        progress_bar(t, 0.0..=1.0, fill_level).length(Length::Fill),
        text(free).size(Typography::MICRO).color(dim(p.text_muted)),
    ]
    .spacing(6.0)
    .align_x(app.leading());
    let content = app
        .line(vec![glyph(icon, 34.0, dim(p.accent_top)), details.into()])
        .spacing(14.0);
    let rest = with_alpha(
        p.surface_hover,
        p.surface_hover.a * (1.0 + 0.6 * look.hover + 0.4 * look.selected) * shown,
    );
    let edge = with_alpha(p.accent, look.selected);
    container(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([0.0, 14.0])
            .align_y(Alignment::Center)
            .style(move |_: &Theme| container::Style {
                border: Border {
                    color: edge,
                    width: 1.5,
                    radius: radius.into(),
                },
                ..surface(rest, radius)
            }),
    )
    .width(size.width)
    .height(size.height)
    .padding(5.0)
    .into()
}

/// Name of an item, or the field that renames it.
fn name_or_field<'a>(
    app: &'a App,
    entry: &'a Entry,
    label: impl FnOnce(&'a str) -> Element<'a, Message>,
) -> Element<'a, Message> {
    match &app.renaming {
        Some((path, value)) if *path == entry.path => inline_input(
            &app.tokens,
            RENAME_ID,
            value,
            Message::RenameInput,
            Message::RenameSubmit,
        )
        .into(),
        _ => label(entry.label()),
    }
}

/// Icon or thumbnail of an item.
pub fn picture<'a>(app: &App, entry: &Entry, size: f32, opacity: f32) -> Element<'a, Message> {
    if entry.is_dir {
        return svg(svg::Handle::from_memory(FOLDER_SVG))
            .width(size)
            .height(size)
            .opacity(opacity)
            .into();
    }
    match app.icons.get(entry, app.icon_view) {
        Some(picture) if picture.is_photo && size > 32.0 => {
            photo(&picture, size, opacity * picture.opacity())
        }
        Some(picture) => {
            let opacity = opacity * picture.opacity();
            image(picture.handle)
                .width(size)
                .height(size)
                .content_fit(ContentFit::Contain)
                .opacity(opacity)
                .into()
        }
        None => container(glyph(
            Icon::Document,
            size * 0.8,
            with_alpha(app.tokens.palette.text_muted, 0.35 * opacity),
        ))
        .center(size)
        .into(),
    }
}

/// Photo or page, with the white edge and the soft shadow of a print.
fn photo<'a>(picture: &Picture, size: f32, opacity: f32) -> Element<'a, Message> {
    const EDGE: f32 = 2.0;
    let room = size - EDGE * 2.0;
    let scale = (room / picture.size.width)
        .min(room / picture.size.height)
        .min(1.0);
    let print = container(
        image(picture.handle.clone())
            .width((picture.size.width * scale).max(1.0))
            .height((picture.size.height * scale).max(1.0))
            .opacity(opacity),
    )
    .padding(EDGE)
    .style(move |_: &Theme| container::Style {
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.35 * opacity),
            offset: Vector::new(0.0, 1.5),
            blur_radius: 5.0,
        },
        ..surface(Color::from_rgba(1.0, 1.0, 1.0, opacity), 2.0)
    });
    container(print).center(size).into()
}

/// Path of the current place, and what it holds.
fn path_bar(app: &App) -> Element<'_, Message> {
    let p = app.tokens.palette;
    let labels = app.text();
    let tab = app.tab();
    let (message, color) = if let Some(notice) = &app.notice {
        (notice.clone(), p.warning)
    } else {
        let mut parts = Vec::new();
        if !tab.loading || !tab.entries.is_empty() {
            let count = app.count_text(tab.entries.len());
            parts.push(if tab.more {
                format!("{count} +")
            } else {
                count
            });
        }
        if !tab.selected.is_empty() {
            let selection = tab.selection();
            let size: u64 = selection.iter().filter_map(|entry| entry.size).sum();
            let mut selected = fill(labels.selected, &selection.len().to_string());
            if size > 0 {
                selected = format!("{selected} ({})", app.size_text(size));
            }
            parts.push(selected);
        }
        let drive = tab.location.folder().and_then(|folder| {
            app.drives
                .iter()
                .find(|drive| folder.starts_with(&drive.root))
        });
        if let Some(drive) = drive {
            parts.push(fill(labels.free, &app.size_text(drive.free)));
        }
        (parts.join("  ·  "), p.text_muted)
    };
    let message = text(message)
        .size(Typography::MICRO)
        .wrapping(text::Wrapping::None)
        .color(color);
    let path = responsive(move |available| crumbs(app, available.width));
    let bar = container(app.line(vec![path.into(), message.into()]).spacing(16.0))
        .width(Length::Fill)
        .height(STATUS - 1.0)
        .align_y(Alignment::Center)
        .padding([0.0, 14.0]);
    column![hairline(app, 1.0), bar].into()
}

// Overlays ---------------------------------------------------------------------------------------

/// Turning wheel, for something that takes time.
fn wheel<'a>(app: &App, size: f32, color: Color) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(SPINNER_SVG))
        .width(size)
        .height(size)
        .rotation(Radians(app.wheel))
        .opacity(color.a)
        .style(move |_: &Theme, _| svg::Style { color: Some(color) })
        .into()
}

/// What takes the place of something not read yet: nothing at first, then a wheel.
pub fn waiting<'a>(app: &App) -> Element<'a, Message> {
    if app.is_waiting() {
        wheel(app, 28.0, app.tokens.palette.text_secondary)
    } else {
        space().into()
    }
}

/// Operations under way, in a corner above the files.
fn jobs(app: &App) -> Element<'_, Message> {
    const CARD: Size = Size::new(304.0, 66.0);
    let t = &app.glass;
    let p = t.palette;
    let mut cards = Column::new().width(CARD.width);
    for job in app.jobs.shown() {
        let shown = job.shown.value.clamp(0.0, 1.0);
        let known = job.progress.fraction().is_some() || job.bar.target > 0.0;
        let percent = if known {
            format!("{:.0} %", job.bar.value.clamp(0.0, 1.0) * 100.0)
        } else {
            String::new()
        };
        let line = app
            .line(vec![
                text(job.label)
                    .size(Typography::CAPTION)
                    .font(Typography::FONT_STRONG)
                    .wrapping(text::Wrapping::None)
                    .color(p.text_primary)
                    .width(Length::Fill)
                    .into(),
                text(percent)
                    .size(Typography::MICRO)
                    .color(p.text_secondary)
                    .into(),
            ])
            .spacing(8.0);
        let bar = progress_bar(t, 0.0..=1.0, job.bar.value.clamp(0.0, 1.0)).length(Length::Fill);
        let content = app
            .line(vec![
                wheel(app, 18.0, p.accent_top),
                column![line, bar].spacing(8.0).width(Length::Fill).into(),
                tool(app, Icon::Close, Some(Message::CancelJob(job.id))),
            ])
            .spacing(11.0)
            .height(Length::Fill);
        let card = glass_elevated(t, content)
            .width(CARD.width)
            .height(CARD.height)
            .padding([0.0, 16.0])
            .reveal(shown, 1.0);
        // The cards above come down as one leaves.
        cards = cards.push(container(opaque(card)).height(CARD.height * shown));
    }
    container(cards)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(if app.language.is_right_to_left() {
            Alignment::Start
        } else {
            Alignment::End
        })
        .align_y(Alignment::End)
        .padding(Padding::from(8.0).bottom(STATUS + 4.0))
        .into()
}

fn overlay_view<'a>(
    app: &'a App,
    overlay: &'a Overlay,
    layers: Stack<'a, Message>,
) -> Stack<'a, Message> {
    let openness = overlay.open.value.clamp(0.0, 1.0);
    let radius = app.window_radius();
    let closing = overlay.open.target == 0.0;
    let shade = match overlay.kind {
        OverlayKind::Menu { .. } => 0.0,
        OverlayKind::QuickLook(_) => 0.18,
        OverlayKind::Confirm(_) | OverlayKind::Unlock(_) | OverlayKind::Compress(_) => 0.32,
    };
    let shade = container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| surface(Color::from_rgba(0.0, 0.0, 0.0, shade * openness), radius));
    // While it closes, the files are already usable.
    let layers = if closing {
        layers.push(shade)
    } else {
        layers.push(opaque(
            mouse_area(shade)
                .on_press(Message::CloseOverlay)
                .on_right_press(Message::CloseOverlay),
        ))
    };
    match &overlay.kind {
        OverlayKind::Menu { at, items, .. } => layers.push(
            pin(context_menu(&app.glass, items, Message::MenuAction).openness(openness))
                .position(*at),
        ),
        OverlayKind::QuickLook(look) => layers.push(quick_look::view(app, look, openness)),
        OverlayKind::Unlock(unlock) => layers.push(dialogs::unlock(app, unlock, openness)),
        OverlayKind::Compress(compress) => layers.push(dialogs::compress(app, compress, openness)),
        OverlayKind::Confirm(confirm) => layers.push(confirmation(app, *confirm, openness)),
    }
}

fn confirmation(app: &App, confirm: Confirm, openness: f32) -> Element<'_, Message> {
    const PANEL: Size = Size::new(380.0, 158.0);
    let t = &app.reading_glass;
    let p = t.palette;
    let labels = app.text();
    let (label, action) = match confirm {
        Confirm::DeleteForever => (labels.confirm_delete, labels.delete_forever),
        Confirm::EmptyTrash => (labels.confirm_empty, labels.empty_trash),
    };
    let choice = |label, variant, message| {
        GlassButton::new(&app.on_panel, text(label).size(Typography::BODY), variant)
            .padding([8.0, 16.0])
            .on_press(message)
            .into()
    };
    let window = app.window_size();
    let panel = glass_elevated(
        t,
        column![
            text(label.title)
                .size(16.0)
                .font(Typography::FONT_STRONG)
                .color(p.text_primary),
            text(label.detail)
                .size(Typography::BODY)
                .color(p.text_secondary),
            space().height(Length::Fill),
            app.line(vec![
                space::horizontal().into(),
                choice(
                    labels.cancel,
                    ButtonVariant::Secondary,
                    Message::CloseOverlay
                ),
                choice(action, ButtonVariant::Destructive, Message::ConfirmYes),
            ])
            .spacing(8.0),
        ]
        .spacing(6.0)
        .align_x(app.leading()),
    )
    .padding([22.0, 24.0])
    .width(PANEL.width)
    .height(PANEL.height)
    .reveal(openness, 0.5);
    pin(opaque(panel))
        .x((window.width - PANEL.width) * 0.5)
        .y((window.height - PANEL.height) * 0.42)
        .into()
}

// Pieces -----------------------------------------------------------------------------------------

pub fn glyph<'a>(icon: Icon, size: f32, color: Color) -> Element<'a, Message> {
    svg(icon.handle())
        .width(size)
        .height(size)
        // SVG tinting drops alpha, so it goes through the opacity instead.
        .opacity(color.a)
        .style(move |_: &Theme, _| svg::Style { color: Some(color) })
        .into()
}

pub fn surface(fill: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(fill)),
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

pub fn flat(fill: Color, radius: f32) -> button::Style {
    button::Style {
        background: Some(Background::Color(fill)),
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size::new(1040.0, 660.0);

    fn list_of(count: usize) -> Tab {
        let drive = crate::drives::Drive {
            root: "C:\\".into(),
            name: String::new(),
            total: 1,
            free: 1,
            removable: false,
        };
        let mut tab = Tab::new(0, Location::Trash);
        tab.entries = vec![Entry::drive(&drive, "x"); count];
        tab
    }

    #[test]
    fn draws_only_what_is_on_screen() {
        let geometry = Geometry::new(WINDOW, 0.0, false, false);
        let mut tab = list_of(50_000);
        for scroll in [0.0, 12_345.0, 1_499_000.0] {
            tab.scroll = scroll;
            let visible = geometry.visible(&tab);
            assert!(visible.len() < 40 && !visible.is_empty(), "{visible:?}");
            let height = geometry.rows_above(&visible)
                + geometry.rows_below(&visible, 50_000)
                + f32::from(u16::try_from(visible.len()).expect("few")) * ROW;
            assert!((height - 1_500_000.0).abs() < 1.0);
        }
    }

    #[test]
    fn icons_fill_whole_rows() {
        let geometry = Geometry::new(WINDOW, 0.0, false, true);
        assert!(geometry.columns > 4);
        let mut tab = list_of(1000);
        tab.scroll = 5000.0;
        assert_eq!(geometry.visible(&tab).start % geometry.columns, 0);
    }

    #[test]
    fn scrolls_only_when_needed() {
        let geometry = Geometry::new(WINDOW, 0.0, false, false);
        assert_eq!(geometry.scroll_showing(0, 0.0), None);
        assert_eq!(geometry.scroll_showing(0, 300.0), Some(0.0));
        let down = geometry.scroll_showing(100, 0.0).expect("off screen");
        assert_eq!(geometry.scroll_showing(100, down), None);
    }

    #[test]
    fn long_names_keep_their_extension() {
        let name = "a very long name that cannot fit in such a small column (end)";
        let short = fit(name, 13.0, 150.0);
        assert!(short.contains('…') && short.ends_with("(end)"), "{short}");
        assert!(text_width(&short, 13.0) <= 150.0);
        assert_eq!(fit("short.txt", 13.0, 150.0), "short.txt");
    }

    #[test]
    fn menus_stay_in_the_window() {
        let items = [MenuItem::Separator; 1];
        let size = context_menu_size(&items);
        let at = menu_position(Point::new(1035.0, 655.0), &items, WINDOW);
        assert!(at.x + size.width <= WINDOW.width && at.y + size.height <= WINDOW.height);
        let point = Point::new(100.0, 100.0);
        assert_eq!(menu_position(point, &items, WINDOW), point);
    }
}
