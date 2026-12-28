//! What the window looks like: its frame, the building blocks of the pages and what opens above.

use std::f32::consts::FRAC_PI_2;
use std::sync::LazyLock;
use std::time::Instant;

use iced::widget::{
    Stack, button, column, container, image, mouse_area, opaque, pin, scrollable, space, stack,
    svg, text,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Radians, Size, Theme,
    Vector,
};
use rexplorer_core::window_frames::RgbColor;
use rexplorer_ui::tokens::{rgb_to_color, with_alpha};
use rexplorer_ui::{
    ButtonVariant, GlassButton, GlassSurfaceSpec, Icon, Typography, fit, glass_elevated,
    glass_surface, resize_frame, scrollable_style, search_input, separator, shift, text_input,
    toggler, window_controls,
};

use crate::app::{
    App, CONTENT_ID, Choice, Message, Overlay, OverlayKind, PASSWORD_ID, is_password,
};
use crate::catalogue::{CATALOGUE, Glyph};
use crate::pages;
use crate::place::{self, Place};
pub use crate::rows::replaced;

const SIDEBAR: f32 = 246.0;
/// Between the edge of the window and its side panel.
const MARGIN: f32 = 8.0;
const TOOLBAR: f32 = 54.0;
const LINE: f32 = 36.0;
/// Widest page: longer lines are hard to follow.
const PAGE: f32 = 740.0;
const ROW: f32 = 46.0;
/// Between a card and its lines, that light up under the pointer.
const CARD: f32 = 4.0;
/// Between a line and its content.
const INNER: f32 = 12.0;
/// Column of the pictures, so that names stay under each other.
const SLOT: f32 = 26.0;
/// Distance the page travels when it opens.
const TRAVEL: f32 = 18.0;

pub fn view(app: &App) -> Element<'_, Message> {
    let window = app.line(vec![
        sidebar(app),
        column![header(app), content(app)]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ]);
    let mut layers = stack![paper(app), window]
        .width(Length::Fill)
        .height(Length::Fill);
    if !app.maximized {
        layers = layers.push(resize_frame(Message::Resize));
    }
    if let Some(notice) = app.notice {
        layers = layers.push(notice_view(app, notice));
    }
    if let Some(overlay) = &app.overlay {
        layers = overlay_view(app, overlay, layers);
    }
    layers.into()
}

/// The window itself: dense glass that keeps the colors of what lies behind.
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
    let arrived = app.glass_shown.value.clamp(0.0, 1.0);
    let mut spec = GlassSurfaceSpec::convex(t);
    spec.tint = with_alpha(color, 1.0 - (1.0 - density) * arrived);
    spec.corner_radius = radius;
    spec.blur = 1.0;
    spec.inset = 0.0;
    glass_surface(spec)
}

