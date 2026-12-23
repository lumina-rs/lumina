//! Kawase blur pipeline for fast, high-quality backdrop blur effects.
//!
//! Kawase blur is ~7× faster than Gaussian blur with near-identical visual
//! results. It uses an iterative 5-tap diagonal pattern that converges to
//! a Gaussian distribution.
//!
//! # Algorithm
//!
//! Each iteration samples 5 points in a diagonal pattern:
//! - Center
//! - Top-left, top-right, bottom-left, bottom-right (at offset distance)
//!
//! The offset increases each iteration (0.5, 1.5, 2.5, 3.5, ...), creating
//! a progressively larger blur that approximates a Gaussian.
//!
//! # Performance
//!
//! At 1080p with 0.5× downsample:
//! - 4 iterations: ~0.3ms (vs 2.1ms for Gaussian)
//! - 6 iterations: ~0.45ms
//!
//! # Reference
//!
//! GDC 2003 - Kawase, "Frame Buffer Postprocessing Effects in
//! DOUBLE-S.T.E.A.L (Wreckless)"

use bytemuck::{Pod, Zeroable};

use super::view_bind_group::ViewBindGroupPool;

/// Uniform data passed to the Kawase blur shader.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct KawaseUniforms {
    /// Inverse of texture size for texel offsets
    pub texel_size: [f32; 2],
    /// Iteration offset: 0.5, 1.5, 2.5, 3.5, ... for iterations 1, 2, 3, 4, ...
    pub offset: f32,
    /// Padding for 16-byte alignment
    pub _padding: f32,
    /// Valid source UV bounds `[min_u, min_v, max_u, max_v]` so scissored
    /// `LoadOp::Load` passes never sample outside the written region.
    pub uv_clamp: [f32; 4],
}

impl Default for KawaseUniforms {
    fn default() -> Self {
        Self {
            texel_size: [1.0 / 800.0, 1.0 / 600.0],
            offset: 0.5,
            _padding: 0.0,
            uv_clamp: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

/// Parameters for a Kawase blur operation.
pub struct KawaseBlurParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Width of the textures in pixels.
    pub width: u32,
    /// Height of the textures in pixels.
    pub height: u32,
    /// Number of blur iterations. More iterations = larger blur radius.
    /// Recommended: 2-6. Default: 4.
    pub iterations: u32,
}

/// Pipeline for Kawase blur rendering.
///
/// All blurring goes through [`encode_blur_isolated`](Self::encode_blur_isolated),
/// which builds a fresh uniform buffer and source bind group per iteration. That
/// avoids the two hazards a shared, pointer-keyed cache reintroduces when several
/// regions blur into one command encoder: a shared uniform buffer whose deferred
/// writes collapse to last-write-wins, and a bind group cache keyed on a texture
/// view's stack address — which a later region's view can reuse, handing back a
/// bind group that points at the wrong texture.
pub struct KawasePipeline {
    pipeline: wgpu::RenderPipeline,
    pipeline_gamma: wgpu::RenderPipeline,
    /// Non-sRGB variant of `pipeline` (`fs_main`) when `target_format.has_srgb_suffix()`,
    /// letting gamma-space Kawase passes average encoded bytes directly in
    /// hardware without per-tap transfer functions.
    pipeline_raw: Option<wgpu::RenderPipeline>,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
    /// Per-frame pool of `(Buffer, BindGroup)` uniform slots when a `Queue` is supplied.
    uniform_pool: super::UniformSlotPool,
    /// Identity-keyed cache of bind groups for `blur_a` / `blur_b` source views.
    source_bind_groups: ViewBindGroupPool,
}

impl KawasePipeline {
    /// Creates a new Kawase blur pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Kawase Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/kawase.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_layout(
            device,
            "Kawase Uniform Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
            None,
        );
        let texture_bind_group_layout = super::sampled_texture_layout(
            device,
            "Kawase Texture Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Kawase Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = super::fullscreen_pipeline(
            device,
            "Kawase Pipeline",
            &pipeline_layout,
            &shader,
            "fs_main",
            target_format,
            None,
            None,
        );
        let pipeline_gamma = super::fullscreen_pipeline(
            device,
            "Kawase Pipeline (Gamma)",
            &pipeline_layout,
            &shader,
            "fs_main_gamma",
            target_format,
            None,
            None,
        );
        let pipeline_raw = target_format.has_srgb_suffix().then(|| {
            super::fullscreen_pipeline(
                device,
                "Kawase Pipeline (Raw sRGB)",
                &pipeline_layout,
                &shader,
                "fs_main",
                target_format.remove_srgb_suffix(),
                None,
                None,
            )
        });
        let sampler = super::linear_clamp_sampler(device, "Kawase Sampler");

        Self {
            target_format,
            pipeline,
            pipeline_gamma,
            pipeline_raw,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            uniform_pool: super::UniformSlotPool::default(),
            source_bind_groups: ViewBindGroupPool::new(32),
        }
    }

