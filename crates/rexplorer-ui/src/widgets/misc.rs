//! Compact semantic *liquid glass* badges and hairline separators.

use iced::widget::{Container, Rule, container, rule, text};
use iced::{Background, Border, Color, Padding, Shadow, Theme};

use crate::tokens::{DesignTokens, RadiusTokens, Typography, mix, with_alpha};

/// Semantic status tone for [`badge`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BadgeTone {
    /// Quiet neutral glass pill.
    #[default]
    Neutral,
    /// Theme deep-blue / cyan accent highlight.
    Accent,
    /// Healthy / active green status.
    Success,
    /// Caution / fallback amber status.
    Warning,
    /// Error / destructive crimson status.
    Danger,
}

/// Compact pill status badge rendered with a subtle semantic tint.
#[must_use]
pub fn badge<'a, Message: 'a>(
    tokens: &DesignTokens,
    label: impl Into<String>,
    tone: BadgeTone,
) -> Container<'a, Message> {
    let p = tokens.palette;
    let is_dark = tokens.is_dark();

    let tinted = |color: Color| {
        let fg = if is_dark {
            mix(color, Color::WHITE, 0.30)
        } else {
            color
        };
        (with_alpha(color, if is_dark { 0.20 } else { 0.12 }), fg)
    };
    let (bg, fg) = match tone {
        BadgeTone::Neutral => (p.surface_pressed, p.text_secondary),
        BadgeTone::Accent => tinted(p.accent),
        BadgeTone::Success => tinted(p.success),
        BadgeTone::Warning => tinted(p.warning),
        BadgeTone::Danger => tinted(p.danger),
    };

    container(text(label.into()).size(Typography::MICRO).color(fg))
        .padding(Padding::from([3.0, 9.0]))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(fg),
            background: Some(Background::Color(bg)),
            border: Border {
                radius: RadiusTokens::pill().into(),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: true,
        })
}

/// Subtle horizontal 1 px optical divider hairline.
#[must_use]
pub fn separator<'a>(tokens: &DesignTokens) -> Rule<'a> {
    let divider = tokens.palette.divider;
    rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
        color: divider,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    })
}

/// Subtle vertical 1 px optical divider hairline.
#[must_use]
pub fn separator_vertical<'a>(tokens: &DesignTokens) -> Rule<'a> {
    let divider = tokens.palette.divider;
    rule::vertical(1.0).style(move |_theme: &Theme| rule::Style {
        color: divider,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    })
}
