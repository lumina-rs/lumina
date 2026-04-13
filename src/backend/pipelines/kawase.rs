//! Kawase blur pipeline for fast, high-quality backdrop blur effects.
//!
//! Kawase blur is ~7× faster than Gaussian blur with near-identical visual
//! results. It uses an iterative 5-tap diagonal pattern that converges to
//! a Gaussian distribution.
//!
//! # Algorithm
//!
//! Each iteration samples 5 points in a diagonal pattern:
//! - Center
//! - Top-left, top-right, bottom-left, bottom-right (at offset distance)
//!
//! The offset increases each iteration (0.5, 1.5, 2.5, 3.5, ...), creating
//! a progressively larger blur that approximates a Gaussian.
//!
//! # Performance
//!
//! At 1080p with 0.5× downsample:
//! - 4 iterations: ~0.3ms (vs 2.1ms for Gaussian)
//! - 6 iterations: ~0.45ms
//!
//! # Reference
//!
//! GDC 2003 - Kawase, "Frame Buffer Postprocessing Effects in
//! DOUBLE-S.T.E.A.L (Wreckless)"

use std::cell::{Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::sdf::StencilCompare;

/// Uniform data passed to the Kawase blur shader.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct KawaseUniforms {
    /// Inverse of texture size for texel offsets
    pub texel_size: [f32; 2],
    /// Iteration offset: 0.5, 1.5, 2.5, 3.5, ... for iterations 1, 2, 3, 4, ...
    pub offset: f32,
    /// Padding for alignment
    pub _padding: f32,
}

impl Default for KawaseUniforms {
    fn default() -> Self {
        Self {
            texel_size: [1.0 / 800.0, 1.0 / 600.0],
            offset: 0.5,
            _padding: 0.0,
        }
    }
}

/// Parameters for a Kawase blur operation.
pub struct KawaseBlurParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Width of the textures in pixels.
    pub width: u32,
    /// Height of the textures in pixels.
    pub height: u32,
    /// Number of blur iterations. More iterations = larger blur radius.
    /// Recommended: 2-6. Default: 4.
    pub iterations: u32,
}

/// Pipeline for Kawase blur rendering.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches bind groups keyed by texture view pointer address.
/// This eliminates per-frame bind group allocations during blur passes.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when
/// render targets are resized/recreated.
pub struct KawasePipeline {
    pipeline: wgpu::RenderPipeline,
    pipeline_linear: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Cached bind groups keyed by texture view pointer address.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl KawasePipeline {
    /// Creates a new Kawase blur pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Kawase Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/kawase.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Kawase Uniform Bind Group Layout"),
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
                label: Some("Kawase Texture Bind Group Layout"),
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
            label: Some("Kawase Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Standard pipeline (sRGB passthrough)
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Kawase Pipeline"),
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
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Linear color space pipeline (prevents dark halos)
        let pipeline_linear = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Kawase Pipeline (Linear)"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main_linear"),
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
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Kawase Uniform Buffer"),
            size: std::mem::size_of::<KawaseUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Kawase Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler for blur texture sampling
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Kawase Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            pipeline_linear,
            uniform_buffer,
            uniform_bind_group,
            texture_bind_group_layout,
            sampler,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Gets or creates a cached bind group for the texture view.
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
                    label: Some("Kawase Texture Bind Group (Cached)"),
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

        Ref::filter_map(self.cached_bind_groups.borrow(), |cache| cache.get(&key)).ok()
    }

