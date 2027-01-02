//! Text rendering pipelines.
//!
//! Provides two pipelines for text rendering:
//! - [`TextPipeline`] - Basic text rendering from glyph atlas
//! - [`StyledTextPipeline`] - Extended with outline and shadow effects

use super::GlyphPipelineCommon;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{StyledTextInstance, TextInstance};

/// Uniform data passed to the text shader.
///
/// Each pass binds its own (see [`TextPipeline::create_uniform_bind_group`]):
/// buffer writes land before the submit's passes run, so two passes sharing a
/// buffer — the main pass and any RTT pass — would both read its last write.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextUniforms {
    /// Viewport size in pixels [width, height]
    pub viewport_size: [f32; 2],
    /// Content-space origin of the render target in pixels [x, y].
    ///
    /// Subtracted from glyph positions before NDC conversion, so a pass can
    /// render content-space instance data into a texture whose origin isn't
    /// the window's (0,0) — the scroll content-layer RTTs. `[0, 0]` for the
    /// main pass and all window-space targets.
    pub viewport_offset: [f32; 2],
    /// 1 = raw (non-sRGB) target: the shader gamma-encodes output rgb;
    /// 0 = sRGB view (default). Derived from `BlendSpace::of_format`.
    pub blend_space: u32,
    /// 1 = DirectWrite contrast & gamma-1.8 coverage curve; 0 = unadjusted.
    pub glyph_contrast: u32,
    /// Padding to a 16-byte multiple for WebGPU uniform alignment.
    pub _pad: [u32; 2],
}

impl TextUniforms {
    /// Uniforms for a text pass with the given viewport, in the default
    /// (linear) blend space. Chain [`with_blend_space`](Self::with_blend_space)
    /// to tag the render format's implied space.
    pub fn new(viewport_size: [f32; 2], viewport_offset: [f32; 2]) -> Self {
        Self {
            viewport_size,
            viewport_offset,
            blend_space: 0,
            glyph_contrast: 0,
            _pad: [0; 2],
        }
    }

    /// Tags the frame with the blend space the render format implies, so the
    /// shader gamma-encodes output on raw (non-sRGB) targets.
    ///
    /// The single place the `BlendSpace` → `blend_space` flag encoding lives —
    /// every text pass derives it here rather than open-coding
    /// `!space.is_linear()`, so a gamma-compositing fix can't reach one pass
    /// and miss another. Mirrors `SdfTextUniforms::with_blend_space`
    /// (requires the `text-sdf` feature).
    #[must_use]
    pub fn with_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.blend_space = u32::from(!space.is_linear());
        self
    }

    /// Tags the pass with the platform glyph contrast curve.
    #[cfg(feature = "text")]
    #[must_use]
    pub fn with_glyph_contrast(mut self, contrast: crate::text::GlyphContrast) -> Self {
        self.glyph_contrast = contrast.shader_flag();
        self
    }
}

impl Default for TextUniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            viewport_offset: [0.0, 0.0],
            blend_space: 0,
            glyph_contrast: 0,
            _pad: [0; 2],
        }
    }
}

/// Pipeline for rendering text from a glyph atlas.
///
/// # Performance: Bind Group Caching
///
/// The atlas bind group is cached for the atlas view it binds, so text passes
/// allocate none while the atlas keeps its texture; see
/// [`atlas_bind_group`](Self::atlas_bind_group).
pub struct TextPipeline {
    pipeline: wgpu::RenderPipeline,
    stencil_pipeline: std::sync::Arc<std::sync::OnceLock<wgpu::RenderPipeline>>,
    pipeline_layout: wgpu::PipelineLayout,
    shader_module: wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
    queue: wgpu::Queue,
    uniform_pool: super::PairedUniformSlotPool,
}

