//! Spring-animated *liquid glass* context menu with left-aligned crisp vector icons,
//! right-aligned keyboard shortcuts, animated open scale/fade (`0.95 -> 1.0`), and a
//! physically gliding *liquid glass* hover highlight pill sliding smoothly from row to row.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as CoreRenderer, Shell, Widget, layout, renderer, text,
};
use iced::{
    Background, Border, Color, Element, Event, Length, Rectangle, Shadow, Size, Theme, alignment,
    mouse, window,
};
use rexplorer_core::context_menu::{ActionId, MenuAction, MenuItem};

use crate::glass_renderer::{GlassSurfaceSpec, SurfaceMode, draw_glass};
use crate::icons::icon_for_action;
use crate::spring::Spring;
use crate::tokens::{DesignTokens, Typography, mix, with_alpha};
use crate::widgets::{draw_pill_quad, draw_text_line, draw_vector_icon, scale_rect, text_width};

/// Margin reserved around the visible slab for its shadow.
const SHADOW_INSET: f32 = 5.0;
/// Row padding, measured from the widget bounds (5 px inside the visible slab).
const MENU_PAD: f32 = SHADOW_INSET + 5.0;
const MIN_WIDTH: f32 = 180.0;
/// From the edge of a row to its label, and to the end of its shortcut.
const LABEL_LEFT: f32 = 34.0;
const ROW_END: f32 = 10.0;
/// Between a label and its shortcut.
const SHORTCUT_GAP: f32 = 28.0;
const ROW_HEIGHT: f32 = 30.0;
const SEPARATOR_HEIGHT: f32 = 11.0;
const ICON_SIZE: f32 = 15.0;

#[derive(Debug)]
struct MenuState {
    last_generation: u64,
    open_t: Spring,
    highlight_y: Spring,
    highlight_alpha: Spring,
    danger_mix: Spring,
    press_t: Spring,
    hovered_idx: Option<usize>,
    pressed_idx: Option<usize>,
}

impl Default for MenuState {
    fn default() -> Self {
        let mut open = Spring::smooth(0.0);
        open.set_target(1.0);
        Self {
            last_generation: 0,
            open_t: open,
            highlight_y: Spring::smooth(MENU_PAD),
            highlight_alpha: Spring::snappy(0.0),
            danger_mix: Spring::snappy(0.0),
            press_t: Spring::snappy(0.0),
            hovered_idx: None,
            pressed_idx: None,
        }
    }
}

/// Deep *liquid glass* context menu widget with vector icons and gliding hover highlight.
pub struct GlassContextMenu<'a, Message> {
    tokens: DesignTokens,
    items: Vec<MenuItem>,
    on_select: Box<dyn Fn(ActionId) -> Message + 'a>,
    open_generation: u64,
    openness: Option<f32>,
    width: Length,
}

impl<'a, Message> GlassContextMenu<'a, Message> {
    /// Builds a *liquid glass* context menu from `rexplorer-core`'s [`MenuItem`] slice.
    #[must_use]
    pub fn new(
        tokens: &DesignTokens,
        items: &[MenuItem],
        on_select: impl Fn(ActionId) -> Message + 'a,
    ) -> Self {
        Self {
            tokens: tokens.clone(),
            items: items.to_vec(),
            on_select: Box::new(on_select),
            open_generation: 0,
            openness: None,
            width: Length::Fixed(context_menu_size(items).width),
        }
    }

    /// Drives the opening from outside, from `0.0` (hidden) to `1.0`, which also allows closing.
    #[must_use]
    pub fn openness(mut self, t: f32) -> Self {
        self.openness = Some(t);
        self
    }

    /// Sets an open generation token — incrementing this replays the `0.95 -> 1.0` spring open.
    #[must_use]
    pub fn open_generation(mut self, generation: u64) -> Self {
        self.open_generation = generation;
        self
    }

