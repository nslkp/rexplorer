//! Spring-animated *liquid glass* toggle switch with a refractive droplet thumb and sober
//! deep-blue / cyan theme accent track.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme, mouse, window};

use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::spring::Spring;
use crate::tokens::{DesignTokens, with_alpha};

const SWITCH_WIDTH: f32 = 42.0;
const SWITCH_HEIGHT: f32 = 24.0;
const THUMB_PAD: f32 = 2.5;

#[derive(Debug)]
struct ToggleState {
    initialized: bool,
    progress: Spring,
    hover: Spring,
    press: Spring,
    is_hovered: bool,
    is_pressed: bool,
}

impl Default for ToggleState {
    fn default() -> Self {
        Self {
            initialized: false,
            progress: Spring::bouncy(0.0),
            hover: Spring::snappy(0.0),
            press: Spring::snappy(0.0),
            is_hovered: false,
            is_pressed: false,
        }
    }
}

/// Spring-animated *liquid glass* switch widget.
pub struct GlassToggle<'a, Message> {
    tokens: DesignTokens,
    is_toggled: bool,
    on_toggle: Option<Box<dyn Fn(bool) -> Message + 'a>>,
}

impl<'a, Message> GlassToggle<'a, Message> {
    /// Creates a new toggle switch reflecting `is_toggled`.
    #[must_use]
    pub fn new(tokens: &DesignTokens, is_toggled: bool) -> Self {
        Self {
            tokens: tokens.clone(),
            is_toggled,
            on_toggle: None,
        }
    }

    /// Attaches a toggle callback. Omitting this renders the switch disabled.
    #[must_use]
    pub fn on_toggle(mut self, callback: impl Fn(bool) -> Message + 'a) -> Self {
        self.on_toggle = Some(Box::new(callback));
        self
    }

    /// Conditionally attaches a toggle callback.
    #[must_use]
    pub fn on_toggle_maybe(mut self, callback: Option<impl Fn(bool) -> Message + 'a>) -> Self {
        self.on_toggle = callback.map(|cb| Box::new(cb) as Box<dyn Fn(bool) -> Message + 'a>);
        self
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GlassToggle<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ToggleState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ToggleState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(SWITCH_WIDTH), Length::Fixed(SWITCH_HEIGHT))
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<ToggleState>();
        let target = if self.is_toggled { 1.0 } else { 0.0 };
        if state.initialized {
            state.progress.set_target(target);
        } else {
            state.initialized = true;
            state.progress.snap_to(target);
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::new(SWITCH_WIDTH, SWITCH_HEIGHT))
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
        let state = tree.state.downcast_mut::<ToggleState>();
        let enabled = self.on_toggle.is_some();
        let target = if self.is_toggled { 1.0 } else { 0.0 };
        if !state.initialized {
            state.initialized = true;
            state.progress.snap_to(target);
        } else if state.progress.set_target(target) {
            shell.request_redraw();
        }

        let bounds = layout.bounds();

        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let active =
                    state.progress.tick(*now) | state.hover.tick(*now) | state.press.tick(*now);
                if active {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = enabled && cursor.is_over(bounds);
                if hovered != state.is_hovered {
                    state.is_hovered = hovered;
                    state.hover.set_target(if hovered { 1.0 } else { 0.0 });
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if enabled && cursor.is_over(bounds) {
                    state.is_pressed = true;
                    state.press.set_target(1.0);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.is_pressed => {
                state.is_pressed = false;
                state.press.set_target(0.0);
                if enabled && cursor.is_over(bounds) {
                    let next = !self.is_toggled;
                    state.progress.set_target(if next { 1.0 } else { 0.0 });
                    if let Some(cb) = &self.on_toggle {
                        shell.publish(cb(next));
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
        if self.on_toggle.is_some() && cursor.is_over(layout.bounds()) {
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

        let state = tree.state.downcast_ref::<ToggleState>();
        let enabled = self.on_toggle.is_some();
        let prog = state.progress.value.clamp(0.0, 1.0);
        let hover = if enabled {
            state.hover.value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let press = if enabled {
            state.press.value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = self.tokens.palette;

        // 1. Recessed pill track transitioning smoothly into sober deep-blue / cyan accent glass.
        let mut track = GlassSurfaceSpec::rail(&self.tokens);
        track.corner_radius = SWITCH_HEIGHT * 0.5;
        track.accent = with_alpha(p.accent, prog * if enabled { 1.0 } else { 0.45 });
        track.opacity = if enabled { 1.0 } else { 0.55 };
        track.hover_t = hover;
        draw_glass(renderer, bounds, viewport, cursor, track);

        // 2. Refractive Liquid Glass droplet thumb that stretches organically when pressed or gliding.
        let base_d = SWITCH_HEIGHT - THUMB_PAD * 2.0;
        let stretch = (press * 5.0 + state.progress.velocity.abs() * 1.4).min(7.5);
        let thumb_w = base_d + stretch;
        let travel = SWITCH_WIDTH - THUMB_PAD * 2.0 - thumb_w;
        let thumb_x = bounds.x + THUMB_PAD + travel * prog;
        let thumb_rect = Rectangle {
            x: thumb_x - 2.0,
            y: bounds.y + THUMB_PAD - 2.0,
            width: thumb_w + 4.0,
            height: base_d + 4.0,
        };

        let mut thumb = GlassSurfaceSpec::droplet(&self.tokens);
        thumb.corner_radius = base_d * 0.5;
        thumb.tint = if enabled {
            Color::from_rgba(1.0, 1.0, 1.0, 0.97)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.60)
        };
        thumb.hover_t = hover;
        thumb.opacity = if enabled { 1.0 } else { 0.65 };
        thumb.inset = 2.0;
        draw_glass(renderer, thumb_rect, viewport, cursor, thumb);
    }
}

impl<'a, Message: 'a> From<GlassToggle<'a, Message>> for Element<'a, Message> {
    fn from(toggle: GlassToggle<'a, Message>) -> Self {
        Self::new(toggle)
    }
}

/// Spring-animated *liquid glass* toggle switch using the theme's sober deep-blue / cyan accent.
#[must_use]
pub fn toggler<'a, Message: 'a>(
    tokens: &DesignTokens,
    is_toggled: bool,
) -> GlassToggle<'a, Message> {
    GlassToggle::new(tokens, is_toggled)
}
