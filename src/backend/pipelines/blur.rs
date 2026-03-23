//! Gaussian blur pipeline for backdrop blur effects.
//!
//! Implements a separable two-pass Gaussian blur:
//! 1. Horizontal pass: blur_a -> blur_b
//! 2. Vertical pass: blur_b -> blur_a
//!
//! The separation reduces complexity from O(n^2) to O(2n) texture samples.

use std::cell::{Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::sdf::StencilCompare;

/// Uniform data passed to the blur shader.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BlurUniforms {
    /// Direction: (1.0, 0.0) for horizontal, (0.0, 1.0) for vertical
    pub direction: [f32; 2],
    /// Inverse of texture size for texel offsets
    pub texel_size: [f32; 2],
    /// Blur sigma (controls kernel size and spread)
    pub sigma: f32,
    /// Padding for alignment
    pub _padding: f32,
}

impl Default for BlurUniforms {
    fn default() -> Self {
        Self {
            direction: [1.0, 0.0],
            texel_size: [1.0 / 800.0, 1.0 / 600.0],
            sigma: 8.0,
            _padding: 0.0,
        }
    }
}

/// Parameters for a blur pass operation.
pub struct BlurPassParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Width of the textures in pixels.
    pub width: u32,
    /// Height of the textures in pixels.
    pub height: u32,
    /// Blur sigma (controls kernel size and spread).
    pub sigma: f32,
}

