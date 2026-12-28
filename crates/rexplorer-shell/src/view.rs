//! Drawing of each panel.

use iced::widget::{
    Column, Row, column, container, image, mouse_area, pin, scrollable, space, stack, svg, text,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Point, Rectangle, Size, Theme,
    Vector, border, window,
};
use rexplorer_core::desktop::apps::SettingsPage;
use rexplorer_core::desktop::notices::Notice;
use rexplorer_core::desktop::status::Volume;
use rexplorer_core::desktop::tray::TrayClick;
use rexplorer_ui::{
    ButtonVariant, DesignTokens, GlassButton, Icon, SceneLayer, Shape, Typography, button,
    context_menu, glass_elevated, inline_input, logo_svg_handle, scene, scrollable_style,
    search_input, shift, slider,
};

use crate::Component;
use crate::app::{Message, Panel, Shell};
use crate::catalog::IconSource;
use crate::launchpad::{self, Dot, Drawn, FolderScene, Shown};

/// Margin of the windows around their glass, where its shadow fades.
pub const EDGE: f32 = 5.0;

/// Room above the dock for the icons that grow and bounce.
pub const DOCK_TOP: f32 = 20.0;
pub const DOCK_HEIGHT: f32 = 68.0;
/// Space between the dock and the edge of the screen.
pub const DOCK_MARGIN: f32 = 8.0;
/// Height of the window of the dock.
pub const DOCK_STRIP: f32 = DOCK_TOP + DOCK_HEIGHT + DOCK_MARGIN;
/// Room for the longest label of a dock icon.
pub const HINT_WIDTH: f32 = 340.0;
pub const HINT_HEIGHT: f32 = 36.0;
/// Largest height the search and the control center can reach.
pub const POPUP_MAX_HEIGHT: f32 = 400.0;
/// Left edge of the name of the active application in the top bar.
pub const BAR_NAME_X: f32 = 48.0;
const BAR_BLEED: f32 = 48.0;
const DOCK_RADIUS: f32 = 22.0;
const POPUP_RADIUS: f32 = 22.0;

pub const MAX_RESULTS: usize = 7;
const RESULT_HEIGHT: f32 = 44.0;
const SEARCH_PADDING: f32 = 12.0 + EDGE;
const SEARCH_FIELD: f32 = 36.0;

/// Field for the name of the open folder of applications.
pub const FOLDER_INPUT_ID: &str = "rexplorer-folder-name";

const TILE_WIDTH: f32 = 112.0;
const SWITCHER_PADDING: f32 = 14.0 + EDGE;

const CONTROL_PADDING: f32 = 14.0 + EDGE;
const CONTROL_GAP: f32 = 10.0;
const TILE_HEIGHT: f32 = 54.0;
const LEVEL_HEIGHT: f32 = 34.0;
const ACTIONS_HEIGHT: f32 = 36.0;

const NOTICE_WIDTH: f32 = 348.0;
const NOTICE_HEIGHT: f32 = 66.0;
const NOTICE_PADDING: f32 = 8.0 + EDGE;
const NOTICE_HEADER: f32 = 36.0;
/// Notifications shown at once; the wheel brings the others.
const NOTICE_ROWS: usize = 5;

#[allow(clippy::cast_precision_loss)] // Counts of icons and rows.
const fn count(value: usize) -> f32 {
    value as f32
}

pub fn search_size(shell: &Shell) -> Size {
    let rows = if shell.query.trim().is_empty() {
        0.0
    } else {
        // "No results" takes one row.
        count(shell.results.len().max(1)) * RESULT_HEIGHT + 8.0
    };
    Size::new(600.0, 2.0 * SEARCH_PADDING + SEARCH_FIELD + rows)
}

pub fn switcher_size(windows: usize) -> Size {
    Size::new(
        count(windows) * TILE_WIDTH + 2.0 * SWITCHER_PADDING,
        118.0 + 2.0 * SWITCHER_PADDING,
    )
}

/// Windows the switcher can show on a screen this wide.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn switcher_capacity(screen_width: f32) -> usize {
    (((screen_width - 80.0) / TILE_WIDTH) as usize).max(1)
}

