//! Times the glass on every way this computer has to draw, without a window.
//!
//! `mesure <folder>` also saves what the glass looks like, to compare its lighter versions.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::wgpu;
use rexplorer_core::desktop::capture::ScreenImage;
use rexplorer_core::desktop::surface::ScreenRect;

const SHADER: &str = include_str!("../src/shaders/glass_surface.wgsl");
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
/// Time given to each measure.
const TIME: Duration = Duration::from_millis(700);

/// Window and glass in it: the dock, a menu, a window of an application.
const SURFACES: [(&str, [u32; 2], [f32; 4]); 3] = [
    ("dock", [1920, 96], [560.0, 15.0, 800.0, 78.0]),
    ("menu", [400, 400], [0.0, 0.0, 400.0, 400.0]),
    ("window", [1040, 720], [0.0, 0.0, 1040.0, 720.0]),
];

fn main() {
    let folder = std::env::args_os().nth(1).map(PathBuf::from);
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12 | wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::default()
    });
    for adapter in instance.enumerate_adapters(wgpu::Backends::all()) {
        let info = adapter.get_info();
        println!(
            "{:?} | {} | {:?}",
            info.backend, info.name, info.device_type
        );
        if let Err(err) = measure(&adapter, folder.as_deref()) {
            println!("  {err}");
        }
    }
}

fn measure(
    adapter: &wgpu::Adapter,
    folder: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) =
        iced::futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_defaults(),
            ..wgpu::DeviceDescriptor::default()
        }))?;
    let info = adapter.get_info();
    let bench = Bench::new(&device, &queue);
    for (name, size, glass) in SURFACES {
        let mut line = format!("  {name:<7}");
        let scene = scene(size);
        // The blur in the shader, then done beforehand as without a graphics card.
        for (label, picture, blur) in [
            ("blurred here", scene.clone(), 0.8),
            ("beforehand", scene.softened(3), 0.0),
        ] {
            let target = bench.target(size, &picture, glass, blur);
            for (copy, step) in [(false, ""), (true, " + copy")] {
                bench.draw(&target, copy)?;
                let start = Instant::now();
                let mut frames = 0_u32;
                while start.elapsed() < TIME {
                    bench.draw(&target, copy)?;
                    frames += 1;
                }
                let each = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                write!(line, " | {label}{step} {each:.2} ms")?;
            }
            if let Some(folder) = folder {
                let rows = bench.draw(&target, true)?;
                let mut pixels = Vec::new();
                for row in rows.chunks_exact(target.row as usize) {
                    pixels.extend_from_slice(&row[..size[0] as usize * 4]);
                }
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                let file = format!(
                    "{:?}-{:?}-{name}-{blur}.png",
                    info.backend, info.device_type
                );
                image::save_buffer(
                    folder.join(file),
                    &pixels,
                    size[0],
                    size[1],
                    image::ColorType::Rgba8,
                )?;
            }
        }
        println!("{line}");
    }
    Ok(())
}

/// Half-size picture of a busy screen, like those the desktop takes.
fn scene(size: [u32; 2]) -> ScreenImage {
    let (width, height) = (size[0] / 2, size[1] / 2);
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let window = (x / 60 + y / 40) % 3 == 0;
            let text = window && y % 7 < 2 && (x * 7 + y) % 11 < 6;
            let shade = |value: u32| u8::try_from(value.min(255)).unwrap_or(u8::MAX);
            rgba.extend_from_slice(&match (window, text) {
                (_, true) => [20, 20, 24, 255],
                (true, _) => [240, 240, 244, 255],
                _ => [
                    shade(40 + x * 180 / width),
                    shade(90 + y * 90 / height),
                    shade(200 - x * 120 / width),
                    255,
                ],
            });
        }
    }
    ScreenImage {
        area: ScreenRect::default(),
        width,
        height,
        rgba: rgba.into(),
    }
}

struct Bench<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
}

struct Target {
    size: [u32; 2],
    texture: wgpu::Texture,
    copy: wgpu::Buffer,
    row: u32,
    group: wgpu::BindGroup,
}

impl<'a> Bench<'a> {
    fn new(device: &'a wgpu::Device, queue: &'a wgpu::Queue) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        Self {
            device,
            queue,
            pipeline,
        }
    }

    fn target(&self, size: [u32; 2], picture: &ScreenImage, glass: [f32; 4], blur: f32) -> Target {
        let texture = |size: [u32; 2], format, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let behind = texture(
            [picture.width, picture.height],
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        self.queue.write_texture(
            behind.as_image_copy(),
            &picture.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(picture.width * 4),
                rows_per_image: None,
            },
            extent([picture.width, picture.height]),
        );
        #[allow(clippy::cast_precision_loss)] // Sizes of windows.
        let [width, height, aspect] = [
            size[0] as f32,
            size[1] as f32,
            picture.width as f32 / picture.height as f32,
        ];
        let [x, y, w, h] = glass;
        #[rustfmt::skip]
        let look: [f32; 32] = [
            x, y, w, h,
            width, height, -1000.0, -1000.0,
            0.12, 0.12, 0.13, 0.42,
            0.0, 0.0, 0.0, 0.0,
            22.0, 0.7, 0.5, 0.7,
            blur, 0.01, 1.0, aspect,
            0.0, 0.0, 0.0, 0.0,
            1.0, 1.0, 1.0, 5.0,
        ];
        let uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 128,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bytes: Vec<u8> = look.iter().flat_map(|value| value.to_ne_bytes()).collect();
        self.queue.write_buffer(&uniforms, 0, &bytes);
        let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &behind.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let row = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        Target {
            size,
            texture: texture(
                size,
                FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            ),
            copy: self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(row * size[1]),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            row,
            group,
        }
    }

    /// Draws one frame and waits for it. With `copy`, also brings it back as rows of BGRA pixels.
    fn draw(&self, target: &Target, copy: bool) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let view = target
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..wgpu::RenderPassDescriptor::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &target.group, &[]);
            pass.draw(0..3, 0..1);
        }
        if copy {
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
                extent(target.size),
            );
        }
        self.queue.submit([encoder.finish()]);
        if !copy {
            self.device.poll(wgpu::PollType::wait_indefinitely())?;
            return Ok(Vec::new());
        }
        let slice = target.copy.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let pixels = slice.get_mapped_range().to_vec();
        target.copy.unmap();
        Ok(pixels)
    }
}

const fn extent(size: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: size[0],
        height: size[1],
        depth_or_array_layers: 1,
    }
}
