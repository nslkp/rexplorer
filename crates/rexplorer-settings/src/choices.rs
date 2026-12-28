//! Choices that a drawing explains better than their names.

use iced::widget::{Column, Row, button, column, container, space, stack, text};
use iced::{Alignment, Border, Color, Element, Length, Theme};
use rexplorer_core::windows_settings::{Setting, Value};
use rexplorer_ui::tokens::with_alpha;
use rexplorer_ui::{GlassSurfaceSpec, Typography, glass_surface};

use crate::app::{App, Choice, Message, chosen};
use crate::rows::stacked;
use crate::view::{row, select};
use crate::words::known;

const WIDTH: f32 = 124.0;
const HEIGHT: f32 = 78.0;

/// Setting whose choices are drawn, or named when no drawing helps.
pub fn view<'a>(
    app: &'a App,
    name: Option<&'a str>,
    setting: &'a Setting,
    id: &str,
) -> Option<Element<'a, Message>> {
    let names = app.choices(setting);
    let now = chosen(setting);
    let draw: fn(&App, usize) -> Element<'static, Message> = match id {
        "SystemSettings_DesktopTaskbar_Lo" => taskbar,
        "SystemSettings_Start_ChooseLayout" => start,
        _ => {
            let now = now.and_then(|now| names.get(now)).copied()?;
            let choice = Choice::Windows(setting.handle);
            return Some(row(app, name?, None, select(app, now.to_owned(), choice)));
        }
    };
    let detail = (id == "SystemSettings_DesktopTaskbar_Lo")
        .then(|| app.words.get(known::TASKBAR_PLACE_DETAIL))
        .flatten();
    let can_change = setting.is_enabled && !setting.is_locked;
    let options = names.into_iter().enumerate().map(|(index, name)| {
        #[allow(clippy::cast_precision_loss)] // A few choices.
        let choose = Message::SetWindows(setting.handle, Value::Number(index as f64));
        let press = can_change.then_some(choose);
        option(app, draw(app, index), name, now == Some(index), press)
    });
    let options = app
        .line(options.collect())
        .spacing(12.0)
        .align_y(Alignment::Start);
    Some(stacked(app, name?, detail, options.wrap().into()))
}

/// Drawing on a pane of glass, with a ring around the current one.
fn option<'a>(
    app: &App,
    drawing: Element<'a, Message>,
    name: &'a str,
    is_chosen: bool,
    press: Option<Message>,
) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let radius = app.tokens.radius.control();
    let mut glass = GlassSurfaceSpec::droplet(&app.on_panel);
    glass.corner_radius = radius;
    glass.inset = 1.0;
    let pane = stack![
        container(glass_surface(glass)).width(WIDTH).height(HEIGHT),
        container(drawing).width(WIDTH).height(HEIGHT).padding(5.0),
    ];
    let ring = if is_chosen {
        p.accent_top
    } else {
        Color::TRANSPARENT
    };
    let pane = container(pane)
        .padding(3.0)
        .style(move |_: &Theme| container::Style {
            border: Border {
                color: ring,
                width: 2.0,
                radius: (radius + 3.0).into(),
            },
            ..container::Style::default()
        });
    let ink = if is_chosen {
        p.text_primary
    } else {
        p.text_secondary
    };
    let name = text(name).size(Typography::CAPTION).color(ink).center();
    button(
        column![pane, container(name).center_x(WIDTH + 6.0)]
            .spacing(5.0)
            .align_x(Alignment::Center),
    )
    .padding(0.0)
    .on_press_maybe(press)
    .style(|_: &Theme, _| button::Style::default())
    .into()
}

/// Plain shape of a drawing.
fn shape(
    width: impl Into<Length>,
    height: impl Into<Length>,
    color: Color,
    round: f32,
) -> Element<'static, Message> {
    container(space())
        .width(width)
        .height(height)
        .style(move |_: &Theme| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: round.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// Screen with its taskbar at the bottom, the top, the left or the right.
fn taskbar(app: &App, place: usize) -> Element<'static, Message> {
    const BAR: f32 = 13.0;
    let p = app.tokens.palette;
    let dots = (0..5).map(|_| shape(5.0, 5.0, p.text_primary, 2.0));
    let is_flat = place < 2;
    let dots: Element<'static, Message> = if is_flat {
        Row::with_children(dots).spacing(4.0).into()
    } else {
        Column::with_children(dots).spacing(4.0).into()
    };
    let (width, height) = if is_flat {
        (Length::Fill, Length::Fixed(BAR))
    } else {
        (Length::Fixed(BAR), Length::Fill)
    };
    let color = with_alpha(p.text_primary, 0.18);
    let bar = stack![
        shape(width, height, color, 5.0),
        container(dots).center_x(width).center_y(height)
    ];
    let (x, y) = match place {
        1 => (Alignment::Center, Alignment::Start),
        2 => (Alignment::Start, Alignment::Center),
        3 => (Alignment::End, Alignment::Center),
        _ => (Alignment::Center, Alignment::End),
    };
    container(bar)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(x)
        .align_y(y)
        .into()
}

/// Start menu: its pinned applications, then its recommendations.
fn start(app: &App, layout: usize) -> Element<'static, Message> {
    let p = app.tokens.palette;
    let (pinned, recommended) = [(2, 2), (3, 1), (1, 3)][layout.min(2)];
    let pin = with_alpha(p.accent_top, 0.95);
    let line = with_alpha(p.text_primary, 0.34);
    let pins = (0..pinned).map(|_| {
        let pins = (0..6).map(|_| shape(8.0, 8.0, pin, 2.5));
        Row::with_children(pins).spacing(6.0).into()
    });
    let lines = (0..recommended).map(|_| {
        let half = || shape(36.0, 6.0, line, 3.0);
        Row::with_children([half(), half()]).spacing(6.0).into()
    });
    container(
        column![
            Column::with_children(pins).spacing(5.0),
            Column::with_children(lines).spacing(5.0),
        ]
        .spacing(8.0),
    )
    .center(Length::Fill)
    .into()
}
