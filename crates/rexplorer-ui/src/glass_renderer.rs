//! Unified GPU *liquid glass* surface renderer shared by EVERY widget in `rexplorer-ui`.
//!
//! Uses a single shared `wgpu::RenderPipeline` with a dynamic uniform buffer ring (`512` slots per
//! frame, reset in [`Pipeline::trim`]) and a few cached GPU backdrop textures so panels, buttons,
//! slider droplets, toggle thumbs, segmented active pills, inputs, and context menus all refract
//! the exact live backdrop behind their current screen coordinates at 60–144 FPS.

use std::borrow::Cow;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use iced::advanced::widget::Tree;
use iced::advanced::{Layout, Widget, layout, renderer};
use iced::wgpu;
use iced::widget::shader::{Pipeline, Primitive, Program, Shader, Viewport};
use iced::{Color, Element, Length, Rectangle, Theme, mouse};

use crate::backdrop::BackdropTexture;
use crate::tokens::DesignTokens;

const WGSL_SOURCE: &str = include_str!("shaders/glass_surface.wgsl");
const UNIFORM_SIZE_BYTES: u64 = 128;
const MAX_SURFACES_PER_FRAME: u32 = 512;
/// Backdrops kept on the GPU: windows sharing the renderer each have their own.
const MAX_BACKDROPS: usize = 10;
/// Stands for the ambient gradient used when a surface has no backdrop.
const DEFAULT_BACKDROP: u64 = u64::MAX;

