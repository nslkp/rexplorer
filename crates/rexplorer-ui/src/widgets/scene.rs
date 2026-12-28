//! Many images, plates and labels drawn at once.
//!
//! A widget for each would give each its own layer, too slow for a screen full of icons in motion.

use iced::advanced::image::{self, Handle, Renderer as _};
use iced::advanced::text::{self, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Layout, Renderer as _, Widget, layout, renderer};
use iced::{
    Background, Border, Color, Element, Length, Pixels, Point, Rectangle, Renderer, Shadow, Size,
    Theme, Vector, alignment, border, mouse,
};

use crate::tokens::Typography;

/// Something to draw. In one layer, plates come first, then images, then labels.
#[derive(Debug, Clone)]
pub enum Shape {
    Plate {
        bounds: Rectangle,
        color: Color,
        border: Border,
    },
    Image {
        handle: Handle,
        bounds: Rectangle,
        opacity: f32,
        /// On the pixels of the screen: sharp, but not for what moves.
        is_sharp: bool,
    },
    /// One centered line.
    Label {
        content: String,
        center: Point,
        width: f32,
        size: f32,
        color: Color,
    },
}

/// Shapes over those of the previous layers.
#[derive(Debug, Clone, Default)]
pub struct SceneLayer {
    /// Hides what goes past it.
    pub clip: Option<Rectangle>,
    pub shapes: Vec<Shape>,
}

/// Fills its room with layers of [`Shape`], placed from its top left corner.
#[derive(Debug)]
pub struct Scene(Vec<SceneLayer>);

/// Draws `layers` one over the other.
#[must_use]
pub const fn scene(layers: Vec<SceneLayer>) -> Scene {
    Scene(layers)
}

impl<Message> Widget<Message, Theme, Renderer> for Scene {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let origin = layout.position() - Point::ORIGIN;
        for layer in &self.0 {
            let clip = layer.clip.map_or(Some(*viewport), |clip| {
                viewport.intersection(&(clip + origin))
            });
            let Some(clip) = clip else {
                continue;
            };
            renderer.with_layer(clip, |renderer| {
                for shape in &layer.shapes {
                    draw_shape(renderer, shape, origin, clip);
                }
            });
        }
    }
}

fn draw_shape(renderer: &mut Renderer, shape: &Shape, origin: Vector, clip: Rectangle) {
    match shape {
        Shape::Plate {
            bounds,
            color,
            border,
        } => renderer.fill_quad(
            renderer::Quad {
                bounds: *bounds + origin,
                border: *border,
                shadow: Shadow::default(),
                snap: false,
            },
            Background::Color(*color),
        ),
        Shape::Image {
            handle,
            bounds,
            opacity,
            is_sharp,
        } => renderer.draw_image(
            image::Image {
                handle: handle.clone(),
                filter_method: image::FilterMethod::Linear,
                rotation: iced::Radians(0.0),
                border_radius: border::Radius::default(),
                opacity: *opacity,
                snap: *is_sharp,
            },
            *bounds + origin,
            clip,
        ),
        Shape::Label {
            content,
            center,
            width,
            size,
            color,
        } => renderer.fill_text(
            text::Text {
                content: content.clone(),
                bounds: Size::new(*width, size * 1.6),
                size: Pixels(*size),
                line_height: text::LineHeight::default(),
                font: Typography::FONT,
                align_x: text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
            },
            *center + origin,
            *color,
            clip,
        ),
    }
}

impl<'a, Message: 'a> From<Scene> for Element<'a, Message> {
    fn from(scene: Scene) -> Self {
        Self::new(scene)
    }
}