fn sidebar(app: &App) -> Element<'_, Message> {
    let t = &app.tokens;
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

    let search = search_input(
        &app.glass,
        app.strings().files.search,
        &app.query,
        Message::Search,
    )
    .width(Length::Fill);

    let lines: Vec<_> = place::sidebar().collect();
    #[allow(clippy::cast_precision_loss)] // A dozen lines.
    let height = lines.len() as f32 * LINE;
    let lines = column(lines.into_iter().map(|place| place_line(app, place)));
    let mut highlight = GlassSurfaceSpec::droplet(&app.glass);
    if t.is_dark() {
        highlight.tint = Color::from_rgba(0.30, 0.30, 0.32, 0.72);
    }
    highlight.corner_radius = app.tokens.radius.control() + 2.0;
    highlight.inset = 1.0;
    // The answers of a search belong to no page.
    highlight.opacity = if app.query.is_empty() { 1.0 } else { 0.0 };
    let lines = stack![
        space().width(Length::Fill).height(height),
        pin(container(glass_surface(highlight))
            .width(Length::Fill)
            .height(LINE))
        .y(app.highlight.value * LINE),
        lines,
    ];
    let lines = scrollable(lines)
        .height(Length::Fill)
        .direction(thin_scrollbar())
        .style(|_, status| scrollable_style(t, status));

    container(
        glass_elevated(
            &app.glass,
            column![controls, account(app), search, lines].spacing(12.0),
        )
        .inset(MARGIN * 0.5)
        .radius((app.window_radius() - MARGIN).max(t.radius.card))
        .padding([12.0, 10.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(SIDEBAR)
    .height(Length::Fill)
    .padding(MARGIN * 0.5)
    .into()
}

/// Who uses this PC, as in the settings of Windows. Leads to the accounts.
fn account(app: &App) -> Element<'_, Message> {
    const PICTURE: f32 = 40.0;
    let p = app.tokens.palette;
    let radius = app.tokens.radius.control();
    let drawing = container(windows_glyph(
        Glyph {
            letter: '\u{e77b}',
            is_from_settings: false,
        },
        20.0,
        p.text_secondary,
    ))
    .center(PICTURE)
    .style(move |_: &Theme| surface(p.surface_hover, PICTURE * 0.5));
    let picture = avatar(app, PICTURE).unwrap_or_else(|| drawing.into());
    let names = column![
        text(std::env::var("USERNAME").unwrap_or_default())
            .size(Typography::BODY)
            .font(Typography::FONT_STRONG)
            .color(p.text_primary),
        text(app.about.as_ref().map_or("", |about| &about.pc_name))
            .size(Typography::MICRO)
            .color(p.text_secondary),
    ]
    .align_x(app.leading());
    let line = app.line(vec![picture, names.into()]).spacing(10.0);
    button(container(line).width(Length::Fill).align_x(app.leading()))
        .width(Length::Fill)
        .padding([4.0, 6.0])
        .on_press_maybe(
            CATALOGUE
                .tab("Accounts")
                .map(|tab| Message::Go(Place::Tab(tab))),
        )
        .style(move |_: &Theme, status| flat(hover_fill(p.surface_hover, status, true), radius))
        .into()
}

/// Picture that the user chose for their account.
pub fn avatar<'a>(app: &App, size: f32) -> Option<Element<'a, Message>> {
    let picture = app.avatar.as_ref()?;
    let round = if app.tokens.radius.card == 0.0 {
        0.0
    } else {
        size * 0.5
    };
    let picture = image(picture.handle.clone())
        .width(size)
        .height(size)
        .border_radius(round);
    Some(picture.into())
}

fn place_line(app: &App, place: Place) -> Element<'_, Message> {
    let p = app.tokens.palette;
    let radius = app.tokens.radius.control();
    let is_here = place.line() == app.place.line() && app.query.is_empty();
    let title = place.title(&app.words, app.strings()).unwrap_or_default();
    let line = app
        .line(vec![
            tile(app, place, 24.0),
            text(title)
                .size(Typography::BODY)
                .color(p.text_primary)
                .into(),
        ])
        .spacing(10.0);
    button(
        container(line)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(app.leading())
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(LINE)
    .padding([0.0, 8.0])
    .on_press(Message::Go(place))
    .style(move |_: &Theme, status| flat(hover_fill(p.surface_hover, status, !is_here), radius))
    .into()
}

/// Picture of a tab: white on a color of its own, as on a Mac.
pub fn tile<'a>(app: &App, place: Place, size: f32) -> Element<'a, Message> {
    let (letter, color) = match place {
        Place::Tab(tab) => match CATALOGUE.tabs[tab].name {
            "System" => ('\u{e770}', 0x3A_82F7),
            "Devices" => ('\u{e702}', 0x1F_6FEB),
            "Network" => ('\u{e701}', 0x32_ADE6),
            "Personalization" => ('\u{e771}', 0xF0_6A3C),
            "Apps" => ('\u{e71d}', 0x5E_6AD2),
            "Accounts" => ('\u{e77b}', 0x34_A853),
            "Time" => ('\u{e775}', 0xF2_A33A),
            "Gaming" => ('\u{e7fc}', 0x30_9F6B),
            "Accessibility" => ('\u{e776}', 0x0A_84C6),
            "Privacy" => ('\u{ea18}', 0x6E_7681),
            _ => ('\u{e895}', 0x2A_A7B8),
        },
        Place::Rexplorer | Place::Own(_) => {
            return svg(rexplorer_ui::logo_svg_handle())
                .width(size)
                .height(size)
                .into();
        }
        Place::Home | Place::Page(_) => ('\u{e80f}', 0x8E_8E93),
    };
    colored(letter, color, app, size)
}

/// White letter of the icons of Windows on `color`.
pub fn colored<'a>(letter: char, color: u32, app: &App, size: f32) -> Element<'a, Message> {
    let color = rgb_to_color(RgbColor::from_hex(color));
    let radius = if app.tokens.radius.card == 0.0 {
        0.0
    } else {
        size * 0.28
    };
    let glyph = Glyph {
        letter,
        is_from_settings: false,
    };
    // Even sizes in even tiles fall on whole pixels.
    let drawn = (size * 0.29).round() * 2.0;
    container(windows_glyph(glyph, drawn, Color::WHITE))
        .center(size)
        .style(move |_: &Theme| surface(color, radius))
        .into()
}

fn header(app: &App) -> Element<'_, Message> {
    let p = app.tokens.palette;
    let title = if app.query.is_empty() {
        app.title()
    } else {
        app.strings().files.search.to_owned()
    };
    let title = text(title)
        .size(18.0)
        .font(Typography::FONT_STRONG)
        .color(p.text_primary);
    let mut line = Vec::new();
    if !app.before.is_empty() && app.query.is_empty() {
        let radius = app.tokens.radius.control();
        let arrow = if app.language.is_right_to_left() {
            Icon::Forward
        } else {
            Icon::Back
        };
        line.push(
            button(container(glyph(arrow, 14.0, p.text_primary)).center(28.0))
                .padding(0.0)
                .on_press(Message::Back)
                .style(move |_: &Theme, status| {
                    flat(hover_fill(p.surface_hover, status, true), radius)
                })
                .into(),
        );
    }
    line.push(title.into());
    mouse_area(
        container(app.line(line).spacing(8.0))
            .width(Length::Fill)
            .height(TOOLBAR)
            .align_x(app.leading())
            .align_y(Alignment::Center)
            .padding([0.0, 26.0]),
    )
    .on_press(Message::Drag)
    .on_double_click(Message::Zoom)
    .into()
}