/// Picks a backdrop texture format matching the encoding of the render target.
///
/// Iced blends in gamma space on a non-sRGB surface. Sampling an sRGB texture there would decode
/// to linear without ever re-encoding, which renders images far too dark.
pub(crate) fn backdrop_format(target: wgpu::TextureFormat) -> wgpu::TextureFormat {
    if target.is_srgb() {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

/// Optical surface geometry / shader mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceMode {
    /// Full-window crisp backdrop wallpaper.
    Backdrop,
    /// Convex *liquid glass* slab (panels, cards, buttons, context menus).
    Convex,
    /// Recessed *liquid glass* well (inputs, tracks, segmented trays).
    Recessed,
    /// High-refraction *liquid glass* droplet (slider thumb, toggle thumb, gliding pills).
    Droplet,
}

impl SurfaceMode {
    const fn as_f32(self) -> f32 {
        match self {
            Self::Backdrop => 0.0,
            Self::Convex => 1.0,
            Self::Recessed => 2.0,
            Self::Droplet => 3.0,
        }
    }
}

/// Complete optical specification for drawing one unified GPU *liquid glass* surface.
#[derive(Debug, Clone)]
pub struct GlassSurfaceSpec {
    /// Optional backdrop image sampled behind the surface (falls back to ambient studio gradient).
    pub backdrop: Option<BackdropTexture>,
    /// Optical rendering mode.
    pub mode: SurfaceMode,
    /// Glass base tint RGB + opacity.
    pub tint: Color,
    /// Optional accent / focus RGB + wash amount (`a` in `0.0..=1.0`).
    pub accent: Color,
    /// Corner radius in logical pixels.
    pub corner_radius: f32,
    /// Rim refraction strength (`0.0..=1.0`).
    pub refraction: f32,
    /// Chromatic dispersion & thin-film iridescence (`0.0..=1.0`).
    pub dispersion: f32,
    /// Directional specular catchlight & cursor sheen (`0.0..=1.0`).
    pub specular: f32,
    /// Optical frost blur radius (`0.0..=1.0`).
    pub blur: f32,
    /// Micro-grain amplitude (`0.0..=0.05`).
    pub grain: f32,
    /// Dark polarity flag.
    pub is_dark: bool,
    /// Spring-driven hover factor (`0.0..=1.0`).
    pub hover_t: f32,
    /// Spring-driven press factor (`0.0..=1.0`).
    pub press_t: f32,
    /// Spring-driven focus factor (`0.0..=1.0`).
    pub focus_t: f32,
    /// Spring-driven typing / interaction pulse (`0.0..=1.0`).
    pub pulse_t: f32,
    /// Master alpha multiplier (`0.0..=1.0`).
    pub opacity: f32,
    /// Optical bevel thickness multiplier (`0.4..=1.5`).
    pub bevel_scale: f32,
    /// Logical inset reserved around the rounded box for soft outer shadow & micro-scale.
    pub inset: f32,
}

impl GlassSurfaceSpec {
    /// Creates a standard convex *liquid glass* surface spec initialized from [`DesignTokens`].
    #[must_use]
    pub fn convex(tokens: &DesignTokens) -> Self {
        Self {
            backdrop: tokens.backdrop.clone(),
            mode: SurfaceMode::Convex,
            tint: tokens.surface_color(),
            accent: Color::TRANSPARENT,
            corner_radius: tokens.radius.card,
            refraction: tokens.glass.refraction_strength,
            dispersion: tokens.glass.dispersion_strength,
            specular: tokens.glass.specular_strength,
            blur: tokens.glass.blur_strength,
            grain: tokens.glass.grain_strength,
            is_dark: tokens.is_dark(),
            hover_t: 0.0,
            press_t: 0.0,
            focus_t: 0.0,
            pulse_t: 0.0,
            opacity: 1.0,
            bevel_scale: 1.0,
            inset: 1.0,
        }
    }

    /// Creates a recessed *liquid glass* well spec (inputs, tracks, segmented trays).
    #[must_use]
    pub fn recessed(tokens: &DesignTokens) -> Self {
        let mut spec = Self::convex(tokens);
        spec.mode = SurfaceMode::Recessed;
        spec.tint = tokens.palette.surface_recessed;
        spec.corner_radius = tokens.radius.control();
        spec.blur = (tokens.glass.blur_strength * 0.65).clamp(0.1, 0.8);
        spec.inset = 0.75;
        spec
    }

    /// Creates a thin track spec (slider and progress rails, switched-off toggles).
    ///
    /// Lighter than a well: a dark groove this thin disappears on dark glass.
    #[must_use]
    pub fn rail(tokens: &DesignTokens) -> Self {
        let mut spec = Self::recessed(tokens);
        spec.tint = if tokens.is_dark() {
            Color::from_rgba(1.0, 1.0, 1.0, 0.17)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.13)
        };
        spec.inset = 0.5;
        spec
    }

    /// Creates a high-refraction *liquid glass* droplet spec (slider thumb, toggle thumb, gliding pills).
    #[must_use]
    pub fn droplet(tokens: &DesignTokens) -> Self {
        let mut spec = Self::convex(tokens);
        spec.mode = SurfaceMode::Droplet;
        spec.tint = if tokens.is_dark() {
            Color::from_rgba(1.0, 1.0, 1.0, 0.16)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.92)
        };
        spec.refraction = (tokens.glass.refraction_strength * 1.15).min(1.0);
        spec.dispersion = (tokens.glass.dispersion_strength * 1.15).min(1.0);
        spec.specular = (tokens.glass.specular_strength * 1.15).min(1.0);
        spec.blur = (tokens.glass.blur_strength * 0.35).clamp(0.05, 0.45);
        spec.bevel_scale = 1.25;
        spec.inset = 2.5;
        spec
    }

    /// Creates a full-window crisp backdrop wallpaper spec.
    #[must_use]
    pub fn backdrop(tokens: &DesignTokens) -> Self {
        let veil = if tokens.is_dark() {
            Color::from_rgba(0.11, 0.11, 0.118, 0.45)
        } else {
            Color::from_rgba(0.96, 0.96, 0.97, 0.50)
        };
        let mut spec = Self::convex(tokens);
        spec.mode = SurfaceMode::Backdrop;
        spec.tint = veil;
        spec.inset = 0.0;
        spec
    }
}

