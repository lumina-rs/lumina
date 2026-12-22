//! HDR threshold bloom: bright-pass extraction blurred down and back up a
//! chain of half-resolution mips.
//!
//! [`BloomPipeline::encode`] turns the scene into a bloom texture — the
//! chain's mip 0, at half the scene's resolution — that the tonemap pass adds
//! back onto the scene. The chain never writes to the scene itself, so
//! encoding bloom is idempotent: re-running it over the same frame produces the
//! same bloom texture, and readback paths can resolve a frame more than once.
//!
//! Each mip is its own texture. Ping-ponging one texture through deferred
//! render passes is the classic clobber: a later pass's write lands before an
//! earlier pass's read executes.

use crate::backend::allocate;
use bytemuck::{Pod, Zeroable};

/// Texture format of every mip in the chain. Bloom lives in linear light with
/// values above 1.0, so it needs the same half-float format as the scene.
const MIP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The chain never downsamples a dimension below this many pixels: past it a
/// mip is a handful of texels whose blur adds radius but no shape.
const MIN_MIP_EXTENT: u32 = 8;

/// GPU-side uniforms for one bloom pass.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BloomUniforms {
    /// `1 / size` of the texture the pass samples.
    pub texel_size: [f32; 2],
    /// Brightness at which a pixel starts to bloom (exposure-scaled, linear).
    pub threshold: f32,
    /// Soft-knee half-width in the same units as `threshold`.
    pub knee: f32,
    /// `2^exposure_ev`, the factor the tonemap pass applies.
    pub exposure_scale: f32,
    /// Pads the struct to the 16-byte multiple uniform buffers require.
    pub _padding: [f32; 3],
}

/// The fraction of `color` that blooms, from its exposure-scaled brightness.
///
/// This is the CPU mirror of the shader's `bright_weight`: brightness is the
/// largest channel; above `threshold + knee` the contribution is
/// `b - threshold`, inside the knee it follows `(b - threshold + knee)² /
/// (4 knee)`, and below `threshold - knee` it is zero. The result is the
/// contribution divided by the brightness, so multiplying the colour by it
/// leaves exactly the above-threshold energy.
#[cfg(test)]
pub fn bright_weight(color: [f32; 3], threshold: f32, knee: f32, exposure_scale: f32) -> f32 {
    let brightness = color
        .iter()
        .map(|c| c * exposure_scale)
        .fold(f32::MIN, f32::max);
    let soft = (brightness - threshold + knee).clamp(0.0, 2.0 * knee);
    let soft_sq = soft * soft / (4.0 * knee + 1e-5);
    let contribution = (brightness - threshold).max(soft_sq);
    contribution / brightness.max(1e-5)
}

/// How many mips a bloom chain gets for a scene of `width × height`, capped at
/// `max_levels`.
///
/// Mip `i` is the scene halved `i + 1` times, and the chain stops before any
/// dimension would drop below [`MIN_MIP_EXTENT`]. Zero means the scene is too
/// small to bloom at all.
pub fn chain_depth(width: u32, height: u32, max_levels: u32) -> u32 {
    let min_extent = width.min(height);
    if min_extent < 2 * MIN_MIP_EXTENT {
        return 0;
    }
    // The k-th mip has extent `min_extent >> (k + 1)`, so the deepest mip
    // still at least MIN_MIP_EXTENT wide is index ilog2(min_extent) - 1 -
    // ilog2(MIN_MIP_EXTENT); depth is one more than that.
    (min_extent.ilog2() - MIN_MIP_EXTENT.ilog2()).min(max_levels)
}

/// The `(width, height)` of each mip in a chain of `depth` over a scene of
/// `width × height`: half, quarter, eighth…
pub fn mip_sizes(width: u32, height: u32, depth: u32) -> Vec<(u32, u32)> {
    (1..=depth)
        .map(|halvings| ((width >> halvings).max(1), (height >> halvings).max(1)))
        .collect()
}

