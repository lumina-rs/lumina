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
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
}

impl ColorTextPipeline {
    /// Creates a new color text pipeline targeting `surface_format`.
    pub fn new(
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Color Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/color_text.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_layout(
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
            uniform_bind_group_layout,
            common,
        }
    }

    /// Creates a bind group for a color glyph atlas texture view.
    pub fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.common.create_atlas_bind_group(device, atlas_view)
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

    /// Returns a reference to the unit-quad vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        self.common.vertex_buffer()
    }

    /// Creates a uniform bind group (group 0) over `uniforms` in its own buffer.
    pub fn create_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        super::uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "ColorTextUniforms",
            uniforms,
        )
    }
}