pub fn control_size(shell: &Shell) -> Size {
    let levels =
        usize::from(shell.status.volume.is_some()) + usize::from(shell.brightness.is_some());
    let tiles = 1 + usize::from(shell.status.battery.is_some());
    Size::new(
        328.0,
        2.0 * CONTROL_PADDING
            + count(tiles) * (TILE_HEIGHT + CONTROL_GAP)
            + count(levels) * (LEVEL_HEIGHT + CONTROL_GAP)
            + ACTIONS_HEIGHT,
    )
}

pub fn notices_size(shell: &Shell) -> Size {
    let rows = shell.notices.len().clamp(1, NOTICE_ROWS);
    Size::new(
        NOTICE_WIDTH,
        2.0 * NOTICE_PADDING + NOTICE_HEADER + count(rows) * NOTICE_HEIGHT,
    )
}

pub fn toast_size(shell: &Shell) -> Size {
    Size::new(
        NOTICE_WIDTH,
        2.0 * NOTICE_PADDING + count(shell.toasts.len().max(1)) * NOTICE_HEIGHT,
    )
}

pub fn panel(shell: &Shell, id: window::Id) -> Element<'_, Message> {
    let Some(panel) = shell.panel_of(id) else {
        return space().into();
    };
    let tokens = shell.glass(panel);
    let filled = |content| {
        glass_elevated(tokens, content)
            .padding(0.0)
            .width(Length::Fill)
            .height(Length::Fill)
    };
    let reveal = shell.reveal(panel);
    match panel {
        Panel::Bar => filled(bar(shell))
            .radius(0.0)
            .inset(0.5)
            // One with the edges of the screen: only the bottom one is a real edge.
            .bleed(Padding::from(BAR_BLEED).bottom(0.0))
            .into(),
        Panel::Dock => dock(shell),
        Panel::Hint => container(
            glass_elevated(
                tokens,
                container(text(short(shell.hint(), 44)).size(Typography::CAPTION))
                    .center_y(Length::Fill),
            )
            .padding(Padding::from([0.0, 17.0]))
            .height(Length::Fill)
            .radius(13.0),
        )
        .center_x(Length::Fill)
        .into(),
        // The menu has its own glass.
        Panel::Menu if shell.is_open(Panel::Menu) || reveal > 0.0 => {
            context_menu(tokens, &shell.menu_items, Message::MenuAction)
                .open_generation(shell.menu_generation)
                .openness(reveal)
                .into()
        }
        Panel::Control if reveal > 0.0 => filled(control(shell))
            .radius(POPUP_RADIUS)
            .reveal(reveal, 0.0)
            .into(),
        Panel::Notices if reveal > 0.0 => filled(notices(shell))
            .radius(POPUP_RADIUS)
            .reveal(reveal, 0.0)
            .into(),
        Panel::Toast if reveal > 0.0 => mouse_area(
            filled(toasts(shell))
                .radius(POPUP_RADIUS)
                .reveal(reveal, 0.0),
        )
        .on_enter(Message::HoldToasts(true))
        .on_exit(Message::HoldToasts(false))
        .into(),
        Panel::Search if shell.is_open(Panel::Search) || reveal > 0.0 => filled(search(shell))
            .radius(POPUP_RADIUS)
            .reveal(reveal, 0.0)
            .into(),
        Panel::Apps if shell.is_open(Panel::Apps) || reveal > 0.0 => all_apps(shell, reveal),
        Panel::Switcher if reveal > 0.0 => filled(switcher(shell))
            .radius(POPUP_RADIUS)
            .reveal(reveal, 0.5)
            .into(),
        _ => space().into(),
    }
}

/// Row that follows the reading direction.
fn line<'a>(shell: &Shell, mut children: Vec<Element<'a, Message>>) -> Row<'a, Message> {
    if shell.language.is_right_to_left() {
        children.reverse();
    }
    Row::with_children(children).align_y(Alignment::Center)
}

fn glyph<'a>(icon: Icon, size: f32, color: Color) -> Element<'a, Message> {
    svg(icon.handle())
        .width(size)
        .height(size)
        // SVG tinting drops alpha, so it goes through the opacity instead.
        .opacity(color.a)
        .style(move |_: &Theme, _| svg::Style { color: Some(color) })
        .into()
}

fn picture<'a>(shell: &Shell, source: &IconSource, size: f32) -> Element<'a, Message> {
    shell.icon(source).map_or_else(
        || space().width(size).height(size).into(),
        |handle| image(handle.clone()).width(size).height(size).into(),
    )
}

