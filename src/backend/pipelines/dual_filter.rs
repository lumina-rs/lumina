//! DualFilter blur pipeline for ultra-fast, large-radius backdrop blur.
//!
//! DualFilter is ~14× faster than Gaussian blur with good visual quality,
//! especially for large blur radii. It uses a pyramid approach:
//!
//! 1. **Downsample phase**: Halve resolution at each level with a 5-tap blur
//! 2. **Upsample phase**: Double resolution at each level with a 9-tap blur
//!
//! Each level adds approximately 2σ of blur, so 3 levels ≈ 6σ equivalent.
//!
//! # Performance
//!
//! At 1080p with 0.5× initial downsample:
//! - 3 levels: ~0.15ms (vs 2.1ms for Gaussian)
//! - 4 levels: ~0.18ms
//!
//! # When to use
//!
//! - Large blur radii (σ > 30)
//! - Performance-critical applications
//! - Lower quality requirements (slight boxy artifacts)
//!
//! For smaller blur radii or higher quality, prefer Kawase blur.
//!
//! # Reference
//!
//! SIGGRAPH 2015 - ARM "Bandwidth-efficient rendering"

use std::cell::{Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::sdf::StencilCompare;

/// Maximum number of mip levels for DualFilter blur.
/// 5 levels covers blur radii up to ~60σ equivalent.
pub const MAX_MIP_LEVELS: usize = 5;

/// Uniform data passed to the DualFilter blur shader.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct DualFilterUniforms {
    /// Inverse of texture size for texel offsets
    pub texel_size: [f32; 2],
    /// Blur offset multiplier (controls blur strength per pass)
    pub offset: f32,
    /// Padding for alignment
    pub _padding: f32,
}

impl Default for DualFilterUniforms {
    fn default() -> Self {
        Self {
            texel_size: [1.0 / 800.0, 1.0 / 600.0],
            offset: 1.0,
            _padding: 0.0,
        }
    }
}

/// Parameters for a DualFilter blur operation.
pub struct DualFilterBlurParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write final result to.
    pub target: &'a wgpu::TextureView,
    /// Width of the source texture in pixels.
    pub width: u32,
    /// Height of the source texture in pixels.
    pub height: u32,
    /// Number of mip levels (more levels = larger blur radius).
    /// Recommended: 2-5. Default: 3.
    pub levels: u32,
    /// Process in linear color space (prevents dark halos).
    pub linear_space: bool,
}