/// Pipeline for Gaussian blur rendering.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches bind groups keyed by texture view pointer address.
/// This eliminates per-frame bind group allocations during blur passes.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when
/// render targets are resized/recreated.
///
/// # Two-Buffer Design
///
/// Uses separate uniform buffers for horizontal and vertical passes to avoid
/// a GPU race condition. With a single buffer, both `queue.write_buffer()` calls
/// are staged before GPU execution, causing the second write to overwrite the first.
/// Separate buffers ensure each pass sees its correct direction value.
pub struct BlurPipeline {
    pipeline: wgpu::RenderPipeline,
    /// Uniform buffer for horizontal pass (direction = [1, 0])
    horizontal_uniform_buffer: wgpu::Buffer,
    /// Uniform buffer for vertical pass (direction = [0, 1])
    vertical_uniform_buffer: wgpu::Buffer,
    /// Bind group for horizontal pass uniforms
    horizontal_uniform_bind_group: wgpu::BindGroup,
    /// Bind group for vertical pass uniforms
    vertical_uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Cached bind groups keyed by texture view pointer address.
    /// Uses RefCell for interior mutability to allow caching with &self.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl BlurPipeline {
    /// Creates a new blur pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/blur.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Uniform Bind Group Layout"),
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

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Texture Bind Group Layout"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout"),
            bind_group_layouts: &[Some(&uniform_bind_group_layout), Some(&texture_bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Blur Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[], // Full-screen triangle uses vertex_index
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None, // No blending, just write the blurred result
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
            multiview_mask: None,
            cache: None,
        });

        // Create separate uniform buffers for horizontal and vertical passes
        // This avoids a race condition where both queue.write_buffer() calls
        // are staged before GPU execution, causing the second to overwrite the first.
        let horizontal_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Blur Horizontal Uniform Buffer"),
            size: std::mem::size_of::<BlurUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let vertical_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Blur Vertical Uniform Buffer"),
            size: std::mem::size_of::<BlurUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create bind groups for each pass
        let horizontal_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Horizontal Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: horizontal_uniform_buffer.as_entire_binding(),
            }],
        });

        let vertical_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Vertical Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: vertical_uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler for blur texture sampling
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Blur Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            horizontal_uniform_buffer,
            vertical_uniform_buffer,
            horizontal_uniform_bind_group,
            vertical_uniform_bind_group,
            texture_bind_group_layout,
            sampler,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Creates a bind group for a texture to be blurred.
    ///
    /// Note: Prefer [`ensure_bind_group_cached`](Self::ensure_bind_group_cached)
    /// for cached access.
    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Gets or creates a cached bind group for the texture view.
    ///
    /// This avoids per-frame bind group allocations by caching based on the
    /// texture view pointer address. Uses interior mutability for ergonomic API.
    ///
    /// Returns a `Ref` to the bind group that must be held during the render pass.
    fn get_or_create_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> Option<Ref<'_, wgpu::BindGroup>> {
        let key = texture_view as *const _ as usize;

        // Ensure the bind group exists (mutable borrow scope)
        {
            let mut cache = self.cached_bind_groups.borrow_mut();
            cache.entry(key).or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Blur Texture Bind Group (Cached)"),
                    layout: &self.texture_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(texture_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                })
            });
        }

        Ref::filter_map(self.cached_bind_groups.borrow(), |cache| {
            cache.get(&key)
        }).ok()
    }

    /// Clears the bind group cache.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    ///
    /// Useful for debugging and performance monitoring.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the texture bind group layout.
    #[inline]
    pub fn texture_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.texture_bind_group_layout
    }

    /// Encodes a horizontal blur pass.
    ///
    /// This method uses bind group caching for improved performance.
    /// The bind group is cached based on the source texture view pointer.
    pub fn encode_horizontal_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
    ) {
        let uniforms = BlurUniforms {
            direction: [1.0, 0.0], // Horizontal
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            _padding: 0.0,
        };
        // Write to horizontal-specific buffer to avoid race condition
        queue.write_buffer(
            &self.horizontal_uniform_buffer,
            0,
            bytemuck::bytes_of(&uniforms),
        );

        // Get or create cached bind group
        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blur Horizontal Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &self.horizontal_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1); // Full-screen triangle
    }

    /// Encodes a vertical blur pass.
    ///
    /// This method uses bind group caching for improved performance.
    /// The bind group is cached based on the source texture view pointer.
    pub fn encode_vertical_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
    ) {
        let uniforms = BlurUniforms {
            direction: [0.0, 1.0], // Vertical
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            _padding: 0.0,
        };
        // Write to vertical-specific buffer to avoid race condition
        queue.write_buffer(
            &self.vertical_uniform_buffer,
            0,
            bytemuck::bytes_of(&uniforms),
        );

        // Get or create cached bind group
        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blur Vertical Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &self.vertical_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1); // Full-screen triangle
    }

    /// Creates a stencil-enabled pipeline variant.
    ///
    /// The returned [`BlurStencilPipeline`] can be used to perform blur operations
    /// that are limited to regions marked in a stencil buffer.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `target_format` - The render target format
    /// * `compare` - Stencil comparison function (typically `Equal` to blur only marked regions)
    pub fn create_stencil_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        compare: StencilCompare,
    ) -> BlurStencilPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blur Shader (Stencil)"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/blur.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Uniform Bind Group Layout (Stencil)"),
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

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Texture Bind Group Layout (Stencil)"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout (Stencil)"),
            bind_group_layouts: &[Some(&uniform_bind_group_layout), Some(&texture_bind_group_layout)],
            immediate_size: 0,
        });

        // Stencil state for test-only (blur only where stencil passes)
        let depth_stencil = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Stencil8,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState {
                front: wgpu::StencilFaceState {
                    compare: compare.to_wgpu(),
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::Keep,
                },
                back: wgpu::StencilFaceState {
                    compare: compare.to_wgpu(),
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::Keep,
                },
                read_mask: 0xFF,
                write_mask: 0x00, // Don't write to stencil
            },
            bias: wgpu::DepthBiasState::default(),
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Blur Pipeline (Stencil)"),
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
                    format: target_format,
                    blend: None,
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
            depth_stencil: Some(depth_stencil),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create sampler
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Blur Stencil Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        BlurStencilPipeline {
            pipeline,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            compare,
        }
    }
}

/// A stencil-enabled variant of the Gaussian blur pipeline.
///
/// Created by [`BlurPipeline::create_stencil_variant`]. This variant only processes
/// pixels where the stencil test passes, reducing GPU work for non-rectangular
/// blur regions.
pub struct BlurStencilPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    compare: StencilCompare,
}