fn content(app: &App) -> Element<'_, Message> {
    let t = &app.tokens;
    let page = if app.query.is_empty() {
        pages::view(app)
    } else {
        results(app)
    };
    let page = container(container(page).max_width(PAGE))
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .padding(Padding::from([4.0, 22.0]).bottom(26.0));
    let away = 1.0 - app.entrance.value;
    scrollable(shift(page, Vector::new(0.0, away * TRAVEL)))
        .id(CONTENT_ID)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(thin_scrollbar())
        .style(|_, status| scrollable_style(t, status))
        .into()
}

fn results(app: &App) -> Element<'_, Message> {
    let found = app.found();
    if found.is_empty() {
        return hint(app, app.strings().files.no_results);
    }
    let rows = found
        .into_iter()
        .map(|found| {
            let go = Message::Go(found.place);
            let picture = match found.place {
                Place::Page(page) => Place::Tab(CATALOGUE.tab_of(page).unwrap_or_default()),
                place => place,
            };
            line_to(
                app,
                tile(app, picture, 24.0),
                found.label,
                Some(found.parent),
                go,
            )
        })
        .collect();
    card(app, rows)
}

// ---- Building blocks of the pages ----

/// Group of settings, on a panel of glass.
pub fn card<'a>(app: &'a App, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut lines = column![];
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            lines = lines.push(container(separator(&app.tokens)).padding([0.0, INNER]));
        }
        lines = lines.push(row);
    }
    glass_elevated(&app.reading_glass, lines)
        .padding(CARD)
        .width(Length::Fill)
        .into()
}

/// Cards of a page, one under the other.
pub fn cards<'a>(app: &App, all: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    iced::widget::Column::with_children(all)
        .spacing(14.0)
        .align_x(app.leading())
        .width(Length::Fill)
        .into()
}

pub fn heading<'a>(app: &App, title: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    container(
        text(title)
            .size(Typography::HEADING)
            .font(Typography::FONT_STRONG)
            .color(app.tokens.palette.text_primary),
    )
    .width(Length::Fill)
    .align_x(app.leading())
    .padding(Padding::from([0.0, CARD + INNER]).top(6.0))
    .into()
}

/// Sentence under or instead of the settings.
pub fn hint<'a>(app: &App, sentence: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    said(app, sentence, [0.0, CARD + INNER])
}