/// Clips `bounds` strictly inside `viewport` so `iced_wgpu`'s `RenderPass::set_viewport`
/// NEVER receives negative coordinates or dimensions exceeding the physical render target
/// (which causes `wgpu` to reject the entire render pass inside scrollables).
#[must_use]
pub fn clip_to_viewport(bounds: Rectangle, viewport: &Rectangle) -> Option<Rectangle> {
    let vp_right = viewport.x + viewport.width;
    let vp_bottom = viewport.y + viewport.height;
    let right = bounds.x + bounds.width;
    let bottom = bounds.y + bounds.height;

    let x0 = if bounds.x < viewport.x {
        viewport.x.ceil()
    } else {
        bounds.x
    }
    .max(viewport.x);
    let y0 = if bounds.y < viewport.y {
        viewport.y.ceil()
    } else {
        bounds.y
    }
    .max(viewport.y);
    let x1 = if right > vp_right {
        vp_right.floor()
    } else {
        right
    }
    .min(vp_right);
    let y1 = if bottom > vp_bottom {
        vp_bottom.floor()
    } else {
        bottom
    }
    .min(vp_bottom);

    let w = x1 - x0;
    let h = y1 - y0;
    if w < 1.0 || h < 1.0 {
        return None;
    }
    Some(Rectangle {
        x: x0,
        y: y0,
        width: w,
        height: h,
    })
}

/// Draws a unified GPU *liquid glass* surface at `bounds` inside any custom Iced widget.
pub fn draw_glass(
    renderer: &mut iced::Renderer,
    bounds: Rectangle,
    viewport: &Rectangle,
    cursor: mouse::Cursor,
    spec: GlassSurfaceSpec,
) {
    if bounds.width < 1.0 || bounds.height < 1.0 || spec.opacity <= 0.002 {
        return;
    }
    let Some(visible_bounds) = clip_to_viewport(bounds, viewport) else {
        return;
    };

    let local_offset = [visible_bounds.x - bounds.x, visible_bounds.y - bounds.y];
    let true_size = [bounds.width, bounds.height];

    let shader_widget: Shader<(), GlassSurfaceProgram> = Shader::new(GlassSurfaceProgram {
        spec,
        local_offset,
        true_size,
    });
    let tree = Tree::new(&shader_widget as &dyn Widget<(), Theme, iced::Renderer>);
    let node = layout::Node::new(visible_bounds.size()).move_to(visible_bounds.position());

    Widget::draw(
        &shader_widget,
        &tree,
        renderer,
        &Theme::Dark,
        &renderer::Style::default(),
        Layout::new(&node),
        cursor,
        viewport,
    );
}

/// Full-window crisp backdrop wallpaper widget matching the optical coordinates sampled by all
/// *liquid glass* widgets floating above it.
#[must_use]
pub fn backdrop_wallpaper<'a, Message: 'static>(tokens: &DesignTokens) -> Element<'a, Message> {
    Element::new(BackdropWidget {
        spec: GlassSurfaceSpec::backdrop(tokens),
    })
}

/// Bare *liquid glass* surface filling the room it is given.
#[must_use]
pub fn glass_surface<'a, Message: 'static>(spec: GlassSurfaceSpec) -> Element<'a, Message> {
    Element::new(BackdropWidget { spec })
}

struct BackdropWidget {
    spec: GlassSurfaceSpec,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for BackdropWidget {
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        draw_glass(
            renderer,
            layout.bounds(),
            viewport,
            cursor,
            self.spec.clone(),
        );
    }
}

#[derive(Debug, Clone)]
struct GlassSurfaceProgram {
    spec: GlassSurfaceSpec,
    local_offset: [f32; 2],
    true_size: [f32; 2],
}

impl<Message> Program<Message> for GlassSurfaceProgram {
    type State = ();
    type Primitive = GlassSurfacePrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        // Translation-invariant cursor offset relative to clipped primitive origin.
        let cursor_local = cursor
            .position()
            .map(|pt| [pt.x - bounds.x, pt.y - bounds.y]);

