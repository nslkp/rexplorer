//! Visual design tokens for Rexplorer's *liquid glass* design system.
//!
//! Designed around crystal-clear optical glass (low tint opacity, whisper-thin hairline edges,
//! high-contrast typography, physical rim refraction, and delicate chromatic dispersion) —
//! aligned directly with `rexplorer-core` (`ThemeMode`, `GlassConfig`, `WindowFrameTheme`).

use iced::{Color, Font, font};
use rexplorer_core::config::{GlassConfig, RexplorerConfig, ThemeMode};
use rexplorer_core::dwm::{BackdropType, CornerPreference};
use rexplorer_core::window_frames::{RgbColor, WindowFrameTheme};

use crate::backdrop::BackdropTexture;

/// Concrete light/dark appearance resolved from [`ThemeMode`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResolvedTheme {
    /// Deep luminous obsidian glass.
    #[default]
    Dark,
    /// Clear sunlit crystal glass.
    Light,
}

impl ResolvedTheme {
    /// Resolves a [`ThemeMode`] into a concrete appearance (defaulting `System` to `Dark`).
    #[must_use]
    pub const fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::System | ThemeMode::Dark => Self::Dark,
            ThemeMode::Light => Self::Light,
        }
    }

    /// Converts back to a [`ThemeMode`] for persistence.
    #[must_use]
    pub const fn to_mode(self) -> ThemeMode {
        match self {
            Self::Dark => ThemeMode::Dark,
            Self::Light => ThemeMode::Light,
        }
    }

    /// Returns `true` when dark mode is active.
    #[must_use]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

/// Consistent 4 px spatial rhythm.
pub struct Spacing;

impl Spacing {
    /// 4 px — tight inline spacing.
    pub const XS: f32 = 4.0;
    /// 8 px — compact control spacing.
    pub const SM: f32 = 8.0;
    /// 12 px — default group spacing.
    pub const MD: f32 = 12.0;
    /// 16 px — generous panel padding.
    pub const LG: f32 = 16.0;
    /// 24 px — section breathing room.
    pub const XL: f32 = 24.0;
    /// 32 px — major layout separation.
    pub const XXL: f32 = 32.0;
}

/// Crisp desktop typography scale.
pub struct Typography;

impl Typography {
    /// System interface typeface.
    pub const FONT: Font = Font::with_name("Segoe UI");
    /// Semibold cut for titles and headings.
    pub const FONT_STRONG: Font = Font {
        weight: font::Weight::Semibold,
        ..Self::FONT
    };
    /// 26 px — display title.
    pub const DISPLAY: f32 = 26.0;
    /// 20 px — window / view title.
    pub const TITLE: f32 = 20.0;
    /// 13.5 px — section title (semibold).
    pub const HEADING: f32 = 13.5;
    /// 13 px — default body & control label.
    pub const BODY: f32 = 13.0;
    /// 12 px — captions, readouts, shortcuts.
    pub const CAPTION: f32 = 12.0;
    /// 11 px — compact badges.
    pub const MICRO: f32 = 11.0;
}

/// Dynamic corner radii scaled proportionally from a base `card` radius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadiusTokens {
    /// Primary lens / panel corner radius (default `16.0`).
    pub card: f32,
}

impl Default for RadiusTokens {
    fn default() -> Self {
        Self { card: 16.0 }
    }
}

impl RadiusTokens {
    /// Creates radius tokens from a base card radius clamped to `[0.0, 36.0]`.
    #[must_use]
    pub const fn new(card: f32) -> Self {
        Self {
            card: card.clamp(0.0, 36.0),
        }
    }

    /// Menu rows and small pills.
    #[must_use]
    pub fn sm(self) -> f32 {
        (self.card * 0.36).clamp(0.0, 12.0)
    }

    /// Buttons and input fields.
    #[must_use]
    pub fn control(self) -> f32 {
        (self.card * 0.50).clamp(0.0, 16.0)
    }

    /// Context menus and floating popovers.
    #[must_use]
    pub fn menu(self) -> f32 {
        (self.card * 0.72).clamp(0.0, 22.0)
    }

    /// Full pill capsule.
    #[must_use]
    pub const fn pill() -> f32 {
        999.0
    }
}

