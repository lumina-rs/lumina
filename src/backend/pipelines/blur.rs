//! Gaussian blur pipeline for backdrop blur effects.
//!
//! Implements a separable two-pass Gaussian blur:
//! 1. Horizontal pass: blur_a -> blur_b
//! 2. Vertical pass: blur_b -> blur_a
//!
//! The separation reduces complexity from O(n^2) to O(2n) texture samples.

use bytemuck::{Pod, Zeroable};

/// Uniform data passed to the blur shader.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BlurUniforms {
    /// Direction: (1.0, 0.0) for horizontal, (0.0, 1.0) for vertical
    pub direction: [f32; 2],
    /// Inverse of texture size for texel offsets
    pub texel_size: [f32; 2],
    /// Blur sigma (controls kernel size and spread)
    pub sigma: f32,
    /// 1 = average gamma-encoded values (browser-parity), 0 = linear light.
    pub gamma_space: u32,
}

impl Default for BlurUniforms {
    fn default() -> Self {
        Self {
            direction: [1.0, 0.0],
            texel_size: [1.0 / 800.0, 1.0 / 600.0],
            sigma: 8.0,
            gamma_space: 0,
        }
    }
}

/// Parameters for a blur pass operation.
pub struct BlurPassParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Width of the textures in pixels.
    pub width: u32,
    /// Height of the textures in pixels.
    pub height: u32,
    /// Blur sigma (controls kernel size and spread).
    pub sigma: f32,
    /// Color space the blur averages in (linear light or gamma sRGB).
    pub filter_space: crate::backend::BlendSpace,
}

/// Pipeline for Gaussian blur rendering.
///
/// # Per-Encode Isolated Uniforms
///
/// Each pass builds its own uniform buffer at encode time (see
/// [`encode_horizontal_pass`](Self::encode_horizontal_pass)). This is the only
/// shape that is correct when more than one H/V pass shares a single command
/// encoder before submission — exactly what the layer-filter arm does (a chain
/// can hold several `Blur` segments, and several filtered elements blur in one
/// frame, e.g. the gel's gloss `blur(1px)` and glow `blur(3px)`). A shared
/// uniform buffer would lose all but the last `queue.write_buffer` to the
/// deferred-write clobber, so every pass would read the final pass's σ/texel.
/// The masked-blit and premult-composite variants isolate their uniforms the
/// same way and for the same reason.
pub struct BlurPipeline {
    pipeline: wgpu::RenderPipeline,
    /// Non-sRGB variant of `pipeline` when `target_format.has_srgb_suffix()`, averaging
    /// encoded bytes directly in hardware without per-tap transfer functions.
    pipeline_raw: Option<wgpu::RenderPipeline>,
    /// Layout for the per-pass uniform bind group (group 0), built fresh each encode.
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
    uniform_pool: super::UniformSlotPool,
}

