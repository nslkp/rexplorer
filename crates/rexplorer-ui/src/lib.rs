//! Shared Rexplorer *liquid glass* design system: optical tokens, damped spring physics,
//! monochrome vector icon library, unified `wgpu` WGSL *liquid glass* surface renderer,
//! spring-animated native widgets, high-resolution test backdrops, and DWM window bridge.

pub mod assets;
pub mod backdrop;
pub mod behind;
pub mod film;
pub mod glass_renderer;
pub mod icons;
pub mod shader;
pub mod spring;
pub mod theme;
pub mod tokens;
pub mod widgets;
pub mod window_effects;

pub use assets::{
    LOGO_SVG, SEARCH_ICON_SVG, logo_svg_handle, rasterize_logo_rgba, rasterize_svg_rgba,
    search_icon_handle,
};
pub use backdrop::{BackdropPreset, BackdropTexture};
pub use film::{FilmFrame, film};
pub use glass_renderer::{
    GlassSurfaceSpec, SurfaceMode, backdrop_wallpaper, draw_glass, glass_surface,
};
pub use iced_wgpu::window::compositor::{draw_all, draw_once, draw_only, is_copied, is_software};
pub use icons::{Icon, icon_for_action};
pub use shader::{CanvasState, LiquidGlassCanvas, liquid_glass_canvas};
pub use spring::Spring;
pub use theme::{scrollable_style, to_iced_theme, window_style};
pub use tokens::{
    DesignTokens, GlassTokens, Palette, RadiusTokens, ResolvedTheme, Spacing, Typography,
};
pub use widgets::{
    BadgeTone, ButtonVariant, GlassButton, GlassContextMenu, GlassInput, GlassPanel,
    GlassProgressBar, GlassSegmented, GlassSlider, GlassToggle, MapScreen, SEARCH_INPUT_ID, Scene,
    SceneLayer, Shape, Spinner, badge, button, context_menu, context_menu_size, fit,
    glass_elevated, glass_panel, glass_recessed, inline_input, nav_item, progress_bar,
    resize_frame, scene, screen_map, search_input, segmented, separator, separator_vertical, shift,
    slider, spinner, text_input, text_width, toggler, waveform, window_controls, window_surface,
};
