//! Pages of PDF files, drawn by Windows itself.
//!
//! Everything here reads the disk: call it away from the interface thread.

use std::path::Path;

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, IStream};
use windows::Win32::System::WinRT::{
    CreateRandomAccessStreamOnFile, CreateStreamOverRandomAccessStream,
};
use windows::core::PCWSTR;

use crate::desktop::apps::IconImage;
use crate::desktop::{to_wide_null, with_com};
use crate::error::{CoreError, Result};

/// Size of each page of `path`.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the file is damaged or protected by a password.
pub fn pages(path: &Path) -> Result<Vec<(f32, f32)>> {
    with_com(|| {
        let read = || -> windows::core::Result<Vec<(f32, f32)>> {
            let document = open(path)?;
            (0..document.PageCount()?)
                .map(|index| {
                    let size = document.GetPage(index)?.Size()?;
                    Ok((size.Width, size.Height))
                })
                .collect()
        };
        read().map_err(|err| CoreError::from_windows("PDF", &err))
    })
}

/// Draws the page `index` of `path`, `width` pixels wide.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows cannot draw it.
pub fn page(path: &Path, index: u32, width: u32) -> Result<IconImage> {
    with_com(|| draw(path, index, width).map_err(|err| CoreError::from_windows("PDF page", &err)))
}

fn open(path: &Path) -> windows::core::Result<PdfDocument> {
    /// `FileAccessMode.Read`
    const READ: u32 = 0;
    let path = to_wide_null(&path.to_string_lossy());
    // SAFETY: `path` is NUL-terminated.
    let file: IRandomAccessStream =
        unsafe { CreateRandomAccessStreamOnFile(PCWSTR(path.as_ptr()), READ)? };
    PdfDocument::LoadFromStreamAsync(&file)?.join()
}

fn draw(path: &Path, index: u32, width: u32) -> windows::core::Result<IconImage> {
    let page = open(path)?.GetPage(index)?;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    let picture = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&picture, &options)?
        .join()?;
    // SAFETY: Every object is alive, and `rgba` has room for every line of the picture.
    unsafe {
        let picture: IStream = CreateStreamOverRandomAccessStream(&picture)?;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL)?;
        let decoder = factory.CreateDecoderFromStream(
            &picture,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &decoder.GetFrame(0)?,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&raw mut width, &raw mut height)?;
        let mut rgba = vec![0; width as usize * height as usize * 4];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
        Ok(IconImage {
            width,
            height,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use super::*;

    #[test]
    fn draws_a_page() {
        let content = "1 0 0 rg 0 0 100 50 re f";
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>".to_owned(),
            format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
        ];
        let mut file = String::from("%PDF-1.4\n");
        let mut table = String::from("0000000000 65535 f \n");
        for (index, object) in objects.iter().enumerate() {
            let _ = writeln!(table, "{:010} 00000 n ", file.len());
            let _ = writeln!(file, "{} 0 obj{object}endobj", index + 1);
        }
        let start = file.len();
        let _ = write!(
            file,
            "xref\n0 5\n{table}trailer<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF"
        );
        let path = std::env::temp_dir().join(format!("rexplorer-{}.pdf", std::process::id()));
        std::fs::write(&path, file).unwrap();

        let sizes = pages(&path).unwrap();
        assert_eq!(sizes.len(), 1);
        assert!((sizes[0].0 / sizes[0].1 - 2.0).abs() < 0.01, "{sizes:?}");
        let picture = page(&path, 0, 400).unwrap();
        assert_eq!((picture.width, picture.height), (400, 200));
        let pixel = |x: usize, y: usize| &picture.rgba[(y * 400 + x) * 4..][..4];
        assert_eq!(pixel(50, 150), [255, 0, 0, 255]);
        assert_eq!(pixel(300, 50), [255; 4]);
        std::fs::write(&path, "not a document").unwrap();
        assert!(pages(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