/// One mip of the chain: a texture the passes both render into and sample.
struct Mip {
    #[allow(dead_code)] // Keeps the texture alive behind `view`.
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// The chain of half-resolution mips bloom is blurred through.
///
/// Built for one scene size; the owner rebuilds it when the scene is resized
/// or the requested depth changes (see [`BloomChain::fits`]).
pub struct BloomChain {
    mips: Vec<Mip>,
    scene_size: (u32, u32),
}

impl BloomChain {
    /// Allocates a chain of `depth` mips for a scene of `width × height`.
    ///
    /// Callers size `depth` with [`chain_depth`]; a chain of depth zero has no
    /// mips and nothing to encode.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](crate::OverDeviceLimit) for a scene whose half is
    /// past the device's largest texture.
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        depth: u32,
    ) -> Result<Self, crate::backend::OverDeviceLimit> {
        let mips = mip_sizes(width, height, depth)
            .into_iter()
            .enumerate()
            .map(|(level, (w, h))| {
                let texture = crate::backend::allocate::texture(
                    device,
                    &wgpu::TextureDescriptor {
                        label: Some(&format!("Bloom Mip {level}")),
                        size: wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: MIP_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    },
                )?;
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                Ok(Mip {
                    texture,
                    view,
                    width: w,
                    height: h,
                })
            })
            .collect::<Result<_, crate::backend::OverDeviceLimit>>()?;
        Ok(Self {
            mips,
            scene_size: (width, height),
        })
    }

    /// Whether this chain was built for exactly this scene size and depth.
    pub fn fits(&self, width: u32, height: u32, depth: u32) -> bool {
        self.scene_size == (width, height) && self.mips.len() == depth as usize
    }

    /// Number of mips in the chain.
    pub fn depth(&self) -> u32 {
        self.mips.len() as u32
    }

    /// The bloom texture: mip 0, holding the whole pyramid's sum once
    /// [`BloomPipeline::encode`] has run. `None` for an empty chain.
    pub fn output(&self) -> Option<&wgpu::TextureView> {
        self.mips.first().map(|mip| &mip.view)
    }
}

/// Parameters for one bloom encode.
pub struct BloomParams<'a> {
    /// The linear HDR scene to extract bloom from.
    pub scene: &'a wgpu::TextureView,
    /// Brightness at which a pixel starts to bloom, exposure-scaled.
    pub threshold: f32,
    /// Soft-knee half-width in the same units as `threshold`.
    pub knee: f32,
    /// Exposure in EV stops, matching the tonemap pass.
    pub exposure_ev: f32,
}

/// The bright-pass, downsample, and additive upsample pipelines.
pub struct BloomPipeline {
    bright_downsample: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_pool: super::UniformBufferPool,
}

