//! Close / minimize / zoom buttons for undecorated Rexplorer windows.

use iced::widget::{Row, button, column, container, mouse_area, row, space, svg};
use iced::window::Direction;
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Theme, mouse};

use crate::icons::Icon;
use crate::tokens::{DesignTokens, Palette, RadiusTokens, mix};

const DIAMETER: f32 = 14.0;
/// Thickness of the edges that resize the window.
const RESIZE_GRIP: f32 = 6.0;
/// Its corners reach further in, because the window is rounded.
const CORNER_GRIP: f32 = 16.0;

/// Leading window controls, ordered close, minimize, zoom.
///
/// Without `on_zoom` (fixed-size windows) the zoom button is shown greyed out.
#[must_use]
pub fn window_controls<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    on_close: Message,
    on_minimize: Message,
    on_zoom: Option<Message>,
) -> Row<'a, Message> {
    // Same hues in both themes: the dark palette's semantic colors are the vivid ones.
    let p = Palette::dark();
    let ring = tokens.palette.border_subtle;
    let inactive = tokens.palette.surface_pressed;
    let control = |icon: Icon, color: Color, message: Option<Message>| {
        button(
            container(
                svg(icon.handle())
                    .width(8.0)
                    .height(8.0)
                    .opacity(0.65_f32)
                    .style(|_: &Theme, _| svg::Style {
                        color: Some(Color::from_rgb(0.12, 0.12, 0.12)),
                    }),
            )
            .center(DIAMETER),
        )
        .padding(Padding::ZERO)
        .on_press_maybe(message)
        .style(move |_: &Theme, status| {
            let fill = match status {
                button::Status::Hovered => mix(color, Color::WHITE, 0.25),
                button::Status::Pressed => mix(color, Color::BLACK, 0.20),
                button::Status::Disabled => inactive,
                button::Status::Active => color,
            };
            button::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: ring,
                    width: 1.0,
                    radius: RadiusTokens::pill().into(),
                },
                ..button::Style::default()
            }
        })
    };

    row![
        control(Icon::Close, p.danger, Some(on_close)),
        control(Icon::Minimize, p.warning, Some(on_minimize)),
        control(Icon::Zoom, p.success, on_zoom),
    ]
    .spacing(8.0)
}

/// Invisible grips restoring edge resizing on the undecorated window. Goes above everything else.
#[must_use]
pub fn resize_frame<'a, Message: Clone + 'a>(
    on_resize: impl Fn(Direction) -> Message,
) -> Element<'a, Message> {
    let grip = |direction, interaction, width, height| {
        mouse_area(space().width(width).height(height))
            .interaction(interaction)
            .on_press(on_resize(direction))
    };
    let edge = Length::Fixed(RESIZE_GRIP);
    let corner = Length::Fixed(CORNER_GRIP);
    let fill = Length::Fill;
    let (nwse, nesw) = (
        mouse::Interaction::ResizingDiagonallyDown,
        mouse::Interaction::ResizingDiagonallyUp,
    );
    let (ew, ns) = (
        mouse::Interaction::ResizingHorizontally,
        mouse::Interaction::ResizingVertically,
    );
    column![
        row![
            grip(Direction::NorthWest, nwse, corner, corner),
            grip(Direction::North, ns, fill, edge),
            grip(Direction::NorthEast, nesw, corner, corner),
        ],
        row![
            grip(Direction::West, ew, edge, fill),
            space::horizontal(),
            grip(Direction::East, ew, edge, fill),
        ]
        .height(fill),
        row![
            grip(Direction::SouthWest, nesw, corner, corner),
            grip(Direction::South, ns, fill, edge),
            grip(Direction::SouthEast, nwse, corner, corner),
        ]
        .align_y(Alignment::End),
    ]
    .into()
}