/// One line of text cut with an ellipsis after `max` characters.
fn short(content: &str, max: usize) -> String {
    if content.chars().count() <= max {
        return content.to_owned();
    }
    let kept: String = content.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

fn bar(shell: &Shell) -> Element<'_, Message> {
    let tokens = &shell.tokens;
    let p = tokens.palette;
    let ghost = |content: Element<'static, Message>, message| -> Element<'_, Message> {
        button(tokens, content, ButtonVariant::Ghost)
            .padding(Padding::from([3.0, 8.0]))
            .on_press(message)
            .into()
    };

    let active = shell
        .snapshot
        .windows
        .iter()
        .find(|window| Some(window.handle) == shell.snapshot.active);
    let (name, title) = active.map_or_else(
        || (shell.text().desktop.to_owned(), None),
        |window| {
            let (name, _) = shell.catalog.describe(window);
            let title = (window.title != name).then(|| short(&window.title, 70));
            (name, title)
        },
    );
    let has_window = active.is_some();
    let name = text(short(&name, 40))
        .size(Typography::BODY)
        .font(Typography::FONT_STRONG)
        .into();
    let mut label = vec![name];
    if let Some(title) = title {
        label.push(
            text(title)
                .size(Typography::BODY)
                .color(p.text_secondary)
                .into(),
        );
    }
    let label = line(shell, label).spacing(10.0).into();
    let mut children = vec![ghost(
        svg(logo_svg_handle()).width(16.0).height(16.0).into(),
        Message::ToggleSystemMenu,
    )];
    // Both buttons of the mouse open the menu of the window.
    children.push(if has_window {
        mouse_area(ghost(label, Message::ToggleWindowMenu))
            .on_right_press(Message::ToggleWindowMenu)
            .into()
    } else {
        container(label).padding(Padding::from([3.0, 8.0])).into()
    });
    children.push(space::horizontal().into());
    let icons = shell.tray.iter().map(|(icon, picture)| {
        let key = icon.key;
        let picture = container(image(picture.clone()).width(16.0).height(16.0));
        mouse_area(picture.padding(Padding::from([6.0, 4.0])))
            .on_press(Message::Tray(key, TrayClick::Left))
            .on_double_click(Message::Tray(key, TrayClick::Double))
            .on_right_press(Message::Tray(key, TrayClick::Right))
            .into()
    });
    children.push(line(shell, icons.collect()).into());
    if shell.has(Component::Search) {
        children.push(ghost(
            glyph(Icon::Search, 14.0, p.text_primary),
            Message::ToggleSearch,
        ));
    }
    if shell.has(Component::Control) {
        children.push(ghost(status_icons(shell), Message::ToggleControl));
    }
    if shell.has(Component::Notices) {
        let bell = if shell.settings.do_not_disturb {
            Icon::BellOff
        } else {
            Icon::Bell
        };
        // Quiet until there is something to read.
        let ink = if shell.notices.is_empty() {
            p.text_muted
        } else {
            p.text_primary
        };
        children.push(ghost(glyph(bell, 14.0, ink), Message::ToggleNotices));
    }
    children.push(
        text(shell.clock.date.as_str())
            .size(Typography::BODY)
            .color(p.text_secondary)
            .into(),
    );
    children.push(
        text(shell.clock.time.as_str())
            .size(Typography::BODY)
            .font(Typography::FONT_STRONG)
            .into(),
    );
    container(line(shell, children).spacing(10.0))
        .center_y(Length::Fill)
        .padding(Padding::from([0.0, 12.0]))
        .into()
}

fn status_icons(shell: &Shell) -> Element<'static, Message> {
    let ink = shell.tokens.palette.text_primary;
    let mut children = vec![glyph(network_icon(shell), 14.0, ink)];
    if let Some(volume) = shell.status.volume {
        children.push(glyph(volume_icon(volume), 14.0, ink));
    }
    if let Some(battery) = shell.status.battery {
        children.push(glyph(Icon::Battery, 16.0, ink));
        children.push(
            text(format!("{} %", battery.percent))
                .size(Typography::CAPTION)
                .into(),
        );
    }
    line(shell, children).spacing(9.0).into()
}