    /// Sets the menu width. By default, the longest line fits exactly.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    fn total_height(&self) -> f32 {
        context_menu_size(&self.items).height
    }

    fn row_y(&self, index: usize) -> f32 {
        let mut y = MENU_PAD;
        for item in self.items.iter().take(index) {
            y += match item {
                MenuItem::Action(_) => ROW_HEIGHT,
                MenuItem::Separator => SEPARATOR_HEIGHT,
            };
        }
        y
    }

    fn action_at(&self, bounds: Rectangle, pos: iced::Point) -> Option<(usize, &MenuAction)> {
        if !bounds.contains(pos) {
            return None;
        }
        let local_y = pos.y - bounds.y;
        let mut cursor_y = MENU_PAD;
        for (idx, item) in self.items.iter().enumerate() {
            match item {
                MenuItem::Action(action) => {
                    if local_y >= cursor_y && local_y < cursor_y + ROW_HEIGHT {
                        return action.enabled.then_some((idx, action));
                    }
                    cursor_y += ROW_HEIGHT;
                }
                MenuItem::Separator => {
                    cursor_y += SEPARATOR_HEIGHT;
                }
            }
        }
        None
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GlassContextMenu<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<MenuState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(MenuState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fixed(self.total_height()))
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<MenuState>();
        if state.last_generation != self.open_generation {
            state.last_generation = self.open_generation;
            state.open_t.snap_to(0.0);
            state.open_t.set_target(1.0);
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let h = self.total_height();
        let size = limits.resolve(self.width, Length::Fixed(h), Size::new(MIN_WIDTH, h));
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
        let state = tree.state.downcast_mut::<MenuState>();
        if state.last_generation != self.open_generation {
            state.last_generation = self.open_generation;
            state.open_t.snap_to(0.0);
            state.open_t.set_target(1.0);
            shell.request_redraw();
        }
        if state.open_t.is_animating()
            && matches!(event, Event::Window(window::Event::Opened { .. }))
        {
            shell.request_redraw();
        }

        let bounds = layout.bounds();

        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let animating = state.open_t.tick(*now)
                    | state.highlight_y.tick(*now)
                    | state.highlight_alpha.tick(*now)
                    | state.danger_mix.tick(*now)
                    | state.press_t.tick(*now);
                if animating {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = cursor
                    .position()
                    .and_then(|pt| self.action_at(bounds, pt))
                    .map(|(idx, action)| (idx, action.destructive));

                let next_idx = hovered.map(|(idx, _)| idx);
                if next_idx != state.hovered_idx {
                    state.hovered_idx = next_idx;
                    if let Some((idx, is_destructive)) = hovered {
                        let target_y = self.row_y(idx);
                        if state.highlight_alpha.value < 0.05 {
                            state.highlight_y.snap_to(target_y);
                        } else {
                            state.highlight_y.set_target(target_y);
                        }
                        state.highlight_alpha.set_target(1.0);
                        state
                            .danger_mix
                            .set_target(if is_destructive { 1.0 } else { 0.0 });
                    } else {
                        state.highlight_alpha.set_target(0.0);
                    }
                    shell.request_redraw();
                } else if hovered.is_some() {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some((idx, _)) = cursor.position().and_then(|pt| self.action_at(bounds, pt))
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
                if let Some((_, action)) =
                    cursor.position().and_then(|pt| self.action_at(bounds, pt))
                {
                    shell.publish((self.on_select)(action.id.clone()));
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
        if cursor
            .position()
            .and_then(|pt| self.action_at(layout.bounds(), pt))
            .is_some()
        {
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

        let state = tree.state.downcast_ref::<MenuState>();
        let open = self.openness.unwrap_or(state.open_t.value).clamp(0.0, 1.0);
        if open <= 0.01 {
            return;
        }

        let scale = 0.95 + 0.05 * open;
        let pop_bounds = scale_rect(bounds, scale);
        let p = self.tokens.palette;

        // 1. Deep elevated Liquid Glass popover shell.
        let mut menu_spec = GlassSurfaceSpec::convex(&self.tokens);
        menu_spec.tint = self.tokens.elevated_surface_color();
        menu_spec.corner_radius = self.tokens.radius.menu();
        menu_spec.blur = (self.tokens.glass.blur_strength * 1.2).min(1.0);
        menu_spec.opacity = open;
        menu_spec.inset = SHADOW_INSET;
        draw_glass(renderer, pop_bounds, viewport, cursor, menu_spec);

        // 2. Physically gliding Liquid Glass hover highlight pill sliding smoothly across rows.
        let hl_alpha = state.highlight_alpha.value.clamp(0.0, 1.0) * open;
        if hl_alpha > 0.02 {
            let danger_t = state.danger_mix.value.clamp(0.0, 1.0);
            let press_t = state.press_t.value.clamp(0.0, 1.0);
            let hl_rect = Rectangle {
                x: pop_bounds.x + MENU_PAD * scale - 1.0,
                y: pop_bounds.y + state.highlight_y.value * scale - 1.0,
                width: (pop_bounds.width - MENU_PAD * 2.0 * scale + 2.0).max(8.0),
                height: ROW_HEIGHT * scale + 2.0,
            };
            let hl_color = mix(p.accent, p.danger, danger_t);
            let mut hl_spec = GlassSurfaceSpec::droplet(&self.tokens);
            hl_spec.mode = SurfaceMode::Convex;
            hl_spec.corner_radius = (self.tokens.radius.menu() - 5.0).max(4.0);
            hl_spec.accent = with_alpha(hl_color, 1.0);
            hl_spec.tint = Color::TRANSPARENT;
            hl_spec.specular = 0.0;
            hl_spec.opacity = hl_alpha;
            hl_spec.press_t = press_t;
            hl_spec.inset = 1.0;
            draw_glass(renderer, hl_rect, viewport, cursor, hl_spec);
        }

        // 3. Crisp vector icons, labels, right-aligned shortcuts, and hairline separators.
        let mut cursor_y = MENU_PAD;
        for (idx, item) in self.items.iter().enumerate() {
            match item {
                MenuItem::Separator => {
                    let sep_y = pop_bounds.y + (cursor_y + SEPARATOR_HEIGHT * 0.5) * scale;
                    let sep_rect = Rectangle {
                        x: pop_bounds.x + (MENU_PAD + 9.0) * scale,
                        y: sep_y,
                        width: (pop_bounds.width - (MENU_PAD + 9.0) * 2.0 * scale).max(2.0),
                        height: 1.0,
                    };
                    renderer.with_layer(*viewport, |r| {
                        draw_pill_quad(
                            r,
                            sep_rect,
                            Background::Color(with_alpha(p.divider, p.divider.a * open)),
                            0.5,
                            Border::default(),
                            Shadow::default(),
                        );
                    });
                    cursor_y += SEPARATOR_HEIGHT;
                }
                MenuItem::Action(action) => {
                    let hovered = state.hovered_idx == Some(idx);
                    self.draw_action_row(
                        renderer, pop_bounds, cursor_y, scale, open, hovered, action, *viewport,
                    );
                    cursor_y += ROW_HEIGHT;
                }
            }
        }
    }
}

impl<Message> GlassContextMenu<'_, Message> {
    #[allow(clippy::too_many_arguments)]
    fn draw_action_row(
        &self,
        renderer: &mut iced::Renderer,
        pop_bounds: Rectangle,
        local_y: f32,
        scale: f32,
        open: f32,
        hovered: bool,
        action: &MenuAction,
        clip: Rectangle,
    ) {
        let p = self.tokens.palette;
        let row_y = pop_bounds.y + local_y * scale;
        let row_h = ROW_HEIGHT * scale;

        let (icon_color, label_color, shortcut_color) = if !action.enabled {
            let disabled = with_alpha(p.text_muted, 0.48 * open);
            (disabled, disabled, with_alpha(p.text_muted, 0.34 * open))
        } else if hovered {
            let on = with_alpha(p.on_accent, open);
            (on, on, with_alpha(p.on_accent, 0.80 * open))
        } else if action.destructive {
            let danger = with_alpha(p.danger, open);
            (danger, danger, with_alpha(p.danger, 0.70 * open))
        } else {
            (
                with_alpha(p.text_secondary, p.text_secondary.a * open),
                with_alpha(p.text_primary, p.text_primary.a * open),
                with_alpha(p.text_muted, p.text_muted.a * open),
            )
        };

        // Left-aligned vector icon.
        let icon_x = pop_bounds.x + (MENU_PAD + 9.0) * scale;
        let icon_dim = ICON_SIZE * scale;
        let icon_rect = Rectangle {
            x: icon_x,
            y: row_y + (row_h - icon_dim) * 0.5,
            width: icon_dim,
            height: icon_dim,
        };
        draw_vector_icon(
            renderer,
            icon_for_action(&action.id),
            icon_color,
            icon_rect,
            clip,
        );

        // Action label.
        let text_left = pop_bounds.x + (MENU_PAD + LABEL_LEFT) * scale;
        let label_rect = Rectangle {
            x: text_left,
            y: row_y,
            width: (pop_bounds.width - (MENU_PAD * 2.0 + LABEL_LEFT) * scale).max(20.0),
            height: row_h,
        };
        draw_text_line(
            renderer,
            action.label.clone(),
            Typography::BODY * scale,
            label_color,
            label_rect,
            text::Alignment::Left,
            alignment::Vertical::Center,
            clip,
        );

        // Right-aligned keyboard shortcut.
        if let Some(shortcut) = &action.shortcut {
            let shortcut_rect = Rectangle {
                x: text_left,
                y: row_y,
                width: (pop_bounds.width - (MENU_PAD * 2.0 + LABEL_LEFT + ROW_END) * scale)
                    .max(20.0),
                height: row_h,
            };
            draw_text_line(
                renderer,
                shortcut.clone(),
                Typography::CAPTION * scale,
                shortcut_color,
                shortcut_rect,
                text::Alignment::Right,
                alignment::Vertical::Center,
                clip,
            );
        }
    }
}

impl<'a, Message: 'a> From<GlassContextMenu<'a, Message>> for Element<'a, Message> {
    fn from(menu: GlassContextMenu<'a, Message>) -> Self {
        Self::new(menu)
    }
}

/// Size of a menu showing `items`, shadow included, to open a window that fits it.
#[must_use]
pub fn context_menu_size(items: &[MenuItem]) -> Size {
    let rows: f32 = items
        .iter()
        .map(|item| match item {
            MenuItem::Action(_) => ROW_HEIGHT,
            MenuItem::Separator => SEPARATOR_HEIGHT,
        })
        .sum();
    let widest = items
        .iter()
        .filter_map(|item| match item {
            MenuItem::Action(action) => Some(action),
            MenuItem::Separator => None,
        })
        .map(|action| {
            let shortcut = action.shortcut.as_ref().map_or(0.0, |shortcut| {
                SHORTCUT_GAP + text_width(shortcut, Typography::CAPTION)
            });
            text_width(&action.label, Typography::BODY) + shortcut
        })
        .fold(0.0, f32::max);
    // One pixel more, against rounding.
    let width = (MENU_PAD * 2.0 + LABEL_LEFT + widest + ROW_END + 1.0).ceil();
    Size::new(width.max(MIN_WIDTH), rows + MENU_PAD * 2.0)
}

/// Spring-animated *liquid glass* context menu with vector icons and gliding hover highlight.
#[must_use]
pub fn context_menu<'a, Message: 'a>(
    tokens: &DesignTokens,
    items: &[MenuItem],
    on_select: impl Fn(ActionId) -> Message + 'a,
) -> GlassContextMenu<'a, Message> {
    GlassContextMenu::new(tokens, items, on_select)
}