    /// Clears the bind group cache.
    ///
    /// Call this when render targets are resized or recreated.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Updates the uniform buffer with new parameters.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &KawaseUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Encodes a single Kawase blur iteration.
    ///
    /// This is the low-level method. For most use cases, prefer
    /// [`encode_blur`](Self::encode_blur) which handles ping-pong buffering.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_iteration(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        offset: f32,
        linear_space: bool,
    ) {
        let uniforms = KawaseUniforms {
            texel_size: [1.0 / width as f32, 1.0 / height as f32],
            offset,
            _padding: 0.0,
        };
        self.update_uniforms(queue, &uniforms);

        let Some(bind_group) = self.get_or_create_bind_group(device, source) else {
            return;
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Kawase Blur Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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

        let pipeline = if linear_space {
            &self.pipeline_linear
        } else {
            &self.pipeline
        };

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a complete Kawase blur with multiple iterations.
    ///
    /// Uses ping-pong buffering between `blur_a` and `blur_b` textures.
    /// After completion, the result is in the texture that was the last target.
    ///
    /// # Returns
    ///
    /// Returns `true` if the result is in `blur_a`, `false` if in `blur_b`.
    /// This allows the caller to know which texture to read from.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        iterations: u32,
        linear_space: bool,
    ) -> bool {
        let iterations = iterations.max(1);
        let mut result_in_a = false;

        for i in 0..iterations {
            // Offset increases each iteration: 0.5, 1.5, 2.5, 3.5, ...
            let offset = i as f32 + 0.5;

            // Alternate between textures
            let (source, target) = if i % 2 == 0 {
                (blur_a, blur_b)
            } else {
                (blur_b, blur_a)
            };

            self.encode_iteration(
                encoder,
                queue,
                device,
                source,
                target,
                width,
                height,
                offset,
                linear_space,
            );

            result_in_a = i % 2 == 1;
        }

        result_in_a
    }

    /// Encodes a complete Kawase blur with isolated uniform data per iteration.
    ///
    /// This method creates temporary uniform buffers and bind groups for each
    /// iteration, avoiding the GPU race condition that occurs when multiple blurs
    /// with different parameters are encoded into the same command encoder.
    ///
    /// Use this method when you need to blur multiple regions within the same
    /// command encoder submission (e.g., per-region backdrop blur).
    ///
    /// # Returns
    ///
    /// Returns `true` if the result is in `blur_a`, `false` if in `blur_b`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        iterations: u32,
        linear_space: bool,
    ) -> bool {
        let iterations = iterations.max(1);
        let mut result_in_a = false;

        let texel_size = [1.0 / width as f32, 1.0 / height as f32];

        for i in 0..iterations {
            // Offset increases each iteration: 0.5, 1.5, 2.5, 3.5, ...
            let offset = i as f32 + 0.5;

            let uniforms = KawaseUniforms {
                texel_size,
                offset,
                _padding: 0.0,
            };

            // Create a temporary uniform buffer for this specific iteration
            let temp_uniform_buffer =
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Kawase Temp Uniform Buffer"),
                    contents: bytemuck::bytes_of(&uniforms),
                    usage: wgpu::BufferUsages::UNIFORM,
                });

            // Create a temporary bind group for the uniforms
            let uniform_bind_group_layout = self.pipeline.get_bind_group_layout(0);
            let temp_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Kawase Temp Uniform Bind Group"),
                layout: &uniform_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: temp_uniform_buffer.as_entire_binding(),
                }],
            });

            // Alternate between textures
            let (source, target) = if i % 2 == 0 {
                (blur_a, blur_b)
            } else {
                (blur_b, blur_a)
            };

            // Create a fresh bind group for the source texture. Do NOT use
            // the pointer-based cache here: callers pass stack-local clones of
            // pool texture views, and consecutive calls to encode_blur_isolated
            // (for different regions) reuse the same stack address, causing the
            // cache to return a stale bind group that points to a different
            // texture array layer.
            let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Kawase Source Bind Group (Isolated)"),
                layout: &self.texture_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Kawase Blur Pass (Isolated)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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

            let pipeline = if linear_space {
                &self.pipeline_linear
            } else {
                &self.pipeline
            };

            render_pass.set_pipeline(pipeline);
            render_pass.set_bind_group(0, &temp_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &source_bind_group, &[]);
            render_pass.draw(0..3, 0..1);

            result_in_a = i % 2 == 1;
        }

        result_in_a
    }

    /// Converts a blur radius (sigma-like value) to iteration count.
    ///
    /// This provides visual equivalence with Gaussian blur for easier migration.
    /// The mapping is approximate but produces similar visual results.
    pub fn radius_to_iterations(radius: f32) -> u32 {
        // Empirical mapping: radius/5 gives similar blur spread
        // Clamped to reasonable range
        (radius / 5.0).round().clamp(1.0, 8.0) as u32
    }

    /// Returns a reference to the standard render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the linear color space render pipeline.
    #[inline]
    pub fn pipeline_linear(&self) -> &wgpu::RenderPipeline {
        &self.pipeline_linear
    }

    /// Creates a stencil-enabled pipeline variant.
    ///
    /// The returned [`KawaseStencilPipeline`] can be used to perform blur operations
    /// that are limited to regions marked in a stencil buffer. This is useful for
    /// optimizing blur on non-rectangular shapes where scissor rects would waste
    /// GPU work on pixels outside the actual shape.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `target_format` - The render target format
    /// * `compare` - Stencil comparison function (typically `Equal` to blur only marked regions)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create stencil pipeline that blurs only where stencil == 1
    /// let stencil_blur = kawase_pipeline.create_stencil_variant(
    ///     &device,
    ///     format,
    ///     StencilCompare::Equal,
    /// );
    ///
    /// // In render pass:
    /// stencil_blur.encode_blur(
    ///     &mut encoder,
    ///     &device,
    ///     blur_a,
    ///     blur_b,
    ///     width,
    ///     height,
    ///     iterations,
    ///     linear_space,
    ///     &stencil_view,
    ///     1, // reference value
    /// );
    /// ```
    pub fn create_stencil_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        compare: StencilCompare,
    ) -> KawaseStencilPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Kawase Blur Shader (Stencil)"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/kawase.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Kawase Uniform Bind Group Layout (Stencil)"),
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
                label: Some("Kawase Texture Bind Group Layout (Stencil)"),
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
            label: Some("Kawase Pipeline Layout (Stencil)"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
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

        // Standard pipeline (sRGB passthrough) with stencil
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Kawase Pipeline (Stencil)"),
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
            depth_stencil: Some(depth_stencil.clone()),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Linear color space pipeline with stencil
        let pipeline_linear = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Kawase Pipeline Linear (Stencil)"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main_linear"),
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

        KawaseStencilPipeline {
            pipeline,
            pipeline_linear,
            texture_bind_group_layout,
            compare,
        }
    }
}