const fn network_icon(shell: &Shell) -> Icon {
    if shell.status.network.online {
        Icon::Network
    } else {
        Icon::Offline
    }
}

fn volume_icon(volume: Volume) -> Icon {
    if volume.muted || volume.level <= 0.0 {
        Icon::Muted
    } else {
        Icon::Volume
    }
}

fn dock(shell: &Shell) -> Element<'_, Message> {
    let p = shell.tokens.palette;
    let layout = shell.dock_layout();
    let middle = shell.dock_width / 2.0;
    let bottom = DOCK_TOP + DOCK_HEIGHT;
    let glass = glass_elevated(shell.glass(Panel::Dock), space())
        .radius(DOCK_RADIUS)
        .width(layout.right - layout.left + 2.0 * EDGE)
        .height(DOCK_HEIGHT + 2.0 * EDGE);
    let top = bottom - DOCK_HEIGHT;
    let mut layers = stack![pin(glass).x(middle + layout.left - EDGE).y(top - EDGE)]
        .width(Length::Fill)
        .height(Length::Fill);

    // The icon being moved goes over the others.
    let held = shell.held_icon();
    let entries = || shell.dock.iter().zip(&layout.places);
    let above = entries().filter(|(entry, _)| Some(&entry.icon) == held);
    let entries = entries().filter(|(entry, _)| Some(&entry.icon) != held);
    for (entry, place) in entries.chain(above) {
        let center = middle + place.center;
        layers = layers.push(
            pin(picture(shell, &entry.icon, place.size))
                .x(center - place.size / 2.0)
                .y(bottom - 13.0 - place.size - place.rise),
        );
        if place.mark > 0.05 {
            let (dot, active) = (4.0 * place.mark.min(1.0), (place.mark - 1.0).max(0.0));
            // The active application gets a longer, brighter mark.
            let width = dot + 9.0 * active;
            let color = Color {
                a: p.text_muted.a + (p.text_primary.a - p.text_muted.a) * active.min(1.0),
                ..p.text_primary
            };
            let mark =
                container(space().width(width).height(dot)).style(move |_| container::Style {
                    background: Some(Background::Color(color)),
                    border: Border {
                        radius: (dot / 2.0).into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                });
            layers = layers.push(
                pin(mark)
                    .x(center - width / 2.0)
                    .y(bottom - 7.0 - dot / 2.0),
            );
        }
    }
    let down = shell.dock_away() * (DOCK_HEIGHT + DOCK_MARGIN + EDGE);
    mouse_area(shift(layers, Vector::new(0.0, down)))
        .on_enter(Message::DockEnter)
        .on_exit(Message::DockLeave)
        .on_press(Message::DockPress)
        .on_right_press(Message::DockMenu)
        .into()
}

fn search(shell: &Shell) -> Element<'_, Message> {
    let tokens = &shell.tokens;
    let p = tokens.palette;
    let field = container(search_input(
        tokens,
        shell.text().search,
        &shell.query,
        Message::Query,
    ))
    .height(SEARCH_FIELD);
    let mut content = column![field];
    if shell.query.trim().is_empty() {
        return content.padding(SEARCH_PADDING).into();
    }
    content = content.push(space().height(8.0));
    if shell.results.is_empty() {
        content = content.push(
            container(
                text(shell.text().no_results)
                    .size(Typography::BODY)
                    .color(p.text_muted),
            )
            .center_x(Length::Fill)
            .center_y(RESULT_HEIGHT),
        );
    }
    let results = shell.results.iter().enumerate().map(|(index, app)| {
        let icon = picture(shell, &IconSource::App(app.id.clone()), 28.0);
        let name = text(short(&app.name, 60)).size(Typography::HEADING);
        let children = vec![icon, name.into(), space::horizontal().into()];
        let selected = index == shell.selected;
        mouse_area(
            container(line(shell, children).spacing(12.0))
                .center_y(RESULT_HEIGHT)
                .padding(Padding::from([0.0, 10.0]))
                .style(move |_| highlight(tokens, selected)),
        )
        .on_press(Message::LaunchResult(index))
        .into()
    });
    content
        .push(Column::with_children(results))
        .padding(SEARCH_PADDING)
        .into()
}