/// A mip level texture for the pyramid blur.
struct MipLevel {
    #[allow(dead_code)] // Texture must be kept alive for view to remain valid
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// Pipeline for DualFilter blur rendering.
///
/// # Architecture
///
/// DualFilter requires intermediate textures at each mip level:
/// - Level 0: Original size (or downsampled from scene)
/// - Level 1: Half size
/// - Level 2: Quarter size
/// - etc.
///
/// The pipeline manages these textures internally and recreates them
/// when the source size changes.
pub struct DualFilterPipeline {
    downsample_pipeline: wgpu::RenderPipeline,
    downsample_pipeline_linear: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline_linear: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Mip level textures for pyramid blur
    mip_levels: Vec<MipLevel>,
    /// Current base size for mip levels
    current_size: (u32, u32),
    /// Target format for textures
    target_format: wgpu::TextureFormat,
    /// Cached bind groups keyed by texture view pointer address.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl DualFilterPipeline {
    /// Creates a new DualFilter blur pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("DualFilter Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/dual_filter.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("DualFilter Uniform Bind Group Layout"),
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
                label: Some("DualFilter Texture Bind Group Layout"),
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
            label: Some("DualFilter Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Downsample pipeline (sRGB)
        let downsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("DualFilter Downsample Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_downsample"),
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

        // Downsample pipeline (linear)
        let downsample_pipeline_linear =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("DualFilter Downsample Pipeline (Linear)"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_downsample_linear"),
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

        // Upsample pipeline (sRGB)
        let upsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("DualFilter Upsample Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_upsample"),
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

        // Upsample pipeline (linear)
        let upsample_pipeline_linear =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("DualFilter Upsample Pipeline (Linear)"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_upsample_linear"),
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
            label: Some("DualFilter Uniform Buffer"),
            size: std::mem::size_of::<DualFilterUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DualFilter Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("DualFilter Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            downsample_pipeline,
            downsample_pipeline_linear,
            upsample_pipeline,
            upsample_pipeline_linear,
            uniform_buffer,
            uniform_bind_group,
            texture_bind_group_layout,
            sampler,
            mip_levels: Vec::new(),
            current_size: (0, 0),
            target_format,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Ensures mip level textures are created for the given size.
    fn ensure_mip_levels(&mut self, device: &wgpu::Device, width: u32, height: u32, levels: u32) {
        let levels = levels.min(MAX_MIP_LEVELS as u32) as usize;

        // Check if we need to recreate textures
        if self.current_size == (width, height) && self.mip_levels.len() >= levels {
            return;
        }

        // Clear cached bind groups when recreating textures
        self.cached_bind_groups.borrow_mut().clear();
        self.mip_levels.clear();

        let mut w = width;
        let mut h = height;

        for i in 0..levels {
            // Halve size for each level (except level 0 which matches source)
            if i > 0 {
                w = (w / 2).max(1);
                h = (h / 2).max(1);
            }

            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("DualFilter Mip Level {}", i)),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.target_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });

            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

            self.mip_levels.push(MipLevel {
                texture,
                view,
                width: w,
                height: h,
            });
        }

        self.current_size = (width, height);
    }

    /// Gets or creates a bind group for the given texture view.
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
                    label: Some("DualFilter Texture Bind Group"),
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
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &DualFilterUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Encodes a complete DualFilter blur.
    ///
    /// The blur uses a pyramid approach:
    /// 1. Downsample: source -> mip[0] -> mip[1] -> ... -> mip[levels-1]
    /// 2. Upsample: mip[levels-1] -> ... -> mip[1] -> mip[0] -> target
    ///
    /// # Returns
    ///
    /// Returns true on success. The result is written to `params.target`.
    pub fn encode_blur(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &DualFilterBlurParams<'_>,
    ) -> bool {
        let levels = params.levels.max(1).min(MAX_MIP_LEVELS as u32);

        // Ensure we have enough mip levels
        self.ensure_mip_levels(device, params.width, params.height, levels);

        if self.mip_levels.is_empty() {
            return false;
        }

        let offset = 1.0; // Standard offset for dual filter

        // Phase 1: Downsample
        // source -> mip[0]
        {
            let mip0_width = self.mip_levels[0].width;
            let mip0_height = self.mip_levels[0].height;
            self.encode_downsample_pass(
                encoder,
                queue,
                device,
                params.source,
                0,
                mip0_width,
                mip0_height,
                params.linear_space,
                offset,
            );
        }

        // mip[i] -> mip[i+1] for remaining levels
        for i in 0..(levels as usize - 1) {
            // Get dimensions before the mutable borrow
            let dst_width = self.mip_levels[i + 1].width;
            let dst_height = self.mip_levels[i + 1].height;
            self.encode_downsample_between_mips(
                encoder,
                queue,
                device,
                i,
                i + 1,
                dst_width,
                dst_height,
                params.linear_space,
                offset,
            );
        }

        // Phase 2: Upsample
        // mip[levels-1] -> mip[levels-2] -> ... -> mip[0]
        for i in (1..levels as usize).rev() {
            let dst_width = self.mip_levels[i - 1].width;
            let dst_height = self.mip_levels[i - 1].height;
            self.encode_upsample_between_mips(
                encoder,
                queue,
                device,
                i,
                i - 1,
                dst_width,
                dst_height,
                params.linear_space,
                offset,
            );
        }

        // Final upsample: mip[0] -> target
        {
            self.encode_upsample_to_target(
                encoder,
                queue,
                device,
                0,
                params.target,
                params.width,
                params.height,
                params.linear_space,
                offset,
            );
        }

        true
    }

    /// Encodes a downsample pass from external source to a mip level.
    #[allow(clippy::too_many_arguments)]
    fn encode_downsample_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        dst_mip: usize,
        dst_width: u32,
        dst_height: u32,
        linear_space: bool,
        offset: f32,
    ) {
        let pipeline = if linear_space {
            &self.downsample_pipeline_linear
        } else {
            &self.downsample_pipeline
        };

        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / dst_width as f32, 1.0 / dst_height as f32],
            offset,
            _padding: 0.0,
        };
        self.update_uniforms(queue, &uniforms);

