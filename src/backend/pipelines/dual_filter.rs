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

/// Deepest DualFilter pyramid. Six levels at unit offset reach σ ≈ 38 slot
/// texels; the planner never stretches the offset past unit, since taps
/// wider than that skip source texels and the blur turns blocky.
pub const MAX_MIP_LEVELS: usize = 6;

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

        let uniform_bind_group_layout = super::uniform_layout(
            device,
            "DualFilter Uniform Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
            None,
        );
        let texture_bind_group_layout = super::sampled_texture_layout(
            device,
            "DualFilter Texture Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("DualFilter Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let downsample_pipeline = super::fullscreen_pipeline(
            device,
            "DualFilter Downsample Pipeline",
            &pipeline_layout,
            &shader,
            "fs_downsample",
            target_format,
            None,
            None,
        );
        let downsample_pipeline_gamma = super::fullscreen_pipeline(
            device,
            "DualFilter Downsample Pipeline (Linear)",
            &pipeline_layout,
            &shader,
            "fs_downsample_gamma",
            target_format,
            None,
            None,
        );
        let upsample_pipeline = super::fullscreen_pipeline(
            device,
            "DualFilter Upsample Pipeline",
            &pipeline_layout,
            &shader,
            "fs_upsample",
            target_format,
            None,
            None,
        );
        let upsample_pipeline_gamma = super::fullscreen_pipeline(
            device,
            "DualFilter Upsample Pipeline (Linear)",
            &pipeline_layout,
            &shader,
            "fs_upsample_gamma",
            target_format,
            None,
            None,
        );
        let sampler = super::linear_clamp_sampler(device, "DualFilter Sampler");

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
    /// frames so steady-state blurring allocates no textures. A refusal
    /// leaves the slot's pyramid as it was.
    fn ensure_pyramid(
        &self,
        device: &wgpu::Device,
        region_slot: usize,
        width: u32,
        height: u32,
        levels: usize,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        let mut pyramids = self.pyramids.borrow_mut();
        if pyramids.len() <= region_slot {
            pyramids.resize_with(region_slot + 1, || MipPyramid {
                levels: Vec::new(),
                base_size: (0, 0),
            });
        }
        let pyramid = &mut pyramids[region_slot];
        if pyramid.base_size == (width, height) && pyramid.levels.len() >= levels {
            return Ok(());
        }

        let mut built = Vec::with_capacity(levels);
        let mut w = width;
        let mut h = height;
        for i in 0..levels {
            // Level 0 matches the source resolution; each deeper level halves it.
            if i > 0 {
                w = (w / 2).max(1);
                h = (h / 2).max(1);
            }
            let texture = crate::backend::allocate::texture(
                device,
                &wgpu::TextureDescriptor {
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
                },
            )?;
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            built.push(MipLevel {
                texture,
                view,
                width: w,
                height: h,
            });
        }
        pyramid.levels = built;
        pyramid.base_size = (width, height);
        Ok(())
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
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](crate::OverDeviceLimit) when `width` × `height` is
    /// past the device's largest texture.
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
        plan: super::DualFilterPlan,
        filter_space: crate::backend::BlendSpace,
    ) -> Result<bool, crate::backend::OverDeviceLimit> {
        self.encode_blur_isolated_scissored(
            encoder,
            device,
            region_slot,
            source,
            target,
            width,
            height,
            plan,
            filter_space,
            None,
        )
    }

    /// Same as [`encode_blur_isolated`](Self::encode_blur_isolated), but scissors
    /// each pyramid pass to the scaled `active_rect` plus conservative tap reach.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_blur_isolated_scissored(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        region_slot: usize,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::DualFilterPlan,
        filter_space: crate::backend::BlendSpace,
        active_rect: Option<[f32; 4]>,
    ) -> Result<bool, crate::backend::OverDeviceLimit> {
        let levels = (plan.levels.max(1) as usize).min(MAX_MIP_LEVELS);
        self.ensure_pyramid(device, region_slot, width, height, levels)?;

        let pyramids = self.pyramids.borrow();
        let pyramid = &pyramids[region_slot];
        if pyramid.levels.is_empty() {
            return Ok(false);
        }

        let offset = plan.offset;
        // Intermediate mip scissor margin in destination texels: bounds the
        // cumulative geometric reach of subsequent downsample/upsample taps.
        let intermediate_pad = (8.0 * offset + 8.0).ceil();
        let mip_scissor = |dst_w: u32, dst_h: u32, pad: f32| -> Option<(u32, u32, u32, u32)> {
            let [rx, ry, rw, rh] = active_rect?;
            let sx = dst_w as f32 / width.max(1) as f32;
            let sy = dst_h as f32 / height.max(1) as f32;
            let x0 = (rx * sx - pad).floor().max(0.0) as u32;
            let y0 = (ry * sy - pad).floor().max(0.0) as u32;
            let x1 = ((rx + rw) * sx + pad).ceil().min(dst_w as f32).max(0.0) as u32;
            let y1 = ((ry + rh) * sy + pad).ceil().min(dst_h as f32).max(0.0) as u32;
            (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
        };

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
            mip_scissor(m0.width, m0.height, intermediate_pad),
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
                mip_scissor(dst.width, dst.height, intermediate_pad),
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
                mip_scissor(dst.width, dst.height, intermediate_pad),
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
            mip_scissor(width, height, 1.0),
        );

        Ok(true)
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
        scissor: Option<(u32, u32, u32, u32)>,
    ) {
        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / dst_width as f32, 1.0 / dst_height as f32],
            offset,
            _padding: 0.0,
        };
        let uniform_bind_group = super::uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "DualFilter Temp Uniform Bind Group",
            &uniforms,
        );
        let source_bind_group = super::sampled_texture_bind_group(
            device,
            &self.texture_bind_group_layout,
            "DualFilter Source Bind Group (Isolated)",
            source,
            &self.sampler,
        );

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

        if let Some((sx, sy, sw, sh)) = scissor {
            render_pass.set_scissor_rect(sx, sy, sw, sh);
        }
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &source_bind_group, &[]);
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
}
