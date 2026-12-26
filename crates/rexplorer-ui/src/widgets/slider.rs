//! Spring-animated *liquid glass* slider with a discreet recessed pill rail, luminous accent fill,
//! and a morphing *liquid glass* droplet thumb that stretches and refracts the rail underneath
//! while dragged.

use std::ops::RangeInclusive;

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme, mouse, window};

use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::spring::Spring;
use crate::tokens::{DesignTokens, with_alpha};

const WIDGET_HEIGHT: f32 = 26.0;
const RAIL_HEIGHT: f32 = 5.0;
const THUMB_BASE_W: f32 = 22.0;
const THUMB_BASE_H: f32 = 16.0;

#[derive(Debug)]
struct SliderState {
    initialized: bool,
    is_dragging: bool,
    is_hovered: bool,
    visual_norm: Spring,
    drag_t: Spring,
    hover_t: Spring,
}

impl Default for SliderState {
    fn default() -> Self {
        Self {
            initialized: false,
            is_dragging: false,
            is_hovered: false,
            visual_norm: Spring::smooth(0.0),
            drag_t: Spring::bouncy(0.0),
            hover_t: Spring::snappy(0.0),
        }
    }
}

/// Tactile *liquid glass* slider with a morphing optical droplet thumb.
pub struct GlassSlider<'a, Message> {
    tokens: DesignTokens,
    range: RangeInclusive<f32>,
    value: f32,
    step: f32,
    on_change: Box<dyn Fn(f32) -> Message + 'a>,
    width: Length,
}

impl<'a, Message> GlassSlider<'a, Message> {
    /// Creates a *liquid glass* slider (defaults to a restrained `240 px` width).
    #[must_use]
    pub fn new(
        tokens: &DesignTokens,
        range: RangeInclusive<f32>,
        value: f32,
        on_change: impl Fn(f32) -> Message + 'a,
    ) -> Self {
        Self {
            tokens: tokens.clone(),
            range,
            value,
            step: 0.0,
            on_change: Box::new(on_change),
            width: Length::Fixed(240.0),
        }
    }

    /// Sets the slider width.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets value quantization step (`0.0` for continuous).
    #[must_use]
    pub fn step(mut self, step: f32) -> Self {
        self.step = step.max(0.0);
        self
    }

    fn normalized_value(&self) -> f32 {
        let start = *self.range.start();
        let end = *self.range.end();
        let span = (end - start).max(f32::EPSILON);
        ((self.value - start) / span).clamp(0.0, 1.0)
    }

    fn value_from_x(&self, bounds: Rectangle, cursor_x: f32) -> f32 {
        let pad = THUMB_BASE_W * 0.5;
        let usable = (bounds.width - pad * 2.0).max(1.0);
        let norm = ((cursor_x - (bounds.x + pad)) / usable).clamp(0.0, 1.0);
        let start = *self.range.start();
        let end = *self.range.end();
        let raw = start + norm * (end - start);
        if self.step > f32::EPSILON {
            let snapped = ((raw - start) / self.step).round() * self.step + start;
            snapped.clamp(start, end)
        } else {
            raw.clamp(start, end)
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GlassSlider<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SliderState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SliderState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fixed(WIDGET_HEIGHT))
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<SliderState>();
        let norm = self.normalized_value();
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
            self.width,
            Length::Fixed(WIDGET_HEIGHT),
            Size::new(240.0, WIDGET_HEIGHT),
        );
        layout::Node::new(size)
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
        let state = tree.state.downcast_mut::<SliderState>();
        let norm = self.normalized_value();
        if !state.initialized {
            state.initialized = true;
            state.visual_norm.snap_to(norm);
        } else if state.visual_norm.set_target(norm) {
            shell.request_redraw();
        }