/// Sentence among the lines of a card.
pub fn sentence_line<'a>(app: &App, sentence: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    said(app, sentence, [10.0, INNER])
}

fn said<'a>(
    app: &App,
    sentence: impl text::IntoFragment<'a>,
    padding: [f32; 2],
) -> Element<'a, Message> {
    container(
        text(sentence)
            .size(Typography::CAPTION)
            .color(app.tokens.palette.text_secondary),
    )
    .width(Length::Fill)
    .align_x(app.leading())
    .padding(padding)
    .into()
}

/// One setting: its name on a side, how to change it on the other.
pub fn row<'a>(
    app: &App,
    label: impl text::IntoFragment<'a>,
    detail: Option<&'a str>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    line_with(app, None, names(app, label, detail), control.into())
}

/// Same, with a picture before the name.
pub fn row_with_icon<'a>(
    app: &App,
    icon: Element<'a, Message>,
    label: impl text::IntoFragment<'a>,
    detail: Option<&'a str>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    line_with(
        app,
        Some(slot(icon)),
        names(app, label, detail),
        control.into(),
    )
}

/// Puts a picture in the middle of its column.
pub fn slot<'a>(picture: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(picture).center(SLOT).into()
}

/// Line without a picture, under one that has some: their names start at the same place.
pub fn under<'a>(app: &App, line: Element<'a, Message>) -> Element<'a, Message> {
    let shift = SLOT + 12.0;
    let padding = if app.language.is_right_to_left() {
        Padding::ZERO.right(shift)
    } else {
        Padding::ZERO.left(shift)
    };
    container(line).padding(padding).into()
}

pub fn names<'a>(
    app: &App,
    label: impl text::IntoFragment<'a>,
    detail: Option<&'a str>,
) -> Element<'a, Message> {
    names_with(app, label, detail)
}

fn names_with<'a>(
    app: &App,
    label: impl text::IntoFragment<'a>,
    detail: Option<impl text::IntoFragment<'a>>,
) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let mut names = column![
        text(label)
            .size(Typography::BODY)
            .color(p.text_primary)
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(1.0)
    .align_x(app.leading());
    if let Some(detail) = detail {
        names = names.push(text(detail).size(Typography::MICRO).color(p.text_secondary));
    }
    container(names)
        .width(Length::Fill)
        .align_x(app.leading())
        .into()
}

pub fn line_with<'a>(
    app: &App,
    icon: Option<Element<'a, Message>>,
    names: Element<'a, Message>,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    let children = icon.into_iter().chain([names, control]).collect();
    // As high as its text needs, but never less than the others.
    let line = app.line(children).spacing(12.0).padding([6.0, INNER]);
    app.line(vec![space().height(ROW).into(), line.into()])
        .into()
}

pub fn switch<'a>(
    app: &App,
    label: &'a str,
    detail: Option<&'a str>,
    is_on: bool,
    message: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    row(
        app,
        label,
        detail,
        toggler(&app.on_panel, is_on).on_toggle(message),
    )
}

/// Button that shows the current choice and opens the others.
pub fn select<'a>(app: &App, current: String, choice: Choice) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let arrow = svg(Icon::Forward.handle())
        .width(10.0)
        .height(10.0)
        .rotation(Radians(FRAC_PI_2))
        .opacity(p.text_secondary.a)
        .style(move |_: &Theme, _| svg::Style {
            color: Some(p.text_secondary),
        });
    let label = text(current)
        .size(Typography::CAPTION)
        .color(p.text_primary);
    GlassButton::new(
        &app.on_panel,
        app.line(vec![label.into(), arrow.into()]).spacing(8.0),
        ButtonVariant::Secondary,
    )
    .padding([6.0, 12.0])
    .on_press(Message::Choose(choice))
    .into()
}

pub fn small_button<'a>(
    app: &App,
    label: &'a str,
    variant: ButtonVariant,
    message: Option<Message>,
) -> Element<'a, Message> {
    GlassButton::new(
        &app.on_panel,
        text(label).size(Typography::CAPTION),
        variant,
    )
    .padding([6.0, 14.0])
    .on_press_maybe(message)
    .into()
}

