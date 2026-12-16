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
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
    queue: wgpu::Queue,
    uniform_pool: super::UniformSlotPool,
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

        let uniform_bind_group_layout = super::uniform_layout(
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
            uniform_bind_group_layout,
            common,
            queue: queue.clone(),
            uniform_pool: super::UniformSlotPool::default(),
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
        self.common.create_atlas_bind_group(device, atlas_view)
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
        self.uniform_pool
            .acquire(device, &self.queue, "TextUniforms", uniforms, |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("TextUniforms"),
                    layout: &self.uniform_bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            })
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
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
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    style_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
    queue: wgpu::Queue,
    uniform_pool: super::UniformSlotPool,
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

        let uniform_bind_group_layout = super::uniform_layout(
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

        Self {
            pipeline,
            uniform_bind_group_layout,
            style_bind_group_layout,
            common,
            queue: queue.clone(),
            uniform_pool: super::UniformSlotPool::default(),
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
        self.common.create_atlas_bind_group(device, atlas_view)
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
        self.uniform_pool
            .acquire(device, &self.queue, "TextUniforms", uniforms, |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("TextUniforms"),
                    layout: &self.uniform_bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            })
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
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