impl TextPipeline {
    /// Creates a new text pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/text.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_with_plane3d_layout(
            device,
            "Text Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            Some(std::mem::size_of::<TextUniforms>() as u64),
        );
        let common = GlyphPipelineCommon::new(
            device,
            "Text Vertex Buffer",
            "Text Atlas Bind Group Layout",
            "Text Atlas Sampler",
            "Text Atlas Bind Group",
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(common.atlas_layout()),
            ],
            immediate_size: 0,
        });

        let pipeline = super::glyph_render_pipeline(
            device,
            "Text Pipeline",
            &pipeline_layout,
            &shader,
            "fs_main",
            TextInstance::LAYOUT,
            surface_format,
            wgpu::BlendState::ALPHA_BLENDING,
        );

        Self {
            pipeline,
            stencil_pipeline: std::sync::Arc::new(std::sync::OnceLock::new()),
            pipeline_layout,
            shader_module: shader,
            surface_format,
            uniform_bind_group_layout,
            common,
            queue: queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
        }
    }

    /// Shares compiled GPU pipelines and static geometry with an isolated
    /// per-compositor uniform pool and atlas bind-group cache.
    pub(crate) fn share(&self) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            stencil_pipeline: self.stencil_pipeline.clone(),
            pipeline_layout: self.pipeline_layout.clone(),
            shader_module: self.shader_module.clone(),
            surface_format: self.surface_format,
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            common: self.common.share(),
            queue: self.queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
        }
    }

    /// The bind group for an atlas view, cached until a different view is
    /// asked for — as when the atlas grows into a new texture.
    pub fn atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.common.atlas_bind_group(device, atlas_view)
    }

    /// Drops the cached atlas bind group and the view it holds.
    pub fn clear_bind_group_cache(&self) {
        self.common.clear_cache();
    }

    /// Returns the number of cached bind groups: one or none.
    pub fn cached_bind_group_count(&self) -> usize {
        self.common.cached_count()
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a stencil-tested render pipeline variant (`CompareFunction::Equal`),
    /// lazily compiled on first stencil-clipped text pass.
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    pub(crate) fn stencil_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.stencil_pipeline.get_or_init(|| {
            super::glyph_render_pipeline_with_depth_stencil(
                device,
                "Text Pipeline (Stencil)",
                &self.pipeline_layout,
                &self.shader_module,
                "fs_main",
                TextInstance::LAYOUT,
                self.surface_format,
                wgpu::BlendState::ALPHA_BLENDING,
                Some(super::stencil_equal_test_state()),
            )
        })
    }

    /// Returns a reference to the vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        self.common.vertex_buffer()
    }

    /// A uniform bind group (group 0) over `uniforms` in a buffer of their
    /// own. Each pass binds one: a buffer write lands before the next
    /// submit's passes run, so passes sharing a buffer all read its last
    /// write.
    pub fn create_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        self.create_uniform_bind_group_3d(
            device,
            uniforms,
            &crate::math::transform3d::PlaneTransform3D::IDENTITY,
        )
    }

    /// Like [`create_uniform_bind_group`](Self::create_uniform_bind_group),
    /// binding an explicit 3D planar transform for perspective-projected text.
    pub(crate) fn create_uniform_bind_group_3d(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
        plane_3d: &crate::math::transform3d::PlaneTransform3D,
    ) -> wgpu::BindGroup {
        self.uniform_pool.acquire(
            device,
            &self.queue,
            &self.uniform_bind_group_layout,
            "TextUniforms",
            uniforms,
            plane_3d,
        )
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }
}

/// Uniforms for compositing a per-run `R8Unorm` blurred text shadow coverage
/// target onto the destination render target once with the run's shadow colour.
#[cfg(feature = "text")]
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct ShadowCompositeUniforms {
    /// Destination rectangle `[x, y, width, height]` in destination render-target pixels.
    pub dst_rect: [f32; 4],
    /// Destination render-target viewport `[width, height]` in pixels.
    pub dst_viewport: [f32; 2],
    /// Source coverage region `[width, height]` in pixels inside the scratch texture.
    pub src_size: [f32; 2],
    /// Linear shadow colour `[r, g, b, a]`.
    pub shadow_color: [f32; 4],
    /// `1` when drawing to a raw (non-sRGB) target, `0` for an sRGB view.
    pub blend_space: u32,
    pub _pad: [u32; 3],
}