/// Every application, on the whole screen.
fn all_apps(shell: &Shell, reveal: f32) -> Element<'_, Message> {
    let tokens = &shell.tokens;
    let launchpad = &shell.launchpad;
    let reveal = reveal.clamp(0.0, 1.0);
    let shade = if tokens.is_dark() {
        Color::from_rgba(0.0, 0.0, 0.0, 0.42 * reveal)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.38 * reveal)
    };
    let (items, dots) = launchpad.pages_scene(reveal);
    let mut pages = SceneLayer::default();
    pages.shapes.push(Shape::Plate {
        bounds: Rectangle::with_size(launchpad.size()),
        color: shade,
        border: Border::default(),
    });
    for item in &items {
        draw_app(shell, &mut pages.shapes, item);
    }
    draw_dots(tokens, &mut pages.shapes, &dots);
    if launchpad.is_empty() && launchpad.is_searching() {
        pages.shapes.push(Shape::Label {
            content: shell.text().no_results.to_owned(),
            center: launchpad.middle(),
            width: 400.0,
            size: Typography::TITLE,
            color: tokens.palette.text_secondary,
        });
    }
    let screen = scene(vec![background(shell, reveal), pages]);
    let area = mouse_area(screen)
        .on_press(Message::AppsPress)
        .on_release(Message::AppsRelease)
        .on_scroll(Message::AppsScroll);

    let field = container(search_input(
        tokens,
        shell.text().search,
        &shell.query,
        Message::Query,
    ))
    .width(280.0)
    .height(SEARCH_FIELD);
    let top = launchpad.search_center() - SEARCH_FIELD / 2.0;
    // Comes down from the edge of the screen.
    let above = (reveal - 1.0) * (top + SEARCH_FIELD + EDGE);
    let field = shift(
        container(field)
            .center_x(Length::Fill)
            .padding(Padding::ZERO.top(top)),
        Vector::new(0.0, above),
    );
    let mut layers = stack![area, field].width(Length::Fill).height(Length::Fill);
    if let Some(folder) = launchpad.folder_scene() {
        layers = layers.push(open_folder(shell, &folder));
    }
    // Over the dock, it is the dock that shows it.
    if let Some(dragged) = launchpad.dragged().filter(|_| shell.held_icon().is_none()) {
        let mut layer = SceneLayer::default();
        draw_app(shell, &mut layer.shapes, &dragged);
        layers = layers.push(scene(vec![layer]));
    }
    layers.into()
}

/// The screen behind, blurred. One still picture, cheap to draw in every frame.
fn background(shell: &Shell, reveal: f32) -> SceneLayer {
    let size = shell.launchpad.size();
    let bounds = Rectangle::with_size(size);
    let shape = shell.apps_background().map_or_else(
        || Shape::Plate {
            bounds,
            color: Color {
                a: reveal,
                ..shell.tokens.palette.window_solid
            },
            border: Border::default(),
        },
        |picture| Shape::Image {
            handle: picture.clone(),
            bounds,
            opacity: reveal,
            is_sharp: false,
        },
    );
    SceneLayer {
        clip: None,
        shapes: vec![shape],
    }
}

fn open_folder<'a>(shell: &'a Shell, folder: &FolderScene<'_>) -> Element<'a, Message> {
    let tokens = &shell.tokens;
    let panel = folder.panel;
    let radius = 14.0 + 20.0 * folder.reveal;
    let glass = glass_elevated(shell.glass(Panel::Apps), space())
        .radius(radius)
        .width(panel.width + 2.0 * EDGE)
        .height(panel.height + 2.0 * EDGE);
    let mut inside = SceneLayer {
        clip: Some(panel),
        shapes: Vec::new(),
    };
    for item in &folder.items {
        draw_app(shell, &mut inside.shapes, item);
    }
    draw_dots(tokens, &mut inside.shapes, &folder.dots);
    let ink = tokens.palette.text_primary;
    let mut above = SceneLayer::default();
    if !folder.is_named {
        above.shapes.push(Shape::Label {
            content: short(folder.name, 40),
            center: folder.title,
            width: 500.0,
            size: 22.0,
            color: Color {
                a: ink.a * folder.reveal,
                ..ink
            },
        });
    }
    let mut layers = stack![
        pin(glass).x(panel.x - EDGE).y(panel.y - EDGE),
        scene(vec![inside, above]),
    ]
    .width(Length::Fill)
    .height(Length::Fill);
    if folder.is_named {
        let input = inline_input(
            tokens,
            FOLDER_INPUT_ID,
            folder.name,
            Message::FolderName,
            Message::FolderNamed,
        )
        .size(18.0);
        let input = container(input).width(280.0);
        layers = layers.push(
            pin(input)
                .x(folder.title.x - 140.0)
                .y(folder.title.y - 16.0),
        );
    }
    layers.into()
}

