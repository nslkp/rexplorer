//! High-resolution GPU backdrop textures for testing and rendering optical *liquid glass*.
//!
//! Generates crisp vector/procedural scenes via `resvg` and supports loading arbitrary PNG, JPEG,
//! or WebP images from disk via `image` so real optical refraction, lens bending, and chromatic
//! dispersion can be inspected directly over detailed imagery and typography.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

static NEXT_TEXTURE_ID: AtomicU64 = AtomicU64::new(1);

/// Built-in high-contrast optical test backdrops.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BackdropPreset {
    /// Vivid macOS-inspired coastal sunset landscape with luminous sun orb and sharp horizon ridges.
    #[default]
    SequoiaHorizon,
    /// High-contrast geometric calibration grid with bold color bars, circles, and crisp vector lines.
    OpticalGrid,
    /// Deep studio obsidian backdrop with sharp golden, glacier-blue, and crisp white sculptural arcs.
    StudioCaustics,
}

impl BackdropPreset {
    /// Human-readable label for UI switchers.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SequoiaHorizon => "Sequoia Sunset",
            Self::OpticalGrid => "Optical Grid",
            Self::StudioCaustics => "Studio Caustics",
        }
    }

    /// All built-in presets in display order.
    #[must_use]
    pub const fn all() -> [Self; 3] {
        [
            Self::SequoiaHorizon,
            Self::OpticalGrid,
            Self::StudioCaustics,
        ]
    }
}

/// CPU-side RGBA8 image ready to be uploaded once into a GPU `wgpu::Texture`.
#[derive(Debug, Clone)]
pub struct BackdropTexture {
    /// Unique monotonic ID used by the GPU pipeline to detect texture changes without hashing bytes.
    pub id: u64,
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
    /// Straight RGBA8 pixel buffer (`width * height * 4` bytes).
    pub rgba: Arc<[u8]>,
    /// Whether it is exactly what lies behind the window: it fills it, whatever its proportions.
    /// Halving 29 rows gives 14: keeping the proportions would magnify the picture.
    pub is_live: bool,
    /// Short label describing the active backdrop.
    pub label: String,
}

impl BackdropTexture {
    /// Generates a crisp 1440×860 RGBA8 texture for one of the built-in [`BackdropPreset`] scenes.
    #[must_use]
    pub fn from_preset(preset: BackdropPreset) -> Self {
        let svg_markup = match preset {
            BackdropPreset::SequoiaHorizon => SEQUOIA_HORIZON_SVG,
            BackdropPreset::OpticalGrid => OPTICAL_GRID_SVG,
            BackdropPreset::StudioCaustics => STUDIO_CAUSTICS_SVG,
        };

        let (width, height) = (1440_u32, 860_u32);
        let rgba = rasterize_svg(svg_markup.as_bytes(), width, height)
            .unwrap_or_else(|| fallback_checkerboard(width, height));

        Self {
            id: NEXT_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            rgba: Arc::from(rgba),
            is_live: false,
            label: preset.label().to_owned(),
        }
    }

    /// Wraps a picture of what lies behind a surface (`width * height` RGBA8 pixels).
    #[must_use]
    pub fn from_pixels(width: u32, height: u32, rgba: Arc<[u8]>) -> Self {
        Self {
            id: NEXT_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            rgba,
            is_live: true,
            label: String::new(),
        }
    }

    /// Loads the user's current desktop wallpaper, or a built-in scene when there is none.
    ///
    /// Decodes a full-size image: run it off the UI thread.
    #[must_use]
    pub fn from_desktop_wallpaper() -> Self {
        rexplorer_core::wallpaper::current_path()
            .and_then(|path| Self::from_file(&path).ok())
            .unwrap_or_else(|| Self::from_preset(BackdropPreset::SequoiaHorizon))
    }