/// Line that leads to a page, with a picture of any kind.
pub fn line_to<'a>(
    app: &App,
    picture: impl Into<Option<Element<'a, Message>>>,
    label: String,
    detail: Option<String>,
    message: Message,
) -> Element<'a, Message> {
    line_with_control(app, picture.into(), label, detail, None, message)
}

/// Same, with something to set on the way.
pub fn line_with_control<'a>(
    app: &App,
    picture: Option<Element<'a, Message>>,
    label: String,
    detail: Option<String>,
    control: Option<Element<'a, Message>>,
    message: Message,
) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let arrow = if app.language.is_right_to_left() {
        Icon::Back
    } else {
        Icon::Forward
    };
    let end = control
        .into_iter()
        .chain([glyph(arrow, 11.0, p.text_muted)]);
    let line = line_with(
        app,
        picture.map(slot),
        names_with(app, label, detail),
        app.line(end.collect()).spacing(14.0).into(),
    );
    pressed(app, line, message)
}

/// Line that lights up to the edges of its card, and shares its corners.
pub fn pressed<'a>(
    app: &App,
    line: Element<'a, Message>,
    message: Message,
) -> Element<'a, Message> {
    let p = app.tokens.palette;
    // Its glass keeps a pixel for its shadow.
    let radius = (app.tokens.radius.card - CARD - 1.0).max(0.0);
    button(line)
        .width(Length::Fill)
        .padding(0.0)
        .on_press(message)
        .style(move |_: &Theme, status| flat(hover_fill(p.surface_hover, status, true), radius))
        .into()
}

/// Lines that open under another one, told apart by `key` on this page.
pub fn fold<'a>(
    app: &App,
    key: u64,
    picture: Element<'a, Message>,
    label: String,
    detail: Option<String>,
    lines: Vec<Element<'a, Message>>,
) -> Vec<Element<'a, Message>> {
    let is_open = app.unfolded.contains(&key);
    let head = line_with(
        app,
        Some(slot(picture)),
        names_with(app, label, detail),
        chevron(app, is_open),
    );
    let mut all = vec![pressed(app, head, Message::Unfold(key))];
    if is_open {
        all.extend(lines.into_iter().map(|line| under(app, line)));
    }
    all
}

/// Arrow of a line that opens on the spot.
pub fn chevron<'a>(app: &App, is_open: bool) -> Element<'a, Message> {
    let color = app.tokens.palette.text_muted;
    let turn = if is_open { -FRAC_PI_2 } else { FRAC_PI_2 };
    svg(Icon::Forward.handle())
        .width(11.0)
        .height(11.0)
        .rotation(Radians(turn))
        .opacity(color.a)
        .style(move |_: &Theme, _| svg::Style { color: Some(color) })
        .into()
}

/// Picture of a line, among the icons of Windows.
pub fn picture<'a>(app: &App, letter: char, is_from_settings: bool) -> Element<'a, Message> {
    let icon = Glyph {
        letter,
        is_from_settings,
    };
    windows_glyph(icon, 18.0, app.tokens.palette.text_primary)
}

/// Value that cannot be changed.
pub fn value<'a>(app: &App, content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(content)
        .size(Typography::CAPTION)
        .color(app.tokens.palette.text_secondary)
        .into()
}

// ---- In front of the page ----

fn notice_view<'a>(app: &'a App, notice: &'a str) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let panel = glass_elevated(
        &app.reading_glass,
        app.line(vec![
            glyph(Icon::Alert, 15.0, p.warning),
            text(notice)
                .size(Typography::BODY)
                .color(p.text_primary)
                .into(),
        ])
        .spacing(10.0),
    )
    .padding([11.0, 16.0]);
    container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(20.0)
        .into()
}

