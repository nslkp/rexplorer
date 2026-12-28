//! Small wheel of dots, while something is on its way.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer};
use iced::{Border, Color, Element, Event, Length, Point, Rectangle, Size, Theme, mouse, window};

use crate::tokens::{DesignTokens, with_alpha};

const SIZE: f32 = 20.0;
const DOT: f32 = 3.0;
const DOTS: u8 = 8;
const TURN: Duration = Duration::from_millis(900);
/// What comes sooner needs no wheel.
const PATIENCE: Duration = Duration::from_millis(250);

/// See [`spinner`].
#[derive(Debug, Clone, Copy)]
pub struct Spinner {
    color: Color,
    since: Instant,
}

/// Wheel for something awaited `since` then. It shows after a moment, and turns on its own.
#[must_use]
pub fn spinner(tokens: &DesignTokens, since: Instant) -> Spinner {
    Spinner {
        color: tokens.palette.text_primary,
        since,
    }
}

/// How visible a dot is: the head of the wheel is full, and the others fade behind it.
fn strength(dot: u8, waited: Duration) -> f32 {
    let head = (waited.as_secs_f32() / TURN.as_secs_f32()).fract();
    let behind = (head - f32::from(dot) / f32::from(DOTS)).rem_euclid(1.0);
    let appeared = waited.saturating_sub(PATIENCE).as_secs_f32() / 0.2;
    (0.85 - 0.7 * behind) * appeared.min(1.0)
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Spinner {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(SIZE), Length::Fixed(SIZE))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(SIZE, SIZE, Size::ZERO))
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(_)) = event {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let waited = self.since.elapsed();
        let bounds = layout.bounds();
        if waited < PATIENCE || !bounds.intersects(viewport) {
            return;
        }
        for dot in 0..DOTS {
            let angle = TAU * f32::from(dot) / f32::from(DOTS);
            let reach = (SIZE - DOT) * 0.5;
            let corner = Point::new(
                bounds.center_x() + angle.sin() * reach - DOT * 0.5,
                bounds.center_y() - angle.cos() * reach - DOT * 0.5,
            );
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(corner, Size::new(DOT, DOT)),
                    border: Border {
                        radius: (DOT * 0.5).into(),
                        ..Border::default()
                    },
                    ..renderer::Quad::default()
                },
                with_alpha(self.color, strength(dot, waited)),
            );
        }
    }
}

impl<'a, Message: 'a> From<Spinner> for Element<'a, Message> {
    fn from(spinner: Spinner) -> Self {
        Self::new(spinner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_dot_leads_the_wheel() {
        // Nothing yet, then the third dot after a quarter of a turn.
        assert!(strength(0, PATIENCE).abs() < f32::EPSILON);
        let waited = TURN + TURN / 4 + Duration::from_millis(1);
        for dot in (0..DOTS).filter(|dot| *dot != 2) {
            assert!(strength(2, waited) > strength(dot, waited));
        }
    }
}
