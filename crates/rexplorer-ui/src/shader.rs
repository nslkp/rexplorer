//! Interactive `wgpu` WGSL *liquid glass* optical canvas & refractive lens widget.
//!
//! Renders a high-resolution GPU backdrop texture (`BackdropTexture`) underneath real-time
//! optical Liquid Glass lenses featuring SDF convex bevel refraction, RGB chromatic dispersion,
//! thin-film soap-bubble iridescence, directional specular rim catchlights, cursor glint,
//! optical blur, and micro-grain. Users can drag the floating glass lens directly across the
//! background to inspect optical distortion live.

use std::borrow::Cow;
use std::sync::Arc;

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::wgpu;
use iced::widget::shader::{Action, Pipeline, Primitive, Program, Shader, Viewport};
use iced::{Element, Event, Length, Rectangle, Size, Theme, mouse};

use crate::backdrop::BackdropTexture;
use crate::glass_renderer::clip_to_viewport;
use crate::tokens::DesignTokens;

const WGSL_SOURCE: &str = include_str!("shaders/liquid_glass.wgsl");

/// Internal drag state for [`LiquidGlassCanvas`].
#[derive(Debug, Clone, Copy)]
pub struct CanvasState {
    /// Normalized `(0..1, 0..1)` center of the draggable main glass lens.
    pub lens_center_uv: [f32; 2],
    dragging: bool,
    drag_grab_offset_px: [f32; 2],
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            lens_center_uv: [0.50, 0.42],
            dragging: false,
            drag_grab_offset_px: [0.0, 0.0],
        }
    }
}

/// Interactive *liquid glass* shader program combining a live GPU backdrop and draggable lens.
#[derive(Debug, Clone)]
pub struct LiquidGlassCanvas {
    /// High-resolution RGBA8 backdrop texture refracted by the glass lenses.
    pub backdrop: BackdropTexture,
    /// Glass tint RGB + low alpha (`0.04..=0.82`).
    pub tint: [f32; 4],
    /// Corner radius in logical pixels.
    pub corner_radius: f32,
    /// Rim refraction / lens bending strength (`0.0..=1.0`).
    pub refraction_strength: f32,
    /// RGB chromatic dispersion & thin-film iridescence (`0.0..=1.0`).
    pub dispersion_strength: f32,
    /// Directional specular catchlight & cursor reflection (`0.0..=1.0`).
    pub specular_strength: f32,
    /// Optical frost blur factor (`0.0..=1.0`).
    pub blur_strength: f32,
    /// Optical micro-grain amplitude (`0.0..=0.05`).
    pub grain_strength: f32,
    /// Dark polarity flag.
    pub is_dark: bool,
    /// Logical dimensions `(width, height)` of the draggable lens.
    pub lens_size: [f32; 2],
}

impl LiquidGlassCanvas {
    /// Creates an interactive optical canvas synchronized with [`DesignTokens`].
    #[must_use]
    pub fn new(tokens: &DesignTokens, backdrop: BackdropTexture) -> Self {
        let base = tokens.palette.surface_base;
        let tint_alpha = tokens.glass.surface_opacity.clamp(0.04, 0.82);
        Self {
            backdrop,
            tint: [base.r, base.g, base.b, tint_alpha],
            corner_radius: tokens.radius.card,
            refraction_strength: tokens.glass.refraction_strength,
            dispersion_strength: tokens.glass.dispersion_strength,
            specular_strength: tokens.glass.specular_strength,
            blur_strength: tokens.glass.blur_strength,
            grain_strength: tokens.glass.grain_strength,
            is_dark: tokens.is_dark(),
            lens_size: [300.0, 150.0],
        }
    }

    fn lens_half_size_logical(&self, bounds: Rectangle) -> [f32; 2] {
        let hw = (self.lens_size[0] * 0.5).min((bounds.width * 0.42).max(40.0));
        let hh = (self.lens_size[1] * 0.5).min((bounds.height * 0.36).max(32.0));
        [hw, hh]
    }

    fn lens_center_logical(&self, state: &CanvasState, bounds: Rectangle) -> [f32; 2] {
        let [hw, hh] = self.lens_half_size_logical(bounds);
        let pad = 16.0;
        let cx = (state.lens_center_uv[0] * bounds.width)
            .clamp(hw + pad, (bounds.width - hw - pad).max(hw + pad));
        let cy = (state.lens_center_uv[1] * bounds.height)
            .clamp(hh + pad, (bounds.height - hh - pad).max(hh + pad));
        [cx, cy]
    }

    fn point_inside_lens(&self, state: &CanvasState, bounds: Rectangle, pos: iced::Point) -> bool {
        let [cx, cy] = self.lens_center_logical(state, bounds);
        let [hw, hh] = self.lens_half_size_logical(bounds);
        (pos.x - cx).abs() <= hw && (pos.y - cy).abs() <= hh
    }
}

