//! Loudness of a sound along its duration, that also moves through it.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer};
use iced::{Border, Color, Element, Event, Length, Rectangle, Size, Theme, mouse};

use crate::tokens::{DesignTokens, mix};

const BAR: f32 = 3.0;
const GAP: f32 = 2.0;

/// Bars whose played part stands out. Pressing or dragging calls `on_change` with a place from 0
/// to 1.
pub struct Waveform<'a, Message> {
    /// Loudness of each part, from 0 to 1. Empty while it is unknown.
    levels: &'a [f32],
    progress: f32,
    /// Goes to 1 while the bars grow.
    shown: f32,
    height: f32,
    played: Color,
    rest: Color,
    on_change: Box<dyn Fn(f32) -> Message + 'a>,
}

/// Builds a [`Waveform`] as wide as it can.
#[must_use]
pub fn waveform<'a, Message: 'a>(
    tokens: &DesignTokens,
    levels: &'a [f32],
    progress: f32,
    shown: f32,
    height: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    let p = tokens.palette;
    Element::new(Waveform {
        levels,
        progress: progress.clamp(0.0, 1.0),
        shown: shown.clamp(0.0, 1.0),
        height,
        played: p.accent,
        rest: Color {
            a: p.text_muted.a * 0.45,
            ..p.text_muted
        },
        on_change: Box::new(on_change),
    })
}

#[derive(Default)]
struct State {
    is_dragging: bool,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Waveform<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.height)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(bounds) =>
            {
                state.is_dragging = true;
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.is_dragging = false;
                return;
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.is_dragging => {}
            _ => return,
        }
        if let Some(at) = cursor.position() {
            let place = ((at.x - bounds.x) / bounds.width.max(1.0)).clamp(0.0, 1.0);
            shell.publish((self.on_change)(place));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss
    )] // A few hundred bars.
    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let count = ((bounds.width + GAP) / (BAR + GAP)).floor().max(1.0);
        let left = bounds.x + f32::midpoint(bounds.width - count * (BAR + GAP), GAP);
        for index in 0..count as usize {
            let start = index as f32 / count;
            let end = (index + 1) as f32 / count;
            // The loudest part under the bar.
            let len = self.levels.len() as f32;
            let parts =
                (start * len) as usize..((end * len).ceil() as usize).min(self.levels.len());
            let level = self.levels[parts].iter().copied().fold(0.0, f32::max) * self.shown;
            let height = (level * bounds.height).max(BAR);
            // The bar being played fills little by little.
            let done = ((self.progress - start) / (end - start)).clamp(0.0, 1.0);
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: left + index as f32 * (BAR + GAP),
                        y: bounds.y + (bounds.height - height) * 0.5,
                        width: BAR,
                        height,
                    },
                    border: Border {
                        radius: (BAR * 0.5).into(),
                        ..Border::default()
                    },
                    ..renderer::Quad::default()
                },
                mix(self.rest, self.played, done),
            );
        }
    }
}