/// Physical optical parameters driving both native DWM backdrops and the WGSL *liquid glass* shader.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTokens {
    /// Enables DWM backdrop transparency and optical glass effects.
    pub enabled: bool,
    /// Native Windows 11 DWM backdrop material (`Acrylic`, `Mica`, `Tabbed`, `None`).
    pub backdrop: BackdropType,
    /// Native Windows 11 DWM corner preference.
    pub corners: CornerPreference,
    /// Opacity of the root window veil drawn over the live desktop (`0.0..=1.0`).
    ///
    /// This is what keeps text legible over a bright wallpaper; lower it for clearer glass.
    pub veil_opacity: f32,
    /// Tint opacity of glass panels (`0.0..=0.85`). Kept low for crystal clarity.
    pub surface_opacity: f32,
    /// Opacity of elevated popovers & context menus (`0.35..=0.95`) for instant legibility.
    pub elevated_opacity: f32,
    /// Optical rim refraction / lens bending strength (`0.0..=1.0`).
    pub refraction_strength: f32,
    /// Chromatic RGB dispersion & thin-film soap-bubble iridescence (`0.0..=1.0`).
    pub dispersion_strength: f32,
    /// Directional specular edge sheen & cursor reflection (`0.0..=1.0`).
    pub specular_strength: f32,
    /// Optical frost blur radius behind the glass (`0.0..=1.0`).
    pub blur_strength: f32,
    /// Fine optical micro-grain to eliminate banding (`0.0..=0.05`).
    pub grain_strength: f32,
}

impl Default for GlassTokens {
    fn default() -> Self {
        Self {
            enabled: true,
            backdrop: BackdropType::Acrylic,
            corners: CornerPreference::Round,
            veil_opacity: 0.36,
            surface_opacity: 0.06,
            elevated_opacity: 0.92,
            refraction_strength: 0.70,
            dispersion_strength: 0.30,
            specular_strength: 0.70,
            blur_strength: 0.45,
            grain_strength: 0.010,
        }
    }
}

impl GlassTokens {
    /// Resets the opacities that depend on light/dark polarity.
    const fn apply_polarity(&mut self, mode: ResolvedTheme) {
        let (veil, surface) = if mode.is_dark() {
            (0.36, 0.06)
        } else {
            (0.40, 0.46)
        };
        self.veil_opacity = veil;
        self.surface_opacity = surface;
    }

    /// Synchronizes [`GlassTokens`] with `rexplorer-core`'s [`GlassConfig`].
    #[must_use]
    pub fn from_core(glass: &GlassConfig) -> Self {
        Self {
            enabled: glass.enabled,
            backdrop: if glass.enabled {
                glass.backdrop
            } else {
                BackdropType::None
            },
            corners: glass.corners,
            ..Self::default()
        }
    }
}

/// High-contrast native color palette calibrated for crystal glass in dark & light modes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Root window veil RGB (alpha taken from [`GlassTokens::veil_opacity`]).
    pub window_tint: Color,
    /// Solid canvas fallback top color when `BackdropType::None` is active.
    pub window_solid: Color,
    /// Solid canvas fallback bottom color for subtle ambient depth.
    pub window_solid_bottom: Color,
    /// Base RGB of translucent glass surfaces (alpha taken from [`GlassTokens`]).
    pub surface_base: Color,
    /// Subtle inner top highlight wash for tactile glass relief (`rgba(255,255,255,0.08..0.14)`).
    pub surface_top_highlight: Color,
    /// Base RGB of elevated popovers / context menus.
    pub surface_elevated_base: Color,
    /// Recessed track / input top fill (subtle inner shadow).
    pub surface_recessed: Color,
    /// Recessed track / input bottom fill.
    pub surface_recessed_bottom: Color,
    /// Subtle hover wash.
    pub surface_hover: Color,
    /// Subtle pressed wash.
    pub surface_pressed: Color,
    /// Whisper-thin resting border (never chalky opaque white).
    pub border_subtle: Color,
    /// Delicate optical specular hairline highlight.
    pub border_specular: Color,
    /// Subtle divider hairline.
    pub divider: Color,
    /// Soft ambient elevation shadow.
    pub shadow: Color,
    /// Primary crisp foreground text.
    pub text_primary: Color,
    /// Secondary descriptive text.
    pub text_secondary: Color,
    /// Muted captions & keyboard shortcuts.
    pub text_muted: Color,
    /// Primary sober deep-blue / cyan accent (mid).
    pub accent: Color,
    /// Lighter top edge of the accent gradient.
    pub accent_top: Color,
    /// Deeper bottom edge of the accent gradient.
    pub accent_bottom: Color,
    /// Hovered accent.
    pub accent_hover: Color,
    /// Pressed accent.
    pub accent_pressed: Color,
    /// Text on solid accent fills.
    pub on_accent: Color,
    /// Semantic success green.
    pub success: Color,
    /// Semantic warning amber (echoes Rexplorer's mark).
    pub warning: Color,
    /// Semantic destructive red.
    pub danger: Color,
    /// Hovered destructive red.
    pub danger_hover: Color,
}