fn draw_dots(tokens: &DesignTokens, shapes: &mut Vec<Shape>, dots: &[Dot]) {
    const SIDE: f32 = 8.0;
    let ink = tokens.palette.text_primary;
    shapes.extend(dots.iter().map(|dot| Shape::Plate {
        bounds: around(dot.center, SIDE),
        color: Color {
            a: dot.opacity * if dot.is_current { 0.95 } else { 0.32 },
            ..ink
        },
        border: border::rounded(SIDE / 2.0),
    }));
}

fn around(center: Point, side: f32) -> Rectangle {
    Rectangle::new(
        Point::new(center.x - side / 2.0, center.y - side / 2.0),
        Size::new(side, side),
    )
}

/// Icon or folder with its name.
fn draw_app(shell: &Shell, shapes: &mut Vec<Shape>, item: &Drawn<'_>) {
    let tokens = &shell.tokens;
    if item.opacity <= 0.01 {
        return;
    }
    let is_sharp = !shell.launchpad.is_moving();
    // Darker under a click, like on a Mac.
    let opacity = item.opacity * if item.is_pressed { 0.6 } else { 1.0 };
    let plate = |side: f32, strength: f32| Shape::Plate {
        bounds: around(item.center, side),
        color: Color::from_rgba(1.0, 1.0, 1.0, strength * opacity),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.24 * opacity),
            width: 1.0,
            radius: (side * 0.24).into(),
        },
    };
    if item.is_selected {
        shapes.push(plate(item.size * 1.2, 0.16));
    }
    let mut picture = |handle: Option<&image::Handle>, center, side| {
        if let Some(handle) = handle {
            shapes.push(Shape::Image {
                handle: handle.clone(),
                bounds: around(center, side),
                opacity,
                is_sharp,
            });
        }
    };
    let name = match item.shown {
        Shown::App(id) => {
            let side = item.size * if item.is_joined { 0.62 } else { 1.0 };
            let source = IconSource::App(id.to_owned());
            picture(shell.icon(&source), item.center, side);
            if item.is_joined {
                shapes.push(plate(item.size * 1.12, 0.22));
            }
            shell.catalog.name(id)
        }
        Shown::Folder { name, apps } => {
            // The tile grows to welcome one more.
            let size = item.size * if item.is_joined { 1.14 } else { 1.0 };
            for (index, id) in apps.iter().take(launchpad::PREVIEW).enumerate() {
                let center = item.center + launchpad::preview_offset(index, size);
                let small = shell
                    .preview(id)
                    .or_else(|| shell.icon(&IconSource::App(id.clone())));
                picture(small, center, launchpad::preview_size(size));
            }
            shapes.push(plate(size, 0.22));
            name
        }
    };
    if item.label_opacity > 0.01 {
        let ink = tokens.palette.text_primary;
        let mut label = |down, color: Color, strength: f32| {
            shapes.push(Shape::Label {
                content: short(name, item.label_length),
                center: item.center + Vector::new(0.0, item.size * 0.5 + 18.0 + down),
                width: item.size * 2.6,
                size: Typography::HEADING,
                color: Color {
                    a: color.a * strength * item.label_opacity,
                    ..color
                },
            });
        };
        // Stands out from a bright wallpaper.
        if tokens.is_dark() {
            label(1.0, Color::BLACK, 0.55);
        }
        label(0.0, ink, 1.0);
    }
}