#[cfg(feature = "text")]
impl ShadowCompositeUniforms {
    pub(crate) fn new(
        dst_rect: [f32; 4],
        dst_viewport: [f32; 2],
        src_size: [f32; 2],
        shadow_color: [f32; 4],
        blend_space: crate::backend::BlendSpace,
    ) -> Self {
        Self {
            dst_rect,
            dst_viewport,
            src_size,
            shadow_color,
            blend_space: match blend_space {
                crate::backend::BlendSpace::Linear => 0,
                crate::backend::BlendSpace::Srgb => 1,
            },
            _pad: [0; 3],
        }
    }
}

/// Reusable `R8Unorm` scratch target for accumulating a multi-glyph blurred
/// shadow run's coverage before compositing it once with `shadow_color`.
#[cfg(feature = "text")]
struct ShadowCoverageTarget {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

/// Pipeline for rendering styled text with outlines and shadows.
///
/// This pipeline uses [`StyledTextInstance`] for extended styling options
/// including text outlines, drop shadows, and affine transforms.
///
/// # Performance: Bind Group Caching
///
/// The atlas bind group is cached for the atlas view it binds, so text passes
/// allocate none while the atlas keeps its texture; see
/// [`atlas_bind_group`](Self::atlas_bind_group).
pub struct StyledTextPipeline {
    pipeline: wgpu::RenderPipeline,
    stencil_pipeline: std::sync::Arc<std::sync::OnceLock<wgpu::RenderPipeline>>,
    pipeline_layout: wgpu::PipelineLayout,
    shader_module: wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    #[cfg(feature = "text")]
    shadow_coverage_pipeline: wgpu::RenderPipeline,
    #[cfg(feature = "text")]
    shadow_composite_pipeline: wgpu::RenderPipeline,
    #[cfg(feature = "text")]
    shadow_composite_stencil_pipeline: std::sync::Arc<std::sync::OnceLock<wgpu::RenderPipeline>>,
    #[cfg(feature = "text")]
    shadow_composite_layout: wgpu::PipelineLayout,
    #[cfg(feature = "text")]
    shadow_composite_shader: wgpu::ShaderModule,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "text")]
    shadow_composite_uniform_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "text")]
    shadow_coverage_layout: wgpu::BindGroupLayout,
    style_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
    queue: wgpu::Queue,
    uniform_pool: super::PairedUniformSlotPool,
    #[cfg(feature = "text")]
    shadow_composite_uniform_pool: super::UniformSlotPool,
    #[cfg(feature = "text")]
    shadow_coverage_target: std::cell::RefCell<Option<ShadowCoverageTarget>>,
}

#[cfg_attr(not(feature = "text"), allow(dead_code))]
impl StyledTextPipeline {
    /// Creates a new styled text pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Styled Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/styled_text.wgsl"))
                    .into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_with_plane3d_layout(
            device,
            "Styled Text Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            Some(std::mem::size_of::<TextUniforms>() as u64),
        );
        let common = GlyphPipelineCommon::new(
            device,
            "Styled Text Vertex Buffer",
            "Styled Text Atlas Bind Group Layout",
            "Styled Text Atlas Sampler",
            "Styled Text Atlas Bind Group",
        );
        let style_bind_group_layout = super::glyph_style_layout(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Styled Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(common.atlas_layout()),
                Some(&style_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = super::glyph_render_pipeline(
            device,
            "Styled Text Pipeline",
            &pipeline_layout,
            &shader,
            "fs_main",
            StyledTextInstance::LAYOUT,
            surface_format,
            wgpu::BlendState::ALPHA_BLENDING,
        );

        #[cfg(feature = "text")]
        let shadow_coverage_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Styled Text Shadow Coverage Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[
                        Some(crate::backend::buffers::QuadVertex::LAYOUT),
                        Some(StyledTextInstance::LAYOUT),
                    ],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_shadow_coverage"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::R8Unorm,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent::OVER,
                        }),
                        write_mask: wgpu::ColorWrites::RED,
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