fn overlay_view<'a>(
    app: &'a App,
    overlay: &'a Overlay,
    layers: Stack<'a, Message>,
) -> Stack<'a, Message> {
    let openness = overlay.open.value.clamp(0.0, 1.0);
    let radius = app.window_radius();
    let shade = match overlay.kind {
        OverlayKind::List { .. } => 0.0,
        _ => 0.32,
    };
    let shade = container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| surface(Color::from_rgba(0.0, 0.0, 0.0, shade * openness), radius));
    // While it closes, the page is already usable.
    let layers = if overlay.open.target == 0.0 {
        layers.push(shade)
    } else {
        layers.push(opaque(mouse_area(shade).on_press(Message::CloseOverlay)))
    };
    layers.push(match &overlay.kind {
        OverlayKind::List {
            at,
            options,
            selected,
        } => list(app, *at, options, *selected, openness),
        OverlayKind::Trial { end, .. } => trial(app, *end, openness),
        OverlayKind::Password { network, password } => {
            password_panel(app, &network.name, password, openness)
        }
        OverlayKind::Undo => undo_panel(app, openness),
        OverlayKind::Confirm {
            title,
            button,
            handle,
        } => dialog(
            app,
            Size::new(400.0, 138.0),
            title,
            space().into(),
            vec![
                small_button(
                    app,
                    app.strings().files.cancel,
                    ButtonVariant::Secondary,
                    Some(Message::CloseOverlay),
                ),
                small_button(
                    app,
                    button,
                    ButtonVariant::Destructive,
                    Some(Message::Press(*handle)),
                ),
            ],
            openness,
        ),
    })
}

fn list<'a>(
    app: &'a App,
    at: iced::Point,
    options: &'a [(String, Message)],
    selected: Option<usize>,
    openness: f32,
) -> Element<'a, Message> {
    const WIDTH: f32 = 290.0;
    const OPTION: f32 = 30.0;
    const PADDING: f32 = 6.0;
    const TALLEST: f32 = 340.0;
    /// Between the list and the edges of the window.
    const AWAY: f32 = 10.0;
    let t = &app.tokens;
    let p = t.palette;
    let radius = t.radius.sm();
    let lines = options.iter().enumerate().map(|(index, (label, message))| {
        let check = if selected == Some(index) {
            glyph(Icon::Check, 13.0, p.accent_top)
        } else {
            space().width(13.0).into()
        };
        let label = text(fit(label, Typography::BODY, WIDTH - 60.0))
            .size(Typography::BODY)
            .color(p.text_primary)
            .wrapping(text::Wrapping::None);
        let line = app
            .line(vec![
                check,
                container(label)
                    .width(Length::Fill)
                    .align_x(app.leading())
                    .clip(true)
                    .into(),
            ])
            .spacing(8.0);
        button(container(line).center_y(Length::Fill))
            .width(Length::Fill)
            .height(OPTION)
            .padding([0.0, 8.0])
            .on_press(message.clone())
            .style(move |_: &Theme, status| flat(hover_fill(p.surface_hover, status, true), radius))
            .into()
    });
    #[allow(clippy::cast_precision_loss)] // A few dozen options.
    let full = options.len() as f32 * OPTION + PADDING * 2.0;
    let height = full.min(TALLEST).min(app.size.height - AWAY * 2.0);
    let lines = scrollable(iced::widget::Column::with_children(lines))
        .direction(thin_scrollbar())
        .style(|_, status| scrollable_style(t, status));
    let panel = glass_elevated(&app.reading_glass, lines)
        .padding(PADDING)
        .radius(t.radius.menu())
        .width(WIDTH)
        .height(height)
        .reveal(openness, 0.9);
    // Under the button, on the side where there is room.
    let x = (at.x - WIDTH * 0.75).clamp(AWAY, (app.size.width - WIDTH - AWAY).max(AWAY));
    let y = (at.y + 14.0).clamp(AWAY, (app.size.height - height - AWAY).max(AWAY));
    pin(opaque(panel)).x(x).y(y).into()
}

/// Panel in the middle of the window, with its buttons at the bottom.
fn dialog<'a>(
    app: &'a App,
    size: Size,
    title: &'a str,
    body: Element<'a, Message>,
    buttons: Vec<Element<'a, Message>>,
    openness: f32,
) -> Element<'a, Message> {
    let buttons = std::iter::once(space::horizontal().into())
        .chain(buttons)
        .collect();
    let panel = glass_elevated(
        &app.reading_glass,
        column![
            text(title)
                .size(16.0)
                .font(Typography::FONT_STRONG)
                .color(app.tokens.palette.text_primary),
            body,
            space().height(Length::Fill),
            app.line(buttons).spacing(8.0),
        ]
        .spacing(8.0)
        .align_x(app.leading()),
    )
    .padding([22.0, 24.0])
    .width(size.width)
    .height(size.height)
    .reveal(openness, 0.5);
    pin(opaque(panel))
        .x((app.size.width - size.width) * 0.5)
        .y((app.size.height - size.height) * 0.42)
        .into()
}

