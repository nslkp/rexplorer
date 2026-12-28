//! Spring-animated GPU *liquid glass* button with tactile micro-scale (`0.97` on press),
//! live cursor specular sheen, and semantic glass variants (`Primary`, `Secondary`, `Ghost`, `Destructive`).

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{Color, Element, Event, Length, Padding, Rectangle, Size, Theme, mouse, window};

use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::spring::Spring;
use crate::tokens::{DesignTokens, mix, with_alpha};
use crate::widgets::scale_rect;

/// Semantic button hierarchy rendered in unified *liquid glass*.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    /// Luminous deep-blue / cyan accented *liquid glass* primary action.
    #[default]
    Primary,
    /// Clear refracting *liquid glass* secondary button with dynamic specular bevel.
    Secondary,
    /// Quiet borderless action that materializes into *liquid glass* smoothly on hover.
    Ghost,
    /// Refined crimson *liquid glass* destructive action.
    Destructive,
}

#[derive(Debug)]
struct ButtonState {
    is_hovered: bool,
    is_pressed: bool,
    hover: Spring,
    press: Spring,
    scale: Spring,
}

impl Default for ButtonState {
    fn default() -> Self {
        Self {
            is_hovered: false,
            is_pressed: false,
            hover: Spring::snappy(0.0),
            press: Spring::snappy(0.0),
            scale: Spring::snappy(1.0),
        }
    }
}

/// Spring-animated *liquid glass* button widget.
pub struct GlassButton<'a, Message> {
    tokens: DesignTokens,
    variant: ButtonVariant,
    content: Element<'a, Message>,
    on_press: Option<Message>,
    padding: Padding,
    width: Length,
    height: Length,
    radius: Option<f32>,
}

impl<'a, Message> GlassButton<'a, Message> {
    /// Creates a new *liquid glass* button wrapping `content`.
    #[must_use]
    pub fn new(
        tokens: &DesignTokens,
        content: impl Into<Element<'a, Message>>,
        variant: ButtonVariant,
    ) -> Self {
        Self {
            tokens: tokens.clone(),
            variant,
            content: content.into(),
            on_press: None,
            padding: Padding::from([7.0, 16.0]),
            width: Length::Shrink,
            height: Length::Shrink,
            radius: None,
        }
    }

    /// Overrides the corner radius from [`DesignTokens`].
    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }

    /// Sets the message emitted on click. Leaving this unset renders the button disabled.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Conditionally sets the message emitted on click.
    #[must_use]
    pub fn on_press_maybe(mut self, message: Option<Message>) -> Self {
        self.on_press = message;
        self
    }

    /// Overrides button inner padding.
    #[must_use]
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Sets button width.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets button height.
    #[must_use]
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    fn build_visuals(&self, state: &ButtonState) -> (GlassSurfaceSpec, Color) {
        let p = self.tokens.palette;
        let enabled = self.on_press.is_some();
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

        let mut spec = GlassSurfaceSpec::convex(&self.tokens);
        spec.corner_radius = self.radius.unwrap_or(self.tokens.radius.control());
        spec.hover_t = hover;
        spec.press_t = press;
        spec.bevel_scale = 0.92;
        spec.inset = 2.0;

        let text_color = match self.variant {
            ButtonVariant::Primary => {
                spec.tint = Color::TRANSPARENT;
                spec.accent = with_alpha(p.accent, if enabled { 1.0 } else { 0.40 });
                if enabled {
                    p.on_accent
                } else {
                    with_alpha(p.on_accent, 0.60)
                }
            }
            ButtonVariant::Secondary => {
                spec.tint = if self.tokens.is_dark() {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.10)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.82)
                };
                spec.opacity = if enabled { 1.0 } else { 0.55 };
                if enabled {
                    p.text_primary
                } else {
                    p.text_muted
                }
            }
            ButtonVariant::Ghost => {
                spec.tint = p.surface_hover;
                spec.specular = 0.0;
                spec.inset = 1.0;
                spec.opacity = hover.max(press);
                if enabled {
                    mix(p.text_secondary, p.text_primary, hover)
                } else {
                    p.text_muted
                }
            }
            ButtonVariant::Destructive => {
                spec.tint = Color::TRANSPARENT;
                spec.accent =
                    with_alpha(p.danger, if enabled { 0.16 + hover * 0.74 } else { 0.08 });
                spec.specular *= 0.5;
                if enabled {
                    mix(p.danger, p.on_accent, hover)
                } else {
                    with_alpha(p.danger, 0.50)
                }
            }
        };

        (spec, text_color)
    }
}

impl<Message: Clone> Widget<Message, Theme, iced::Renderer> for GlassButton<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ButtonState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ButtonState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::padded(limits, self.width, self.height, self.padding, |inner| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, inner)
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child_layout) = layout.children().next() {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                child_layout,
                renderer,
                operation,
            );
        }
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
        let state = tree.state.downcast_mut::<ButtonState>();
        let enabled = self.on_press.is_some();
        let bounds = layout.bounds();

        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let active =
                    state.hover.tick(*now) | state.press.tick(*now) | state.scale.tick(*now);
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
                } else if hovered {
                    // Keep dynamic specular cursor glint tracking smoothly across the surface.
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if enabled && cursor.is_over(bounds) {
                    state.is_pressed = true;
                    state.press.set_target(1.0);
                    state.scale.set_target(0.97);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.is_pressed => {
                state.is_pressed = false;
                state.press.set_target(0.0);
                let hovered = enabled && cursor.is_over(bounds);
                state.is_hovered = hovered;
                state.hover.set_target(if hovered { 1.0 } else { 0.0 });
                state.scale.set_target(1.0);
                if hovered && let Some(msg) = self.on_press.clone() {
                    shell.publish(msg);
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
        if self.on_press.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }

        let state = tree.state.downcast_ref::<ButtonState>();
        let (spec, text_color) = self.build_visuals(state);
        let scaled_bounds = scale_rect(bounds, state.scale.value.clamp(0.94, 1.04));

        draw_glass(renderer, scaled_bounds, viewport, cursor, spec);

        if let Some(child_layout) = layout.children().next() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &renderer::Style { text_color },
                child_layout,
                cursor,
                viewport,
            );
        }
    }
}

impl<'a, Message: Clone + 'a> From<GlassButton<'a, Message>> for Element<'a, Message> {
    fn from(btn: GlassButton<'a, Message>) -> Self {
        Self::new(btn)
    }
}

/// Spring-animated GPU *liquid glass* button.
#[must_use]
pub fn button<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    content: impl Into<Element<'a, Message>>,
    variant: ButtonVariant,
) -> GlassButton<'a, Message> {
    GlassButton::new(tokens, content, variant)
}
