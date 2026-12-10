//! Text rendering pipelines.
//!
//! Provides two pipelines for text rendering:
//! - [`TextPipeline`] - Basic text rendering from glyph atlas
//! - [`StyledTextPipeline`] - Extended with outline and shadow effects

use super::view_bind_group::ViewBindGroup;
use crate::backend::allocate;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{QuadVertex, StyledTextInstance, TextInstance};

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
    /// and miss another. Mirrors
    /// [`SdfTextUniforms::with_blend_space`](crate::backend::pipelines::SdfTextUniforms::with_blend_space).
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
    vertex_buffer: wgpu::Buffer,
    /// Layout of the uniform bind group each pass
    /// [creates](Self::create_uniform_bind_group).
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas_bind_group: ViewBindGroup,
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

        // Uniform bind group layout (group 0): each pass binds a buffer
        // of its own.
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    // Fragment stage reads viewport_offset for the clip test
                    // (content-space mapping inside offset RTTs).
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<TextUniforms>() as u64,
                        ),
                    },
                    count: None,
                }],
            });

        // Create atlas bind group layout (group 1)
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Text Atlas Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        // The vertex stage reads the atlas's size to normalize texel UVs.
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
            label: Some("Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&atlas_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Text Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(QuadVertex::LAYOUT), Some(TextInstance::LAYOUT)],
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
            // No depth buffer - we use painter's algorithm (back-to-front rendering)
            // for correct transparency. Depth buffers block transparent content.
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create and initialize vertex buffer with unit quad data
        let vertex_buffer = allocate::buffer_for::<[QuadVertex; QuadVertex::UNIT_QUAD.len()]>(
            device,
            "Text Vertex Buffer",
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(
            &vertex_buffer,
            0,
            bytemuck::cast_slice(&QuadVertex::UNIT_QUAD),
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Text Atlas Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            vertex_buffer,
            uniform_bind_group_layout,
            atlas_bind_group_layout,
            sampler,
            atlas_bind_group: ViewBindGroup::default(),
        }
    }

    /// Creates a bind group for a glyph atlas texture.
    ///
    /// [`atlas_bind_group`](Self::atlas_bind_group) caches one.
    pub fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Text Atlas Bind Group"),
            layout: &self.atlas_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// The bind group for an atlas view, cached until a different view is
    /// asked for — as when the atlas grows into a new texture.
    pub fn atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.atlas_bind_group.get(atlas_view, || {
            self.create_atlas_bind_group(device, atlas_view)
        })
    }

    /// Drops the cached atlas bind group and the view it holds.
    pub fn clear_bind_group_cache(&self) {
        self.atlas_bind_group.clear();
    }

    /// Returns the number of cached bind groups: one or none.
    pub fn cached_bind_group_count(&self) -> usize {
        self.atlas_bind_group.len()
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

    /// A uniform bind group (group 0) over `uniforms` in a buffer of their
    /// own. Each pass binds one: a buffer write lands before the next
    /// submit's passes run, so passes sharing a buffer all read its last
    /// write.
    pub fn create_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        super::uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "TextUniforms",
            uniforms,
        )
    }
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
    vertex_buffer: wgpu::Buffer,
    /// Layout of the uniform bind group each pass
    /// [creates](Self::create_uniform_bind_group).
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    /// Layout of the glyph style table each pass
    /// [binds](Self::create_style_bind_group).
    style_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas_bind_group: ViewBindGroup,
}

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

        // Uniform bind group layout (group 0): each pass binds a buffer
        // of its own.
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Styled Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    // Fragment stage reads viewport_offset for the clip test
                    // (content-space mapping inside offset RTTs).
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<TextUniforms>() as u64,
                        ),
                    },
                    count: None,
                }],
            });

        // Create atlas bind group layout (group 1)
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Styled Text Atlas Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        // The vertex stage reads the atlas's size to normalize texel UVs.
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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

        let style_bind_group_layout = super::glyph_style_layout(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Styled Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&atlas_bind_group_layout),
                Some(&style_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Styled Text Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(QuadVertex::LAYOUT), Some(StyledTextInstance::LAYOUT)],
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
            // No depth buffer - we use painter's algorithm (back-to-front rendering)
            // for correct transparency. Depth buffers block transparent content.
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create and initialize vertex buffer with unit quad data
        let vertex_buffer = allocate::buffer_for::<[QuadVertex; QuadVertex::UNIT_QUAD.len()]>(
            device,
            "Styled Text Vertex Buffer",
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(
            &vertex_buffer,
            0,
            bytemuck::cast_slice(&QuadVertex::UNIT_QUAD),
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Styled Text Atlas Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            vertex_buffer,
            uniform_bind_group_layout,
            atlas_bind_group_layout,
            style_bind_group_layout,
            sampler,
            atlas_bind_group: ViewBindGroup::default(),
        }
    }

    /// Creates a bind group for a glyph atlas texture.
    ///
    /// [`atlas_bind_group`](Self::atlas_bind_group) caches one.
    pub fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Styled Text Atlas Bind Group"),
            layout: &self.atlas_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// The bind group for an atlas view, cached until a different view is
    /// asked for — as when the atlas grows into a new texture.
    pub fn atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.atlas_bind_group.get(atlas_view, || {
            self.create_atlas_bind_group(device, atlas_view)
        })
    }

    /// Drops the cached atlas bind group and the view it holds.
    pub fn clear_bind_group_cache(&self) {
        self.atlas_bind_group.clear();
    }

    /// Returns the number of cached bind groups: one or none.
    pub fn cached_bind_group_count(&self) -> usize {
        self.atlas_bind_group.len()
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

    /// A uniform bind group (group 0) over `uniforms` in a buffer of their
    /// own. Each pass binds one: a buffer write lands before the next
    /// submit's passes run, so passes sharing a buffer all read its last
    /// write.
    pub fn create_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        super::uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "TextUniforms",
            uniforms,
        )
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