fn sentence<'a>(app: &App, content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(content)
        .size(Typography::BODY)
        .color(app.tokens.palette.text_secondary)
        .into()
}

fn trial(app: &App, end: Instant, openness: f32) -> Element<'_, Message> {
    let own = app.text();
    let left = end.saturating_duration_since(Instant::now());
    let seconds = left.as_secs_f32().ceil().to_string();
    dialog(
        app,
        Size::new(380.0, 158.0),
        own.keep_mode.title,
        sentence(app, own.keep_mode.detail.replace("{}", &seconds)),
        vec![
            small_button(
                app,
                own.go_back,
                ButtonVariant::Secondary,
                Some(Message::CloseOverlay),
            ),
            small_button(app, own.keep, ButtonVariant::Primary, Some(Message::Keep)),
        ],
        openness,
    )
}

fn password_panel<'a>(
    app: &'a App,
    network: &'a str,
    password: &str,
    openness: f32,
) -> Element<'a, Message> {
    let files = &app.strings().files;
    let field = text_input(&app.on_panel, files.password, password)
        .id(PASSWORD_ID)
        .secret()
        .on_input(Message::Password)
        .width(Length::Fill);
    dialog(
        app,
        Size::new(410.0, 178.0),
        network,
        field.into(),
        vec![
            small_button(
                app,
                files.cancel,
                ButtonVariant::Secondary,
                Some(Message::CloseOverlay),
            ),
            small_button(
                app,
                app.text().connect,
                ButtonVariant::Primary,
                is_password(password).then_some(Message::Join),
            ),
        ],
        openness,
    )
}

fn undo_panel(app: &App, openness: f32) -> Element<'_, Message> {
    /// More lines would hide the question.
    const SHOWN: usize = 6;
    let own = app.text();
    let p = app.tokens.palette;
    let changes = app
        .service
        .as_ref()
        .map_or(&[][..], |service| &service.to_undo[..]);
    let mut body = column![sentence(app, own.undo_confirm.detail)]
        .spacing(4.0)
        .align_x(app.leading());
    for change in changes.iter().take(SHOWN) {
        body = body.push(
            text(change)
                .size(Typography::MICRO)
                .color(p.text_muted)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    if changes.len() > SHOWN {
        let more = own
            .more_changes
            .replace("{}", &(changes.len() - SHOWN).to_string());
        body = body.push(text(more).size(Typography::MICRO).color(p.text_muted));
    }
    dialog(
        app,
        Size::new(470.0, 330.0),
        own.undo_confirm.title,
        body.into(),
        vec![
            small_button(
                app,
                app.strings().files.cancel,
                ButtonVariant::Secondary,
                Some(Message::CloseOverlay),
            ),
            small_button(
                app,
                app.strings().files.restore,
                ButtonVariant::Destructive,
                Some(Message::Undo),
            ),
        ],
        openness,
    )
}

// ---- Small pieces ----

/// Icon of Windows, that tells its pages apart as its own settings do.
pub fn windows_glyph<'a>(icon: Glyph, size: f32, color: Color) -> Element<'a, Message> {
    if icon.is_from_settings {
        rexplorer_ui::font_glyph("Settings Fluent Icons", icon.letter, size, color)
    } else {
        rexplorer_ui::system_glyph(icon.letter, size, color)
    }
}

pub fn glyph<'a>(icon: Icon, size: f32, color: Color) -> Element<'a, Message> {
    svg(icon.handle())
        .width(size)
        .height(size)
        // SVG tinting drops alpha, so it goes through the opacity instead.
        .opacity(color.a)
        .style(move |_: &Theme, _| svg::Style { color: Some(color) })
        .into()
}

pub fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .scroller_width(6.0)
            .margin(2.0),
    )
}

pub fn hover_fill(fill: Color, status: button::Status, allowed: bool) -> Color {
    if allowed && matches!(status, button::Status::Hovered | button::Status::Pressed) {
        fill
    } else {
        Color::TRANSPARENT
    }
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
