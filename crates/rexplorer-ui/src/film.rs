//! Moving pictures: each one replaces the last in the same texture, without going through the image
//! cache of Iced, made for pictures that stay.

use std::borrow::Cow;
use std::sync::Arc;

use iced::widget::shader::{Pipeline, Primitive, Program, Shader, Viewport};
use iced::{Element, Length, Rectangle, mouse, wgpu};

/// Picture to draw. The fourth byte of each pixel is ignored.
#[derive(Debug, Clone)]
pub struct FilmFrame {
    /// Different for every picture.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub bgrx: Arc<Vec<u8>>,
}

/// Shows `frame` over all the room it is given, with round corners.
#[must_use]
pub fn film<'a, Message: 'a>(frame: FilmFrame, radius: f32, opacity: f32) -> Element<'a, Message> {
    Shader::new(Film {
        frame,
        radius,
        opacity,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[derive(Debug, Clone)]
struct Film {
    frame: FilmFrame,
    radius: f32,
    opacity: f32,
}

impl<Message> Program<Message> for Film {
    type State = ();
    type Primitive = Self;

    fn draw(&self, _state: &(), _cursor: mouse::Cursor, _bounds: Rectangle) -> Self {
        self.clone()
    }
}

struct Screen {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    shown: u64,
}

/// Draws one film at a time.
pub struct FilmPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    screen: Option<Screen>,
}

impl FilmPipeline {
    fn screen(&mut self, device: &wgpu::Device, width: u32, height: u32) -> &mut Screen {
        let fits =
            |screen: &Screen| screen.texture.width() == width && screen.texture.height() == height;
        if !self.screen.as_ref().is_some_and(fits) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("rexplorer.film.picture"),
                size: extent(width, height),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rexplorer.film.bind_group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.uniforms.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.screen = None;
            return self.screen.insert(Screen {
                texture,
                bind_group,
                shown: 0,
            });
        }
        self.screen.as_mut().expect("just checked")
    }
}

const fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

impl Pipeline for FilmPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rexplorer.film.shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/film.wgsl"))),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rexplorer.film.bind_group_layout"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    2,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rexplorer.film.pipeline_layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rexplorer.film.pipeline"),
            layout: Some(&pipeline_layout),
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
                    format,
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
            pipeline,
            layout,
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rexplorer.film.uniforms"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("rexplorer.film.sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..wgpu::SamplerDescriptor::default()
            }),
            // The colors go out as they came in, whatever the window expects.
            format: if format.is_srgb() {
                wgpu::TextureFormat::Bgra8UnormSrgb
            } else {
                wgpu::TextureFormat::Bgra8Unorm
            },
            screen: None,
        }
    }
}

impl Primitive for Film {
    type Pipeline = FilmPipeline;

    fn prepare(
        &self,
        pipeline: &mut FilmPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let FilmFrame {
            id,
            width,
            height,
            bgrx,
        } = &self.frame;
        if *width == 0 || *height == 0 || bgrx.len() < *width as usize * *height as usize * 4 {
            return;
        }
        let screen = pipeline.screen(device, *width, *height);
        if screen.shown != *id {
            screen.shown = *id;
            queue.write_texture(
                screen.texture.as_image_copy(),
                bgrx,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(*height),
                },
                extent(*width, *height),
            );
        }
        let scale = viewport.scale_factor();
        let values = [
            bounds.x * scale,
            bounds.y * scale,
            bounds.width * scale,
            bounds.height * scale,
            self.radius * scale,
            self.opacity,
            0.0,
            0.0,
        ];
        let bytes: Vec<u8> = values.into_iter().flat_map(f32::to_ne_bytes).collect();
        queue.write_buffer(&pipeline.uniforms, 0, &bytes);
    }

    fn draw(&self, pipeline: &FilmPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if let Some(screen) = &pipeline.screen {
            pass.set_pipeline(&pipeline.pipeline);
            pass.set_bind_group(0, &screen.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }
}