impl BlurStencilPipeline {
    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns the stencil comparison function used by this pipeline.
    #[inline]
    pub fn compare(&self) -> StencilCompare {
        self.compare
    }

    /// Encodes a horizontal blur pass with stencil masking.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_horizontal_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
        stencil_view: &wgpu::TextureView,
        stencil_reference: u32,
    ) {
        let uniforms = BlurUniforms {
            direction: [1.0, 0.0],
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            _padding: 0.0,
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blur Stencil Horizontal Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blur Horizontal Pass (Stencil)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: stencil_view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_stencil_reference(stencil_reference);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a vertical blur pass with stencil masking.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_vertical_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
        stencil_view: &wgpu::TextureView,
        stencil_reference: u32,
    ) {
        let uniforms = BlurUniforms {
            direction: [0.0, 1.0],
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            _padding: 0.0,
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blur Stencil Vertical Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blur Vertical Pass (Stencil)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: stencil_view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_stencil_reference(stencil_reference);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_uniforms_default() {
        let uniforms = BlurUniforms::default();
        assert_eq!(uniforms.direction, [1.0, 0.0]);
        assert!((uniforms.sigma - 8.0).abs() < 0.001);
    }

    #[test]
    fn blur_uniforms_size() {
        // Verify uniform struct is 24 bytes (6 x f32)
        assert_eq!(std::mem::size_of::<BlurUniforms>(), 24);
    }

    #[test]
    fn blur_uniforms_direction_horizontal() {
        let uniforms = BlurUniforms {
            direction: [1.0, 0.0],
            ..Default::default()
        };
        // Horizontal: x=1, y=0
        assert_eq!(uniforms.direction[0], 1.0);
        assert_eq!(uniforms.direction[1], 0.0);
    }

    #[test]
    fn blur_uniforms_direction_vertical() {
        let uniforms = BlurUniforms {
            direction: [0.0, 1.0],
            ..Default::default()
        };
        // Vertical: x=0, y=1
        assert_eq!(uniforms.direction[0], 0.0);
        assert_eq!(uniforms.direction[1], 1.0);
    }

    #[test]
    fn blur_uniforms_texel_size_800x600() {
        let uniforms = BlurUniforms::default();
        // Default is 1/800 x 1/600
        assert!((uniforms.texel_size[0] - 1.0 / 800.0).abs() < 0.0001);
        assert!((uniforms.texel_size[1] - 1.0 / 600.0).abs() < 0.0001);
    }

    #[test]
    fn blur_uniforms_texel_size_1920x1080() {
        let uniforms = BlurUniforms {
            texel_size: [1.0 / 1920.0, 1.0 / 1080.0],
            ..Default::default()
        };
        assert!((uniforms.texel_size[0] - 1.0 / 1920.0).abs() < 0.00001);
        assert!((uniforms.texel_size[1] - 1.0 / 1080.0).abs() < 0.00001);
    }

    #[test]
    fn blur_uniforms_texel_size_4k() {
        let uniforms = BlurUniforms {
            texel_size: [1.0 / 3840.0, 1.0 / 2160.0],
            ..Default::default()
        };
        assert!((uniforms.texel_size[0] - 1.0 / 3840.0).abs() < 0.000001);
        assert!((uniforms.texel_size[1] - 1.0 / 2160.0).abs() < 0.000001);
    }

    #[test]
    fn blur_uniforms_sigma_small() {
        let uniforms = BlurUniforms {
            sigma: 2.0,
            ..Default::default()
        };
        assert!((uniforms.sigma - 2.0).abs() < 0.001);
    }

    #[test]
    fn blur_uniforms_sigma_large() {
        let uniforms = BlurUniforms {
            sigma: 50.0,
            ..Default::default()
        };
        assert!((uniforms.sigma - 50.0).abs() < 0.001);
    }

    #[test]
    fn blur_uniforms_pod_zeroable() {
        let zeroed: BlurUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.direction, [0.0, 0.0]);
        assert_eq!(zeroed.texel_size, [0.0, 0.0]);
        assert_eq!(zeroed.sigma, 0.0);
    }
}
