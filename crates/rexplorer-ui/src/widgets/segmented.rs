//! Spring-animated *liquid glass* segmented control with a physically gliding refractive capsule.
//!
//! Instead of instantly snapping background colors between tabs/options, an elastic *liquid glass*
//! droplet pill glides smoothly on a damped spring from segment to segment with subtle velocity
//! stretch.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer, text};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme, alignment, mouse, window};

use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::spring::Spring;
use crate::tokens::{DesignTokens, Typography, mix};
use crate::widgets::draw_text_line;

const TRAY_PAD: f32 = 3.0;

#[derive(Debug)]
struct SegmentedState {
    initialized: bool,
    active_pos: Spring,
    hover_pos: Spring,
    hover_alpha: Spring,
    press_t: Spring,
    hovered_idx: Option<usize>,
    pressed_idx: Option<usize>,
}

impl Default for SegmentedState {
    fn default() -> Self {
        Self {
            initialized: false,
            active_pos: Spring::bouncy(0.0),
            hover_pos: Spring::smooth(0.0),
            hover_alpha: Spring::snappy(0.0),
            press_t: Spring::snappy(0.0),
            hovered_idx: None,
            pressed_idx: None,
        }
    }
}

/// Segmented control with a physically gliding *liquid glass* droplet active pill.
pub struct GlassSegmented<'a, Message> {
    tokens: DesignTokens,
    options: Vec<String>,
    selected: usize,
    on_select: Box<dyn Fn(usize) -> Message + 'a>,
    width: Length,
    height: f32,
    font_size: f32,
}

impl<'a, Message> GlassSegmented<'a, Message> {
    /// Creates a segmented control from `options` with `selected` initially active.
    #[must_use]
    pub fn new(
        tokens: &DesignTokens,
        options: impl IntoIterator<Item = impl Into<String>>,
        selected: usize,
        on_select: impl Fn(usize) -> Message + 'a,
    ) -> Self {
        let opts: Vec<String> = options.into_iter().map(Into::into).collect();
        let clamped = if opts.is_empty() {
            0
        } else {
            selected.min(opts.len() - 1)
        };
        Self {
            tokens: tokens.clone(),
            options: opts,
            selected: clamped,
            on_select: Box::new(on_select),
            width: Length::Shrink,
            height: 30.0,
            font_size: Typography::CAPTION,
        }
    }

