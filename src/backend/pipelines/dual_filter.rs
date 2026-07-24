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

use std::cell::RefCell;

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

/// A mip level texture for the pyramid blur.
struct MipLevel {
    #[allow(dead_code)] // Texture must be kept alive for view to remain valid
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// One region's reusable downsample/upsample mip chain.
///
/// DualFilter blurs by downsampling through `levels` progressively-halved
/// textures and upsampling back. Each region that blurs in a single command
/// encoder needs its *own* chain: a shared one would have a later region's
/// downsample clobber an earlier region's intermediates before the GPU reads
/// them — the deferred-write hazard, but for textures. Pyramids are pooled per
/// region slot and reused across frames; `base_size` lets a slot detect when it
/// must be rebuilt for a new resolution.
struct MipPyramid {
    levels: Vec<MipLevel>,
    base_size: (u32, u32),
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
    downsample_pipeline_gamma: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline_gamma: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Target format for mip textures
    target_format: wgpu::TextureFormat,
    /// Per-region mip pyramids, indexed by region slot and reused across frames.
    ///
    /// Behind a `RefCell` so [`encode_blur_isolated`](Self::encode_blur_isolated)
    /// can grow and reuse the pyramids through a `&self` receiver — the dispatch
    /// sites hold the pipeline by shared reference.
    pyramids: RefCell<Vec<MipPyramid>>,
}

impl DualFilterPipeline {
    /// Creates a new DualFilter blur pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("DualFilter Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/dual_filter.wgsl"))
                    .into(),
            ),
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

        // Downsample pipeline (gamma-space, browser-parity)
        let downsample_pipeline_gamma =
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
                    entry_point: Some("fs_downsample_gamma"),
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