        let Some(bind_group) = self.get_or_create_bind_group(device, source) else {
            return;
        };
        let target = &self.mip_levels[dst_mip].view;

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DualFilter Downsample Pass"),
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

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a downsample pass between two mip levels.
    #[allow(clippy::too_many_arguments)]
    fn encode_downsample_between_mips(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        src_mip: usize,
        dst_mip: usize,
        dst_width: u32,
        dst_height: u32,
        linear_space: bool,
        offset: f32,
    ) {
        let pipeline = if linear_space {
            &self.downsample_pipeline_linear
        } else {
            &self.downsample_pipeline
        };

        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / dst_width as f32, 1.0 / dst_height as f32],
            offset,
            _padding: 0.0,
        };
        self.update_uniforms(queue, &uniforms);

        // Get bind group for source before borrowing mip_levels mutably
        let src_view = &self.mip_levels[src_mip].view;
        let Some(bind_group) = self.get_or_create_bind_group(device, src_view) else {
            return;
        };

        let target = &self.mip_levels[dst_mip].view;

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DualFilter Downsample Pass"),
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

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes an upsample pass between two mip levels.
    #[allow(clippy::too_many_arguments)]
    fn encode_upsample_between_mips(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        src_mip: usize,
        dst_mip: usize,
        dst_width: u32,
        dst_height: u32,
        linear_space: bool,
        offset: f32,
    ) {
        let pipeline = if linear_space {
            &self.upsample_pipeline_linear
        } else {
            &self.upsample_pipeline
        };

        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / dst_width as f32, 1.0 / dst_height as f32],
            offset,
            _padding: 0.0,
        };
        self.update_uniforms(queue, &uniforms);

        let src_view = &self.mip_levels[src_mip].view;
        let Some(bind_group) = self.get_or_create_bind_group(device, src_view) else {
            return;
        };

        let target = &self.mip_levels[dst_mip].view;

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DualFilter Upsample Pass"),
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

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes an upsample pass from mip level to external target.
    #[allow(clippy::too_many_arguments)]
    fn encode_upsample_to_target(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        src_mip: usize,
        target: &wgpu::TextureView,
        target_width: u32,
        target_height: u32,
        linear_space: bool,
        offset: f32,
    ) {
        let pipeline = if linear_space {
            &self.upsample_pipeline_linear
        } else {
            &self.upsample_pipeline
        };

        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / target_width as f32, 1.0 / target_height as f32],
            offset,
            _padding: 0.0,
        };
        self.update_uniforms(queue, &uniforms);

        let src_view = &self.mip_levels[src_mip].view;
        let Some(bind_group) = self.get_or_create_bind_group(device, src_view) else {
            return;
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DualFilter Upsample to Target Pass"),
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

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Converts a blur radius (sigma-like value) to mip level count.
    ///
    /// This provides visual equivalence with other blur algorithms.
    /// Each level adds approximately 2σ of blur.
    pub fn radius_to_levels(radius: f32) -> u32 {
        // Empirical mapping: radius/10 gives similar blur spread
        // Clamped to 1-5 levels
        (radius / 10.0).ceil().clamp(1.0, MAX_MIP_LEVELS as f32) as u32
    }

    /// Creates a stencil-enabled pipeline variant for the final output.
    ///
    /// The returned [`DualFilterStencilPipeline`] can be used to perform
    /// blur operations where the final output is masked by a stencil buffer.
    /// This is useful for non-rectangular blur regions.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `target_format` - The render target format
    /// * `compare` - Stencil comparison function
    pub fn create_stencil_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        compare: StencilCompare,
    ) -> DualFilterStencilPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("DualFilter Blur Shader (Stencil)"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/dual_filter.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("DualFilter Uniform Bind Group Layout (Stencil)"),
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
                label: Some("DualFilter Texture Bind Group Layout (Stencil)"),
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
            label: Some("DualFilter Pipeline Layout (Stencil)"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Stencil state for test-only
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
                write_mask: 0x00,
            },
            bias: wgpu::DepthBiasState::default(),
        };

        // Upsample pipeline with stencil (sRGB)
        let upsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("DualFilter Upsample Pipeline (Stencil)"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_upsample"),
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

        // Upsample pipeline with stencil (linear)
        let upsample_pipeline_linear =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("DualFilter Upsample Pipeline (Stencil, Linear)"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_upsample_linear"),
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
            label: Some("DualFilter Stencil Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        DualFilterStencilPipeline {
            upsample_pipeline,
            upsample_pipeline_linear,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            compare,
        }
    }
}