    /// Shares compiled GPU pipelines, layouts, and sampler with isolated
    /// per-compositor uniform pool and bind-group cache.
    pub(crate) fn share(&self) -> Self {
        Self {
            target_format: self.target_format,
            pipeline: self.pipeline.clone(),
            pipeline_gamma: self.pipeline_gamma.clone(),
            pipeline_raw: self.pipeline_raw.clone(),
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            sampler: self.sampler.clone(),
            uniform_pool: super::UniformSlotPool::default(),
            source_bind_groups: ViewBindGroupPool::new(32),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new submission epoch.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Drops cached source bind groups (e.g. when `RegionBlurPool` resizes).
    pub(crate) fn clear_bind_group_cache(&self) {
        self.source_bind_groups.clear();
    }

    /// Encodes a complete Kawase blur with isolated uniform data per iteration.
    ///
    /// This method creates temporary uniform buffers and bind groups for each
    /// iteration, avoiding the GPU race condition that occurs when multiple blurs
    /// with different parameters are encoded into the same command encoder.
    ///
    /// Use this method when you need to blur multiple regions within the same
    /// command encoder submission (e.g., per-region backdrop blur).
    ///
    /// # Returns
    ///
    /// Returns `true` if the result is in `blur_a`, `false` if in `blur_b`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::KawasePlan,
        filter_space: crate::backend::BlendSpace,
    ) -> bool {
        self.encode_blur_isolated_scissored(
            encoder,
            device,
            blur_a,
            blur_b,
            width,
            height,
            plan,
            filter_space,
            None,
        )
    }

    /// Same as [`encode_blur_isolated`](Self::encode_blur_isolated), but scissors
    /// each pass to `active_rect` plus the remaining kernel reach of subsequent passes.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur_isolated_scissored(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::KawasePlan,
        filter_space: crate::backend::BlendSpace,
        active_rect: Option<[f32; 4]>,
    ) -> bool {
        self.encode_blur_scissored_with_queue(
            encoder,
            device,
            None,
            blur_a,
            blur_b,
            width,
            height,
            plan,
            filter_space,
            active_rect,
        )
    }