/// Builds an interactive GPU *liquid glass* optical canvas with a draggable refracting lens.
///
/// Automatically clips its GPU primitive strictly within the visible viewport so scrolling
/// partially off-screen never violates `wgpu` viewport bounds.
#[must_use]
pub fn liquid_glass_canvas<'a, Message: 'static>(
    tokens: &DesignTokens,
    backdrop: BackdropTexture,
) -> Element<'a, Message> {
    Element::new(ClippedCanvasWidget {
        program: LiquidGlassCanvas::new(tokens, backdrop),
    })
}

struct ClippedCanvasWidget {
    program: LiquidGlassCanvas,
}

impl<Message: 'static> Widget<Message, Theme, iced::Renderer> for ClippedCanvasWidget {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<CanvasState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(CanvasState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<CanvasState>();
        if let Some(action) = self.program.update(state, event, layout.bounds(), cursor) {
            let (msg, redraw, status) = action.into_inner();
            shell.request_redraw_at(redraw);
            if let Some(message) = msg {
                shell.publish(message);
            }
            if status == iced::event::Status::Captured {
                shell.capture_event();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<CanvasState>();
        <LiquidGlassCanvas as Program<Message>>::mouse_interaction(
            &self.program,
            state,
            layout.bounds(),
            cursor,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(visible_bounds) = clip_to_viewport(bounds, viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<CanvasState>();
        let mut primitive = self.program.draw_with_bounds(state, cursor, bounds);
        primitive.local_offset = [visible_bounds.x - bounds.x, visible_bounds.y - bounds.y];
        primitive.true_size = [bounds.width, bounds.height];

        let shader_widget: Shader<(), StaticPrimitiveProgram> =
            Shader::new(StaticPrimitiveProgram { primitive });
        let temp_tree = Tree::new(&shader_widget as &dyn Widget<(), Theme, iced::Renderer>);
        let node = layout::Node::new(visible_bounds.size()).move_to(visible_bounds.position());

        Widget::draw(
            &shader_widget,
            &temp_tree,
            renderer,
            &Theme::Dark,
            &renderer::Style::default(),
            Layout::new(&node),
            cursor,
            viewport,
        );
    }
}

struct StaticPrimitiveProgram {
    primitive: LiquidGlassPrimitive,
}

impl<Message> Program<Message> for StaticPrimitiveProgram {
    type State = ();
    type Primitive = LiquidGlassPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        self.primitive.clone()
    }
}

impl<Message> Program<Message> for LiquidGlassCanvas {
    type State = CanvasState;
    type Primitive = LiquidGlassPrimitive;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds)
                    && self.point_inside_lens(state, bounds, pos)
                {
                    let [cx, cy] = self.lens_center_logical(state, bounds);
                    state.dragging = true;
                    state.drag_grab_offset_px = [pos.x - cx, pos.y - cy];
                    return Some(Action::capture());
                }
                None
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    state.dragging = false;
                    return Some(Action::capture());
                }
                None
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if state.dragging
                    && let Some(pos) = cursor.position_in(bounds)
                {
                    let [hw, hh] = self.lens_half_size_logical(bounds);
                    let pad = 16.0;
                    let nx = (pos.x - state.drag_grab_offset_px[0])
                        .clamp(hw + pad, (bounds.width - hw - pad).max(hw + pad));
                    let ny = (pos.y - state.drag_grab_offset_px[1])
                        .clamp(hh + pad, (bounds.height - hh - pad).max(hh + pad));
                    state.lens_center_uv =
                        [nx / bounds.width.max(1.0), ny / bounds.height.max(1.0)];
                    return Some(Action::request_redraw());
                }
                if cursor.position_in(bounds).is_some() {
                    return Some(Action::request_redraw());
                }
                None
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        self.draw_with_bounds(state, cursor, bounds)
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            return mouse::Interaction::Grabbing;
        }
        if let Some(pos) = cursor.position_in(bounds)
            && self.point_inside_lens(state, bounds, pos)
        {
            return mouse::Interaction::Grab;
        }
        mouse::Interaction::default()
    }
}