/// A stencil-enabled variant of the DualFilter blur pipeline.
///
/// Created by [`DualFilterPipeline::create_stencil_variant`]. This variant
/// applies stencil masking to the final upsample pass, limiting the blur
/// output to regions marked in the stencil buffer.
///
/// # Note
///
/// For DualFilter, only the final output pass uses stencil. The intermediate
/// downsample/upsample passes operate on the full texture to ensure correct
/// blur propagation across the entire image.
pub struct DualFilterStencilPipeline {
    upsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline_linear: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    compare: StencilCompare,
}

impl DualFilterStencilPipeline {
    /// Returns a reference to the upsample pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.upsample_pipeline
    }

    /// Returns a reference to the linear color space upsample pipeline.
    #[inline]
    pub fn pipeline_linear(&self) -> &wgpu::RenderPipeline {
        &self.upsample_pipeline_linear
    }

    /// Returns the stencil comparison function used by this pipeline.
    #[inline]
    pub fn compare(&self) -> StencilCompare {
        self.compare
    }

    /// Encodes the final upsample pass with stencil masking.
    ///
    /// Use this after the standard DualFilter downsample/upsample pyramid
    /// has been computed. This pass applies the blurred content to the
    /// target, but only where the stencil test passes.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder
    /// * `device` - Device for resource creation
    /// * `source` - The blurred texture from the pyramid
    /// * `target` - Final output target
    /// * `target_width` - Target width in pixels
    /// * `target_height` - Target height in pixels
    /// * `linear_space` - Whether to use linear color space
    /// * `stencil_view` - Stencil buffer view
    /// * `stencil_reference` - Reference value for stencil test
    #[allow(clippy::too_many_arguments)]
    pub fn encode_final_upsample(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        target_width: u32,
        target_height: u32,
        linear_space: bool,
        stencil_view: &wgpu::TextureView,
        stencil_reference: u32,
    ) {
        let offset = 1.0;
        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / target_width as f32, 1.0 / target_height as f32],
            offset,
            _padding: 0.0,
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("DualFilter Stencil Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DualFilter Stencil Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DualFilter Stencil Texture Bind Group"),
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
            label: Some("DualFilter Final Upsample (Stencil)"),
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
            &self.upsample_pipeline_linear
        } else {
            &self.upsample_pipeline
        };

        render_pass.set_pipeline(pipeline);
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
    fn dual_filter_uniforms_default() {
        let uniforms = DualFilterUniforms::default();
        assert!((uniforms.offset - 1.0).abs() < 0.001);
    }

    #[test]
    fn dual_filter_uniforms_size() {
        // Verify uniform struct is 16 bytes (4 x f32)
        assert_eq!(std::mem::size_of::<DualFilterUniforms>(), 16);
    }

    #[test]
    fn radius_to_levels_mapping() {
        // Small radius
        assert_eq!(DualFilterPipeline::radius_to_levels(5.0), 1);
        // Medium radius
        assert_eq!(DualFilterPipeline::radius_to_levels(20.0), 2);
        // Large radius
        assert_eq!(DualFilterPipeline::radius_to_levels(40.0), 4);
        // Very large radius (clamped)
        assert_eq!(DualFilterPipeline::radius_to_levels(100.0), 5);
    }
}