impl Palette {
    /// Neutral graphite palette: surfaces are thin white washes, so the desktop sets the hue.
    #[must_use]
    pub const fn dark() -> Self {
        Self {
            window_tint: Color::from_rgb(0.110, 0.110, 0.118),
            window_solid: Color::from_rgb(0.118, 0.118, 0.125),
            window_solid_bottom: Color::from_rgb(0.098, 0.098, 0.106),
            surface_base: Color::WHITE,
            surface_top_highlight: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            surface_elevated_base: Color::from_rgb(0.157, 0.157, 0.169),
            surface_recessed: Color::from_rgba(0.0, 0.0, 0.0, 0.26),
            surface_recessed_bottom: Color::from_rgba(0.0, 0.0, 0.0, 0.20),
            surface_hover: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
            surface_pressed: Color::from_rgba(1.0, 1.0, 1.0, 0.11),
            border_subtle: Color::from_rgba(1.0, 1.0, 1.0, 0.09),
            border_specular: Color::from_rgba(1.0, 1.0, 1.0, 0.20),
            divider: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
            shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.40),
            text_primary: Color::from_rgba(1.0, 1.0, 1.0, 0.95),
            text_secondary: Color::from_rgba(1.0, 1.0, 1.0, 0.68),
            text_muted: Color::from_rgba(1.0, 1.0, 1.0, 0.46),
            accent: Color::from_rgb(0.039, 0.478, 0.969),
            accent_top: Color::from_rgb(0.251, 0.612, 1.0),
            accent_bottom: Color::from_rgb(0.0, 0.392, 0.839),
            accent_hover: Color::from_rgb(0.161, 0.557, 1.0),
            accent_pressed: Color::from_rgb(0.0, 0.369, 0.788),
            on_accent: Color::WHITE,
            success: Color::from_rgb(0.188, 0.820, 0.345),
            warning: Color::from_rgb(1.0, 0.690, 0.125),
            danger: Color::from_rgb(1.0, 0.271, 0.227),
            danger_hover: Color::from_rgb(1.0, 0.373, 0.333),
        }
    }

    /// Neutral light palette: white glass, near-black ink.
    #[must_use]
    pub const fn light() -> Self {
        Self {
            window_tint: Color::from_rgb(0.957, 0.957, 0.965),
            window_solid: Color::from_rgb(0.957, 0.957, 0.965),
            window_solid_bottom: Color::from_rgb(0.925, 0.925, 0.937),
            surface_base: Color::WHITE,
            surface_top_highlight: Color::from_rgba(1.0, 1.0, 1.0, 0.90),
            surface_elevated_base: Color::from_rgb(0.984, 0.984, 0.988),
            surface_recessed: Color::from_rgba(0.0, 0.0, 0.0, 0.075),
            surface_recessed_bottom: Color::from_rgba(0.0, 0.0, 0.0, 0.05),
            surface_hover: Color::from_rgba(0.0, 0.0, 0.0, 0.045),
            surface_pressed: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            border_subtle: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            border_specular: Color::from_rgba(0.0, 0.0, 0.0, 0.13),
            divider: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.14),
            text_primary: Color::from_rgba(0.0, 0.0, 0.0, 0.88),
            text_secondary: Color::from_rgba(0.0, 0.0, 0.0, 0.62),
            text_muted: Color::from_rgba(0.0, 0.0, 0.0, 0.48),
            accent: Color::from_rgb(0.0, 0.443, 0.929),
            accent_top: Color::from_rgb(0.0, 0.443, 0.929),
            accent_bottom: Color::from_rgb(0.0, 0.353, 0.761),
            accent_hover: Color::from_rgb(0.082, 0.502, 0.969),
            accent_pressed: Color::from_rgb(0.0, 0.337, 0.722),
            on_accent: Color::WHITE,
            success: Color::from_rgb(0.098, 0.533, 0.220),
            warning: Color::from_rgb(0.690, 0.380, 0.0),
            danger: Color::from_rgb(0.843, 0.153, 0.125),
            danger_hover: Color::from_rgb(0.906, 0.227, 0.196),
        }
    }

    /// Returns the calibrated palette for `theme`.
    #[must_use]
    pub const fn for_theme(theme: ResolvedTheme) -> Self {
        match theme {
            ResolvedTheme::Dark => Self::dark(),
            ResolvedTheme::Light => Self::light(),
        }
    }

    /// Syncs accent colors with `rexplorer-core`'s [`WindowFrameTheme`].
    #[must_use]
    pub fn with_accent(mut self, rgb: RgbColor) -> Self {
        let base = rgb_to_color(rgb);
        self.accent = base;
        self.accent_top = mix(base, Color::WHITE, 0.18);
        self.accent_bottom = mix(base, Color::BLACK, 0.16);
        self.accent_hover = mix(base, Color::WHITE, 0.14);
        self.accent_pressed = mix(base, Color::BLACK, 0.18);
        self
    }
}