impl BlurPipeline {
    /// Creates a new blur pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/blur.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_layout(
            device,
            "Blur Uniform Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
            None,
        );
        let texture_bind_group_layout = super::sampled_texture_layout(
            device,
            "Blur Texture Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = super::fullscreen_pipeline(
            device,
            "Blur Pipeline",
            &pipeline_layout,
            &shader,
            "fs_main",
            target_format,
            None,
            None,
        );
        let pipeline_raw = target_format.has_srgb_suffix().then(|| {
            super::fullscreen_pipeline(
                device,
                "Blur Pipeline (Raw sRGB)",
                &pipeline_layout,
                &shader,
                "fs_main",
                target_format.remove_srgb_suffix(),
                None,
                None,
            )
        });
        let sampler = super::linear_clamp_sampler(device, "Blur Sampler");

        Self {
            pipeline,
            pipeline_raw,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            target_format,
            uniform_pool: super::UniformSlotPool::default(),
        }
    }

    /// Shares compiled GPU pipelines, layouts, and sampler with an isolated
    /// per-compositor uniform pool.
    pub(crate) fn share(&self) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            pipeline_raw: self.pipeline_raw.clone(),
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            sampler: self.sampler.clone(),
            target_format: self.target_format,
            uniform_pool: super::UniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Creates a fresh bind group for a texture to be blurred.
    ///
    /// This pipeline intentionally does not cache texture bind groups: blur-pass
    /// callers reuse stack-local texture-view addresses across regions, so a
    /// pointer-keyed cache would return a bind group pointing at the wrong
    /// texture. Each call (and each `encode_*_pass`) builds a new bind group.
    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        super::sampled_texture_bind_group(
            device,
            &self.texture_bind_group_layout,
            "Blur Texture Bind Group",
            texture_view,
            &self.sampler,
        )
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the texture bind group layout.
    #[inline]
    pub fn texture_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.texture_bind_group_layout
    }

    /// Encodes a horizontal blur pass (source → target).
    ///
    /// The uniform buffer and both bind groups are built fresh here, so any
    /// number of passes can share one command encoder without the deferred-write
    /// clobber (see the type-level note).
    pub fn encode_horizontal_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(
            encoder,
            device,
            None,
            params,
            [1.0, 0.0],
            "Blur Horizontal Pass",
            false,
        );
    }

    /// Like [`encode_horizontal_pass`](Self::encode_horizontal_pass), reusing
    /// a slot from the per-frame uniform pool.
    pub(crate) fn encode_horizontal_pass_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(
            encoder,
            device,
            queue,
            params,
            [1.0, 0.0],
            "Blur Horizontal Pass",
            false,
        );
    }

    /// Encodes a vertical blur pass (source → target).
    pub fn encode_vertical_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(
            encoder,
            device,
            None,
            params,
            [0.0, 1.0],
            "Blur Vertical Pass",
            false,
        );
    }

    /// Like [`encode_vertical_pass`](Self::encode_vertical_pass), reusing a
    /// slot from the per-frame uniform pool.
    pub(crate) fn encode_vertical_pass_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(
            encoder,
            device,
            queue,
            params,
            [0.0, 1.0],
            "Blur Vertical Pass",
            false,
        );
    }

    /// Horizontal blur over non-sRGB alias views of sRGB textures (gamma space
    /// without per-tap shader transfer functions).
    pub(crate) fn encode_horizontal_pass_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(
            encoder,
            device,
            queue,
            params,
            [1.0, 0.0],
            "Blur Horizontal Pass (Raw sRGB)",
            true,
        );
    }

    /// Vertical blur over non-sRGB alias views of sRGB textures.
    pub(crate) fn encode_vertical_pass_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(
            encoder,
            device,
            queue,
            params,
            [0.0, 1.0],
            "Blur Vertical Pass (Raw sRGB)",
            true,
        );
    }

    /// Shared body of the horizontal/vertical passes — they differ only in the
    /// separable `direction`.
    #[allow(clippy::too_many_arguments)]
    fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &BlurPassParams<'_>,
        direction: [f32; 2],
        label: &str,
        raw: bool,
    ) {
        let uniforms = BlurUniforms {
            direction,
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            gamma_space: if raw {
                0
            } else {
                u32::from(
                    !crate::backend::BlendSpace::effective_filter_space(
                        params.filter_space,
                        crate::backend::BlendSpace::of_format(self.target_format),
                    )
                    .is_linear(),
                )
            },
        };

        let uniform_bind_group = match queue {
            Some(queue) => {
                self.uniform_pool
                    .acquire(device, queue, "Blur Uniform Slot", &uniforms, |buffer| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Blur Uniform Bind Group"),
                            layout: &self.uniform_bind_group_layout,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buffer.as_entire_binding(),
                            }],
                        })
                    })
            }
            None => super::uniform_bind_group(
                device,
                &self.uniform_bind_group_layout,
                "Blur Uniform Bind Group",
                &uniforms,
            ),
        };
        let source_bind_group = super::sampled_texture_bind_group(
            device,
            &self.texture_bind_group_layout,
            "Blur Source Bind Group",
            params.source,
            &self.sampler,
        );

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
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

        let pipeline = if raw {
            self.pipeline_raw.as_ref().unwrap_or(&self.pipeline)
        } else {
            &self.pipeline
        };
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &source_bind_group, &[]);
        render_pass.draw(0..3, 0..1); // Full-screen triangle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_uniforms_default() {
        let uniforms = BlurUniforms::default();
        assert_eq!(uniforms.direction, [1.0, 0.0]);
        assert!((uniforms.sigma - 8.0).abs() < 0.001);
    }

    #[test]
    fn blur_uniforms_size() {
        // Verify uniform struct is 24 bytes (6 x f32)
        assert_eq!(std::mem::size_of::<BlurUniforms>(), 24);
    }

    #[test]
    fn blur_uniforms_direction_horizontal() {
        let uniforms = BlurUniforms {
            direction: [1.0, 0.0],
            ..Default::default()
        };
        // Horizontal: x=1, y=0
        assert_eq!(uniforms.direction[0], 1.0);
        assert_eq!(uniforms.direction[1], 0.0);
    }

    #[test]
    fn blur_uniforms_direction_vertical() {
        let uniforms = BlurUniforms {
            direction: [0.0, 1.0],
            ..Default::default()
        };
        // Vertical: x=0, y=1
        assert_eq!(uniforms.direction[0], 0.0);
        assert_eq!(uniforms.direction[1], 1.0);
    }

    #[test]
    fn blur_uniforms_texel_size_800x600() {
        let uniforms = BlurUniforms::default();
        // Default is 1/800 x 1/600
        assert!((uniforms.texel_size[0] - 1.0 / 800.0).abs() < 0.0001);
        assert!((uniforms.texel_size[1] - 1.0 / 600.0).abs() < 0.0001);
    }

    #[test]
    fn blur_uniforms_texel_size_1920x1080() {
        let uniforms = BlurUniforms {
            texel_size: [1.0 / 1920.0, 1.0 / 1080.0],
            ..Default::default()
        };
        assert!((uniforms.texel_size[0] - 1.0 / 1920.0).abs() < 0.00001);
        assert!((uniforms.texel_size[1] - 1.0 / 1080.0).abs() < 0.00001);
    }

    #[test]
    fn blur_uniforms_texel_size_4k() {
        let uniforms = BlurUniforms {
            texel_size: [1.0 / 3840.0, 1.0 / 2160.0],
            ..Default::default()
        };
        assert!((uniforms.texel_size[0] - 1.0 / 3840.0).abs() < 0.000001);
        assert!((uniforms.texel_size[1] - 1.0 / 2160.0).abs() < 0.000001);
    }

    #[test]
    fn blur_uniforms_sigma_small() {
        let uniforms = BlurUniforms {
            sigma: 2.0,
            ..Default::default()
        };
        assert!((uniforms.sigma - 2.0).abs() < 0.001);
    }

    #[test]
    fn blur_uniforms_sigma_large() {
        let uniforms = BlurUniforms {
            sigma: 50.0,
            ..Default::default()
        };
        assert!((uniforms.sigma - 50.0).abs() < 0.001);
    }

    #[test]
    fn blur_uniforms_pod_zeroable() {
        let zeroed: BlurUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.direction, [0.0, 0.0]);
        assert_eq!(zeroed.texel_size, [0.0, 0.0]);
        assert_eq!(zeroed.sigma, 0.0);
    }
}
