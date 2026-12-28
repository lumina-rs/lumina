//! Vibrant text pipeline for backdrop-aware text rendering.
//!
//! This pipeline renders text that adapts its color based on the
//! luminance of the backdrop behind it for automatic contrast adaptation
//! text effects.
//!
//! # Features
//!
//! - Automatic dark/light text adaptation
//! - Luminance-based color transitions
//! - Contrast boost for readability
//! - Support for primary and secondary text colors

use super::GlyphPipelineCommon;
use super::view_bind_group::ViewBindGroup;

use bytemuck::{Pod, Zeroable};

use crate::api::VibrantTextConfig;
use crate::backend::BlendSpace;
use crate::backend::buffers::{QuadVertex, TextInstance};

/// Uniform data for vibrant text rendering.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct VibrantTextUniforms {
    /// Viewport size for coordinate transformation
    pub viewport_size: [f32; 2],
    /// Backdrop texture scale (viewport_size / texture_size).
    /// Used to correctly sample from bucketed textures.
    pub backdrop_scale: [f32; 2],
    /// Primary text color (for dark backgrounds)
    pub primary_color: [f32; 4],
    /// Secondary text color (for light backgrounds)
    pub secondary_color: [f32; 4],
    /// Vibrancy parameters:
    /// - `[0]`: min luminance threshold
    /// - `[1]`: max luminance threshold
    /// - `[2]`: contrast boost
    /// - `[3]`: reserved
    pub vibrancy_params: [f32; 4],
    /// Content-space origin of the render target in pixels [x, y].
    ///
    /// Subtracted from glyph positions before NDC conversion, so a pass can
    /// render content-space instance data into a texture whose origin isn't
    /// the window's (0,0) — the scroll content-layer RTTs. `[0, 0]` for the
    /// main pass and all window-space targets.
    pub viewport_offset: [f32; 2],
    /// Padding to keep the struct 16-byte aligned.
    pub _padding: [f32; 2],
}

impl Default for VibrantTextUniforms {
    fn default() -> Self {
        let cfg = VibrantTextConfig::default();
        Self {
            viewport_size: [800.0, 600.0],
            backdrop_scale: [1.0, 1.0], // 1.0 = texture matches viewport
            primary_color: cfg.primary_color,
            secondary_color: cfg.secondary_color,
            vibrancy_params: [cfg.lum_min, cfg.lum_max, cfg.contrast_boost, 0.0],
            viewport_offset: [0.0, 0.0],
            _padding: [0.0, 0.0],
        }
    }
}

#[cfg(test)]
impl VibrantTextUniforms {
    /// Creates uniforms with custom primary and secondary colors (linear RGBA)
    /// and sets both luminance thresholds to their equal-contrast crossover.
    pub fn with_colors(primary: [f32; 4], secondary: [f32; 4]) -> Self {
        let threshold = VibrantTextConfig::equal_contrast_threshold(primary, secondary);
        Self {
            primary_color: primary,
            secondary_color: secondary,
            vibrancy_params: [
                threshold,
                threshold,
                VibrantTextConfig::default().contrast_boost,
                0.0,
            ],
            ..Default::default()
        }
    }

    /// Sets the linear luminance thresholds for text color switching.
    ///
    /// - `min`: Below this linear luminance, use primary color.
    /// - `max`: Above this linear luminance, use secondary color.
    ///   Set `min == max` for a crisp contrast-preserving switch with 1-pixel
    ///   gradient anti-aliasing and no mid-gray dead zone.
    pub fn with_thresholds(mut self, min: f32, max: f32) -> Self {
        self.vibrancy_params[0] = min;
        self.vibrancy_params[1] = max;
        self
    }

    /// Sets the contrast boost factor (0.0-1.0).
    pub fn with_contrast_boost(mut self, boost: f32) -> Self {
        self.vibrancy_params[2] = boost;
        self
    }
}

/// Pipeline for vibrant text rendering.
///
/// This pipeline requires three bind groups:
/// - Group 0: Uniforms
/// - Group 1: Text atlas texture
/// - Group 2: Backdrop texture
pub struct VibrantTextPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    backdrop_bind_group_layout: wgpu::BindGroupLayout,
    common: GlyphPipelineCommon,
    backdrop_bind_group: ViewBindGroup,
    queue: wgpu::Queue,
    uniform_pool: super::PairedUniformSlotPool,
}

