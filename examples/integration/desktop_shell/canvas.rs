//! Shared-device procedural GPU viewport rendered into a `wgpu::Texture`
//! and bound zero-copy into the `Live GPU` window via `View::foreign_texture`.
//!
//! Uses a single fullscreen triangle pass and strictly WebGPU-valid WGSL
//! (uniform control flow, no non-default device limits) so the exact same
//! renderer runs on Vulkan, Metal, DX12, and WebGPU.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

/// Texture format sampled linearly by Lumina's SDF pipeline.
pub const FOREIGN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FieldUniforms {
    time: f32,
    aspect: f32,
    is_dark: f32,
    _pad: f32,
}

const SHADER_WGSL: &str = r#"
struct Uniforms {
    time: f32,
    aspect: f32,
    is_dark: f32,
    _pad: f32,
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn palette(t: f32, is_dark: f32) -> vec3<f32> {
    // Rich deep-studio GPU viewport in both schemes (slightly brighter indigo
    // lift in Light mode) so waves pop crisply and refract vividly under glass.
    let dark_a = vec3<f32>(0.06, 0.10, 0.20);
    let dark_b = vec3<f32>(0.22, 0.42, 0.56);
    let dark_c = vec3<f32>(1.0, 1.0, 1.0);
    let dark_d = vec3<f32>(0.02, 0.18, 0.36);

    let light_a = vec3<f32>(0.11, 0.18, 0.34);
    let light_b = vec3<f32>(0.28, 0.44, 0.56);
    let light_c = vec3<f32>(1.0, 1.0, 1.0);
    let light_d = vec3<f32>(0.04, 0.20, 0.38);

    let a = mix(light_a, dark_a, is_dark);
    let b = mix(light_b, dark_b, is_dark);
    let c = mix(light_c, dark_c, is_dark);
    let d = mix(light_d, dark_d, is_dark);
    return clamp(a + b * cos(6.2831853 * (c * t + d)), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let t = u.time;
    let p = vec2<f32>((in.uv.x - 0.5) * u.aspect, in.uv.y - 0.5);

    // Two drifting orbital wave sources + subtle harmonic interference.
    let c1 = vec2<f32>(cos(t * 0.47) * 0.28, sin(t * 0.39) * 0.22);
    let c2 = vec2<f32>(cos(t * 0.31 + 2.1) * 0.34, sin(t * 0.53 + 1.3) * 0.25);

    let d1 = length(p - c1);
    let d2 = length(p - c2);
    let ring1 = sin(d1 * 19.0 - t * 2.2) * exp(-d1 * 2.0);
    let ring2 = sin(d2 * 16.0 - t * 1.7 + 1.2) * exp(-d2 * 1.8);
    let field = 0.5 + 0.36 * (ring1 + ring2) + 0.14 * sin((p.x * 4.2 - p.y * 3.1) + t * 0.8);

    var col = palette(field, u.is_dark);

    // Crisp luminous contour lines on wave crests + warm accent core.
    let crest = smoothstep(0.76, 0.96, abs(ring1 + ring2));
    col = mix(col, vec3<f32>(0.62, 0.88, 1.0), crest * 0.48);
    let core = exp(-d1 * 7.5) * 0.55 + exp(-d2 * 7.5) * 0.45;
    col = mix(col, vec3<f32>(1.0, 0.72, 0.45), clamp(core, 0.0, 0.75));

    // Quiet coordinate reticle grid.
    let grid_uv = fract(p * 6.0);
    let gx = smoothstep(0.022, 0.0, min(grid_uv.x, 1.0 - grid_uv.x));
    let gy = smoothstep(0.022, 0.0, min(grid_uv.y, 1.0 - grid_uv.y));
    let grid = max(gx, gy) * 0.10;
    col = mix(col, vec3<f32>(1.0), grid);

    // Soft radial vignette.
    let vig = 1.0 - smoothstep(0.35, 1.08, length(p));
    col = col * mix(0.62, 1.0, vig);

    return vec4<f32>(col, 1.0);
}
"#;

/// Procedural GPU renderer sharing Lumina's `wgpu::Device`.
pub struct ForeignFieldRenderer {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    texture: wgpu::Texture,
    view: Arc<wgpu::TextureView>,
    width: u32,
    height: u32,
    time: f32,
    dirty: bool,
}

impl ForeignFieldRenderer {
    /// Creates the pipeline and initial offscreen target on `device`.
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let width = width.clamp(64, 2048);
        let height = height.clamp(64, 2048);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Desktop Shell Live GPU Field Shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Desktop Shell Field Uniforms Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Desktop Shell Field Uniforms"),
            size: std::mem::size_of::<FieldUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Desktop Shell Field Bind Group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Desktop Shell Field Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Desktop Shell Field Pipeline"),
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
                    format: FOREIGN_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let (texture, view) = create_target(device, width, height);

        Self {
            pipeline,
            uniform_buffer,
            bind_group,
            texture,
            view,
            width,
            height,
            time: 1.4,
            dirty: true,
        }
    }

    /// Texture view registered with `Renderer::register_foreign_texture`.
    pub fn view(&self) -> Arc<wgpu::TextureView> {
        Arc::clone(&self.view)
    }

    /// Current offscreen physical dimensions.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Marks the target dirty (for example when light/dark scheme toggles while paused).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Resizes the offscreen texture if physical dimensions changed.
    /// Returns `true` if a new `TextureView` was created and must be passed to
    /// `Renderer::update_foreign_texture`.
    pub fn resize_if_needed(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        let width = width.clamp(64, 2048);
        let height = height.clamp(64, 2048);
        if self.width == width && self.height == height {
            return false;
        }
        let (texture, view) = create_target(device, width, height);
        self.texture = texture;
        self.view = view;
        self.width = width;
        self.height = height;
        self.dirty = true;
        true
    }

    /// Advances the procedural clock when playing and renders a frame if playing or dirty.
    pub fn render_if_needed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dt: f32,
        playing: bool,
        is_dark: bool,
    ) {
        if playing {
            self.time += dt.clamp(0.0, 0.1);
            self.dirty = true;
        }
        if !self.dirty {
            return;
        }
        self.dirty = false;

        let uniforms = FieldUniforms {
            time: self.time,
            aspect: self.width as f32 / self.height.max(1) as f32,
            is_dark: if is_dark { 1.0 } else { 0.0 },
            _pad: 0.0,
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Desktop Shell Field Encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Desktop Shell Field Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit(std::iter::once(encoder.finish()));
    }
}

fn create_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, Arc<wgpu::TextureView>) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Desktop Shell Live GPU Texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FOREIGN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = Arc::new(texture.create_view(&wgpu::TextureViewDescriptor::default()));
    (texture, view)
}
