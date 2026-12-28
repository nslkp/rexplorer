//! Spring-animated *liquid glass* text & Spotlight search input.
//!
//! Renders a physically recessed GPU *liquid glass* capsule around Iced's native [`TextInput`]
//! (preserving full clipboard, IME, caret, and selection fidelity) with a crisp vector leading
//! icon, smooth spring focus halo, and subtle optical ripple pulse on every keystroke.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::widget::{TextInput, text_input as iced_input};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Size, Theme, keyboard,
    mouse, window,
};

use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::icons::Icon;
use crate::spring::Spring;
use crate::tokens::{DesignTokens, RadiusTokens, Typography, mix, with_alpha};
use crate::widgets::draw_vector_icon;

#[derive(Debug)]
struct InputState {
    is_focused: bool,
    is_hovered: bool,
    focus: Spring,
    hover: Spring,
    pulse: Spring,
    last_value: String,
    initialized: bool,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            is_focused: false,
            is_hovered: false,
            focus: Spring::snappy(0.0),
            hover: Spring::snappy(0.0),
            pulse: Spring::snappy(0.0),
            last_value: String::new(),
            initialized: false,
        }
    }
}

/// Identifier of the field built by [`search_input`], to focus it.
pub const SEARCH_INPUT_ID: &str = "rexplorer-search";

/// Recessed *liquid glass* text & search input widget with spring focus & typing feedback.
pub struct GlassInput<'a, Message> {
    tokens: DesignTokens,
    value_snapshot: String,
    placeholder: String,
    icon: Option<Icon>,
    pill: bool,
    enabled: bool,
    id: Option<&'static str>,
    secret: bool,
    inner: Element<'a, Message>,
    width: Length,
}

impl<'a, Message: Clone + 'a> GlassInput<'a, Message> {
    /// Creates a recessed *liquid glass* text input (call `.on_input(...)` to enable editing).
    #[must_use]
    pub fn new(tokens: &DesignTokens, placeholder: &str, value: &str) -> Self {
        let inner = build_inner_input(tokens, placeholder, value, None, None, None);
        Self {
            tokens: tokens.clone(),
            value_snapshot: value.to_owned(),
            placeholder: placeholder.to_owned(),
            icon: None,
            pill: false,
            enabled: false,
            id: None,
            secret: false,
            inner: inner.into(),
            width: Length::Fill,
        }
    }

    /// Creates a pill-shaped Spotlight search input with a crisp leading vector magnifying glass.
    #[must_use]
    pub fn search(
        tokens: &DesignTokens,
        placeholder: &str,
        value: &str,
        on_input: impl Fn(String) -> Message + 'a,
    ) -> Self {
        let on_in: Box<dyn Fn(String) -> Message + 'a> = Box::new(on_input);
        let inner = build_inner_input(
            tokens,
            placeholder,
            value,
            Some(Icon::Search),
            Some(on_in),
            None,
        )
        .id(SEARCH_INPUT_ID);
        Self {
            tokens: tokens.clone(),
            value_snapshot: value.to_owned(),
            placeholder: placeholder.to_owned(),
            icon: Some(Icon::Search),
            pill: true,
            enabled: true,
            id: None,
            secret: false,
            inner: inner.into(),
            width: Length::Fill,
        }
    }

    /// Names the field, to focus it. Comes before the callbacks.
    #[must_use]
    pub fn id(mut self, id: &'static str) -> Self {
        self.id = Some(id);
        self
    }

    /// Hides what is typed. Comes before the callbacks.
    #[must_use]
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    fn finish(&self, input: TextInput<'a, Message>) -> Element<'a, Message> {
        let input = input.secure(self.secret);
        match self.id {
            Some(id) => input.id(id).into(),
            None => input.into(),
        }
    }

    /// Attaches a value-change callback, enabling interactive editing.
    #[must_use]
    pub fn on_input(mut self, callback: impl Fn(String) -> Message + 'a) -> Self {
        self.enabled = true;
        let on_in: Box<dyn Fn(String) -> Message + 'a> = Box::new(callback);
        let input = build_inner_input(
            &self.tokens,
            &self.placeholder,
            &self.value_snapshot,
            self.icon,
            Some(on_in),
            None,
        );
        self.inner = self.finish(input);
        self
    }

    /// Attaches both `on_input` and `on_submit` callbacks.
    #[must_use]
    pub fn on_input_and_submit(
        mut self,
        on_input: impl Fn(String) -> Message + 'a,
        on_submit: Message,
    ) -> Self {
        self.enabled = true;
        let on_in: Box<dyn Fn(String) -> Message + 'a> = Box::new(on_input);
        let input = build_inner_input(
            &self.tokens,
            &self.placeholder,
            &self.value_snapshot,
            self.icon,
            Some(on_in),
            Some(on_submit),
        );
        self.inner = self.finish(input);
        self
    }

    /// Sets the input width.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }
}