/// A stencil-enabled variant of the Kawase blur pipeline.
///
/// Created by [`KawasePipeline::create_stencil_variant`]. This variant only processes
/// pixels where the stencil test passes, reducing GPU work for non-rectangular
/// blur regions.
///
/// # Performance
///
/// For non-rectangular shapes, stencil-based blur can save significant GPU work:
///
/// | Shape | Scissor Waste | Stencil Savings |
/// |-------|---------------|-----------------|
/// | Triangle | 50% | 50% fewer pixels |
/// | Hexagon | 13.4% | 13.4% fewer pixels |
/// | Star (5-pt) | 62% | 62% fewer pixels |
///
/// # Usage
///
/// First mark glass regions in stencil using [`SdfStencilPipeline`](super::SdfStencilPipeline),
/// then blur only the marked regions:
///
/// ```ignore
/// // 1. Mark glass region in stencil
/// let stencil_write = sdf_pipeline.create_stencil_variant(&device, StencilMode::write(1));
/// // ... render glass quads with stencil_write ...
///
/// // 2. Blur only where stencil == 1
/// let stencil_blur = kawase_pipeline.create_stencil_variant(
///     &device,
///     format,
///     StencilCompare::Equal,
/// );
/// stencil_blur.encode_blur(
///     &mut encoder,
///     &device,
///     blur_a,
///     blur_b,
///     width,
///     height,
///     4,
///     true,
///     &stencil_view,
///     1,
/// );
/// ```
pub struct KawaseStencilPipeline {
    pipeline: wgpu::RenderPipeline,
    pipeline_linear: wgpu::RenderPipeline,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    compare: StencilCompare,
}

impl KawaseStencilPipeline {
    /// Returns a reference to the standard render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the linear color space render pipeline.
    #[inline]
    pub fn pipeline_linear(&self) -> &wgpu::RenderPipeline {
        &self.pipeline_linear
    }

    /// Returns the stencil comparison function used by this pipeline.
    #[inline]
    pub fn compare(&self) -> StencilCompare {
        self.compare
    }