#[cfg_attr(not(feature = "text"), allow(dead_code))]
impl VibrantTextPipeline {
    /// Creates a new vibrant text pipeline backed by `queue` so uniform slots
    /// are pooled across frames.
    pub(crate) fn new_with_queue(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Vibrant Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/vibrant_text.wgsl"))
                    .into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_with_plane3d_layout(
            device,
            "Vibrant Text Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            Some(std::mem::size_of::<VibrantTextUniforms>() as u64),
        );
        let common = GlyphPipelineCommon::new(
            device,
            "Vibrant Text Vertex Buffer",
            "Vibrant Text Atlas Bind Group Layout",
            "Vibrant Text Sampler",
            "Vibrant Text Atlas Bind Group",
        );
        let backdrop_bind_group_layout = super::sampled_texture_layout(
            device,
            "Vibrant Text Backdrop Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Vibrant Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(common.atlas_layout()),
                Some(&backdrop_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let is_srgb = !BlendSpace::of_format(target_format).is_linear();
        let main_entry = if is_srgb { "fs_main_srgb" } else { "fs_main" };

        let pipeline = super::glyph_render_pipeline(
            device,
            "Vibrant Text Pipeline",
            &pipeline_layout,
            &shader,
            main_entry,
            TextInstance::LAYOUT,
            target_format,
            wgpu::BlendState::ALPHA_BLENDING,
        );

        Self {
            pipeline,
            uniform_bind_group_layout,
            backdrop_bind_group_layout,
            common,
            backdrop_bind_group: ViewBindGroup::default(),
            queue: queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
        }
    }

    /// Shares compiled GPU pipelines and static geometry with isolated
    /// per-compositor uniform pool and bind-group caches.
    pub(crate) fn share(&self) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            backdrop_bind_group_layout: self.backdrop_bind_group_layout.clone(),
            common: self.common.share(),
            backdrop_bind_group: ViewBindGroup::default(),
            queue: self.queue.clone(),
            uniform_pool: super::PairedUniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Initializes the vertex buffer with unit quad data.
    pub fn init_vertex_buffer(&self, queue: &wgpu::Queue) {
        queue.write_buffer(
            self.common.vertex_buffer(),
            0,
            bytemuck::cast_slice(&QuadVertex::UNIT_QUAD),
        );
    }

    /// The bind group for a glyph atlas view, cached until a different view is
    /// asked for — as when the atlas grows into a new texture.
    pub fn atlas_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.common.atlas_bind_group(device, texture_view)
    }

    /// The bind group for a backdrop view, cached until a different view is
    /// asked for — as when the scene target is recreated.
    pub fn backdrop_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.backdrop_bind_group.get(texture_view, || {
            super::sampled_texture_bind_group(
                device,
                &self.backdrop_bind_group_layout,
                "Vibrant Text Backdrop Bind Group",
                texture_view,
                self.common.sampler(),
            )
        })
    }

    /// Drops the cached bind groups and the views they hold.
    pub fn clear_bind_group_cache(&self) {
        self.common.clear_cache();
        self.backdrop_bind_group.clear();
    }

    /// Returns a reference to the main vibrant text pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Creates a uniform bind group (group 0) over `uniforms` and `plane_3d`
    /// from the per-frame uniform slot pool.
    pub(crate) fn create_uniform_bind_group_3d(
        &self,
        device: &wgpu::Device,
        uniforms: &VibrantTextUniforms,
        plane_3d: &crate::math::transform3d::PlaneTransform3D,
    ) -> wgpu::BindGroup {
        self.uniform_pool.acquire(
            device,
            &self.queue,
            &self.uniform_bind_group_layout,
            "VibrantTextUniforms",
            uniforms,
            plane_3d,
        )
    }

    /// Returns a slice of the vertex buffer.
    #[inline]
    pub fn vertex_buffer_slice(&self) -> wgpu::BufferSlice<'_> {
        self.common.vertex_buffer().slice(..)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibrant_text_uniforms_default() {
        let uniforms = VibrantTextUniforms::default();
        let cfg = VibrantTextConfig::default();
        assert_eq!(uniforms.primary_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(uniforms.secondary_color, cfg.secondary_color);
        assert!((uniforms.vibrancy_params[0] - cfg.lum_min).abs() < 1e-6);
        assert!((uniforms.vibrancy_params[1] - cfg.lum_max).abs() < 1e-6);
    }

    #[test]
    fn vibrant_text_uniforms_size() {
        // Verify struct alignment (80 bytes: 2+2+4+4+4+2+2 f32 = 20 f32),
        // a multiple of 16 as WebGPU uniform layout requires. Must match the
        // WGSL `VibrantTextUniforms` struct in vibrant_text.wgsl.
        assert_eq!(std::mem::size_of::<VibrantTextUniforms>(), 80);
    }

    #[test]
    fn vibrant_text_uniforms_with_colors() {
        let uniforms = VibrantTextUniforms::with_colors([0.5, 0.5, 0.5, 1.0], [0.2, 0.2, 0.2, 1.0]);
        assert_eq!(uniforms.primary_color, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(uniforms.secondary_color, [0.2, 0.2, 0.2, 1.0]);
    }

    #[test]
    fn vibrant_text_uniforms_builder() {
        let uniforms = VibrantTextUniforms::default()
            .with_thresholds(0.2, 0.8)
            .with_contrast_boost(0.5);
        assert!((uniforms.vibrancy_params[0] - 0.2).abs() < 0.001);
        assert!((uniforms.vibrancy_params[1] - 0.8).abs() < 0.001);
        assert!((uniforms.vibrancy_params[2] - 0.5).abs() < 0.001);
    }
}