/// Complete, live-tunable token set shared across all `rexplorer-ui` widgets and GPU shaders.
#[derive(Debug, Clone)]
pub struct DesignTokens {
    /// Active light/dark polarity.
    pub mode: ResolvedTheme,
    /// Calibrated color palette.
    pub palette: Palette,
    /// Proportional corner radii.
    pub radius: RadiusTokens,
    /// Optical glass and native DWM parameters.
    pub glass: GlassTokens,
    /// Optional live backdrop image sampled by every *liquid glass* widget for real optical refraction.
    pub backdrop: Option<BackdropTexture>,
}

impl Default for DesignTokens {
    fn default() -> Self {
        Self::new(ResolvedTheme::Dark)
    }
}

impl DesignTokens {
    /// Creates tuned *liquid glass* defaults for `mode`.
    #[must_use]
    pub fn new(mode: ResolvedTheme) -> Self {
        let mut glass = GlassTokens::default();
        glass.apply_polarity(mode);
        Self {
            mode,
            palette: Palette::for_theme(mode),
            radius: RadiusTokens::default(),
            glass,
            backdrop: None,
        }
    }

    /// Builds tokens from `rexplorer-core`'s global [`RexplorerConfig`].
    #[must_use]
    pub fn from_core_config(config: &RexplorerConfig) -> Self {
        Self::from_parts(config.theme, &config.glass, &config.window_frames)
    }

    /// Builds tokens from individual `rexplorer-core` config sections.
    #[must_use]
    pub fn from_parts(
        theme: ThemeMode,
        glass_cfg: &GlassConfig,
        frames: &WindowFrameTheme,
    ) -> Self {
        let mode = match frames.dark_mode {
            Some(true) => ResolvedTheme::Dark,
            Some(false) => ResolvedTheme::Light,
            None => ResolvedTheme::from_mode(theme),
        };

        let mut palette = Palette::for_theme(mode);
        if let Some(accent) = frames.accent_color {
            palette = palette.with_accent(accent);
        }

        let mut glass = GlassTokens::from_core(glass_cfg);
        glass.apply_polarity(mode);

        let radius = match glass.corners {
            CornerPreference::DoNotRound => RadiusTokens::new(0.0),
            CornerPreference::RoundSmall => RadiusTokens::new(10.0),
            CornerPreference::Default | CornerPreference::Round => RadiusTokens::default(),
        };

        Self {
            mode,
            palette,
            radius,
            glass,
            backdrop: None,
        }
    }

    /// Attaches a live [`BackdropTexture`] so every glass widget refracts the active scene.
    #[must_use]
    pub fn with_backdrop(mut self, backdrop: BackdropTexture) -> Self {
        self.backdrop = Some(backdrop);
        self
    }