impl BloomPipeline {
    /// Compiles the bloom shader and its three pipelines. Every pass targets
    /// a chain mip, so no target format is negotiable.
    pub fn new(device: &wgpu::Device) -> Self {
        let _span = tracing::debug_span!("BloomPipeline::new").entered();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Bloom Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/bloom.wgsl")).into(),
            ),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Bloom Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Bloom Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };

        let make = |label: &str, entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: MIP_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let bright_downsample = make("Bloom Bright Downsample", "fs_bright_downsample", None);
        let downsample = make("Bloom Downsample", "fs_downsample", None);
        let upsample = make("Bloom Upsample", "fs_upsample", Some(additive));

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Bloom Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            bright_downsample,
            downsample,
            upsample,
            bind_group_layout,
            sampler,
            uniform_pool: super::UniformBufferPool::default(),
        }
    }

    /// Rewinds the per-frame uniform buffer pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes the whole bloom: bright pass into mip 0, downsample to the
    /// deepest mip, then additive upsample back to mip 0. Does nothing for an
    /// empty chain.
    ///
    /// Every pass gets a fresh uniform buffer and bind group, so the deferred
    /// render passes never share a write.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        chain: &BloomChain,
        params: &BloomParams<'_>,
    ) {
        self.encode_inner(encoder, device, None, chain, params);
    }

    /// Like [`encode`](Self::encode), reusing pooled uniform buffers across
    /// frames.
    pub(crate) fn encode_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chain: &BloomChain,
        params: &BloomParams<'_>,
    ) {
        self.encode_inner(encoder, device, Some(queue), chain, params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        chain: &BloomChain,
        params: &BloomParams<'_>,
    ) {
        let Some(mip0) = chain.mips.first() else {
            return;
        };
        let _span = tracing::trace_span!(
            "BloomPipeline::encode",
            depth = chain.mips.len(),
            threshold = params.threshold,
            knee = params.knee,
        )
        .entered();

        let uniforms = |width: u32, height: u32| BloomUniforms {
            texel_size: [1.0 / width as f32, 1.0 / height as f32],
            threshold: params.threshold,
            knee: params.knee,
            exposure_scale: 2f32.powf(params.exposure_ev),
            _padding: [0.0; 3],
        };

        let (scene_w, scene_h) = chain.scene_size;
        self.pass(
            encoder,
            device,
            queue,
            &self.bright_downsample,
            params.scene,
            &mip0.view,
            uniforms(scene_w, scene_h),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );

        for pair in chain.mips.windows(2) {
            let (src, dst) = (&pair[0], &pair[1]);
            self.pass(
                encoder,
                device,
                queue,
                &self.downsample,
                &src.view,
                &dst.view,
                uniforms(src.width, src.height),
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
        }

        for pair in chain.mips.windows(2).rev() {
            let (dst, src) = (&pair[0], &pair[1]);
            self.pass(
                encoder,
                device,
                queue,
                &self.upsample,
                &src.view,
                &dst.view,
                uniforms(src.width, src.height),
                wgpu::LoadOp::Load,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        pipeline: &wgpu::RenderPipeline,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        uniforms: BloomUniforms,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let build_bind_group = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Bloom Bind Group"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: buffer.as_entire_binding(),
                    },
                ],
            })
        };
        let bind_group = match queue {
            Some(queue) => self.uniform_pool.acquire(
                device,
                queue,
                "Bloom Uniform Slot",
                &uniforms,
                build_bind_group,
            ),
            None => {
                let uniform_buffer = allocate::buffer_from(
                    device,
                    "Bloom Uniform Buffer",
                    wgpu::BufferUsages::UNIFORM,
                    &uniforms,
                );
                build_bind_group(&uniform_buffer)
            }
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Bloom Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniforms_are_a_16_byte_multiple() {
        assert_eq!(std::mem::size_of::<BloomUniforms>(), 32);
    }

    // --- bright_weight: the CPU mirror of the shader's threshold curve ---

    /// Brightness of a grey `b` after weighting: `b * weight`.
    fn bloomed(b: f32, threshold: f32, knee: f32) -> f32 {
        b * bright_weight([b, b, b], threshold, knee, 1.0)
    }

    #[test]
    fn hard_cutoff_at_zero_knee() {
        assert_eq!(bloomed(0.99, 1.0, 0.0), 0.0);
        assert_eq!(bloomed(1.0, 1.0, 0.0), 0.0);
        assert!((bloomed(3.0, 1.0, 0.0) - 2.0).abs() < 1e-5);
    }

    #[test]
    fn zero_below_the_knee() {
        for b in [0.0, 0.1, 0.49, 0.5] {
            assert_eq!(bloomed(b, 1.0, 0.5), 0.0, "b = {b}");
        }
    }

    #[test]
    fn linear_above_the_knee() {
        for b in [1.5, 2.0, 4.0, 10.0] {
            assert!((bloomed(b, 1.0, 0.5) - (b - 1.0)).abs() < 1e-5, "b = {b}");
        }
    }

    #[test]
    fn continuous_at_both_knee_edges() {
        let (t, k) = (1.0, 0.5);
        let eps = 1e-4;
        let below = bloomed(t - k - eps, t, k);
        let above = bloomed(t - k + eps, t, k);
        assert!(
            (above - below).abs() < 1e-3,
            "lower edge: {below} vs {above}"
        );
        let below = bloomed(t + k - eps, t, k);
        let above = bloomed(t + k + eps, t, k);
        assert!(
            (above - below).abs() < 1e-3,
            "upper edge: {below} vs {above}"
        );
    }

    #[test]
    fn monotonic_in_brightness() {
        let mut prev = 0.0;
        for i in 0..200 {
            let b = i as f32 * 0.02;
            let now = bloomed(b, 1.0, 0.5);
            assert!(now >= prev, "b = {b}: {now} < {prev}");
            prev = now;
        }
    }

    /// Inside the knee the curve sits above the hard cutoff (that is the
    /// point of a soft knee) but never above the distance from the knee's
    /// lower edge, so it cannot bloom more energy than the pixel carries
    /// past that edge.
    #[test]
    fn the_knee_lifts_the_cutoff_but_stays_under_its_lower_edge() {
        let (t, k) = (1.0, 0.5);
        for i in 0..=100 {
            let b = (t - k) + i as f32 * 0.01;
            let c = bloomed(b, t, k);
            assert!(c >= (b - t).max(0.0) - 1e-6, "b = {b}: {c}");
            assert!(c <= (b - (t - k)) + 1e-6, "b = {b}: {c}");
        }
    }

    #[test]
    fn brightness_is_the_largest_channel() {
        // 3x pure red: luminance would call this 0.64 and refuse to bloom it.
        let w = bright_weight([3.0, 0.0, 0.0], 1.0, 0.0, 1.0);
        assert!((w * 3.0 - 2.0).abs() < 1e-5);
        // Weighting scales every channel alike, so hue survives.
        let c = [3.0, 1.5, 0.3];
        let w = bright_weight(c, 1.0, 0.0, 1.0);
        let out: Vec<f32> = c.iter().map(|x| x * w).collect();
        assert!((out[1] / out[0] - 0.5).abs() < 1e-5);
        assert!((out[2] / out[0] - 0.1).abs() < 1e-5);
    }

    #[test]
    fn exposure_scales_the_input_before_thresholding() {
        // Weighting c at +1 EV equals weighting 2c at 0 EV.
        let c = [0.8, 0.6, 0.2];
        let doubled = [1.6, 1.2, 0.4];
        let ev1 = bright_weight(c, 1.0, 0.5, 2.0);
        let ev0 = bright_weight(doubled, 1.0, 0.5, 1.0);
        assert!((ev1 - ev0).abs() < 1e-6);
        // …and the weight is applied to the unexposed colour, so 0.8 at
        // +1 EV blooms as a fraction of 0.8, not of 1.6.
        assert!(ev1 > 0.0);
        assert!(ev1 < 1.0);
    }

    #[test]
    fn black_and_negative_never_bloom_or_divide_by_zero() {
        assert_eq!(bright_weight([0.0; 3], 1.0, 0.5, 1.0), 0.0);
        assert_eq!(bright_weight([-1.0; 3], 1.0, 0.5, 1.0), 0.0);
        assert!(bright_weight([0.0; 3], 0.0, 0.0, 1.0).is_finite());
    }

    // --- chain sizing ---

    #[test]
    fn depth_grows_with_the_viewport_and_caps_at_max() {
        assert_eq!(chain_depth(8, 8, 5), 0);
        assert_eq!(chain_depth(15, 15, 5), 0);
        assert_eq!(chain_depth(16, 16, 5), 1);
        assert_eq!(chain_depth(32, 32, 5), 2);
        assert_eq!(chain_depth(128, 128, 5), 4);
        assert_eq!(chain_depth(256, 256, 5), 5);
        assert_eq!(chain_depth(3840, 2160, 5), 5);
        assert_eq!(chain_depth(3840, 2160, 8), 8);
    }

    #[test]
    fn depth_follows_the_smaller_dimension() {
        assert_eq!(chain_depth(4096, 16, 5), 1);
        assert_eq!(chain_depth(16, 4096, 5), 1);
        assert_eq!(chain_depth(0, 4096, 5), 0);
    }

    #[test]
    fn the_deepest_mip_stays_at_least_the_minimum_extent() {
        for extent in [16u32, 17, 100, 255, 256, 1080, 4321] {
            let depth = chain_depth(extent, extent, u32::MAX);
            let sizes = mip_sizes(extent, extent, depth);
            let last = sizes.last().copied().unwrap_or((extent, extent));
            assert!(last.0 >= MIN_MIP_EXTENT, "{extent}: {sizes:?}");
            assert!(last.0 < 2 * MIN_MIP_EXTENT, "{extent}: could go one deeper");
        }
    }

    #[test]
    fn mips_halve_from_half_resolution() {
        assert_eq!(
            mip_sizes(800, 600, 3),
            vec![(400, 300), (200, 150), (100, 75)]
        );
        assert_eq!(mip_sizes(801, 601, 2), vec![(400, 300), (200, 150)]);
        assert!(mip_sizes(800, 600, 0).is_empty());
    }
}
