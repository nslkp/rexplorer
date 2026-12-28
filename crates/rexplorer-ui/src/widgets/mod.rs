//! Unified GPU-rendered, spring-animated *liquid glass* widget suite for `rexplorer-ui`.
//!
//! Every widget in this module shares the same `wgpu` optical pipeline ([`crate::glass_renderer`])
//! and damped spring physics ([`crate::spring::Spring`]), so panels, buttons, segmented controls,
//! switches, slider droplets, inputs, progress bars, and context menus all refract the live
//! backdrop seamlessly with organic motion.

pub mod button;
pub mod context_menu;
pub mod input;
pub mod misc;
pub mod nav;
pub mod panel;
pub mod progress;
pub mod scene;
pub mod screen_map;
pub mod segmented;
pub mod shift;
pub mod slider;
pub mod spinner;
pub mod toggle;
pub mod waveform;
pub mod window_controls;

use iced::advanced::svg::Renderer as SvgRenderer;
use iced::advanced::text::{Paragraph as _, Renderer as TextRenderer};
use iced::advanced::{Renderer as CoreRenderer, renderer, text};
use iced::{Alignment, Background, Border, Color, Pixels, Point, Rectangle, Shadow, Size};

use crate::icons::Icon;
use crate::tokens::Typography;

pub use button::{ButtonVariant, GlassButton, button};
pub use context_menu::{GlassContextMenu, context_menu, context_menu_size};
pub use input::{GlassInput, SEARCH_INPUT_ID, inline_input, search_input, text_input};
pub use misc::{BadgeTone, badge, separator, separator_vertical};
pub use nav::nav_item;
pub use panel::{GlassPanel, glass_elevated, glass_panel, glass_recessed, window_surface};
pub use progress::{GlassProgressBar, progress_bar};
pub use scene::{Scene, SceneLayer, Shape, scene};
pub use screen_map::{MapScreen, ScreenMap, screen_map};
pub use segmented::{GlassSegmented, segmented};
pub use shift::{Shift, shift};
pub use slider::{GlassSlider, slider};
pub use spinner::{Spinner, spinner};
pub use toggle::{GlassToggle, toggler};
pub use waveform::waveform;
pub use window_controls::{resize_frame, window_controls};

/// Scales `bounds` uniformly around its center by `factor`.
#[must_use]
pub fn scale_rect(bounds: Rectangle, factor: f32) -> Rectangle {
    let w = bounds.width * factor;
    let h = bounds.height * factor;
    Rectangle {
        x: bounds.x + (bounds.width - w) * 0.5,
        y: bounds.y + (bounds.height - h) * 0.5,
        width: w,
        height: h,
    }
}

/// Draws a single clipped line of text using Iced's text renderer.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_line(
    renderer: &mut iced::Renderer,
    content: impl Into<String>,
    size_px: f32,
    color: Color,
    bounds: Rectangle,
    align_x: text::Alignment,
    align_y: iced::alignment::Vertical,
    clip_bounds: Rectangle,
) {
    if color.a <= 0.002 || bounds.width < 1.0 || bounds.height < 1.0 {
        return;
    }

    let anchor_x = match align_x {
        text::Alignment::Center => bounds.x + bounds.width * 0.5,
        text::Alignment::Right => bounds.x + bounds.width,
        _ => bounds.x,
    };
    let anchor_y = match align_y {
        iced::alignment::Vertical::Top => bounds.y,
        iced::alignment::Vertical::Center => bounds.y + bounds.height * 0.5,
        iced::alignment::Vertical::Bottom => bounds.y + bounds.height,
    };

    let mut line = text::Text {
        content: content.into(),
        bounds: Size::new(bounds.width, bounds.height),
        size: Pixels(size_px),
        line_height: text::LineHeight::default(),
        font: Typography::FONT,
        align_x,
        align_y,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::None,
    };
    let mut anchor_x = anchor_x;
    if line.content.chars().any(is_right_to_left) {
        // Iced 0.14 leaves single right-to-left lines at the right edge of `bounds` whenever an
        // alignment is requested. Measure the line and place it here instead.
        line.align_x = text::Alignment::Default;
        let width = <iced::Renderer as text::Renderer>::Paragraph::with_text(line.as_ref())
            .min_bounds()
            .width;
        anchor_x -= match align_x {
            text::Alignment::Center => width * 0.5,
            text::Alignment::Right => width,
            _ => 0.0,
        };
    }

    renderer.fill_text(line, Point::new(anchor_x, anchor_y), color, clip_bounds);
}

/// Hebrew, Arabic and related scripts, including their presentation forms.
const fn is_right_to_left(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

/// Draws a monochrome vector [`Icon`] tinted with `color` inside `bounds`.
pub fn draw_vector_icon(
    renderer: &mut iced::Renderer,
    icon: Icon,
    color: Color,
    bounds: Rectangle,
    clip_bounds: Rectangle,
) {
    if color.a <= 0.002 || bounds.width < 1.0 || bounds.height < 1.0 {
        return;
    }
    let svg_item = iced::advanced::svg::Svg::new(icon.handle())
        .color(color)
        .opacity(color.a);
    renderer.draw_svg(svg_item, bounds, clip_bounds);
}

/// Draws a crisp rounded pill quad (used for luminous accent slider/progress fills).
pub fn draw_pill_quad(
    renderer: &mut iced::Renderer,
    bounds: Rectangle,
    background: Background,
    radius: f32,
    border: Border,
    shadow: Shadow,
) {
    if bounds.width < 0.5 || bounds.height < 0.5 {
        return;
    }
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            border: Border {
                radius: radius.into(),
                ..border
            },
            shadow,
            snap: true,
        },
        background,
    );
}

/// Helper converting [`Alignment`] to [`iced::alignment::Vertical`].
#[must_use]
pub const fn align_vertical(align: Alignment) -> iced::alignment::Vertical {
    match align {
        Alignment::Start => iced::alignment::Vertical::Top,
        Alignment::Center => iced::alignment::Vertical::Center,
        Alignment::End => iced::alignment::Vertical::Bottom,
    }
}

/// Width of a single line of `content`, in logical pixels.
#[must_use]
pub fn text_width(content: &str, size_px: f32) -> f32 {
    <iced::Renderer as TextRenderer>::Paragraph::with_text(text::Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size_px),
        line_height: text::LineHeight::default(),
        font: Typography::FONT,
        align_x: text::Alignment::Left,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::None,
    })
    .min_bounds()
    .width
}

/// Shortens `content` in its middle, which keeps the extension of a file readable.
#[allow(clippy::cast_precision_loss)] // Lengths of names.
#[must_use]
pub fn fit(content: &str, size: f32, width: f32) -> String {
    let chars: Vec<char> = content.chars().collect();
    // Nearly every name is short enough not to be measured.
    if chars.len() as f32 * size * 1.1 <= width || text_width(content, size) <= width {
        return content.to_owned();
    }
    let shortened = |kept: usize| {
        let tail = kept / 3;
        let head: String = chars[..kept - tail].iter().collect();
        let tail: String = chars[chars.len() - tail..].iter().collect();
        format!("{}…{tail}", head.trim_end())
    };
    let (mut fits, mut too_long) = (0, chars.len());
    while fits + 1 < too_long {
        let middle = usize::midpoint(fits, too_long);
        if text_width(&shortened(middle), size) <= width {
            fits = middle;
        } else {
            too_long = middle;
        }
    }
    shortened(fits)
}