        let bounds = layout.bounds();

        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let animating = state.visual_norm.tick(*now)
                    | state.drag_t.tick(*now)
                    | state.hover_t.tick(*now);
                if animating {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position()
                    && bounds.contains(pos)
                {
                    state.is_dragging = true;
                    state.drag_t.set_target(1.0);
                    let next = self.value_from_x(bounds, pos.x);
                    if (next - self.value).abs() > f32::EPSILON {
                        shell.publish((self.on_change)(next));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.is_dragging {
                    state.is_dragging = false;
                    state.drag_t.set_target(0.0);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = cursor.is_over(bounds);
                if hovered != state.is_hovered {
                    state.is_hovered = hovered;
                    state.hover_t.set_target(if hovered { 1.0 } else { 0.0 });
                    shell.request_redraw();
                }
                if state.is_dragging
                    && let Some(pos) = cursor.position()
                {
                    let next = self.value_from_x(bounds, pos.x);
                    if (next - self.value).abs() > f32::EPSILON {
                        shell.publish((self.on_change)(next));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<SliderState>();
        if state.is_dragging {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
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

        let state = tree.state.downcast_ref::<SliderState>();
        let p = self.tokens.palette;
        let norm = state.visual_norm.value.clamp(0.0, 1.0);
        let drag = state.drag_t.value.clamp(0.0, 1.0);
        let hover = state.hover_t.value.clamp(0.0, 1.0);

        let rail_y = bounds.y + (bounds.height - RAIL_HEIGHT) * 0.5;
        let rail_rect = Rectangle {
            x: bounds.x + 2.0,
            y: rail_y,
            width: (bounds.width - 4.0).max(4.0),
            height: RAIL_HEIGHT,
        };

        // 1. Discreet recessed glass pill rail.
        let mut rail_spec = GlassSurfaceSpec::rail(&self.tokens);
        rail_spec.corner_radius = RAIL_HEIGHT * 0.5;
        draw_glass(renderer, rail_rect, viewport, cursor, rail_spec);

        // 2. Luminous accent glass fill inside the rail (drawn in primitive order: rail -> fill -> droplet).
        let pad = THUMB_BASE_W * 0.5;
        let usable = (bounds.width - pad * 2.0).max(1.0);
        let thumb_cx = bounds.x + pad + usable * norm;
        let fill_w = (thumb_cx - rail_rect.x).clamp(0.0, rail_rect.width);
        if fill_w > 2.0 {
            let fill_rect = Rectangle {
                x: rail_rect.x,
                y: rail_rect.y,
                width: fill_w,
                height: RAIL_HEIGHT,
            };
            let mut fill_spec = GlassSurfaceSpec::convex(&self.tokens);
            fill_spec.corner_radius = RAIL_HEIGHT * 0.5;
            fill_spec.accent = with_alpha(p.accent, 1.0);
            fill_spec.tint = Color::TRANSPARENT;
            fill_spec.specular = 0.0;
            fill_spec.inset = 0.5;
            draw_glass(renderer, fill_rect, viewport, cursor, fill_spec);
        }

        // 3. Morphing Liquid Glass droplet capsule thumb (grows & stretches elastically on drag!).
        let vel_stretch = (state.visual_norm.velocity.abs() * 2.4).min(5.0);
        let thumb_w = THUMB_BASE_W + drag * 5.0 + vel_stretch;
        let thumb_h = THUMB_BASE_H + drag * 2.0;
        let thumb_rect = Rectangle {
            x: thumb_cx - thumb_w * 0.5 - 2.5,
            y: bounds.y + (bounds.height - thumb_h) * 0.5 - 2.5,
            width: thumb_w + 5.0,
            height: thumb_h + 5.0,
        };

        let mut thumb = GlassSurfaceSpec::droplet(&self.tokens);
        thumb.corner_radius = thumb_h * 0.5;
        // Pearl at rest; clears into a lens while dragged so the rail shows through.
        thumb.tint = Color::from_rgba(1.0, 1.0, 1.0, 0.96 - drag * 0.30);
        thumb.hover_t = hover;
        thumb.inset = 2.5;
        draw_glass(renderer, thumb_rect, viewport, cursor, thumb);
    }
}

impl<'a, Message: 'a> From<GlassSlider<'a, Message>> for Element<'a, Message> {
    fn from(s: GlassSlider<'a, Message>) -> Self {
        Self::new(s)
    }
}

/// Spring-animated *liquid glass* slider with a refracting droplet thumb.
#[must_use]
pub fn slider<'a, Message: 'a>(
    tokens: &DesignTokens,
    range: RangeInclusive<f32>,
    value: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> GlassSlider<'a, Message> {
    GlassSlider::new(tokens, range, value, on_change)
}