fn build_inner_input<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    placeholder: &str,
    value: &str,
    icon: Option<Icon>,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_submit: Option<Message>,
) -> TextInput<'a, Message> {
    let p = tokens.palette;
    let left_pad = if icon.is_some() { 38.0 } else { 14.0 };
    let mut input = iced_input(placeholder, value)
        .padding(Padding {
            top: 7.0,
            right: 14.0,
            bottom: 7.0,
            left: left_pad,
        })
        .size(Typography::BODY)
        .width(Length::Fill)
        .style(move |_theme: &Theme, status: iced_input::Status| {
            let (value_color, placeholder_color) = match status {
                iced_input::Status::Disabled => (
                    with_alpha(p.text_muted, 0.72),
                    with_alpha(p.text_muted, 0.45),
                ),
                iced_input::Status::Focused { .. } => {
                    (p.text_primary, with_alpha(p.text_muted, 0.65))
                }
                iced_input::Status::Active | iced_input::Status::Hovered => {
                    (p.text_primary, p.text_muted)
                }
            };
            iced_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: p.text_muted,
                placeholder: placeholder_color,
                value: value_color,
                selection: with_alpha(p.accent, 0.36),
            }
        });

    if let Some(cb) = on_input {
        input = input.on_input(cb);
    }
    if let Some(msg) = on_submit {
        input = input.on_submit(msg);
    }
    input
}

