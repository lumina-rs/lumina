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

use super::view_bind_group::ViewBindGroupPool;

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
    /// Padding for 16-byte alignment
    pub _padding: f32,
    /// Valid source UV bounds `[min_u, min_v, max_u, max_v]` so scissored
    /// `LoadOp::Load` passes never sample outside the written region.
    pub uv_clamp: [f32; 4],
}

impl Default for DualFilterUniforms {
    fn default() -> Self {
        Self {
            texel_size: [1.0 / 800.0, 1.0 / 600.0],
            offset: 1.0,
            _padding: 0.0,
            uv_clamp: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

/// A mip level texture for the pyramid blur.
struct MipLevel {
    #[allow(dead_code)] // Texture must be kept alive for view to remain valid
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// Non-sRGB alias view and bind group when `target_format` is sRGB, so
    /// gamma-space DualFilter averages encoded bytes directly in hardware.
    raw_view: Option<wgpu::TextureView>,
    raw_bind_group: Option<wgpu::BindGroup>,
    width: u32,
    height: u32,
}

impl MipLevel {
    fn view(&self, use_raw: bool) -> &wgpu::TextureView {
        if use_raw {
            self.raw_view.as_ref().unwrap_or(&self.view)
        } else {
            &self.view
        }
    }

    fn bind_group(&self, use_raw: bool) -> &wgpu::BindGroup {
        if use_raw {
            self.raw_bind_group.as_ref().unwrap_or(&self.bind_group)
        } else {
            &self.bind_group
        }
    }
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
    downsample_pipeline_raw: Option<wgpu::RenderPipeline>,
    upsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline_gamma: wgpu::RenderPipeline,
    upsample_pipeline_raw: Option<wgpu::RenderPipeline>,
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
    /// Per-frame pool of `(Buffer, BindGroup)` uniform slots when a `Queue` is supplied.
    uniform_pool: super::UniformSlotPool,
    /// Identity-keyed cache of bind groups for external `source` (`blur_a`) views.
    source_bind_groups: ViewBindGroupPool,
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
        let (downsample_pipeline_raw, upsample_pipeline_raw) = if target_format.has_srgb_suffix() {
            let raw_format = target_format.remove_srgb_suffix();
            (
                Some(super::fullscreen_pipeline(
                    device,
                    "DualFilter Downsample Pipeline (Raw sRGB)",
                    &pipeline_layout,
                    &shader,
                    "fs_downsample",
                    raw_format,
                    None,
                    None,
                )),
                Some(super::fullscreen_pipeline(
                    device,
                    "DualFilter Upsample Pipeline (Raw sRGB)",
                    &pipeline_layout,
                    &shader,
                    "fs_upsample",
                    raw_format,
                    None,
                    None,
                )),
            )
        } else {
            (None, None)
        };
        let sampler = super::linear_clamp_sampler(device, "DualFilter Sampler");

        Self {
            downsample_pipeline,
            downsample_pipeline_gamma,
            downsample_pipeline_raw,
            upsample_pipeline,
            upsample_pipeline_gamma,
            upsample_pipeline_raw,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            target_format,
            pyramids: RefCell::new(Vec::new()),
            uniform_pool: super::UniformSlotPool::default(),
            source_bind_groups: ViewBindGroupPool::new(32),
        }
    }

    /// Shares compiled GPU pipelines, layouts, and sampler with isolated
    /// per-compositor pyramids, uniform pool, and bind-group cache.
    pub(crate) fn share(&self) -> Self {
        Self {
            downsample_pipeline: self.downsample_pipeline.clone(),
            downsample_pipeline_gamma: self.downsample_pipeline_gamma.clone(),
            downsample_pipeline_raw: self.downsample_pipeline_raw.clone(),
            upsample_pipeline: self.upsample_pipeline.clone(),
            upsample_pipeline_gamma: self.upsample_pipeline_gamma.clone(),
            upsample_pipeline_raw: self.upsample_pipeline_raw.clone(),
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            sampler: self.sampler.clone(),
            target_format: self.target_format,
            pyramids: RefCell::new(Vec::new()),
            uniform_pool: super::UniformSlotPool::default(),
            source_bind_groups: ViewBindGroupPool::new(32),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new submission epoch.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Drops cached external source bind groups (e.g. when `RegionBlurPool` resizes).
    pub(crate) fn clear_bind_group_cache(&self) {
        self.source_bind_groups.clear();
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
        let raw_format = crate::backend::allocate::non_srgb_view_format(device, self.target_format);
        let view_formats: &[wgpu::TextureFormat] = match &raw_format {
            Some(fmt) => std::slice::from_ref(fmt),
            None => &[],
        };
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
                    view_formats,
                    texture_binding_view_dimension: None,
                },
            )?;
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = super::sampled_texture_bind_group(
                device,
                &self.texture_bind_group_layout,
                "DualFilter Mip Bind Group (Cached)",
                &view,
                &self.sampler,
            );
            let (raw_view, raw_bind_group) = match raw_format {
                Some(fmt) => {
                    let rv = texture.create_view(&wgpu::TextureViewDescriptor {
                        label: Some("DualFilter Region Mip (Raw)"),
                        format: Some(fmt),
                        ..Default::default()
                    });
                    let rbg = super::sampled_texture_bind_group(
                        device,
                        &self.texture_bind_group_layout,
                        "DualFilter Mip Bind Group (Raw Cached)",
                        &rv,
                        &self.sampler,
                    );
                    (Some(rv), Some(rbg))
                }
                None => (None, None),
            };
            built.push(MipLevel {
                texture,
                view,
                bind_group,
                raw_view,
                raw_bind_group,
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
        self.encode_blur_scissored_with_queue(
            encoder,
            device,
            None,
            region_slot,
            source,
            target,
            width,
            height,
            plan,
            filter_space,
            active_rect,
        )
    }

    /// Scissored DualFilter blur using pooled uniform buffers and cached bind groups
    /// when `queue` is supplied.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_blur_scissored_with_queue(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        region_slot: usize,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::DualFilterPlan,
        filter_space: crate::backend::BlendSpace,
        active_rect: Option<[f32; 4]>,
    ) -> Result<bool, crate::backend::OverDeviceLimit> {
        self.encode_blur_inner(
            encoder,
            device,
            queue,
            region_slot,
            source,
            target,
            width,
            height,
            plan,
            filter_space,
            active_rect,
            false,
        )
    }

    /// Scissored DualFilter blur over non-sRGB alias views of sRGB textures,
    /// so every between-texel hardware filter tap averages encoded bytes directly.
    ///
    /// Callers must pass non-sRGB views matching `target_format.remove_srgb_suffix()`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_blur_scissored_with_queue_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        region_slot: usize,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::DualFilterPlan,
        active_rect: Option<[f32; 4]>,
    ) -> Result<bool, crate::backend::OverDeviceLimit> {
        self.encode_blur_inner(
            encoder,
            device,
            queue,
            region_slot,
            source,
            target,
            width,
            height,
            plan,
            crate::backend::BlendSpace::Linear,
            active_rect,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_blur_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        region_slot: usize,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        plan: super::DualFilterPlan,
        filter_space: crate::backend::BlendSpace,
        active_rect: Option<[f32; 4]>,
        use_raw: bool,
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

        let mut valid_src = active_rect.and_then(|r| super::written_texel_box(r, width, height));
        let source_bg = self.source_bind_groups.get(source, || {
            super::sampled_texture_bind_group(
                device,
                &self.texture_bind_group_layout,
                "DualFilter Source Bind Group (Cached)",
                source,
                &self.sampler,
            )
        });

        // Downsample phase: source -> mip[0], then mip[i] -> mip[i + 1].
        let m0 = &pyramid.levels[0];
        let sc0 = mip_scissor(m0.width, m0.height, intermediate_pad);
        let uv_clamp0 = super::uv_clamp_for_written_box(valid_src, width, height);
        self.encode_pass_isolated(
            encoder,
            device,
            queue,
            true,
            use_raw,
            filter_space,
            &source_bg,
            m0.view(use_raw),
            m0.width,
            m0.height,
            offset,
            uv_clamp0,
            sc0,
        );
        valid_src = sc0.map(|(x, y, w, h)| (x, y, x + w, y + h));

        for i in 0..levels - 1 {
            let (src, dst) = (&pyramid.levels[i], &pyramid.levels[i + 1]);
            let sc = mip_scissor(dst.width, dst.height, intermediate_pad);
            let uv_clamp = super::uv_clamp_for_written_box(valid_src, src.width, src.height);
            self.encode_pass_isolated(
                encoder,
                device,
                queue,
                true,
                use_raw,
                filter_space,
                src.bind_group(use_raw),
                dst.view(use_raw),
                dst.width,
                dst.height,
                offset,
                uv_clamp,
                sc,
            );
            valid_src = sc.map(|(x, y, w, h)| (x, y, x + w, y + h));
        }

        // Upsample phase: mip[i] -> mip[i - 1], then mip[0] -> target.
        for i in (1..levels).rev() {
            let (src, dst) = (&pyramid.levels[i], &pyramid.levels[i - 1]);
            let sc = mip_scissor(dst.width, dst.height, intermediate_pad);
            let uv_clamp = super::uv_clamp_for_written_box(valid_src, src.width, src.height);
            self.encode_pass_isolated(
                encoder,
                device,
                queue,
                false,
                use_raw,
                filter_space,
                src.bind_group(use_raw),
                dst.view(use_raw),
                dst.width,
                dst.height,
                offset,
                uv_clamp,
                sc,
            );
            valid_src = sc.map(|(x, y, w, h)| (x, y, x + w, y + h));
        }
        let m0 = &pyramid.levels[0];
        let sc_final = mip_scissor(width, height, 1.0);
        let uv_clamp_final = super::uv_clamp_for_written_box(valid_src, m0.width, m0.height);
        self.encode_pass_isolated(
            encoder,
            device,
            queue,
            false,
            use_raw,
            filter_space,
            m0.bind_group(use_raw),
            target,
            width,
            height,
            offset,
            uv_clamp_final,
            sc_final,
        );

        Ok(true)
    }

    /// Encodes one downsample or upsample pass with an isolated uniform slot and
    /// cached source bind group.
    #[allow(clippy::too_many_arguments)]
    fn encode_pass_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        downsample: bool,
        use_raw: bool,
        filter_space: crate::backend::BlendSpace,
        source_bind_group: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        dst_width: u32,
        dst_height: u32,
        offset: f32,
        uv_clamp: [f32; 4],
        scissor: Option<(u32, u32, u32, u32)>,
    ) {
        let uniforms = DualFilterUniforms {
            texel_size: [1.0 / dst_width as f32, 1.0 / dst_height as f32],
            offset,
            _padding: 0.0,
            uv_clamp,
        };
        let uniform_bind_group = match queue {
            Some(q) => self.uniform_pool.acquire(
                device,
                q,
                "DualFilter Uniform Slot",
                &uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("DualFilter Uniform Bind Group (Pooled)"),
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
                "DualFilter Temp Uniform Bind Group",
                &uniforms,
            ),
        };

        let pipeline = if use_raw {
            match (
                downsample,
                self.downsample_pipeline_raw.as_ref(),
                self.upsample_pipeline_raw.as_ref(),
            ) {
                (true, Some(p), _) => p,
                (false, _, Some(p)) => p,
                (true, None, _) => &self.downsample_pipeline,
                (false, _, None) => &self.upsample_pipeline,
            }
        } else {
            let effective = crate::backend::BlendSpace::effective_filter_space(
                filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            );
            match (downsample, effective.is_linear()) {
                (true, true) => &self.downsample_pipeline,
                (true, false) => &self.downsample_pipeline_gamma,
                (false, true) => &self.upsample_pipeline,
                (false, false) => &self.upsample_pipeline_gamma,
            }
        };

        let is_partial_scissor = scissor
            .is_some_and(|(sx, sy, sw, sh)| sx > 0 || sy > 0 || sw < dst_width || sh < dst_height);
        let load_op = if is_partial_scissor {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DualFilter Blur Pass (Isolated)"),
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
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, source_bind_group, &[]);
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
        assert_eq!(uniforms.uv_clamp, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn dual_filter_uniforms_size() {
        // Verify uniform struct is 32 bytes (8 x f32)
        assert_eq!(std::mem::size_of::<DualFilterUniforms>(), 32);
    }
}