        GlassSurfacePrimitive {
            spec: self.spec.clone(),
            local_offset: self.local_offset,
            true_size: self.true_size,
            cursor_local,
            slot: Arc::new(AtomicU32::new(0)),
        }
    }
}

/// Shared GPU primitive drawn by every *liquid glass* widget.
#[derive(Debug, Clone)]
pub struct GlassSurfacePrimitive {
    spec: GlassSurfaceSpec,
    local_offset: [f32; 2],
    true_size: [f32; 2],
    cursor_local: Option<[f32; 2]>,
    slot: Arc<AtomicU32>,
}

struct UploadedBackdrop {
    id: u64,
    aspect: f32,
    bind_group: wgpu::BindGroup,
}

/// Shared `wgpu` render pipeline using a dynamic uniform buffer ring (up to 512 surfaces/frame).
pub struct GlassSurfacePipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    stride: u32,
    next_slot: u32,
    sampler: wgpu::Sampler,
    /// Oldest first.
    backdrops: Vec<UploadedBackdrop>,
    texture_format: wgpu::TextureFormat,
}

impl GlassSurfacePipeline {
    fn uploaded(&self, id: u64) -> Option<&UploadedBackdrop> {
        self.backdrops.iter().find(|backdrop| backdrop.id == id)
    }

    fn upload_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rexplorer.glass_surface.backdrop"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.texture_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width.saturating_mul(4)),
                rows_per_image: Some(height),
            },
            size,
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rexplorer.glass_surface.bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform_buffer,
                        offset: 0,
                        size: NonZeroU64::new(UNIFORM_SIZE_BYTES),
                    }),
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

        if self.backdrops.len() >= MAX_BACKDROPS {
            self.backdrops.remove(0);
        }
        #[allow(clippy::cast_precision_loss)]
        let aspect = width as f32 / height.max(1) as f32;
        self.backdrops.push(UploadedBackdrop {
            id,
            aspect,
            bind_group,
        });
    }

    fn ensure_default_environment(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.uploaded(DEFAULT_BACKDROP).is_some() {
            return;
        }
        // Subtle 128×128 ambient environment gradient when no explicit wallpaper is set.
        let (width, height) = (128_u32, 128_u32);
        let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        for row_y in 0..height {
            for col_x in 0..width {
                #[allow(clippy::cast_precision_loss)]
                let nx = col_x as f32 / width as f32;
                #[allow(clippy::cast_precision_loss)]
                let ny = row_y as f32 / height as f32;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let red = (18.0 + nx * 28.0 + (1.0 - ny) * 24.0).clamp(0.0, 255.0) as u8;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let green = (26.0 + (1.0 - nx) * 34.0 + (1.0 - ny) * 32.0).clamp(0.0, 255.0) as u8;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let blue = (44.0 + nx * 54.0 + (1.0 - ny) * 42.0).clamp(0.0, 255.0) as u8;
                let idx = ((row_y * width + col_x) as usize) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[red, green, blue, 255]);
            }
        }
        self.upload_texture(device, queue, DEFAULT_BACKDROP, width, height, &rgba);
    }
}

fn create_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("rexplorer.glass_surface.sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

impl Pipeline for GlassSurfacePipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let alignment = device.limits().min_uniform_buffer_offset_alignment.max(256);
        let stride = u32::try_from(UNIFORM_SIZE_BYTES)
            .unwrap_or(128)
            .div_ceil(alignment)
            * alignment;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rexplorer.glass_surface.shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(WGSL_SOURCE)),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rexplorer.glass_surface.bind_group_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(UNIFORM_SIZE_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rexplorer.glass_surface.uniform_ring"),
            size: u64::from(stride) * u64::from(MAX_SURFACES_PER_FRAME),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = create_sampler(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rexplorer.glass_surface.pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rexplorer.glass_surface.pipeline"),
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
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        Self {
            pipeline,
            bind_group_layout,
            uniform_buffer,
            stride,
            next_slot: 0,
            sampler,
            backdrops: Vec::new(),
            texture_format: backdrop_format(format),
        }
    }

    fn trim(&mut self) {
        self.next_slot = 0;
    }
}