impl<Message: Clone> Widget<Message, Theme, iced::Renderer> for GlassInput<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<InputState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(InputState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
        let state = tree.state.downcast_mut::<InputState>();
        if !state.initialized {
            state.initialized = true;
            state.last_value.clone_from(&self.value_snapshot);
        } else if state.last_value != self.value_snapshot {
            state.last_value.clone_from(&self.value_snapshot);
            state.pulse.snap_to(1.0);
            state.pulse.set_target(0.0);
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let child_limits = limits.width(self.width);
        let child_node =
            self.inner
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &child_limits);
        let size = child_node.size();
        layout::Node::with_children(size, vec![child_node])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child_layout) = layout.children().next() {
            self.inner.as_widget_mut().operate(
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
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<InputState>();
        let bounds = layout.bounds();

        if !state.initialized {
            state.initialized = true;
            state.last_value.clone_from(&self.value_snapshot);
        } else if state.last_value != self.value_snapshot {
            state.last_value.clone_from(&self.value_snapshot);
            state.pulse.snap_to(1.0);
            state.pulse.set_target(0.0);
            shell.request_redraw();
        }

        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let animating =
                    state.focus.tick(*now) | state.hover.tick(*now) | state.pulse.tick(*now);
                if animating {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = self.enabled && cursor.is_over(bounds);
                if hovered != state.is_hovered {
                    state.is_hovered = hovered;
                    state.hover.set_target(if hovered { 1.0 } else { 0.0 });
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let inside = self.enabled && cursor.is_over(bounds);
                if inside != state.is_focused {
                    state.is_focused = inside;
                    state.focus.set_target(if inside { 1.0 } else { 0.0 });
                    shell.request_redraw();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) if state.is_focused => {
                if matches!(
                    key,
                    keyboard::Key::Named(keyboard::key::Named::Escape | keyboard::key::Named::Tab)
                ) {
                    state.is_focused = false;
                    state.focus.set_target(0.0);
                    shell.request_redraw();
                }
            }
            _ => {}
        }

        if let Some(child_layout) = layout.children().next() {
            self.inner.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        layout
            .children()
            .next()
            .map_or(mouse::Interaction::default(), |child_layout| {
                self.inner.as_widget().mouse_interaction(
                    &tree.children[0],
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            })
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }

        let state = tree.state.downcast_ref::<InputState>();
        let p = self.tokens.palette;
        let focus = state.focus.value.clamp(0.0, 1.0);
        let hover = state.hover.value.clamp(0.0, 1.0);
        let pulse = state.pulse.value.clamp(0.0, 1.0);

        // 1. Unified GPU recessed Liquid Glass capsule with spring focus halo & typing ripple.
        let mut spec = GlassSurfaceSpec::recessed(&self.tokens);
        spec.corner_radius = if self.pill {
            RadiusTokens::pill().min(bounds.height * 0.5)
        } else {
            self.tokens.radius.control()
        };
        spec.accent = with_alpha(p.accent_top, 0.0);
        if !self.tokens.is_dark() {
            // Fields read as paper on light glass, not as gray wells.
            spec.tint = Color::from_rgba(1.0, 1.0, 1.0, 0.72);
        }
        spec.focus_t = focus;
        spec.hover_t = hover;
        spec.pulse_t = pulse;
        spec.opacity = if self.enabled { 1.0 } else { 0.58 };
        draw_glass(renderer, bounds, viewport, cursor, spec);

        // 2. Crisp leading vector icon smoothly tinting toward theme accent on focus.
        if let Some(icon) = self.icon {
            let icon_size = 15.0 + pulse * 1.4;
            let icon_rect = Rectangle {
                x: bounds.x + 14.0 - (icon_size - 15.0) * 0.5,
                y: bounds.y + (bounds.height - icon_size) * 0.5,
                width: icon_size,
                height: icon_size,
            };
            let icon_color = mix(p.text_muted, p.accent_top, focus * 0.85);
            draw_vector_icon(renderer, icon, icon_color, icon_rect, *viewport);
        }

        // 3. Native Iced TextInput text, caret, selection & placeholder.
        if let Some(child_layout) = layout.children().next() {
            self.inner.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
        }
    }
}

impl<'a, Message: Clone + 'a> From<GlassInput<'a, Message>> for Element<'a, Message> {
    fn from(input: GlassInput<'a, Message>) -> Self {
        Self::new(input)
    }
}

/// Recessed *liquid glass* text input with spring focus halo and subtle typing ripple.
#[must_use]
pub fn text_input<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    placeholder: &str,
    value: &str,
) -> GlassInput<'a, Message> {
    GlassInput::new(tokens, placeholder, value)
}

/// Pill-shaped Spotlight *liquid glass* search bar with leading vector magnifying glass.
#[must_use]
pub fn search_input<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    placeholder: &str,
    value: &str,
    on_input: impl Fn(String) -> Message + 'a,
) -> GlassInput<'a, Message> {
    GlassInput::search(tokens, placeholder, value, on_input)
}

/// Compact field that replaces a label while it is edited, such as a file name.
#[must_use]
pub fn inline_input<'a, Message: Clone + 'a>(
    tokens: &DesignTokens,
    id: &'static str,
    value: &str,
    on_input: impl Fn(String) -> Message + 'a,
    on_submit: Message,
) -> TextInput<'a, Message> {
    let p = tokens.palette;
    let radius = tokens.radius.sm();
    let fill = if tokens.is_dark() {
        Color::from_rgba(0.0, 0.0, 0.0, 0.35)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.85)
    };
    iced_input("", value)
        .id(id)
        .size(Typography::BODY)
        .padding([3.0, 7.0])
        .width(Length::Fill)
        .on_input(on_input)
        .on_submit(on_submit)
        .style(move |_: &Theme, _| iced_input::Style {
            background: Background::Color(fill),
            border: Border {
                color: p.accent,
                width: 1.0,
                radius: radius.into(),
            },
            icon: p.text_muted,
            placeholder: p.text_muted,
            value: p.text_primary,
            selection: with_alpha(p.accent, 0.45),
        })
}