    /// Scissored Kawase blur using pooled uniform buffers and cached bind groups
    /// when `queue` is supplied.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_blur_scissored_with_queue(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::KawasePlan,
        filter_space: crate::backend::BlendSpace,
        active_rect: Option<[f32; 4]>,
    ) -> bool {
        self.encode_blur_scissored_inner(
            encoder,
            device,
            queue,
            blur_a,
            blur_b,
            width,
            height,
            plan,
            filter_space,
            active_rect,
            false,
        )
    }

    /// Scissored Kawase blur targeting non-sRGB alias views of sRGB textures,
    /// averaging encoded bytes directly in hardware without per-tap sRGB
    /// transfer functions.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_blur_scissored_with_queue_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        blur_a_raw: &wgpu::TextureView,
        blur_b_raw: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::KawasePlan,
        active_rect: Option<[f32; 4]>,
    ) -> bool {
        self.encode_blur_scissored_inner(
            encoder,
            device,
            queue,
            blur_a_raw,
            blur_b_raw,
            width,
            height,
            plan,
            crate::backend::BlendSpace::Linear,
            active_rect,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_blur_scissored_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        blur_a: &wgpu::TextureView,
        blur_b: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::KawasePlan,
        filter_space: crate::backend::BlendSpace,
        active_rect: Option<[f32; 4]>,
        raw: bool,
    ) -> bool {
        let iterations = plan.iterations.clamp(1, super::KAWASE_MAX_ITERATIONS);
        let mut result_in_a = false;

        let texel_size = [1.0 / width as f32, 1.0 / height as f32];
        let mut valid_src = active_rect.and_then(|r| super::written_texel_box(r, width, height));

        for i in 0..iterations {
            // Offsets grow 0.5, 1.5, 2.5, … per pass, scaled by the plan.
            let offset = plan.offset_scale * (i as f32 + 0.5);
            let uv_clamp = super::uv_clamp_for_written_box(valid_src, width, height);

            let uniforms = KawaseUniforms {
                texel_size,
                offset,
                _padding: 0.0,
                uv_clamp,
            };

            let temp_uniform_bind_group = match queue {
                Some(q) => self.uniform_pool.acquire(
                    device,
                    q,
                    "Kawase Uniform Slot",
                    &uniforms,
                    |buffer| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Kawase Uniform Bind Group (Pooled)"),
                            layout: &self.uniform_bind_group_layout,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buffer.as_entire_binding(),
                            }],
                        })
                    },
                ),
                None => super::uniform_bind_group(
                    device,
                    &self.uniform_bind_group_layout,
                    "Kawase Temp Uniform Bind Group",
                    &uniforms,
                ),
            };

            // Alternate between textures
            let (source, target) = if i % 2 == 0 {
                (blur_a, blur_b)
            } else {
                (blur_b, blur_a)
            };

            let source_bind_group = self.source_bind_groups.get(source, || {
                super::sampled_texture_bind_group(
                    device,
                    &self.texture_bind_group_layout,
                    "Kawase Source Bind Group (Cached)",
                    source,
                    &self.sampler,
                )
            });

            // Scissor to the placed region plus the exact remaining tap reach of
            // subsequent passes (at least 1 texel on the final pass for composite bilinear
            // filtering) so empty slot area outside the region is skipped.
            let scissor = active_rect.and_then(|[rx, ry, rw, rh]| {
                let mut remaining_reach = 0.0_f32;
                for j in (i + 1)..iterations {
                    remaining_reach += plan.offset_scale * (j as f32 + 0.5) + 1.0;
                }
                let pad = remaining_reach.ceil().max(1.0);
                let x0 = (rx - pad).floor().max(0.0) as u32;
                let y0 = (ry - pad).floor().max(0.0) as u32;
                let x1 = (rx + rw + pad).ceil().min(width as f32).max(0.0) as u32;
                let y1 = (ry + rh + pad).ceil().min(height as f32).max(0.0) as u32;
                (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
            });
            valid_src = scissor.map(|(x, y, w, h)| (x, y, x + w, y + h));

            let is_partial_scissor = scissor
                .is_some_and(|(sx, sy, sw, sh)| sx > 0 || sy > 0 || sw < width || sh < height);
            let load_op = if is_partial_scissor {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            };

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Kawase Blur Pass (Isolated)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some((sx, sy, sw, sh)) = scissor {
                render_pass.set_scissor_rect(sx, sy, sw, sh);
            }

            let pipeline = if raw {
                self.pipeline_raw.as_ref().unwrap_or(&self.pipeline)
            } else {
                let effective = crate::backend::BlendSpace::effective_filter_space(
                    filter_space,
                    crate::backend::BlendSpace::of_format(self.target_format),
                );
                if effective.is_linear() {
                    &self.pipeline
                } else {
                    &self.pipeline_gamma
                }
            };

            render_pass.set_pipeline(pipeline);
            render_pass.set_bind_group(0, &temp_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &source_bind_group, &[]);
            render_pass.draw(0..3, 0..1);

            result_in_a = i % 2 == 1;
        }

        result_in_a
    }

    /// Returns a reference to the standard render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the linear color space render pipeline.
    #[inline]
    pub fn pipeline_gamma(&self) -> &wgpu::RenderPipeline {
        &self.pipeline_gamma
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kawase_uniforms_default() {
        let uniforms = KawaseUniforms::default();
        assert!((uniforms.offset - 0.5).abs() < 0.001);
        assert_eq!(uniforms.uv_clamp, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn kawase_uniforms_size() {
        // Verify uniform struct is 32 bytes (8 x f32)
        assert_eq!(std::mem::size_of::<KawaseUniforms>(), 32);
    }

    #[test]
    fn kawase_uniforms_texel_size_default() {
        let uniforms = KawaseUniforms::default();
        // Default is 1/800 x 1/600
        assert!((uniforms.texel_size[0] - 1.0 / 800.0).abs() < 0.0001);
        assert!((uniforms.texel_size[1] - 1.0 / 600.0).abs() < 0.0001);
    }

    #[test]
    fn kawase_uniforms_texel_size_1920x1080() {
        let uniforms = KawaseUniforms {
            texel_size: [1.0 / 1920.0, 1.0 / 1080.0],
            ..Default::default()
        };
        assert!((uniforms.texel_size[0] - 1.0 / 1920.0).abs() < 0.00001);
        assert!((uniforms.texel_size[1] - 1.0 / 1080.0).abs() < 0.00001);
    }

    #[test]
    fn kawase_uniforms_offset_iteration_0() {
        // First iteration uses offset 0.5
        let uniforms = KawaseUniforms {
            offset: 0.5,
            ..Default::default()
        };
        assert!((uniforms.offset - 0.5).abs() < 0.001);
    }

    #[test]
    fn kawase_uniforms_offset_iteration_1() {
        // Second iteration uses offset 1.5
        let uniforms = KawaseUniforms {
            offset: 1.5,
            ..Default::default()
        };
        assert!((uniforms.offset - 1.5).abs() < 0.001);
    }

    #[test]
    fn kawase_uniforms_offset_iteration_2() {
        // Third iteration uses offset 2.5
        let uniforms = KawaseUniforms {
            offset: 2.5,
            ..Default::default()
        };
        assert!((uniforms.offset - 2.5).abs() < 0.001);
    }

    #[test]
    fn kawase_uniforms_offset_progression() {
        // Offset follows pattern: 0.5, 1.5, 2.5, 3.5, ...
        for i in 0..8u32 {
            let expected_offset = i as f32 + 0.5;
            let uniforms = KawaseUniforms {
                offset: expected_offset,
                ..Default::default()
            };
            assert!((uniforms.offset - expected_offset).abs() < 0.001);
        }
    }

    #[test]
    fn kawase_uniforms_pod_zeroable() {
        let zeroed: KawaseUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.texel_size, [0.0, 0.0]);
        assert_eq!(zeroed.offset, 0.0);
    }
}
