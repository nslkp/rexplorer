//! GPU-refracted *liquid glass* container panels (`glass_panel`, `glass_elevated`, `glass_recessed`)
//! and root window canvas (`window_surface`).

use std::f32::consts::PI;

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget, layout, overlay, renderer};
use iced::widget::{Container, container};
use iced::{
    Background, Border, Color, Element, Event, Gradient, Length, Padding, Radians, Rectangle,
    Shadow, Size, Theme, Vector, gradient, mouse,
};

use crate::glass_renderer::{GlassSurfaceSpec, SurfaceMode, draw_glass};
use crate::tokens::{DesignTokens, Spacing};

/// Visual elevation tier of a [`GlassPanel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTier {
    /// Standard convex *liquid glass* panel.
    Standard,
    /// Deeper, higher-contrast floating glass (popovers, floating hints, dialogs).
    Elevated,
    /// Physically recessed glass tray (toolbars, grouped controls).
    Recessed,
}

/// Part of the opening during which only the glass appears.
const GLASS_FIRST: f32 = 0.4;
/// How far the content slides while opening.
const SLIDE: f32 = 10.0;

fn smooth_step(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Custom Iced widget rendering its background with the unified GPU *liquid glass* shader.
pub struct GlassPanel<'a, Message> {
    tokens: DesignTokens,
    tier: PanelTier,
    content: Element<'a, Message>,
    padding: Padding,
    width: Length,
    height: Length,
    radius_override: Option<f32>,
    inset_override: Option<f32>,
    bleed: Padding,
    reveal: f32,
    reveal_from: f32,
    max_width: f32,
}

impl<'a, Message> GlassPanel<'a, Message> {
    /// Creates a new GPU *liquid glass* panel wrapping `content`.
    #[must_use]
    pub fn new(
        tokens: &DesignTokens,
        tier: PanelTier,
        content: impl Into<Element<'a, Message>>,
    ) -> Self {
        let padding = match tier {
            PanelTier::Standard => Padding::from(Spacing::LG),
            PanelTier::Elevated => Padding::from(8.0),
            PanelTier::Recessed => Padding::from(Spacing::XS),
        };
        Self {
            tokens: tokens.clone(),
            tier,
            content: content.into(),
            padding,
            width: Length::Shrink,
            height: Length::Shrink,
            radius_override: None,
            inset_override: None,
            bleed: Padding::ZERO,
            reveal: 1.0,
            reveal_from: 0.0,
            max_width: f32::INFINITY,
        }
    }

    /// Sets inner padding around the child element.
    #[must_use]
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Sets panel width.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets panel height.
    #[must_use]
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Sets maximum layout width.
    #[must_use]
    pub fn max_width(mut self, max_width: f32) -> Self {
        self.max_width = max_width;
        self
    }