    /// Creates a bind group for a texture to be blurred.
    fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Kawase Stencil Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Encodes a complete Kawase blur with stencil masking.
    ///
    /// Only pixels where the stencil test passes will be blurred.
    /// Uses ping-pong buffering between `blur_a` and `blur_b` textures.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder
    /// * `device` - Device for resource creation
    /// * `blur_a` - First ping-pong texture
    /// * `blur_b` - Second ping-pong texture
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `iterations` - Number of blur iterations
    /// * `linear_space` - Whether to use linear color space (prevents dark halos)
    /// * `stencil_view` - Stencil buffer view
    /// * `stencil_reference` - Reference value for stencil test
    ///
    /// # Returns
    ///
    /// Returns `true` if the result is in `blur_a`, `false` if in `blur_b`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        iterations: u32,
        linear_space: bool,
        stencil_view: &wgpu::TextureView,
        stencil_reference: u32,
    ) -> bool {
        let iterations = iterations.max(1);
        let mut result_in_a = false;

        // Create sampler
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Kawase Stencil Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let texel_size = [1.0 / width as f32, 1.0 / height as f32];

        for i in 0..iterations {
            let offset = i as f32 + 0.5;

            let uniforms = KawaseUniforms {
                texel_size,
                offset,
                _padding: 0.0,
            };

            // Create temporary uniform buffer for this iteration
            let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Kawase Stencil Uniform Buffer"),
                contents: bytemuck::bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });

            let uniform_bind_group_layout = self.pipeline.get_bind_group_layout(0);
            let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Kawase Stencil Uniform Bind Group"),
                layout: &uniform_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                }],
            });

            let (source, target) = if i % 2 == 0 {
                (blur_a, blur_b)
            } else {
                (blur_b, blur_a)
            };

            let texture_bind_group = self.create_texture_bind_group(device, source, &sampler);

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Kawase Blur Pass (Stencil)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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

            let pipeline = if linear_space {
                &self.pipeline_linear
            } else {
                &self.pipeline
            };

            render_pass.set_pipeline(pipeline);
            render_pass.set_stencil_reference(stencil_reference);
            render_pass.set_bind_group(0, &uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &texture_bind_group, &[]);
            render_pass.draw(0..3, 0..1);

            result_in_a = i % 2 == 1;
        }

        result_in_a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kawase_uniforms_default() {
        let uniforms = KawaseUniforms::default();
        assert!((uniforms.offset - 0.5).abs() < 0.001);
    }

    // ========================================================================
    // KawaseStencilPipeline Tests (non-GPU)
    // ========================================================================

    #[test]
    fn kawase_stencil_pipeline_compare_equal() {
        // Test that StencilCompare::Equal is properly stored
        // Note: Actual pipeline creation requires GPU device
        let compare = StencilCompare::Equal;
        assert_eq!(compare.to_wgpu(), wgpu::CompareFunction::Equal);
    }

    #[test]
    fn kawase_stencil_pipeline_compare_not_equal() {
        let compare = StencilCompare::NotEqual;
        assert_eq!(compare.to_wgpu(), wgpu::CompareFunction::NotEqual);
    }

    #[test]
    fn kawase_stencil_pipeline_compare_always() {
        let compare = StencilCompare::Always;
        assert_eq!(compare.to_wgpu(), wgpu::CompareFunction::Always);
    }

    #[test]
    fn kawase_stencil_pipeline_compare_never() {
        let compare = StencilCompare::Never;
        assert_eq!(compare.to_wgpu(), wgpu::CompareFunction::Never);
    }

    #[test]
    fn kawase_stencil_pipeline_compare_less() {
        let compare = StencilCompare::Less;
        assert_eq!(compare.to_wgpu(), wgpu::CompareFunction::Less);
    }

    #[test]
    fn kawase_stencil_pipeline_compare_greater() {
        let compare = StencilCompare::Greater;
        assert_eq!(compare.to_wgpu(), wgpu::CompareFunction::Greater);
    }

    #[test]
    fn kawase_uniforms_size() {
        // Verify uniform struct is 16 bytes (4 x f32)
        assert_eq!(std::mem::size_of::<KawaseUniforms>(), 16);
    }

    #[test]
    fn kawase_uniforms_texel_size_default() {
        let uniforms = KawaseUniforms::default();
        // Default is 1/800 x 1/600
        assert!((uniforms.texel_size[0] - 1.0 / 800.0).abs() < 0.0001);
        assert!((uniforms.texel_size[1] - 1.0 / 600.0).abs() < 0.0001);
    }

    #[test]
    fn kawase_uniforms_texel_size_1920x1080() {
        let uniforms = KawaseUniforms {
            texel_size: [1.0 / 1920.0, 1.0 / 1080.0],
            ..Default::default()
        };
        assert!((uniforms.texel_size[0] - 1.0 / 1920.0).abs() < 0.00001);
        assert!((uniforms.texel_size[1] - 1.0 / 1080.0).abs() < 0.00001);
    }

    #[test]
    fn kawase_uniforms_offset_iteration_0() {
        // First iteration uses offset 0.5
        let uniforms = KawaseUniforms {
            offset: 0.5,
            ..Default::default()
        };
        assert!((uniforms.offset - 0.5).abs() < 0.001);
    }

    #[test]
    fn kawase_uniforms_offset_iteration_1() {
        // Second iteration uses offset 1.5
        let uniforms = KawaseUniforms {
            offset: 1.5,
            ..Default::default()
        };
        assert!((uniforms.offset - 1.5).abs() < 0.001);
    }

    #[test]
    fn kawase_uniforms_offset_iteration_2() {
        // Third iteration uses offset 2.5
        let uniforms = KawaseUniforms {
            offset: 2.5,
            ..Default::default()
        };
        assert!((uniforms.offset - 2.5).abs() < 0.001);
    }

    #[test]
    fn kawase_uniforms_offset_progression() {
        // Offset follows pattern: 0.5, 1.5, 2.5, 3.5, ...
        for i in 0..8u32 {
            let expected_offset = i as f32 + 0.5;
            let uniforms = KawaseUniforms {
                offset: expected_offset,
                ..Default::default()
            };
            assert!((uniforms.offset - expected_offset).abs() < 0.001);
        }
    }

    #[test]
    fn kawase_uniforms_pod_zeroable() {
        let zeroed: KawaseUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.texel_size, [0.0, 0.0]);
        assert_eq!(zeroed.offset, 0.0);
    }

    #[test]
    fn radius_to_iterations_mapping() {
        // Small radius
        assert_eq!(KawasePipeline::radius_to_iterations(5.0), 1);
        // Medium radius
        assert_eq!(KawasePipeline::radius_to_iterations(20.0), 4);
        // Large radius
        assert_eq!(KawasePipeline::radius_to_iterations(40.0), 8);
        // Very large radius (clamped)
        assert_eq!(KawasePipeline::radius_to_iterations(100.0), 8);
    }

    #[test]
    fn radius_to_iterations_minimum() {
        // Very small radius still gives at least 1 iteration
        assert_eq!(KawasePipeline::radius_to_iterations(0.0), 1);
        assert_eq!(KawasePipeline::radius_to_iterations(1.0), 1);
        assert_eq!(KawasePipeline::radius_to_iterations(2.5), 1);
    }

    #[test]
    fn radius_to_iterations_boundary_values() {
        // Test boundary between iteration counts
        assert_eq!(KawasePipeline::radius_to_iterations(7.5), 2);
        assert_eq!(KawasePipeline::radius_to_iterations(12.5), 3);
        assert_eq!(KawasePipeline::radius_to_iterations(17.5), 4);
    }

    #[test]
    fn radius_to_iterations_clamped_maximum() {
        // Very large values are clamped to 8
        assert_eq!(KawasePipeline::radius_to_iterations(50.0), 8);
        assert_eq!(KawasePipeline::radius_to_iterations(1000.0), 8);
        assert_eq!(KawasePipeline::radius_to_iterations(f32::MAX), 8);
    }

    #[test]
    fn radius_to_iterations_negative_clamped() {
        // Negative radius should clamp to minimum
        assert_eq!(KawasePipeline::radius_to_iterations(-5.0), 1);
    }
}