/// Quiet fill behind the selected item of a list.
fn highlight(tokens: &DesignTokens, selected: bool) -> container::Style {
    container::Style {
        background: selected.then_some(Background::Color(tokens.palette.surface_pressed)),
        border: Border {
            radius: tokens.radius.control().into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

fn toasts(shell: &Shell) -> Element<'_, Message> {
    let rows = shell.toasts.iter().rev();
    Column::with_children(rows.map(|toast| notice_row(shell, toast)))
        .padding(NOTICE_PADDING)
        .into()
}

fn notices(shell: &Shell) -> Element<'_, Message> {
    let tokens = &shell.tokens;
    let words = shell.text();
    let small = |label| text(label).size(Typography::CAPTION);
    let quiet = shell.settings.do_not_disturb;
    let mut header = vec![
        text(words.notices)
            .size(Typography::BODY)
            .font(Typography::FONT_STRONG)
            .into(),
        space::horizontal().into(),
        button(
            tokens,
            small(words.do_not_disturb),
            if quiet {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Ghost
            },
        )
        .padding(Padding::from([4.0, 8.0]))
        .on_press(Message::ToggleQuiet)
        .into(),
    ];
    if !shell.notices.is_empty() {
        header.push(
            button(tokens, small(words.clear_all), ButtonVariant::Ghost)
                .padding(Padding::from([4.0, 8.0]))
                .on_press(Message::ClearNotices)
                .into(),
        );
    }
    let header = container(line(shell, header).spacing(4.0))
        .padding(Padding::from([0.0, 10.0]))
        .center_y(NOTICE_HEADER);
    let list: Element<'_, Message> = if shell.notices.is_empty() {
        container(
            text(words.no_notices)
                .size(Typography::BODY)
                .color(tokens.palette.text_muted),
        )
        .center(Length::Fill)
        .into()
    } else {
        let rows = shell.notices.iter();
        scrollable(Column::with_children(
            rows.map(|notice| notice_row(shell, notice)),
        ))
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(5.0)
                .scroller_width(5.0)
                .margin(1.0),
        ))
        .style(|_, status| scrollable_style(tokens, status))
        .into()
    };
    column![header, list].padding(NOTICE_PADDING).into()
}

fn notice_row<'a>(shell: &'a Shell, notice: &'a Notice) -> Element<'a, Message> {
    let p = shell.tokens.palette;
    let align = if shell.language.is_right_to_left() {
        Alignment::End
    } else {
        Alignment::Start
    };
    let one_line = |content: &str, max| short(&content.replace(['\r', '\n'], " "), max);
    let mut label = column![
        text(one_line(&notice.app_name, 34))
            .size(Typography::MICRO)
            .color(p.text_muted),
        text(one_line(&notice.title, 34))
            .size(Typography::BODY)
            .font(Typography::FONT_STRONG),
    ]
    .spacing(2.0)
    .align_x(align);
    if !notice.body.is_empty() {
        label = label.push(
            text(one_line(&notice.body, 44))
                .size(Typography::CAPTION)
                .color(p.text_secondary),
        );
    }
    let close = button(
        &shell.tokens,
        glyph(Icon::Close, 11.0, p.text_secondary),
        ButtonVariant::Ghost,
    )
    .padding(6.0)
    .on_press(Message::RemoveNotice(notice.id));
    let children = vec![
        picture(shell, &IconSource::App(notice.app_id.clone()), 32.0),
        container(label).width(Length::Fill).clip(true).into(),
        close.into(),
    ];
    mouse_area(
        container(line(shell, children).spacing(11.0))
            .padding(Padding::from([0.0, 10.0]))
            .center_y(NOTICE_HEIGHT),
    )
    .on_press(Message::OpenNotice(notice.id))
    .into()
}

fn switcher(shell: &Shell) -> Element<'_, Message> {
    let tokens = &shell.tokens;
    let tiles = shell
        .switcher
        .iter()
        .enumerate()
        .map(|(index, window)| {
            let selected = index == shell.selected;
            let (_, icon) = shell.catalog.describe(window);
            let label = text(short(&window.title, 15))
                .size(Typography::MICRO)
                .color(if selected {
                    tokens.palette.text_primary
                } else {
                    tokens.palette.text_secondary
                });
            mouse_area(
                container(
                    column![picture(shell, &icon, 60.0), label]
                        .spacing(10.0)
                        .align_x(Alignment::Center),
                )
                .center_x(TILE_WIDTH)
                .center_y(Length::Fill)
                .style(move |_| highlight(tokens, selected)),
            )
            .on_press(Message::SwitchTo(index))
            .into()
        })
        .collect();
    container(line(shell, tiles))
        .padding(SWITCHER_PADDING)
        .into()
}