        // Upsample pipeline (gamma-space, browser-parity)
        let upsample_pipeline_gamma =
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
                    entry_point: Some("fs_upsample_gamma"),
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
            downsample_pipeline_gamma,
            upsample_pipeline,
            upsample_pipeline_gamma,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            target_format,
            pyramids: RefCell::new(Vec::new()),
        }
    }

    /// Ensures a reusable mip pyramid exists at `region_slot` for the given base
    /// size and level count, rebuilding it only when the slot is new, the base
    /// size changed, or more levels are needed. Otherwise it is reused across
    /// frames so steady-state blurring allocates no textures.
    fn ensure_pyramid(
        &self,
        device: &wgpu::Device,
        region_slot: usize,
        width: u32,
        height: u32,
        levels: usize,
    ) {
        let mut pyramids = self.pyramids.borrow_mut();
        if pyramids.len() <= region_slot {
            pyramids.resize_with(region_slot + 1, || MipPyramid {
                levels: Vec::new(),
                base_size: (0, 0),
            });
        }
        let pyramid = &mut pyramids[region_slot];
        if pyramid.base_size == (width, height) && pyramid.levels.len() >= levels {
            return;
        }

        pyramid.levels.clear();
        let mut w = width;
        let mut h = height;
        for i in 0..levels {
            // Level 0 matches the source resolution; each deeper level halves it.
            if i > 0 {
                w = (w / 2).max(1);
                h = (h / 2).max(1);
            }
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("DualFilter Region Mip"),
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
            pyramid.levels.push(MipLevel {
                texture,
                view,
                width: w,
                height: h,
            });
        }
        pyramid.base_size = (width, height);
    }

    /// Encodes a complete DualFilter blur for one region into its own mip
    /// pyramid, reading from `source` and writing the final result to `target`.
    ///
    /// The pyramid downsamples `source -> mip[0] -> ... -> mip[levels-1]` then
    /// upsamples back `... -> mip[0] -> target`. Every pass builds a fresh
    /// uniform buffer and source bind group, and the intermediates live in
    /// `self.pyramids[region_slot]`, so any number of regions can blur into one
    /// command encoder without their deferred writes or bind groups aliasing.
    ///
    /// Returns `false` if the pyramid is empty (zero levels), letting the caller
    /// fall back to another blur.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        region_slot: usize,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        levels: u32,
        filter_space: crate::backend::BlendSpace,
    ) -> bool {
        let levels = (levels.max(1) as usize).min(MAX_MIP_LEVELS);
        self.ensure_pyramid(device, region_slot, width, height, levels);

        let pyramids = self.pyramids.borrow();
        let pyramid = &pyramids[region_slot];
        if pyramid.levels.is_empty() {
            return false;
        }

        let offset = 1.0;

        // Downsample phase: source -> mip[0], then mip[i] -> mip[i + 1].
        let m0 = &pyramid.levels[0];
        self.encode_pass_isolated(
            encoder,
            device,
            true,
            filter_space,
            source,
            &m0.view,
            m0.width,
            m0.height,
            offset,
        );
        for i in 0..levels - 1 {
            let (src, dst) = (&pyramid.levels[i], &pyramid.levels[i + 1]);
            self.encode_pass_isolated(
                encoder,
                device,
                true,
                filter_space,
                &src.view,
                &dst.view,
                dst.width,
                dst.height,
                offset,
            );
        }

        // Upsample phase: mip[i] -> mip[i - 1], then mip[0] -> target.
        for i in (1..levels).rev() {
            let (src, dst) = (&pyramid.levels[i], &pyramid.levels[i - 1]);
            self.encode_pass_isolated(
                encoder,
                device,
                false,
                filter_space,
                &src.view,
                &dst.view,
                dst.width,
                dst.height,
                offset,
            );
        }
        let m0 = &pyramid.levels[0];
        self.encode_pass_isolated(
            encoder,
            device,
            false,
            filter_space,
            &m0.view,
            target,
            width,
            height,
            offset,
        );

        true
    }

    /// Encodes one downsample or upsample pass with its own uniform buffer and
    /// source bind group — no shared state a sibling pass could clobber.
    #[allow(clippy::too_many_arguments)]
    fn encode_pass_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        downsample: bool,
        filter_space: crate::backend::BlendSpace,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        dst_width: u32,
        dst_height: u32,
        offset: f32,
    ) {
        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / dst_width as f32, 1.0 / dst_height as f32],
            offset,
            _padding: 0.0,
        };
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("DualFilter Temp Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DualFilter Temp Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DualFilter Source Bind Group (Isolated)"),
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

        let effective = crate::backend::BlendSpace::effective_filter_space(
            filter_space,
            crate::backend::BlendSpace::of_format(self.target_format),
        );
        let pipeline = match (downsample, effective.is_linear()) {
            (true, true) => &self.downsample_pipeline,
            (true, false) => &self.downsample_pipeline_gamma,
            (false, true) => &self.upsample_pipeline,
            (false, false) => &self.upsample_pipeline_gamma,
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DualFilter Blur Pass (Isolated)"),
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
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &source_bind_group, &[]);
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
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/dual_filter.wgsl"))
                    .into(),
            ),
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

        // Upsample pipeline with stencil (gamma-space, browser-parity)
        let upsample_pipeline_gamma =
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
                    entry_point: Some("fs_upsample_gamma"),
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
            target_format,
            upsample_pipeline,
            upsample_pipeline_gamma,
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
    upsample_pipeline_gamma: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    compare: StencilCompare,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
}

impl DualFilterStencilPipeline {
    /// Returns a reference to the upsample pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.upsample_pipeline
    }

    /// Returns a reference to the gamma-space upsample pipeline.
    #[inline]
    pub fn pipeline_gamma(&self) -> &wgpu::RenderPipeline {
        &self.upsample_pipeline_gamma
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
    /// * `filter_space` - Color space the blur averages in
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
        filter_space: crate::backend::BlendSpace,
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

        let effective = crate::backend::BlendSpace::effective_filter_space(
            filter_space,
            crate::backend::BlendSpace::of_format(self.target_format),
        );
        let pipeline = if effective.is_linear() {
            &self.upsample_pipeline
        } else {
            &self.upsample_pipeline_gamma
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
