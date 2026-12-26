//! Sidebar navigation row.

use iced::widget::{Button, button, row, svg, text};
use iced::{Alignment, Background, Border, Length, Padding, Theme};

use crate::icons::Icon;
use crate::tokens::{DesignTokens, Typography};

/// Sidebar row with a leading icon; `selected` rows carry a quiet neutral fill.
#[must_use]
pub fn nav_item<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    icon: Icon,
    label: &'a str,
    selected: bool,
    on_press: Message,
) -> Button<'a, Message> {
    let p = tokens.palette;
    let radius = tokens.radius.control();
    let icon_color = if selected {
        p.accent_top
    } else {
        p.text_secondary
    };
    let label_color = if selected {
        p.text_primary
    } else {
        p.text_secondary
    };

    button(
        row![
            svg(icon.handle())
                .width(16.0)
                .height(16.0)
                // SVG tinting drops alpha, so it goes through the opacity instead.
                .opacity(icon_color.a)
                .style(move |_: &Theme, _| svg::Style {
                    color: Some(icon_color),
                }),
            text(label).size(Typography::BODY).color(label_color),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([7.0, 10.0]))
    .on_press(on_press)
    .style(move |_: &Theme, status| {
        let fill = if selected {
            Some(p.surface_pressed)
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            Some(p.surface_hover)
        } else {
            None
        };
        button::Style {
            background: fill.map(Background::Color),
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
}
