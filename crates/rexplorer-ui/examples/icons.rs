//! Turns the logos into the icons that Windows reads in the programs: dock, Task Manager, files.
//!
//! Run it after a change of a logo: `cargo run -p rexplorer-ui --example icons`. Each `icon.res` is
//! then linked by the `build.rs` next to its folder.

use std::error::Error;
use std::io::Cursor;
use std::path::Path;

use image::{ImageFormat, RgbaImage};
use rexplorer_ui::rasterize_svg_rgba;

const SIZES: [u16; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const LOGOS: [(&str, &str); 4] = [
    ("rexplorer-shell", "rexplorer-ui/assets/logo.svg"),
    ("rexplorer-files", "rexplorer-ui/assets/logo.svg"),
    ("rexplorer-settings", "rexplorer-settings/assets/icon.svg"),
    ("rexplorer-setup", "rexplorer-setup/assets/icon.svg"),
];

const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;

fn main() -> Result<(), Box<dyn Error>> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("no folder")?;
    for (program, logo) in LOGOS {
        let folder = crates.join(program).join("assets");
        std::fs::create_dir_all(&folder)?;
        std::fs::write(
            folder.join("icon.res"),
            resources(&std::fs::read(crates.join(logo))?)?,
        )?;
    }
    Ok(())
}

/// A compiled resource file, with the logo in every size.
fn resources(logo: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut file = Vec::new();
    // The format starts with an empty entry.
    entry(&mut file, 0, 0, &[])?;
    let mut group = Vec::new();
    for value in [0, 1, u16::try_from(SIZES.len())?] {
        group.extend_from_slice(&value.to_le_bytes());
    }
    for (id, size) in (1_u16..).zip(SIZES) {
        let (rgba, width, height) = rasterize_svg_rgba(logo, size.into()).ok_or("bad logo")?;
        let image = RgbaImage::from_raw(width, height, rgba).ok_or("bad size")?;
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png)?;
        let png = png.into_inner();
        entry(&mut file, ICON, id, &png)?;
        // 256 is written 0.
        let side = u8::try_from(size).unwrap_or(0);
        group.extend_from_slice(&[side, side, 0, 0, 1, 0, 32, 0]);
        group.extend_from_slice(&u32::try_from(png.len())?.to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut file, ICON_GROUP, 1, &group)?;
    Ok(file)
}

fn entry(file: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) -> Result<(), Box<dyn Error>> {
    file.extend_from_slice(&u32::try_from(data.len())?.to_le_bytes());
    file.extend_from_slice(&32_u32.to_le_bytes());
    for value in [u16::MAX, kind, u16::MAX, id] {
        file.extend_from_slice(&value.to_le_bytes());
    }
    // Versions, flags and language: Windows ignores them for icons.
    file.extend_from_slice(&[0; 16]);
    file.extend_from_slice(data);
    file.resize(file.len().next_multiple_of(4), 0);
    Ok(())
}