    /// Loads any local PNG, JPEG, WebP, or BMP image from `path` into a GPU-ready RGBA8 texture.
    ///
    /// Images larger than `1920` pixels on their longest edge are downscaled cleanly using a
    /// triangle filter so GPU uploads stay fast and responsive.
    ///
    /// # Errors
    /// Returns a human-readable message if the file cannot be opened or decoded.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let decoded = image::open(path).map_err(|err| format!("Failed to open image: {err}"))?;
        let resized = if decoded.width() > 1920 || decoded.height() > 1920 {
            decoded.resize(1920, 1920, image::imageops::FilterType::Triangle)
        } else {
            decoded
        };
        let rgba_img = resized.to_rgba8();
        let (width, height) = rgba_img.dimensions();
        let label = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("Custom Image")
            .to_owned();

        Ok(Self {
            id: NEXT_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            rgba: Arc::from(rgba_img.into_raw()),
            is_live: false,
            label,
        })
    }
}

fn rasterize_svg(svg_bytes: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let tree = Tree::from_data(svg_bytes, &Options::default(), &Resolvers::default()).ok()?;
    let mut pixmap = Pixmap::new(width, height)?;
    let svg_size = tree.size();

    #[allow(clippy::cast_precision_loss)]
    let sx = width as f32 / svg_size.width().max(1.0);
    #[allow(clippy::cast_precision_loss)]
    let sy = height as f32 / svg_size.height().max(1.0);

    resvg::render(&tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());

    // Convert premultiplied RGBA from tiny-skia to straight RGBA for `wgpu::Texture`.
    let mut rgba = pixmap.take();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(pixel[3]);
        if a > 0 && a < 255 {
            pixel[0] = ((u16::from(pixel[0]) * 255) / a).min(255) as u8;
            pixel[1] = ((u16::from(pixel[1]) * 255) / a).min(255) as u8;
            pixel[2] = ((u16::from(pixel[2]) * 255) / a).min(255) as u8;
        }
    }
    Some(rgba)
}

fn fallback_checkerboard(width: u32, height: u32) -> Vec<u8> {
    let mut data = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) as usize) * 4;
            let light = ((x / 32) + (y / 32)).is_multiple_of(2);
            let v = if light { 210 } else { 40 };
            data[idx..idx + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    data
}

