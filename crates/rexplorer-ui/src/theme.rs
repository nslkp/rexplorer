//! Iced [`Theme`] and root window appearance synchronized with [`DesignTokens`].

use iced::theme::{self, Palette as IcedPalette};
use iced::widget::{container, scrollable};
use iced::{Background, Border, Color, Theme};

use crate::tokens::{DesignTokens, RadiusTokens, with_alpha};

/// Builds a custom Iced [`Theme`] aligned with `tokens`.
#[must_use]
pub fn to_iced_theme(tokens: &DesignTokens) -> Theme {
    let p = tokens.palette;
    Theme::custom(
        "Rexplorer Liquid Glass",
        IcedPalette {
            background: p.window_solid,
            text: p.text_primary,
            primary: p.accent,
            success: p.success,
            warning: p.warning,
            danger: p.danger,
        },
    )
}

/// Returns the root window appearance for `iced::application(...).style(...)`.
///
/// Iced clears the frame with this color verbatim, while the swapchain is composited by DWM with
/// *premultiplied* alpha, so the veil has to be premultiplied here. Otherwise a translucent light
/// veil would saturate to solid white.
#[must_use]
pub fn window_style(tokens: &DesignTokens) -> theme::Style {
    let veil = tokens.window_background_color();
    theme::Style {
        background_color: Color {
            r: veil.r * veil.a,
            g: veil.g * veil.a,
            b: veil.b * veil.a,
            a: veil.a,
        },
        text_color: tokens.palette.text_primary,
    }
}

/// Quiet overlay scrollbar: no track, just a neutral thumb that firms up on interaction.
#[must_use]
pub fn scrollable_style(tokens: &DesignTokens, status: scrollable::Status) -> scrollable::Style {
    let ink = tokens.palette.text_primary;
    let alpha = match status {
        scrollable::Status::Active { .. } => 0.18,
        scrollable::Status::Hovered { .. } => 0.30,
        scrollable::Status::Dragged { .. } => 0.45,
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(with_alpha(ink, alpha)),
            border: Border {
                radius: RadiusTokens::pill().into(),
                ..Border::default()
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(tokens.elevated_surface_color()),
            border: Border::default(),
            shadow: iced::Shadow::default(),
            icon: ink,
        },
    }
}
