//! Color glyph rendering pipeline (RGBA emoji, COLR, CBDT/sbix bitmaps).
//!
//! Mirrors [`TextPipeline`](super::TextPipeline) with `PREMULTIPLIED_ALPHA_BLENDING`
//! over the [`ColorGlyphAtlas`](crate::text::ColorGlyphAtlas) (`Rgba8UnormSrgb`).

use super::GlyphPipelineCommon;
use super::text::TextUniforms;
use crate::backend::buffers::TextInstance;

/// Pipeline for rendering premultiplied RGBA color glyphs from a color atlas.
pub struct ColorTextPipeline {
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

#[cfg_attr(not(feature = "text"), allow(dead_code))]
impl ColorTextPipeline {
    /// Creates a new color text pipeline targeting `surface_format`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Color Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/color_text.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_with_plane3d_layout(
            device,
            "Color Text Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            Some(std::mem::size_of::<TextUniforms>() as u64),
        );
        let common = GlyphPipelineCommon::new(
            device,
            "Color Text Vertex Buffer",
            "Color Text Atlas Bind Group Layout",
            "Color Text Atlas Sampler",
            "Color Text Atlas Bind Group",
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Color Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(common.atlas_layout()),
            ],
            immediate_size: 0,
        });

        let pipeline = super::glyph_render_pipeline(
            device,
            "Color Text Pipeline",
            &pipeline_layout,
            &shader,
            "fs_main",
            TextInstance::LAYOUT,
            surface_format,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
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

    /// Shares compiled GPU pipeline and static geometry with an isolated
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

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// The bind group for an atlas view, cached until a different view is asked
    /// for (as when the atlas grows into a new texture).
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
    /// lazily compiled on first stencil-clipped color-glyph pass.
    pub(crate) fn stencil_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.stencil_pipeline.get_or_init(|| {
            super::glyph_render_pipeline_with_depth_stencil(
                device,
                "Color Text Pipeline (Stencil)",
                &self.pipeline_layout,
                &self.shader_module,
                "fs_main",
                TextInstance::LAYOUT,
                self.surface_format,
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                Some(super::stencil_equal_test_state()),
            )
        })
    }

    /// Returns a reference to the unit-quad vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        self.common.vertex_buffer()
    }

    /// Creates a uniform bind group (group 0) over `uniforms` and `plane_3d`
    /// from the per-frame uniform slot pool.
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
            "ColorTextUniforms",
            uniforms,
            plane_3d,
        )
    }
}