// Vivid macOS-inspired coastal sunset landscape with high-contrast silhouettes, sun disc,
// botanical light ribbons, and crisp horizontal reflection bands for unmistakable lens bending.
const SEQUOIA_HORIZON_SVG: &str = r##"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1440 860" width="1440" height="860">
  <defs>
    <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#071327"/>
      <stop offset="32%" stop-color="#0D315C"/>
      <stop offset="56%" stop-color="#1E6B8A"/>
      <stop offset="74%" stop-color="#E78B38"/>
      <stop offset="88%" stop-color="#F6B94E"/>
      <stop offset="100%" stop-color="#1A2639"/>
    </linearGradient>
    <radialGradient id="sun" cx="62%" cy="54%" r="28%">
      <stop offset="0%" stop-color="#FFFCEB"/>
      <stop offset="22%" stop-color="#FFE082"/>
      <stop offset="55%" stop-color="#F59E0B" stop-opacity="0.55"/>
      <stop offset="100%" stop-color="#F59E0B" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="ridge1" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0F2A44"/>
      <stop offset="100%" stop-color="#081626"/>
    </linearGradient>
    <linearGradient id="ridge2" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#123A52"/>
      <stop offset="50%" stop-color="#1A4D5E"/>
      <stop offset="100%" stop-color="#0A2033"/>
    </linearGradient>
    <linearGradient id="water" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#0A1B2E"/>
      <stop offset="40%" stop-color="#102C46"/>
      <stop offset="100%" stop-color="#060D17"/>
    </linearGradient>
    <linearGradient id="ribbon1" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#38BDF8" stop-opacity="0.85"/>
      <stop offset="50%" stop-color="#FDE68A" stop-opacity="0.9"/>
      <stop offset="100%" stop-color="#FB7185" stop-opacity="0.8"/>
    </linearGradient>
    <linearGradient id="ribbon2" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#34D399" stop-opacity="0.75"/>
      <stop offset="50%" stop-color="#38BDF8" stop-opacity="0.85"/>
      <stop offset="100%" stop-color="#FBBF24" stop-opacity="0.8"/>
    </linearGradient>
  </defs>
  <rect width="1440" height="860" fill="url(#sky)"/>
  <circle cx="892" cy="456" r="320" fill="url(#sun)"/>
  <circle cx="892" cy="456" r="76" fill="#FFFBEB"/>

  <!-- Luminous atmospheric ribbons (high-contrast curves that bend dramatically through the glass rim) -->
  <path d="M-40 190 C 260 60, 560 320, 920 170 C 1180 60, 1340 210, 1490 120" stroke="url(#ribbon1)" stroke-width="18" fill="none" stroke-linecap="round"/>
  <path d="M-40 245 C 290 125, 590 385, 950 230 C 1200 120, 1350 265, 1490 180" stroke="url(#ribbon2)" stroke-width="10" fill="none" stroke-linecap="round"/>
  <path d="M-40 315 C 320 210, 640 420, 1020 290 C 1240 210, 1360 310, 1490 250" stroke="#FFFFFF" stroke-opacity="0.45" stroke-width="3" fill="none"/>

  <!-- Crisp geometric horizon sun-rays & architectural verticals -->
  <g stroke="#FFFBEB" stroke-opacity="0.22" stroke-width="2">
    <line x1="0" y1="380" x2="1440" y2="380"/>
    <line x1="0" y1="430" x2="1440" y2="430"/>
    <line x1="0" y1="480" x2="1440" y2="480"/>
    <line x1="220" y1="0" x2="220" y2="860"/>
    <line x1="480" y1="0" x2="480" y2="860"/>
    <line x1="740" y1="0" x2="740" y2="860"/>
    <line x1="1000" y1="0" x2="1000" y2="860"/>
    <line x1="1260" y1="0" x2="1260" y2="860"/>
  </g>

  <!-- Mountain silhouettes -->
  <path d="M0 570 L 180 430 L 340 495 L 540 375 L 720 490 L 940 415 L 1160 505 L 1340 390 L 1440 450 L 1440 860 L 0 860 Z" fill="url(#ridge2)"/>
  <path d="M0 620 L 230 505 L 430 575 L 650 470 L 870 570 L 1110 475 L 1320 560 L 1440 520 L 1440 860 L 0 860 Z" fill="url(#ridge1)"/>
  <rect x="0" y="615" width="1440" height="245" fill="url(#water)" fill-opacity="0.88"/>

  <!-- Crisp golden water shimmer bars (show refraction & RGB split immediately) -->
  <g fill="#FDE68A">
    <rect x="760" y="636" width="265" height="6" rx="3" fill-opacity="0.90"/>
    <rect x="795" y="656" width="195" height="5" rx="2.5" fill-opacity="0.78"/>
    <rect x="735" y="678" width="315" height="5" rx="2.5" fill-opacity="0.68"/>
    <rect x="815" y="702" width="155" height="4" rx="2" fill-opacity="0.60"/>
    <rect x="700" y="728" width="385" height="4" rx="2" fill-opacity="0.48"/>
    <rect x="780" y="758" width="225" height="3.5" rx="1.75" fill-opacity="0.38"/>
  </g>

  <!-- Crisp colorful bokeh & editorial rings for optical magnification check -->
  <circle cx="290" cy="240" r="52" fill="#38BDF8" fill-opacity="0.78"/>
  <circle cx="290" cy="240" r="24" fill="#E0F2FE"/>
  <circle cx="1160" cy="270" r="46" fill="#FB7185" fill-opacity="0.82"/>
  <circle cx="1160" cy="270" r="18" fill="#FFF1F2"/>
  <circle cx="480" cy="690" r="38" fill="#34D399" fill-opacity="0.85"/>
  <rect x="130" y="660" width="220" height="14" rx="7" fill="#38BDF8"/>
  <rect x="130" y="688" width="160" height="10" rx="5" fill="#F8FAFC" fill-opacity="0.85"/>
  <rect x="130" y="710" width="195" height="10" rx="5" fill="#FBBF24"/>
</svg>
"##;

