//! Embedded vector brand assets and SVG rasterization helpers.

use iced::widget::svg;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

/// Embedded Rexplorer vector logo (`SVG`, cleaned of C2PA metadata), shared across all apps.
pub const LOGO_SVG: &[u8] = include_bytes!("../assets/logo.svg");

/// Minimal vector magnifying-glass icon for Spotlight / search text inputs.
pub const SEARCH_ICON_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="16" height="16" fill="none"><circle cx="7" cy="7" r="4.75" stroke="#FFFFFF" stroke-width="1.5"/><path d="M10.6 10.6L14 14" stroke="#FFFFFF" stroke-width="1.5" stroke-linecap="round"/></svg>"##;

/// Returns an Iced [`svg::Handle`] backed directly by the embedded [`LOGO_SVG`].
#[must_use]
pub fn logo_svg_handle() -> svg::Handle {
    svg::Handle::from_memory(LOGO_SVG)
}

/// Returns an Iced [`svg::Handle`] for the monochrome Spotlight search icon.
#[must_use]
pub fn search_icon_handle() -> svg::Handle {
    svg::Handle::from_memory(SEARCH_ICON_SVG)
}

/// Rasterizes [`LOGO_SVG`] into an RGBA8 buffer of `size x size` pixels via `resvg`.
///
/// Useful for building native Iced window icons (`iced::window::icon::from_rgba`).
#[must_use]
pub fn rasterize_logo_rgba(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    rasterize_svg_rgba(LOGO_SVG, size)
}

/// Rasterizes any `svg` into an RGBA8 buffer of `size x size` pixels, centered and unstretched.
#[must_use]
pub fn rasterize_svg_rgba(svg: &[u8], size: u32) -> Option<(Vec<u8>, u32, u32)> {
    if size == 0 {
        return None;
    }

    let tree = Tree::from_data(svg, &Options::default(), &Resolvers::default()).ok()?;
    let mut pixmap = Pixmap::new(size, size)?;
    let svg_size = tree.size();

    #[allow(clippy::cast_precision_loss)]
    let target = size as f32;
    let sx = target / svg_size.width();
    let sy = target / svg_size.height();
    let scale = sx.min(sy);
    let dx = (target - svg_size.width() * scale) * 0.5;
    let dy = (target - svg_size.height() * scale) * 0.5;

    let transform = Transform::from_translate(dx, dy).pre_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Convert premultiplied RGBA from tiny-skia to straight RGBA for window icons.
    let mut rgba = pixmap.take();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(pixel[3]);
        if a > 0 && a < 255 {
            pixel[0] = ((u16::from(pixel[0]) * 255) / a).min(255) as u8;
            pixel[1] = ((u16::from(pixel[1]) * 255) / a).min(255) as u8;
            pixel[2] = ((u16::from(pixel[2]) * 255) / a).min(255) as u8;
        }
    }

    Some((rgba, size, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_embedded_logo_to_rgba() {
        let (bytes, w, h) = rasterize_logo_rgba(32).expect("logo should rasterize");
        assert_eq!((w, h), (32, 32));
        assert_eq!(bytes.len(), 32 * 32 * 4);
        assert!(bytes.iter().any(|&b| b != 0));
    }
}
