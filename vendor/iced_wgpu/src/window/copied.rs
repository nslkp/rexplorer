//! Rexplorer: draws out of sight with OpenGL, then hands the picture to Windows
//! with its transparency.
use crate::Renderer;
use crate::core::Color;
use crate::graphics::Viewport;
use crate::graphics::compositor::SurfaceError;

use rexplorer_core::composition::Layer;
use rexplorer_core::dwm::WindowHandle;

/// Format that Windows takes as it is.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// Window whose pictures are copied to Windows.
#[derive(Debug)]
pub struct Copied {
    window: Option<WindowHandle>,
    layer: Option<Layer>,
    target: Option<Target>,
    waits: bool,
}

#[derive(Debug)]
struct Target {
    texture: wgpu::Texture,
    copy: wgpu::Buffer,
    row: u32,
}

impl Copied {
    /// Prepares the pictures of `window`.
    pub fn new(window: Option<WindowHandle>) -> Self {
        Self {
            window,
            layer: None,
            target: None,
            waits: false,
        }
    }

    /// Follows the size of the window. `waits` keeps to the pace of the screen.
    pub fn configure(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        waits: bool,
    ) {
        self.waits = waits;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.texture.size() == size)
        {
            return;
        }
        let row =
            (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        self.target = Some(Target {
            texture: device.create_texture(&wgpu::TextureDescriptor {
                label: Some("rexplorer.copied.texture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }),
            copy: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rexplorer.copied.buffer"),
                size: u64::from(row) * u64::from(height),
                usage: wgpu::BufferUsages::MAP_READ
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            row,
        });
    }

    /// Draws a frame and shows it.
    pub fn present(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut Renderer,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), SurfaceError> {
        let target = self.target.as_ref().ok_or(SurfaceError::Outdated)?;
        let size = target.texture.size();
        let view = target
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let _submission =
            renderer.present(Some(background_color), FORMAT, &view, viewport);

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rexplorer.copied.encoder"),
            });
        encoder.copy_texture_to_buffer(
            target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &target.copy,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(target.row),
                    rows_per_image: None,
                },
            },
            size,
        );
        let _submission = queue.submit([encoder.finish()]);
        let slice = target.copy.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            if let Err(error) = result {
                log::warn!("Could not read the frame back: {error}");
            }
        });
        let _status = device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|_| SurfaceError::Timeout)?;

        on_pre_present();
        if self.layer.is_none() {
            self.layer = self.window.and_then(|window| {
                Layer::new(window)
                    .inspect_err(|error| {
                        log::error!("Could not cover the window: {error}");
                    })
                    .ok()
            });
        }
        let shown = self.layer.as_mut().map(|layer| {
            layer.show(
                &slice.get_mapped_range(),
                target.row,
                [size.width, size.height],
                self.waits,
            )
        });
        target.copy.unmap();
        match shown {
            Some(Ok(())) => Ok(()),
            Some(Err(error)) => {
                log::warn!("Could not show the frame: {error}");
                // The next frame starts afresh.
                self.layer = None;
                Err(SurfaceError::Lost)
            }
            None => Err(SurfaceError::Other),
        }
    }
}