impl Primitive for GlassSurfacePrimitive {
    type Pipeline = GlassSurfacePipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        if let Some(tex) = &self.spec.backdrop {
            if pipeline.uploaded(tex.id).is_none() {
                pipeline.upload_texture(device, queue, tex.id, tex.width, tex.height, &tex.rgba);
            }
        } else {
            pipeline.ensure_default_environment(device, queue);
        }

        let slot = pipeline.next_slot.min(MAX_SURFACES_PER_FRAME - 1);
        pipeline.next_slot = (pipeline.next_slot + 1).min(MAX_SURFACES_PER_FRAME - 1);
        self.slot.store(slot, Ordering::Relaxed);

        let scale = viewport.scale_factor();
        let vp_phys = viewport.physical_size();
        #[allow(clippy::cast_precision_loss)]
        let vp_w = vp_phys.width as f32;
        #[allow(clippy::cast_precision_loss)]
        let vp_h = vp_phys.height as f32;

        let (cursor_x, cursor_y) = match self.cursor_local {
            Some([lx, ly]) => ((bounds.x + lx) * scale, (bounds.y + ly) * scale),
            None => (-1000.0, -1000.0),
        };

        let true_x = (bounds.x - self.local_offset[0]) * scale;
        let true_y = (bounds.y - self.local_offset[1]) * scale;
        let true_w = self.true_size[0] * scale;
        let true_h = self.true_size[1] * scale;

        // `0.0` switches the shader into true alpha-composited Live Desktop Liquid Glass mode.
        let backdrop_aspect = self
            .spec
            .backdrop
            .as_ref()
            .and_then(|tex| Some((tex, pipeline.uploaded(tex.id)?)))
            .map_or(0.0, |(tex, uploaded)| {
                if tex.is_live {
                    vp_w / vp_h.max(1.0)
                } else {
                    uploaded.aspect
                }
            });

        let s = &self.spec;
        let floats: [f32; 32] = [
            // widget_rect (true unclipped widget geometry in physical window pixels)
            true_x,
            true_y,
            true_w,
            true_h,
            // viewport_cursor
            vp_w,
            vp_h,
            cursor_x,
            cursor_y,
            // tint
            s.tint.r,
            s.tint.g,
            s.tint.b,
            s.tint.a,
            // accent
            s.accent.r,
            s.accent.g,
            s.accent.b,
            s.accent.a,
            // optics
            s.corner_radius * scale,
            s.refraction,
            s.dispersion,
            s.specular,
            // extra
            s.blur,
            s.grain,
            if s.is_dark { 1.0 } else { 0.0 },
            backdrop_aspect,
            // anim
            s.hover_t,
            s.press_t,
            s.focus_t,
            s.pulse_t,
            // flags
            s.mode.as_f32(),
            s.opacity,
            s.bevel_scale,
            s.inset * scale,
        ];

        let mut bytes = [0u8; 128];
        for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
            chunk.copy_from_slice(&value.to_ne_bytes());
        }

        let offset = u64::from(slot) * u64::from(pipeline.stride);
        queue.write_buffer(&pipeline.uniform_buffer, offset, &bytes);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let id = self
            .spec
            .backdrop
            .as_ref()
            .map_or(DEFAULT_BACKDROP, |tex| tex.id);
        let Some(backdrop) = pipeline.uploaded(id) else {
            return false;
        };
        let dynamic_offset = self.slot.load(Ordering::Relaxed) * pipeline.stride;
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &backdrop.bind_group, &[dynamic_offset]);
        render_pass.draw(0..3, 0..1);
        true
    }
}
