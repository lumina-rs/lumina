//! SDF text rendering pipeline.
//!
//! Renders resolution-independent text using Multi-channel Signed Distance Fields
//! (MTSDF). This pipeline provides sharp text at any scale, making it ideal for:
//! - Animated headlines and titles
//! - Accessibility zoom features
//! - Game UI (damage numbers, floating text)
//! - Any text that needs to scale dynamically
//!
//! # Comparison with Raster Text
//!
//! | Feature | TextPipeline (raster) | SdfTextPipeline |
//! |---------|----------------------|-----------------|
//! | Scaling | Blurs at non-native size | Sharp at any size |
//! | Memory | Lower (~1MB atlas) | Higher (~16MB atlas) |
//! | Effects | Limited (raster effects) | Outline, glow, shadow |
//! | Best for | Body text, fixed-size labels | Headlines, animated text |

use super::GlyphPipelineCommon;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::SdfTextInstance;

/// Uniform data passed to the SDF text shader.
///
/// Layout: 48 bytes (3x vec4), matching WGSL alignment requirements.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SdfTextUniforms {
    /// [viewport_width, viewport_height, atlas_width, atlas_height]
    pub viewport_atlas: [f32; 4],
    /// [sdf_range, blend_space (1.0 = raw target, gamma-encode output), glyph_contrast (1.0 = DirectWrite), pad]
    pub params: [f32; 4],
    /// [offset_x, offset_y, pad, pad] — the render target's origin in content
    /// space. Zero for the main pass; inside a scroll/filter RTT it maps
    /// instance positions (content space) into the target's local space, and
    /// maps fragment positions back for the clip-rect test.
    pub viewport_offset: [f32; 4],
}

impl SdfTextUniforms {
    /// Creates new uniforms with the given parameters.
    pub fn new(viewport_size: [f32; 2], atlas_size: [f32; 2], sdf_range: f32) -> Self {
        Self {
            viewport_atlas: [
                viewport_size[0],
                viewport_size[1],
                atlas_size[0],
                atlas_size[1],
            ],
            params: [sdf_range, 0.0, 0.0, 0.0],
            viewport_offset: [0.0; 4],
        }
    }

    /// Tags the frame with the blend space the render format implies, so the
    /// shader gamma-encodes output on raw (non-sRGB) targets.
    #[must_use]
    pub fn with_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.params[1] = f32::from(u8::from(!space.is_linear()));
        self
    }

    /// Tags the pass with the platform glyph contrast curve.
    #[cfg(feature = "text")]
    #[must_use]
    pub fn with_glyph_contrast(mut self, contrast: crate::text::GlyphContrast) -> Self {
        self.params[2] = contrast.shader_flag() as f32;
        self
    }

    /// Sets the render target's origin in content space (RTT passes).
    #[must_use]
    pub fn with_viewport_offset(mut self, offset: [f32; 2]) -> Self {
        self.viewport_offset = [offset[0], offset[1], 0.0, 0.0];
        self
    }
}

impl Default for SdfTextUniforms {
    fn default() -> Self {
        Self::new([800.0, 600.0], [2048.0, 2048.0], 4.0)
    }
}

/// Pipeline for rendering SDF text from an MTSDF atlas.
///
/// # Features
///
/// - **Resolution independence**: Text remains sharp at any scale
/// - **Outline/stroke effects**: Configurable via true SDF channel
/// - **Drop shadows**: Offset-based shadows from atlas sampling
/// - **Affine transforms**: Skew, rotation, scale
///
/// # Performance: Bind Group Caching
///
/// The atlas bind group is cached for the atlas view it binds; see
/// [`atlas_bind_group`](Self::atlas_bind_group).
pub struct SdfTextPipeline {
    pipeline: wgpu::RenderPipeline,
    stencil_pipeline: std::sync::Arc<std::sync::OnceLock<wgpu::RenderPipeline>>,
    pipeline_layout: wgpu::PipelineLayout,
    shader_module: wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    style_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
    queue: wgpu::Queue,
    uniform_pool: super::PairedUniformSlotPool,
}

impl SdfTextPipeline {
    /// Creates a new SDF text pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SDF Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/sdf_text.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_with_plane3d_layout(
            device,
            "SDF Text Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            Some(std::mem::size_of::<SdfTextUniforms>() as u64),
        );
        let common = GlyphPipelineCommon::new(
            device,
            "SDF Text Vertex Buffer",
            "SDF Text Atlas Bind Group Layout",
            "SDF Text Atlas Sampler",
            "SDF Text Atlas Bind Group",
        );
        let style_bind_group_layout = super::glyph_style_layout(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SDF Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(common.atlas_layout()),
                Some(&style_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = super::glyph_render_pipeline(
            device,
            "SDF Text Pipeline",
            &pipeline_layout,
            &shader,
            "fs_main",
            SdfTextInstance::LAYOUT,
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
            style_bind_group_layout,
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
            style_bind_group_layout: self.style_bind_group_layout.clone(),
            common: self.common.share(),
            queue: self.queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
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
    /// lazily compiled on first stencil-clipped scalable text pass.
    pub(crate) fn stencil_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.stencil_pipeline.get_or_init(|| {
            super::glyph_render_pipeline_with_depth_stencil(
                device,
                "SDF Text Pipeline (Stencil)",
                &self.pipeline_layout,
                &self.shader_module,
                "fs_main",
                SdfTextInstance::LAYOUT,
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

    /// Creates a uniform bind group (group 0) over `uniforms` and `plane_3d`
    /// from the per-frame uniform slot pool.
    pub(crate) fn create_uniform_bind_group_3d(
        &self,
        device: &wgpu::Device,
        uniforms: &SdfTextUniforms,
        plane_3d: &crate::math::transform3d::PlaneTransform3D,
    ) -> wgpu::BindGroup {
        self.uniform_pool.acquire(
            device,
            &self.queue,
            &self.uniform_bind_group_layout,
            "SdfTextUniforms",
            uniforms,
            plane_3d,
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
    fn sdf_text_uniforms_default() {
        let uniforms = SdfTextUniforms::default();
        assert_eq!(uniforms.viewport_atlas, [800.0, 600.0, 2048.0, 2048.0]);
        assert_eq!(uniforms.params[0], 4.0); // sdf_range
    }

    #[test]
    fn sdf_text_uniforms_new() {
        let uniforms = SdfTextUniforms::new([1920.0, 1080.0], [4096.0, 4096.0], 8.0);
        assert_eq!(uniforms.viewport_atlas, [1920.0, 1080.0, 4096.0, 4096.0]);
        assert_eq!(uniforms.params[0], 8.0);
    }

    #[test]
    fn sdf_text_uniforms_size() {
        // Verify uniform struct is 48 bytes (12 x f32, aligned to 16)
        assert_eq!(std::mem::size_of::<SdfTextUniforms>(), 48);
    }
}