// High-contrast Swiss optical calibration poster — sharp grid, concentric rings, diagonal spectrum
// bars, and crisp typographic shapes so every single pixel of lens refraction & chromatic split
// is immediately visible.
const OPTICAL_GRID_SVG: &str = r##"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1440 860" width="1440" height="860">
  <rect width="1440" height="860" fill="#0B1018"/>

  <!-- High-contrast light/dark split field to test both polarities simultaneously -->
  <rect x="720" y="0" width="720" height="860" fill="#F4F6FA"/>

  <!-- Fine calibration grid (36px pitch) -->
  <g stroke="#38BDF8" stroke-opacity="0.28" stroke-width="1.2">
    <path d="M72 0V860M144 0V860M216 0V860M288 0V860M360 0V860M432 0V860M504 0V860M576 0V860M648 0V860"/>
    <path d="M0 72H720M0 144H720M0 216H720M0 288H720M0 360H720M0 432H720M0 504H720M0 576H720M0 648H720M0 720H720M0 792H720"/>
  </g>
  <g stroke="#0F172A" stroke-opacity="0.16" stroke-width="1.2">
    <path d="M792 0V860M864 0V860M936 0V860M1008 0V860M1080 0V860M1152 0V860M1224 0V860M1296 0V860M1368 0V860"/>
    <path d="M720 72H1440M720 144H1440M720 216H1440M720 288H1440M720 360H1440M720 432H1440M720 504H1440M720 576H1440M720 648H1440M720 720H1440M720 792H1440"/>
  </g>

  <!-- Bold optical color bars spanning the dark/light boundary -->
  <g>
    <rect x="88" y="88" width="1264" height="22" rx="11" fill="#F59E0B"/>
    <rect x="88" y="126" width="1264" height="14" rx="7" fill="#0EA5E9"/>
    <rect x="88" y="156" width="1264" height="10" rx="5" fill="#10B981"/>
    <rect x="88" y="182" width="1264" height="8" rx="4" fill="#EF4444"/>
  </g>

  <!-- Concentric optical target rings (left dark side) -->
  <g fill="none" stroke-width="5">
    <circle cx="360" cy="465" r="210" stroke="#F8FAFC"/>
    <circle cx="360" cy="465" r="165" stroke="#38BDF8"/>
    <circle cx="360" cy="465" r="120" stroke="#F59E0B"/>
    <circle cx="360" cy="465" r="75" stroke="#34D399"/>
    <circle cx="360" cy="465" r="32" fill="#F8FAFC"/>
  </g>

  <!-- Crisp geometric editorial stripes & typography blocks (right light side) -->
  <g fill="#0F172A">
    <rect x="780" y="255" width="560" height="32" rx="6"/>
    <rect x="780" y="305" width="440" height="20" rx="5" fill="#0284C7"/>
    <rect x="780" y="343" width="510" height="12" rx="4" fill="#334155"/>
    <rect x="780" y="369" width="470" height="12" rx="4" fill="#334155"/>
    <rect x="780" y="395" width="390" height="12" rx="4" fill="#334155"/>
  </g>

  <!-- High-contrast diagonal zebra stripes to expose subtle lens warping -->
  <g stroke-width="14" stroke-linecap="round">
    <line x1="790" y1="680" x2="960" y2="470" stroke="#0F172A"/>
    <line x1="840" y1="680" x2="1010" y2="470" stroke="#F59E0B"/>
    <line x1="890" y1="680" x2="1060" y2="470" stroke="#0F172A"/>
    <line x1="940" y1="680" x2="1110" y2="470" stroke="#0EA5E9"/>
    <line x1="990" y1="680" x2="1160" y2="470" stroke="#0F172A"/>
    <line x1="1040" y1="680" x2="1210" y2="470" stroke="#10B981"/>
    <line x1="1090" y1="680" x2="1260" y2="470" stroke="#0F172A"/>
    <line x1="1140" y1="680" x2="1310" y2="470" stroke="#EF4444"/>
  </g>

  <!-- Crisp checker strip along bottom -->
  <g>
    <rect x="88" y="742" width="110" height="44" rx="8" fill="#F8FAFC"/>
    <rect x="218" y="742" width="110" height="44" rx="8" fill="#F59E0B"/>
    <rect x="348" y="742" width="110" height="44" rx="8" fill="#38BDF8"/>
    <rect x="478" y="742" width="110" height="44" rx="8" fill="#34D399"/>
    <rect x="780" y="742" width="110" height="44" rx="8" fill="#0F172A"/>
    <rect x="910" y="742" width="110" height="44" rx="8" fill="#D97706"/>
    <rect x="1040" y="742" width="110" height="44" rx="8" fill="#0284C7"/>
    <rect x="1170" y="742" width="110" height="44" rx="8" fill="#DC2626"/>
  </g>