    /// Overrides the corner radius from [`DesignTokens`].
    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius_override = Some(radius);
        self
    }

    /// Overrides the margin kept around the glass for its shadow.
    #[must_use]
    pub fn inset(mut self, inset: f32) -> Self {
        self.inset_override = Some(inset);
        self
    }

    /// Draws the glass past the edges of the panel, so that its rim only shows on the others. For
    /// a bar resting against the edge of the screen.
    #[must_use]
    pub fn bleed(mut self, bleed: impl Into<Padding>) -> Self {
        self.bleed = bleed.into();
        self
    }

    /// Opens the panel: invisible at `t = 0`, complete at `t = 1`. The glass comes first, then its
    /// content. `from` is the fixed line, from `0.0` (top edge) to `1.0` (bottom edge).
    #[must_use]
    pub fn reveal(mut self, t: f32, from: f32) -> Self {
        self.reveal = t.clamp(0.0, 1.0);
        self.reveal_from = from.clamp(0.0, 1.0);
        self
    }

    /// Where the glass is drawn at this point of the opening.
    fn glass_bounds(&self, bounds: Rectangle) -> Rectangle {
        let scale = 0.92 + 0.08 * self.reveal;
        let (width, height) = (bounds.width * scale, bounds.height * scale);
        Rectangle {
            x: bounds.x + (bounds.width - width) * 0.5 - self.bleed.left,
            y: bounds.y + (bounds.height - height) * self.reveal_from - self.bleed.top,
            width: width + self.bleed.left + self.bleed.right,
            height: height + self.bleed.top + self.bleed.bottom,
        }
    }

    fn surface_spec(&self) -> GlassSurfaceSpec {
        let mut spec = match self.tier {
            PanelTier::Standard => {
                let mut s = GlassSurfaceSpec::convex(&self.tokens);
                s.inset = 4.0;
                s
            }
            PanelTier::Elevated => {
                let mut s = GlassSurfaceSpec::convex(&self.tokens);
                s.tint = self.tokens.elevated_surface_color();
                s.corner_radius = self.tokens.radius.menu();
                s.blur = (self.tokens.glass.blur_strength * 1.15).min(1.0);
                s.inset = 5.0;
                s
            }
            PanelTier::Recessed => {
                let mut s = GlassSurfaceSpec::recessed(&self.tokens);
                s.mode = SurfaceMode::Recessed;
                s.inset = 1.0;
                s
            }
        };
        if let Some(r) = self.radius_override {
            spec.corner_radius = r;
        }
        if let Some(inset) = self.inset_override {
            spec.inset = inset;
        }
        spec.opacity = smooth_step(self.reveal / GLASS_FIRST);
        spec
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GlassPanel<'_, Message> {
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
        let limits = limits.max_width(self.max_width);
        layout::padded(&limits, self.width, self.height, self.padding, |inner| {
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
        operation.container(None, layout.bounds());
        operation.traverse(&mut |op| {
            if let Some(child_layout) = layout.children().next() {
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    child_layout,
                    renderer,
                    op,
                );
            }
        });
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
        if let Some(child_layout) = layout.children().next() {
            self.content.as_widget_mut().update(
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
                self.content.as_widget().mouse_interaction(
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
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if self.reveal <= 0.01 {
            return;
        }
        let bounds = self.glass_bounds(layout.bounds());
        let spec = self.surface_spec();
        if bounds.intersects(viewport) {
            draw_glass(renderer, bounds, viewport, cursor, spec.clone());
        }

        let shown = smooth_step((self.reveal - GLASS_FIRST) / (1.0 - GLASS_FIRST));
        let Some(child_layout) = layout.children().next().filter(|_| shown > 0.0) else {
            return;
        };
        // Iced paints a layer's quads before its GPU primitives; without a layer of its own the
        // content's separators and badges would end up underneath the glass.
        renderer.with_layer(*viewport, |renderer| {
            let slide = (2.0 * self.reveal_from - 1.0) * SLIDE * (1.0 - shown);
            renderer.with_translation(Vector::new(0.0, slide), |renderer| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    &renderer::Style {
                        text_color: self.tokens.palette.text_primary,
                    },
                    child_layout,
                    cursor,
                    viewport,
                );
            });
        });
        if shown < 1.0 {
            // Iced cannot fade a whole tree. The same glass over it makes the content sink in.
            let veil = GlassSurfaceSpec {
                opacity: 1.0 - shown,
                ..spec
            };
            renderer.with_layer(*viewport, |renderer| {
                draw_glass(renderer, bounds, viewport, cursor, veil);
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let child_layout = layout.children().next()?;
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<GlassPanel<'a, Message>> for Element<'a, Message> {
    fn from(panel: GlassPanel<'a, Message>) -> Self {
        Self::new(panel)
    }
}

/// Standard convex *liquid glass* panel refracting the live backdrop behind its coordinates.
#[must_use]
pub fn glass_panel<'a, Message: 'a>(
    tokens: &DesignTokens,
    content: impl Into<Element<'a, Message>>,
) -> GlassPanel<'a, Message> {
    GlassPanel::new(tokens, PanelTier::Standard, content)
}

/// Elevated *liquid glass* floating surface (popovers, overlays, floating badges).
#[must_use]
pub fn glass_elevated<'a, Message: 'a>(
    tokens: &DesignTokens,
    content: impl Into<Element<'a, Message>>,
) -> GlassPanel<'a, Message> {
    GlassPanel::new(tokens, PanelTier::Elevated, content)
}

/// Physically recessed *liquid glass* tray (toolbars, grouped controls).
#[must_use]
pub fn glass_recessed<'a, Message: 'a>(
    tokens: &DesignTokens,
    content: impl Into<Element<'a, Message>>,
) -> GlassPanel<'a, Message> {
    GlassPanel::new(tokens, PanelTier::Recessed, content)
}

/// Root canvas for a window's content.
///
/// Paints nothing over glass (the veil comes from [`crate::theme::window_style`]) and a calm
/// vertical gradient when glass is disabled.
pub fn window_surface<'a, Message: 'a>(
    tokens: &DesignTokens,
    content: impl Into<Element<'a, Message>>,
) -> Container<'a, Message> {
    let p = tokens.palette;
    let transparent = tokens.glass.enabled;
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme: &Theme| {
            let (top, bottom) = if transparent {
                (Color::TRANSPARENT, Color::TRANSPARENT)
            } else {
                (p.window_solid, p.window_solid_bottom)
            };

            let bg = Background::Gradient(Gradient::Linear(
                gradient::Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(1.0, bottom),
            ));

            container::Style {
                text_color: Some(p.text_primary),
                background: Some(bg),
                border: Border::default(),
                shadow: Shadow::default(),
                snap: true,
            }
        })
}