        #[cfg(feature = "text")]
        let (
            shadow_composite_uniform_layout,
            shadow_coverage_layout,
            shadow_composite_layout,
            shadow_composite_shader,
            shadow_composite_pipeline,
        ) = {
            let shadow_composite_shader =
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Styled Text Shadow Composite Shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        crate::backend::shaders::compose(include_str!(
                            "../shaders/shadow_composite.wgsl"
                        ))
                        .into(),
                    ),
                });
            let shadow_composite_uniform_layout = super::uniform_layout(
                device,
                "Shadow Composite Uniform Bind Group Layout",
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                Some(std::mem::size_of::<ShadowCompositeUniforms>() as u64),
            );
            let shadow_coverage_layout = super::sampled_texture_layout(
                device,
                "Shadow Coverage Texture Bind Group Layout",
                wgpu::ShaderStages::VERTEX_FRAGMENT,
            );
            let shadow_composite_layout =
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Styled Text Shadow Composite Pipeline Layout"),
                    bind_group_layouts: &[
                        Some(&shadow_composite_uniform_layout),
                        Some(&shadow_coverage_layout),
                    ],
                    immediate_size: 0,
                });
            let shadow_composite_pipeline =
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("Styled Text Shadow Composite Pipeline"),
                    layout: Some(&shadow_composite_layout),
                    vertex: wgpu::VertexState {
                        module: &shadow_composite_shader,
                        entry_point: Some("vs_main"),
                        buffers: &[Some(crate::backend::buffers::QuadVertex::LAYOUT)],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shadow_composite_shader,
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
                    multiview_mask: None,
                    cache: None,
                });
            (
                shadow_composite_uniform_layout,
                shadow_coverage_layout,
                shadow_composite_layout,
                shadow_composite_shader,
                shadow_composite_pipeline,
            )
        };

        Self {
            pipeline,
            stencil_pipeline: std::sync::Arc::new(std::sync::OnceLock::new()),
            pipeline_layout,
            shader_module: shader,
            surface_format,
            #[cfg(feature = "text")]
            shadow_coverage_pipeline,
            #[cfg(feature = "text")]
            shadow_composite_pipeline,
            #[cfg(feature = "text")]
            shadow_composite_stencil_pipeline: std::sync::Arc::new(std::sync::OnceLock::new()),
            #[cfg(feature = "text")]
            shadow_composite_layout,
            #[cfg(feature = "text")]
            shadow_composite_shader,
            uniform_bind_group_layout,
            #[cfg(feature = "text")]
            shadow_composite_uniform_layout,
            #[cfg(feature = "text")]
            shadow_coverage_layout,
            style_bind_group_layout,
            common,
            queue: queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
            #[cfg(feature = "text")]
            shadow_composite_uniform_pool: super::UniformSlotPool::default(),
            #[cfg(feature = "text")]
            shadow_coverage_target: std::cell::RefCell::new(None),
        }
    }

    /// Shares compiled GPU pipelines and static geometry with isolated
    /// per-compositor uniform pools and shadow coverage scratch target.
    pub(crate) fn share(&self) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            stencil_pipeline: self.stencil_pipeline.clone(),
            pipeline_layout: self.pipeline_layout.clone(),
            shader_module: self.shader_module.clone(),
            surface_format: self.surface_format,
            #[cfg(feature = "text")]
            shadow_coverage_pipeline: self.shadow_coverage_pipeline.clone(),
            #[cfg(feature = "text")]
            shadow_composite_pipeline: self.shadow_composite_pipeline.clone(),
            #[cfg(feature = "text")]
            shadow_composite_stencil_pipeline: self.shadow_composite_stencil_pipeline.clone(),
            #[cfg(feature = "text")]
            shadow_composite_layout: self.shadow_composite_layout.clone(),
            #[cfg(feature = "text")]
            shadow_composite_shader: self.shadow_composite_shader.clone(),
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            #[cfg(feature = "text")]
            shadow_composite_uniform_layout: self.shadow_composite_uniform_layout.clone(),
            #[cfg(feature = "text")]
            shadow_coverage_layout: self.shadow_coverage_layout.clone(),
            style_bind_group_layout: self.style_bind_group_layout.clone(),
            common: self.common.share(),
            queue: self.queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
            #[cfg(feature = "text")]
            shadow_composite_uniform_pool: super::UniformSlotPool::default(),
            #[cfg(feature = "text")]
            shadow_coverage_target: std::cell::RefCell::new(None),
        }
    }

    /// The bind group for an atlas view, cached until a different view is
    /// asked for — as when the atlas grows into a new texture.
    pub fn atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.common.atlas_bind_group(device, atlas_view)
    }

    /// Drops the cached atlas bind group and the view it holds.
    pub fn clear_bind_group_cache(&self) {
        self.common.clear_cache();
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a stencil-tested render pipeline variant (`CompareFunction::Equal`),
    /// lazily compiled on first stencil-clipped styled text pass.
    pub(crate) fn stencil_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.stencil_pipeline.get_or_init(|| {
            super::glyph_render_pipeline_with_depth_stencil(
                device,
                "Styled Text Pipeline (Stencil)",
                &self.pipeline_layout,
                &self.shader_module,
                "fs_main",
                StyledTextInstance::LAYOUT,
                self.surface_format,
                wgpu::BlendState::ALPHA_BLENDING,
                Some(super::stencil_equal_test_state()),
            )
        })
    }

    /// Returns a stencil-tested variant of the shadow coverage composite pipeline.
    #[cfg(feature = "text")]
    pub(crate) fn shadow_composite_stencil_pipeline(
        &self,
        device: &wgpu::Device,
    ) -> &wgpu::RenderPipeline {
        self.shadow_composite_stencil_pipeline.get_or_init(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Styled Text Shadow Composite Pipeline (Stencil)"),
                layout: Some(&self.shadow_composite_layout),
                vertex: wgpu::VertexState {
                    module: &self.shadow_composite_shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(crate::backend::buffers::QuadVertex::LAYOUT)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shadow_composite_shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.surface_format,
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
                depth_stencil: Some(super::stencil_equal_test_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        })
    }

    /// Returns a reference to the additive `R8Unorm` shadow coverage pipeline.
    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn shadow_coverage_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.shadow_coverage_pipeline
    }

    /// Returns a reference to the single-pass shadow coverage composite pipeline.
    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn shadow_composite_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.shadow_composite_pipeline
    }

    /// Ensures the reusable `R8Unorm` blurred-shadow coverage target is at
    /// least `min_width × min_height` pixels, growing lazily in 64 px buckets,
    /// and returns its render view and sampling bind group.
    #[cfg(feature = "text")]
    pub(crate) fn acquire_shadow_coverage_target(
        &self,
        device: &wgpu::Device,
        min_width: u32,
        min_height: u32,
    ) -> Result<(wgpu::TextureView, wgpu::BindGroup), crate::backend::allocate::OverDeviceLimit>
    {
        let mut slot = self.shadow_coverage_target.borrow_mut();
        if let Some(target) = slot.as_ref()
            && target.width >= min_width
            && target.height >= min_height
        {
            return Ok((target.view.clone(), target.bind_group.clone()));
        }

        let max_side = crate::backend::allocate::max_texture_side(device);
        let bucket = |side: u32| side.max(1).div_ceil(64).saturating_mul(64).min(max_side);
        let cur_w = slot.as_ref().map_or(0, |t| t.width);
        let cur_h = slot.as_ref().map_or(0, |t| t.height);
        let width = cur_w.max(bucket(min_width));
        let height = cur_h.max(bucket(min_height));

        let texture = crate::backend::allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("Styled Text Shadow Coverage Target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = super::sampled_texture_bind_group(
            device,
            &self.shadow_coverage_layout,
            "Shadow Coverage Bind Group",
            &view,
            self.common.sampler(),
        );
        let target = slot.insert(ShadowCoverageTarget {
            _texture: texture,
            view,
            bind_group,
            width,
            height,
        });
        Ok((target.view.clone(), target.bind_group.clone()))
    }

    /// A uniform bind group (group 0) for [`shadow_composite_pipeline`](Self::shadow_composite_pipeline).
    #[cfg(feature = "text")]
    pub(crate) fn create_shadow_composite_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &ShadowCompositeUniforms,
    ) -> wgpu::BindGroup {
        self.shadow_composite_uniform_pool.acquire(
            device,
            &self.queue,
            "ShadowCompositeUniforms",
            uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ShadowCompositeUniforms"),
                    layout: &self.shadow_composite_uniform_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            },
        )
    }

    /// Returns a reference to the vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        self.common.vertex_buffer()
    }

    /// A uniform bind group (group 0) over `uniforms` in a buffer of their
    /// own. Each pass binds one: a buffer write lands before the next
    /// submit's passes run, so passes sharing a buffer all read its last
    /// write.
    pub fn create_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        self.create_uniform_bind_group_3d(
            device,
            uniforms,
            &crate::math::transform3d::PlaneTransform3D::IDENTITY,
        )
    }

    /// Like [`create_uniform_bind_group`](Self::create_uniform_bind_group),
    /// binding an explicit 3D planar transform for perspective-projected text.
    pub(crate) fn create_uniform_bind_group_3d(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
        plane_3d: &crate::math::transform3d::PlaneTransform3D,
    ) -> wgpu::BindGroup {
        self.uniform_pool.acquire(
            device,
            &self.queue,
            &self.uniform_bind_group_layout,
            "StyledTextUniforms",
            uniforms,
            plane_3d,
        )
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
        #[cfg(feature = "text")]
        self.shadow_composite_uniform_pool.reset();
    }

    /// A bind group (group 2) over the frame's glyph style `table`.
    pub fn create_style_bind_group(
        &self,
        device: &wgpu::Device,
        table: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        super::glyph_style_bind_group(device, &self.style_bind_group_layout, table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_uniforms_default() {
        let uniforms = TextUniforms::default();
        assert_eq!(uniforms.viewport_size, [800.0, 600.0]);
    }

    #[test]
    fn text_uniforms_size() {
        // Verify uniform struct is 32 bytes (2 vec2 + flag + pad, 16-byte aligned)
        assert_eq!(std::mem::size_of::<TextUniforms>(), 32);
        #[cfg(feature = "text")]
        assert_eq!(std::mem::size_of::<ShadowCompositeUniforms>(), 64);
    }

    #[test]
    fn new_carries_viewport_and_defaults_to_linear() {
        let uniforms = TextUniforms::new([1920.0, 1080.0], [10.0, 20.0]);
        assert_eq!(uniforms.viewport_size, [1920.0, 1080.0]);
        assert_eq!(uniforms.viewport_offset, [10.0, 20.0]);
        // No blend space chained → linear (flag 0), matching the shader default.
        assert_eq!(uniforms.blend_space, 0);
    }

    #[test]
    fn with_blend_space_encodes_the_gamma_flag() {
        use crate::backend::BlendSpace;
        // The single home for the BlendSpace → flag encoding every text pass
        // shares: linear compositing leaves the shader alone, gamma (sRGB)
        // compositing asks it to encode output. Mirrors SdfTextUniforms.
        let base = TextUniforms::new([800.0, 600.0], [0.0, 0.0]);
        assert_eq!(base.with_blend_space(BlendSpace::Linear).blend_space, 0);
        assert_eq!(base.with_blend_space(BlendSpace::Srgb).blend_space, 1);
    }
}