impl LiquidGlassCanvas {
    fn draw_with_bounds(
        &self,
        state: &CanvasState,
        cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> LiquidGlassPrimitive {
        let cursor_uv = cursor.position_in(bounds).map_or([-1.0, -1.0], |pos| {
            [
                (pos.x / bounds.width.max(1.0)).clamp(0.0, 1.0),
                (pos.y / bounds.height.max(1.0)).clamp(0.0, 1.0),
            ]
        });

        let [cx, cy] = self.lens_center_logical(state, bounds);
        let [hw, hh] = self.lens_half_size_logical(bounds);

        // Secondary floating dock-style glass pill anchored subtly near the bottom.
        let pill_half_width = (bounds.width * 0.24).clamp(110.0, 220.0);
        let pill_half_height = 24.0_f32;
        let pill_center_x = bounds.width * 0.5;
        let pill_center_y = (bounds.height - 42.0).max(pill_half_height + 12.0);

        LiquidGlassPrimitive {
            backdrop_id: self.backdrop.id,
            backdrop_width: self.backdrop.width,
            backdrop_height: self.backdrop.height,
            backdrop_rgba: Arc::clone(&self.backdrop.rgba),
            local_offset: [0.0, 0.0],
            true_size: [bounds.width, bounds.height],
            cursor_uv,
            lens_rect_logical: [cx, cy, hw, hh],
            pill_rect_logical: [
                pill_center_x,
                pill_center_y,
                pill_half_width,
                pill_half_height,
            ],
            tint: self.tint,
            corner_radius: self.corner_radius,
            refraction_strength: self.refraction_strength,
            dispersion_strength: self.dispersion_strength,
            specular_strength: self.specular_strength,
            blur_strength: self.blur_strength,
            grain_strength: self.grain_strength,
            is_dark: self.is_dark,
        }
    }
}

/// GPU primitive carrying optical parameters and a shared handle to the active backdrop texture.
#[derive(Debug, Clone)]
pub struct LiquidGlassPrimitive {
    backdrop_id: u64,
    backdrop_width: u32,
    backdrop_height: u32,
    backdrop_rgba: Arc<[u8]>,
    local_offset: [f32; 2],
    true_size: [f32; 2],
    cursor_uv: [f32; 2],
    lens_rect_logical: [f32; 4],
    pill_rect_logical: [f32; 4],
    tint: [f32; 4],
    corner_radius: f32,
    refraction_strength: f32,
    dispersion_strength: f32,
    specular_strength: f32,
    blur_strength: f32,
    grain_strength: f32,
    is_dark: bool,
}

/// Shared `wgpu` pipeline holding the compiled WGSL shader, uniform buffer, and cached GPU texture.
pub struct LiquidGlassPipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    sampler: wgpu::Sampler,
    bind_group: Option<wgpu::BindGroup>,
    uploaded_backdrop_id: u64,
    texture_format: wgpu::TextureFormat,
}

impl LiquidGlassPipeline {
    fn upload_backdrop(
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
            label: Some("rexplorer.liquid_glass.backdrop"),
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
            label: Some("rexplorer.liquid_glass.bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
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

        self.bind_group = Some(bind_group);
        self.uploaded_backdrop_id = id;
    }
}

impl Pipeline for LiquidGlassPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rexplorer.liquid_glass.shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(WGSL_SOURCE)),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rexplorer.liquid_glass.bind_group_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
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
            label: Some("rexplorer.liquid_glass.uniforms"),
            size: 112,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rexplorer.liquid_glass.sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rexplorer.liquid_glass.pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rexplorer.liquid_glass.pipeline"),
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
            sampler,
            bind_group: None,
            uploaded_backdrop_id: 0,
            texture_format: crate::glass_renderer::backdrop_format(format),
        }
    }
}

impl Primitive for LiquidGlassPrimitive {
    type Pipeline = LiquidGlassPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        if pipeline.uploaded_backdrop_id != self.backdrop_id {
            pipeline.upload_backdrop(
                device,
                queue,
                self.backdrop_id,
                self.backdrop_width,
                self.backdrop_height,
                &self.backdrop_rgba,
            );
        }

        let scale = viewport.scale_factor();
        #[allow(clippy::cast_precision_loss)]
        let tex_aspect = self.backdrop_width as f32 / (self.backdrop_height.max(1) as f32);

        let origin_x = (bounds.x - self.local_offset[0]) * scale;
        let origin_y = (bounds.y - self.local_offset[1]) * scale;

        let floats: [f32; 28] = [
            // size_cursor
            self.true_size[0] * scale,
            self.true_size[1] * scale,
            self.cursor_uv[0],
            self.cursor_uv[1],
            // lens_rect
            self.lens_rect_logical[0] * scale,
            self.lens_rect_logical[1] * scale,
            self.lens_rect_logical[2] * scale,
            self.lens_rect_logical[3] * scale,
            // pill_rect
            self.pill_rect_logical[0] * scale,
            self.pill_rect_logical[1] * scale,
            self.pill_rect_logical[2] * scale,
            self.pill_rect_logical[3] * scale,
            // tint
            self.tint[0],
            self.tint[1],
            self.tint[2],
            self.tint[3],
            // optics
            self.corner_radius * scale,
            self.refraction_strength,
            self.dispersion_strength,
            self.specular_strength,
            // extra
            self.blur_strength,
            self.grain_strength,
            if self.is_dark { 1.0 } else { 0.0 },
            tex_aspect,
            // canvas_origin
            origin_x,
            origin_y,
            0.0,
            0.0,
        ];

        let mut bytes = [0u8; 112];
        for (slot, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
            slot.copy_from_slice(&value.to_ne_bytes());
        }

        queue.write_buffer(&pipeline.uniform_buffer, 0, &bytes);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(bind_group) = &pipeline.bind_group else {
            return false;
        };
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}