    /// Switches light/dark mode, keeping optical settings but resetting polarity-bound opacities.
    pub fn set_mode(&mut self, mode: ResolvedTheme) {
        self.mode = mode;
        self.palette = Palette::for_theme(mode);
        self.glass.apply_polarity(mode);
    }

    /// Returns `true` when dark mode is active.
    #[must_use]
    pub const fn is_dark(&self) -> bool {
        self.mode.is_dark()
    }

    /// Translucent glass fill color for standard panels (stays genuinely transparent over Windows).
    #[must_use]
    pub fn surface_color(&self) -> Color {
        let alpha = self.glass.surface_opacity.clamp(0.0, 0.85);
        with_alpha(self.palette.surface_base, alpha)
    }

    /// Elevated popover / context menu fill color (high legibility while remaining translucent).
    #[must_use]
    pub fn elevated_surface_color(&self) -> Color {
        let alpha = self.glass.elevated_opacity.clamp(0.42, 1.0);
        with_alpha(self.palette.surface_elevated_base, alpha)
    }

    /// Subtle optical hairline border scaled gently by `specular_strength`.
    #[must_use]
    pub fn hairline_border_color(&self) -> Color {
        let base = self.palette.border_subtle;
        let peak = self.palette.border_specular;
        mix(
            base,
            peak,
            self.glass.specular_strength.clamp(0.0, 1.0) * 0.55,
        )
    }

    /// Root window canvas color: a translucent neutral veil over the live desktop.
    ///
    /// Mica and Tabbed already carry their own system tint, so they get no extra veil. The canvas
    /// is only opaque when glass is disabled in the configuration.
    #[must_use]
    pub fn window_background_color(&self) -> Color {
        if !self.glass.enabled {
            return self.palette.window_solid;
        }
        match self.glass.backdrop {
            BackdropType::Mica | BackdropType::Tabbed | BackdropType::Auto => Color::TRANSPARENT,
            BackdropType::Acrylic | BackdropType::None => with_alpha(
                self.palette.window_tint,
                self.glass.veil_opacity.clamp(0.0, 1.0),
            ),
        }
    }

    /// Returns `true` when a native DWM backdrop material is enabled.
    #[must_use]
    pub const fn uses_transparent_backdrop(&self) -> bool {
        self.glass.enabled && !matches!(self.glass.backdrop, BackdropType::None)
    }
}

/// Converts a `rexplorer-core` [`RgbColor`] into an Iced [`Color`].
#[must_use]
pub fn rgb_to_color(rgb: RgbColor) -> Color {
    Color::from_rgb8(rgb.r, rgb.g, rgb.b)
}

/// Replaces the alpha channel of `color`.
#[must_use]
pub const fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

/// Linearly interpolates between two colors.
#[must_use]
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color::from_rgba(
        a.r * inv + b.r * t,
        a.g * inv + b.g * t,
        a.b * inv + b.b * t,
        a.a * inv + b.a * t,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_tokens_from_core_config() {
        let mut cfg = RexplorerConfig {
            theme: ThemeMode::Light,
            ..Default::default()
        };
        cfg.glass.backdrop = BackdropType::Mica;
        cfg.window_frames.accent_color = Some(RgbColor::from_hex(0x00_7AFF));

        let tokens = DesignTokens::from_core_config(&cfg);
        assert!(!tokens.is_dark());
        assert_eq!(tokens.glass.backdrop, BackdropType::Mica);
        assert!(tokens.uses_transparent_backdrop());
    }

    #[test]
    fn window_canvas_stays_translucent_unless_glass_is_disabled() {
        for mode in [ResolvedTheme::Dark, ResolvedTheme::Light] {
            let mut tokens = DesignTokens::new(mode);
            assert!(tokens.window_background_color().a < 1.0);
            tokens.glass.enabled = false;
            assert!((tokens.window_background_color().a - 1.0).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn clamps_radius_tokens_safely() {
        assert!((RadiusTokens::new(-5.0).card - 0.0).abs() < f32::EPSILON);
        assert!((RadiusTokens::new(99.0).card - 36.0).abs() < f32::EPSILON);
    }
}