</svg>
"##;

// Deep studio glass photography backdrop — sculpted luminous gold & glacier-blue light ribbons on
// rich obsidian so dark-mode clarity, rim refraction, and whisper-thin iridescence shine.
const STUDIO_CAUSTICS_SVG: &str = r##"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1440 860" width="1440" height="860">
  <defs>
    <radialGradient id="studio" cx="50%" cy="46%" r="68%">
      <stop offset="0%" stop-color="#132238"/>
      <stop offset="55%" stop-color="#09101C"/>
      <stop offset="100%" stop-color="#04070D"/>
    </radialGradient>
    <linearGradient id="goldArc" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#FEF3C7"/>
      <stop offset="45%" stop-color="#F59E0B"/>
      <stop offset="100%" stop-color="#B45309"/>
    </linearGradient>
    <linearGradient id="iceArc" x1="0" y1="1" x2="1" y2="0">
      <stop offset="0%" stop-color="#0284C7"/>
      <stop offset="50%" stop-color="#38BDF8"/>
      <stop offset="100%" stop-color="#E0F2FE"/>
    </linearGradient>
  </defs>
  <rect width="1440" height="860" fill="url(#studio)"/>

  <!-- Sculptural luminous caustic arcs -->
  <path d="M-80 680 C 260 120, 660 760, 1020 180 C 1220 -80, 1380 280, 1520 120" stroke="url(#iceArc)" stroke-width="56" fill="none" stroke-linecap="round"/>
  <path d="M-80 210 C 310 680, 740 80, 1140 620 C 1300 790, 1410 540, 1520 460" stroke="url(#goldArc)" stroke-width="46" fill="none" stroke-linecap="round"/>
  <path d="M-40 450 C 360 220, 740 660, 1180 340 C 1320 240, 1420 350, 1500 300" stroke="#FFFFFF" stroke-opacity="0.88" stroke-width="8" fill="none"/>
  <path d="M-40 490 C 360 260, 740 700, 1180 380 C 1320 280, 1420 390, 1500 340" stroke="#38BDF8" stroke-opacity="0.65" stroke-width="4" fill="none"/>

  <!-- Precision architectural dot matrix & luminous orbs -->
  <g fill="#F8FAFC" fill-opacity="0.35">
    <circle cx="180" cy="140" r="6"/><circle cx="300" cy="140" r="6"/><circle cx="420" cy="140" r="6"/>
    <circle cx="180" cy="220" r="6"/><circle cx="300" cy="220" r="6"/><circle cx="420" cy="220" r="6"/>
    <circle cx="1020" cy="660" r="6"/><circle cx="1140" cy="660" r="6"/><circle cx="1260" cy="660" r="6"/>
    <circle cx="1020" cy="740" r="6"/><circle cx="1140" cy="740" r="6"/><circle cx="1260" cy="740" r="6"/>
  </g>
  <circle cx="720" cy="430" r="128" fill="none" stroke="#FDE68A" stroke-opacity="0.85" stroke-width="6"/>
  <circle cx="720" cy="430" r="84" fill="none" stroke="#38BDF8" stroke-opacity="0.90" stroke-width="4"/>
  <circle cx="720" cy="430" r="24" fill="#FFFFFF"/>
</svg>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_all_optical_backdrop_presets() {
        for preset in BackdropPreset::all() {
            let tex = BackdropTexture::from_preset(preset);
            assert_eq!((tex.width, tex.height), (1440, 860));
            assert_eq!(tex.rgba.len(), 1440 * 860 * 4);
            assert!(tex.rgba.iter().any(|&b| b != 0));
        }
    }
}
