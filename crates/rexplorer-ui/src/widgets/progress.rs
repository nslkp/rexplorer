//! Spring-animated *liquid glass* progress bar with a recessed optical rail and smooth
//! luminous accent fill.

use std::ops::RangeInclusive;

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme, mouse, window};

use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::spring::Spring;
use crate::tokens::{DesignTokens, with_alpha};

#[derive(Debug)]
struct ProgressState {
    initialized: bool,
    visual_norm: Spring,
}

impl Default for ProgressState {
    fn default() -> Self {
        Self {
            initialized: false,
            visual_norm: Spring::smooth(0.0),
        }
    }
}

/// Spring-animated *liquid glass* pill progress bar (defaults to `280 px` × `6.0 px`).
pub struct GlassProgressBar {
    tokens: DesignTokens,
    range: RangeInclusive<f32>,
    value: f32,
    length: Length,
    girth: f32,
}

impl GlassProgressBar {
    /// Creates a new animated *liquid glass* progress bar.
    #[must_use]
    pub fn new(tokens: &DesignTokens, range: RangeInclusive<f32>, value: f32) -> Self {
        Self {
            tokens: tokens.clone(),
            range,
            value,
            length: Length::Fixed(280.0),
            girth: 6.0,
        }
    }

    /// Sets the horizontal length of the bar.
    #[must_use]
    pub fn length(mut self, length: impl Into<Length>) -> Self {
        self.length = length.into();
        self
    }

    /// Sets the thickness (height) of the pill bar.
    #[must_use]
    pub fn girth(mut self, girth: f32) -> Self {
        self.girth = girth.max(4.0);
        self
    }

    fn normalized(&self) -> f32 {
        let start = *self.range.start();
        let end = *self.range.end();
        let span = (end - start).max(f32::EPSILON);
        ((self.value - start) / span).clamp(0.0, 1.0)
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GlassProgressBar {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ProgressState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ProgressState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.length, Length::Fixed(self.girth))
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<ProgressState>();
        let norm = self.normalized();
        if state.initialized {
            state.visual_norm.set_target(norm);
        } else {
            state.initialized = true;
            state.visual_norm.snap_to(norm);
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(
            self.length,
            Length::Fixed(self.girth),
            Size::new(280.0, self.girth),
        );
        layout::Node::new(size)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<ProgressState>();
        let norm = self.normalized();
        if !state.initialized {
            state.initialized = true;
            state.visual_norm.snap_to(norm);
        } else if state.visual_norm.set_target(norm) {
            shell.request_redraw();
        }

        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && state.visual_norm.tick(*now)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }

        let state = tree.state.downcast_ref::<ProgressState>();
        let norm = state.visual_norm.value.clamp(0.0, 1.0);
        let p = self.tokens.palette;

        // 1. Recessed glass pill track.
        let mut rail = GlassSurfaceSpec::rail(&self.tokens);
        rail.corner_radius = bounds.height * 0.5;
        draw_glass(renderer, bounds, viewport, cursor, rail);

        // 2. Smooth spring-driven luminous accent glass fill (drawn on top of rail in primitive order).
        // Never narrower than its own girth, so the cap stays round.
        let fill_w = (bounds.width * norm).max(bounds.height);
        if norm > 0.001 {
            let fill_rect = Rectangle {
                x: bounds.x,
                y: bounds.y,
                width: fill_w,
                height: bounds.height,
            };
            let mut fill_spec = GlassSurfaceSpec::convex(&self.tokens);
            fill_spec.corner_radius = bounds.height * 0.5;
            fill_spec.accent = with_alpha(p.accent, 1.0);
            fill_spec.tint = Color::TRANSPARENT;
            fill_spec.specular = 0.0;
            fill_spec.inset = 0.5;
            draw_glass(renderer, fill_rect, viewport, cursor, fill_spec);
        }
    }
}

impl<'a, Message: 'a> From<GlassProgressBar> for Element<'a, Message> {
    fn from(bar: GlassProgressBar) -> Self {
        Self::new(bar)
    }
}

/// Spring-animated *liquid glass* pill progress bar.
#[must_use]
pub fn progress_bar(
    tokens: &DesignTokens,
    range: RangeInclusive<f32>,
    value: f32,
) -> GlassProgressBar {
    GlassProgressBar::new(tokens, range, value)
}
