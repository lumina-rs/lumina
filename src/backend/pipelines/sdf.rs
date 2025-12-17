//! SDF (Signed Distance Field) rendering pipeline.
//!
//! This pipeline supports a two-tier uniform system for late-latching input:
//! - **Early uniforms** (group 0): Viewport size, time - updated once per frame
//! - **Late uniforms** (group 2): Cursor position - updated just before GPU submission
//!
//! The late uniforms allow cursor position to be sampled as late as possible,
//! reducing input-to-display latency from ~16ms to ~1-2ms.

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{QuadInstance, QuadVertex};
use crate::backend::cursors::LateUniforms;

/// Early uniform data passed to the SDF shader.
///
/// These uniforms are stable throughout the frame and updated once
/// during frame preparation.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct Uniforms {
    /// Viewport size in pixels [width, height]
    pub viewport_size: [f32; 2],
    /// Time in seconds for animated effects
    pub time: f32,
    /// Padding to align to 16 bytes
    pub _padding: f32,
}

impl Default for Uniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            time: 0.0,
            _padding: 0.0,
        }
    }
}

/// Pipeline for rendering SDF-based shapes.
///
/// Uses instance batching to render many shapes in a single draw call.
/// Supports late-latching input via separate early and late uniform buffers.
pub struct SdfPipeline {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    /// Early uniforms (viewport, time) - updated once per frame
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    /// Late uniforms (cursor position) - updated just before GPU submission
    late_uniform_buffer: wgpu::Buffer,
    late_uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    /// Dummy texture bind group used when no texture is provided
    dummy_texture_bind_group: wgpu::BindGroup,
}

impl SdfPipeline {
    /// Creates a new SDF pipeline.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, surface_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SDF Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/sdf.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Texture Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        // Create late uniform bind group layout (group 2) - for late-latching cursor input
        let late_uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Late Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SDF Pipeline Layout"),
            bind_group_layouts: &[
                &uniform_bind_group_layout,
                &texture_bind_group_layout,
                &late_uniform_bind_group_layout,
            ],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("SDF Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[QuadVertex::LAYOUT, QuadInstance::LAYOUT],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Create and initialize vertex buffer with unit quad data
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Vertex Buffer"),
            size: std::mem::size_of_val(&QuadVertex::UNIT_QUAD) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&QuadVertex::UNIT_QUAD));

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Uniform Buffer"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SDF Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create late uniform buffer (for cursor position - updated just before GPU submission)
        let late_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Late Uniform Buffer"),
            size: std::mem::size_of::<LateUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Initialize late uniform buffer with default values (cursor at 0,0, pressure 1.0)
        let default_late_uniforms = LateUniforms::default();
        queue.write_buffer(
            &late_uniform_buffer,
            0,
            bytemuck::bytes_of(&default_late_uniforms),
        );

        // Create late uniform bind group
        let late_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SDF Late Uniform Bind Group"),
            layout: &late_uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: late_uniform_buffer.as_entire_binding(),
            }],
        });

        // Create a 1x1 white dummy texture for when no texture is bound
        let dummy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("SDF Dummy Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &dummy_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8, 255, 255, 255], // White pixel
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );

        let dummy_texture_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let dummy_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SDF Dummy Sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let dummy_texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SDF Dummy Texture Bind Group"),
            layout: &texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&dummy_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&dummy_sampler),
                },
            ],
        });

        Self {
            pipeline,
            vertex_buffer,
            uniform_buffer,
            uniform_bind_group,
            late_uniform_buffer,
            late_uniform_bind_group,
            texture_bind_group_layout,
            dummy_texture_bind_group,
        }
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        &self.vertex_buffer
    }

    /// Returns a reference to the uniform buffer.
    #[inline]
    pub fn uniform_buffer(&self) -> &wgpu::Buffer {
        &self.uniform_buffer
    }

    /// Returns a reference to the uniform bind group.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    /// Returns a reference to the texture bind group layout.
    #[inline]
    pub fn texture_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.texture_bind_group_layout
    }

    /// Returns a reference to the dummy texture bind group.
    #[inline]
    pub fn dummy_texture_bind_group(&self) -> &wgpu::BindGroup {
        &self.dummy_texture_bind_group
    }

    /// Updates the early uniform buffer with new values.
    ///
    /// Call this once per frame during frame preparation.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &Uniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Returns a reference to the late uniform buffer.
    #[inline]
    pub fn late_uniform_buffer(&self) -> &wgpu::Buffer {
        &self.late_uniform_buffer
    }

    /// Returns a reference to the late uniform bind group.
    #[inline]
    pub fn late_uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.late_uniform_bind_group
    }

    /// Updates the late uniform buffer with cursor position.
    ///
    /// Call this just before GPU submission for minimal input latency.
    /// This should be the last uniform update before the render pass.
    pub fn update_late_uniforms(&self, queue: &wgpu::Queue, late_uniforms: &LateUniforms) {
        queue.write_buffer(&self.late_uniform_buffer, 0, bytemuck::bytes_of(late_uniforms));
    }

    /// Updates the late uniform buffer from a cursor position.
    ///
    /// Convenience method that reads from a [`CursorPosition`] and updates
    /// the late uniform buffer in one call.
    pub fn update_cursor(&self, queue: &wgpu::Queue, cursor: &crate::backend::cursors::CursorPosition) {
        let late_uniforms = LateUniforms::from_cursor(cursor);
        self.update_late_uniforms(queue, &late_uniforms);
    }
}