    /// Sets control width (default estimates crisp equal-width segments).
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets control height (default `30.0 px`).
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = height.max(26.0);
        self
    }

    /// Sets label font size.
    #[must_use]
    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = size;
        self
    }

    fn segment_index_at(&self, bounds: Rectangle, pos: iced::Point) -> Option<usize> {
        let count = self.options.len();
        if count == 0 || !bounds.contains(pos) {
            return None;
        }
        let inner_w = (bounds.width - TRAY_PAD * 2.0).max(1.0);
        #[allow(clippy::cast_precision_loss)]
        let seg_w = inner_w / count as f32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let idx = ((pos.x - (bounds.x + TRAY_PAD)) / seg_w).floor() as isize;
        usize::try_from(idx.clamp(0, isize::try_from(count - 1).unwrap_or(0))).ok()
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GlassSegmented<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SegmentedState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SegmentedState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fixed(self.height))
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<SegmentedState>();
        #[allow(clippy::cast_precision_loss)]
        let target = self.selected as f32;
        if state.initialized {
            state.active_pos.set_target(target);
        } else {
            state.initialized = true;
            state.active_pos.snap_to(target);
            state.hover_pos.snap_to(target);
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max_chars = self
            .options
            .iter()
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(4);
        #[allow(clippy::cast_precision_loss)]
        let seg_w = ((max_chars as f32) * (self.font_size * 0.62) + 26.0).max(58.0);
        #[allow(clippy::cast_precision_loss)]
        let intrinsic_w = seg_w * (self.options.len().max(1) as f32) + TRAY_PAD * 2.0;

        let resolved = limits.resolve(
            self.width,
            Length::Fixed(self.height),
            Size::new(intrinsic_w, self.height),
        );
        layout::Node::new(resolved)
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
        let state = tree.state.downcast_mut::<SegmentedState>();
        #[allow(clippy::cast_precision_loss)]
        let target = self.selected as f32;
        if !state.initialized {
            state.initialized = true;
            state.active_pos.snap_to(target);
            state.hover_pos.snap_to(target);
        } else if state.active_pos.set_target(target) {
            shell.request_redraw();
        }

        let bounds = layout.bounds();

        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let animating = state.active_pos.tick(*now)
                    | state.hover_pos.tick(*now)
                    | state.hover_alpha.tick(*now)
                    | state.press_t.tick(*now);
                if animating {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = cursor
                    .position()
                    .and_then(|pt| self.segment_index_at(bounds, pt));
                if hovered != state.hovered_idx {
                    state.hovered_idx = hovered;
                    if let Some(idx) = hovered {
                        #[allow(clippy::cast_precision_loss)]
                        let pos = idx as f32;
                        if state.hover_alpha.value < 0.05 {
                            state.hover_pos.snap_to(pos);
                        } else {
                            state.hover_pos.set_target(pos);
                        }
                        state.hover_alpha.set_target(1.0);
                    } else {
                        state.hover_alpha.set_target(0.0);
                    }
                    shell.request_redraw();
                } else if hovered.is_some() {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(idx) = cursor
                    .position()
                    .and_then(|pt| self.segment_index_at(bounds, pt))
                {
                    state.pressed_idx = Some(idx);
                    state.press_t.set_target(1.0);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.pressed_idx.take().is_some() =>
            {
                state.press_t.set_target(0.0);
                if let Some(idx) = cursor
                    .position()
                    .and_then(|pt| self.segment_index_at(bounds, pt))
                {
                    #[allow(clippy::cast_precision_loss)]
                    state.active_pos.set_target(idx as f32);
                    if idx != self.selected {
                        shell.publish((self.on_select)(idx));
                    }
                }
                shell.capture_event();
                shell.request_redraw();
            }
            _ => {}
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
        let count = self.options.len();
        if count == 0 || !bounds.intersects(viewport) {
            return;
        }

        let state = tree.state.downcast_ref::<SegmentedState>();
        let p = self.tokens.palette;
        let inner_w = (bounds.width - TRAY_PAD * 2.0).max(1.0);
        let inner_h = (bounds.height - TRAY_PAD * 2.0).max(1.0);
        #[allow(clippy::cast_precision_loss)]
        let seg_w = inner_w / count as f32;
        let pill_radius = (inner_h * 0.5).min(self.tokens.radius.control());

        // 1. Recessed liquid glass tray.
        let mut tray_spec = GlassSurfaceSpec::recessed(&self.tokens);
        tray_spec.corner_radius = pill_radius + TRAY_PAD;
        draw_glass(renderer, bounds, viewport, cursor, tray_spec);

        // 2. Subtle gliding hover whisper pill behind unselected segments.
        let hover_a = state.hover_alpha.value.clamp(0.0, 1.0);
        if hover_a > 0.02 {
            let hx = bounds.x + TRAY_PAD + state.hover_pos.value * seg_w;
            let hover_rect = Rectangle {
                x: hx,
                y: bounds.y + TRAY_PAD,
                width: seg_w,
                height: inner_h,
            };
            let mut h_spec = GlassSurfaceSpec::convex(&self.tokens);
            h_spec.corner_radius = pill_radius;
            h_spec.tint = p.surface_hover;
            h_spec.specular = 0.0;
            h_spec.opacity = hover_a * 0.7;
            h_spec.inset = 1.0;
            draw_glass(renderer, hover_rect, viewport, cursor, h_spec);
        }

        // 3. Physically gliding Liquid Glass active droplet pill with velocity stretch.
        let vel_stretch = (state.active_pos.velocity.abs() * 1.9).min(seg_w * 0.22);
        let press_squeeze = state.press_t.value.clamp(0.0, 1.0) * 1.5;
        let pill_w = (seg_w + vel_stretch).min(inner_w);
        let center_x = bounds.x + TRAY_PAD + (state.active_pos.value + 0.5) * seg_w;
        let pill_x = (center_x - pill_w * 0.5).clamp(
            bounds.x + TRAY_PAD - 1.0,
            bounds.x + bounds.width - TRAY_PAD - pill_w + 1.0,
        );
        let pill_rect = Rectangle {
            x: pill_x - 1.5,
            y: bounds.y + TRAY_PAD - 1.5 + press_squeeze * 0.5,
            width: pill_w + 3.0,
            height: (inner_h + 3.0 - press_squeeze).max(8.0),
        };

        let mut pill_spec = GlassSurfaceSpec::droplet(&self.tokens);
        pill_spec.corner_radius = pill_radius;
        pill_spec.tint = if self.tokens.is_dark() {
            Color::from_rgba(1.0, 1.0, 1.0, 0.18)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.96)
        };
        pill_spec.press_t = state.press_t.value.clamp(0.0, 1.0);
        pill_spec.inset = 2.0;
        draw_glass(renderer, pill_rect, viewport, cursor, pill_spec);

        // 4. Crisp labels with smooth contrast following the gliding pill.
        for (i, label) in self.options.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let dist = (state.active_pos.value - i as f32).abs();
            let active_t = (1.0 - dist).clamp(0.0, 1.0);
            let hovered_t = if state.hovered_idx == Some(i) {
                0.35
            } else {
                0.0
            };
            let color = mix(
                p.text_secondary,
                p.text_primary,
                (active_t + hovered_t).min(1.0),
            );

            #[allow(clippy::cast_precision_loss)]
            let seg_rect = Rectangle {
                x: bounds.x + TRAY_PAD + (i as f32) * seg_w,
                y: bounds.y + TRAY_PAD,
                width: seg_w,
                height: inner_h,
            };

            draw_text_line(
                renderer,
                label.clone(),
                self.font_size,
                color,
                seg_rect,
                text::Alignment::Center,
                alignment::Vertical::Center,
                *viewport,
            );
        }
    }
}

impl<'a, Message: 'a> From<GlassSegmented<'a, Message>> for Element<'a, Message> {
    fn from(seg: GlassSegmented<'a, Message>) -> Self {
        Self::new(seg)
    }
}

/// Spring-animated segmented control with a physically gliding *liquid glass* active capsule.
#[must_use]
pub fn segmented<'a, Message: 'a>(
    tokens: &DesignTokens,
    options: impl IntoIterator<Item = impl Into<String>>,
    selected: usize,
    on_select: impl Fn(usize) -> Message + 'a,
) -> GlassSegmented<'a, Message> {
    GlassSegmented::new(tokens, options, selected, on_select)
}