fn control(shell: &Shell) -> Element<'_, Message> {
    let tokens = &shell.tokens;
    let text_of = shell.text();
    let status = &shell.status;

    let network = match (&status.network.name, status.network.online) {
        (Some(name), _) => name.as_str(),
        (None, true) => text_of.connected,
        (None, false) => text_of.offline,
    };
    let mut content = column![tile(
        shell,
        network_icon(shell),
        text_of.network,
        short(network, 30),
        SettingsPage::Network,
    )]
    .spacing(CONTROL_GAP);

    if let Some(battery) = status.battery {
        let mut detail = format!("{} %", battery.percent);
        if battery.charging {
            detail = format!("{detail} · {}", text_of.charging);
        }
        content = content.push(tile(
            shell,
            Icon::Battery,
            text_of.battery,
            detail,
            SettingsPage::Power,
        ));
    }
    if let Some(volume) = status.volume {
        let level = if volume.muted { 0.0 } else { volume.level };
        content = content.push(level_row(
            shell,
            volume_icon(volume),
            text_of.volume,
            Some(Message::ToggleMute),
            slider(tokens, 0.0..=1.0, level, Message::SetVolume).into(),
        ));
    }
    if let Some(level) = shell.brightness {
        content = content.push(level_row(
            shell,
            Icon::Brightness,
            text_of.brightness,
            None,
            slider(tokens, 0.0..=1.0, level, Message::SetBrightness).into(),
        ));
    }

    let quick = |icon, action: &str| -> Element<'_, Message> {
        let message = Message::MenuAction(rexplorer_core::context_menu::ActionId::Custom(
            action.to_owned(),
        ));
        wide_button(tokens, icon, message).into()
    };
    let actions = vec![
        quick(Icon::Sliders, "settings"),
        quick(Icon::Lock, "lock"),
        quick(Icon::Sleep, "sleep"),
        quick(Icon::Power, "power"),
    ];
    content
        .push(line(shell, actions).spacing(8.0))
        .padding(CONTROL_PADDING)
        .into()
}

fn wide_button<'a>(
    tokens: &DesignTokens,
    icon: Icon,
    message: Message,
) -> GlassButton<'a, Message> {
    let icon = glyph(icon, 16.0, tokens.palette.text_primary);
    button(
        tokens,
        container(icon).center(Length::Fill),
        ButtonVariant::Secondary,
    )
    .padding(0.0)
    .width(Length::Fill)
    .height(ACTIONS_HEIGHT)
    .on_press(message)
}

fn tile<'a>(
    shell: &Shell,
    icon: Icon,
    title: &'a str,
    detail: String,
    settings_page: SettingsPage,
) -> Element<'a, Message> {
    let tokens = &shell.tokens;
    let p = tokens.palette;
    let align = if shell.language.is_right_to_left() {
        Alignment::End
    } else {
        Alignment::Start
    };
    let label = column![
        text(title)
            .size(Typography::BODY)
            .font(Typography::FONT_STRONG),
        text(detail)
            .size(Typography::CAPTION)
            .color(p.text_secondary),
    ]
    .align_x(align);
    let children = vec![
        glyph(icon, 18.0, p.accent_top),
        label.into(),
        space::horizontal().into(),
    ];
    button(
        tokens,
        container(line(shell, children).spacing(12.0)).center_y(Length::Fill),
        ButtonVariant::Secondary,
    )
    .padding(Padding::from([0.0, 14.0]))
    .width(Length::Fill)
    .height(TILE_HEIGHT)
    .on_press(Message::OpenSettings(settings_page))
    .into()
}

fn level_row<'a>(
    shell: &Shell,
    icon: Icon,
    label: &'a str,
    on_icon: Option<Message>,
    slider: Element<'a, Message>,
) -> Element<'a, Message> {
    let p = shell.tokens.palette;
    let icon: Element<'a, Message> = glyph(icon, 16.0, p.text_primary);
    let icon = match on_icon {
        Some(message) => mouse_area(icon).on_press(message).into(),
        None => icon,
    };
    let children = vec![
        icon,
        container(text(label).size(Typography::BODY))
            .width(84.0)
            .into(),
        slider,
    ];
    container(line(shell, children).spacing(10.0))
        .center_y(LEVEL_HEIGHT)
        .padding(Padding::from([0.0, 6.0]))
        .into()
}
