//! Mip-pyramid progressive blur: the GPU half of [`Filter::ProgressiveBlur`].
//!
//! A layer whose chain holds a progressive blur renders into a mip-chained
//! target. [`encode_downsample_chain`](MipPyramidPipeline::encode_downsample_chain)
//! fills levels `1..n` from level `0` with the 5-tap DualFilter kernel, and
//! [`encode_resolve`](MipPyramidPipeline::encode_resolve) writes the blurred
//! layer: per pixel, a [`BlurRamp`] value → Gaussian-equivalent σ → fractional
//! level of detail → cubic B-spline reconstruction from the two nearest levels.
//! Cost is one ⅓-area downsample chain plus nine bilinear taps per output pixel,
//! independent of σ.
//!
//! Uniform buffers and bind groups are built per encode, for the reason the
//! [`BlurPipeline`](super::BlurPipeline) documents: several passes share one
//! command encoder and wgpu's deferred writes would clobber a shared buffer.
//!
//! [`Filter::ProgressiveBlur`]: crate::api::Filter::ProgressiveBlur

use crate::backend::allocate;
use bytemuck::{Pod, Zeroable};

use crate::api::BlurRamp;
use crate::backend::BlendSpace;

/// Levels a progressive-blur pyramid may hold (`0..9`, max LOD `8`).
///
/// Under the calibrated variance model `σ(l) = sqrt(PYRAMID_VARIANCE_SCALE · (7·4^l / 12 − 1/4))`,
/// level 7 reaches `σ ≈ 97.0` physical px (short of [`MAX_PROGRESSIVE_SIGMA`] at 2×/3× HiDPI),
/// while level 8 (`9` levels) reaches `σ ≈ 194.0` physical px — covering
/// [`MAX_PROGRESSIVE_SIGMA`] (`64.0` logical px) up to `3×` display scale (`192.0` physical px).
///
/// [`MAX_PROGRESSIVE_SIGMA`]: crate::api::MAX_PROGRESSIVE_SIGMA
pub const MAX_PROGRESSIVE_LEVELS: u32 = 9;

/// Measured multiplier on the pyramid's variance model.
///
/// Level `l ≥ 1` of the chain blurs with variance
/// `PYRAMID_VARIANCE_SCALE · (7·4^l / 12 − 1/4)` base px²: the 5-tap
/// downsample chain, bilinear half-texel straddling included, contributes
/// `(4^l − 1) / 4`, the cubic B-spline reconstruction `4^l / 3` (the
/// derivation sits above `level_variance` in `mip_pyramid.wgsl`). The constant
/// absorbs what the closed form leaves out (odd-size level rounding, the
/// discrete sampling of a narrow profile) and is pinned by the calibration
/// test in `tests/visual/mip_pyramid.rs`.
pub const PYRAMID_VARIANCE_SCALE: f32 = 0.984;

/// Levels a `width × height` layer's pyramid gets: the full chain, capped at
/// [`MAX_PROGRESSIVE_LEVELS`].
pub fn pyramid_levels(width: u32, height: u32) -> u32 {
    crate::backend::textures::calculate_mip_levels(width, height).clamp(1, MAX_PROGRESSIVE_LEVELS)
}

/// A mip-chained texture the pyramid passes read and write.
#[derive(Clone, Copy)]
pub struct PyramidTarget<'a> {
    /// View over every level, for the resolve's `textureSampleLevel`.
    pub view: &'a wgpu::TextureView,
    /// One single-level view per mip; `level_views[0]` is the base.
    pub level_views: &'a [wgpu::TextureView],
    /// Base level width in pixels.
    pub width: u32,
    /// Base level height in pixels.
    pub height: u32,
}

impl PyramidTarget<'_> {
    fn level_dims(&self, level: u32) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }
}

/// Parameters for one resolve pass.
pub struct PyramidResolveParams<'a> {
    /// The pyramid to read, its levels already filled.
    pub source: PyramidTarget<'a>,
    /// Where the blurred layer lands: a single-level view the size of the base.
    pub target: &'a wgpu::TextureView,
    /// Where the blur ramps from sharp to soft, in element fractions.
    pub ramp: BlurRamp,
    /// The element box's top-left inside the target, in target pixels.
    pub element_origin: [f32; 2],
    /// The element box's size, in target pixels.
    pub element_size: [f32; 2],
    /// Gaussian-equivalent σ at ramp value 1, in target pixels.
    pub sigma_px: f32,
    /// The variance model's multiplier — [`PYRAMID_VARIANCE_SCALE`] except when
    /// calibrating it.
    pub variance_scale: f32,
    /// Colour space the taps average in.
    pub filter_space: BlendSpace,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DownsampleUniforms {
    texel_size: [f32; 2],
    gamma_space: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ResolveUniforms {
    ramp_a: [f32; 4],
    element: [f32; 4],
    sigma_px: f32,
    max_lod: f32,
    variance_scale: f32,
    ramp_kind: u32,
    gamma_space: u32,
    _pad: [u32; 3],
}

/// The downsample and resolve pipelines of a progressive blur.
pub struct MipPyramidPipeline {
    downsample: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    downsample_raw: Option<wgpu::RenderPipeline>,
    resolve_raw: Option<wgpu::RenderPipeline>,
    downsample_uniform_layout: wgpu::BindGroupLayout,
    resolve_uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    target_format: wgpu::TextureFormat,
    downsample_uniform_pool: super::UniformSlotPool,
    resolve_uniform_pool: super::UniformSlotPool,
}

impl MipPyramidPipeline {
    /// Builds both passes for targets of `target_format`.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mip Pyramid Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/mip_pyramid.wgsl"))
                    .into(),
            ),
        });

        let uniform_layout = |binding: u32, label: &str| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            })
        };
        let downsample_uniform_layout = uniform_layout(0, "Mip Pyramid Downsample Uniforms");
        let resolve_uniform_layout = uniform_layout(1, "Mip Pyramid Resolve Uniforms");

        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Mip Pyramid Texture Bind Group Layout"),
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
            ],
        });

        let make_pipeline = |uniforms: &wgpu::BindGroupLayout,
                             entry: &str,
                             format: wgpu::TextureFormat,
                             label: &str| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(uniforms), Some(&texture_layout)],
                immediate_size: 0,
            });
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
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let downsample = make_pipeline(
            &downsample_uniform_layout,
            "fs_downsample",
            target_format,
            "Mip Pyramid Downsample Pipeline",
        );
        let resolve = make_pipeline(
            &resolve_uniform_layout,
            "fs_resolve",
            target_format,
            "Mip Pyramid Resolve Pipeline",
        );
        let (downsample_raw, resolve_raw) = if target_format.has_srgb_suffix() {
            let raw_format = target_format.remove_srgb_suffix();
            (
                Some(make_pipeline(
                    &downsample_uniform_layout,
                    "fs_downsample",
                    raw_format,
                    "Mip Pyramid Downsample Pipeline (Raw sRGB)",
                )),
                Some(make_pipeline(
                    &resolve_uniform_layout,
                    "fs_resolve",
                    raw_format,
                    "Mip Pyramid Resolve Pipeline (Raw sRGB)",
                )),
            )
        } else {
            (None, None)
        };

        // Levels are addressed explicitly, so the mip filter never engages;
        // clamping keeps the transparent padding halo as the edge value.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Mip Pyramid Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        Self {
            downsample,
            resolve,
            downsample_raw,
            resolve_raw,
            downsample_uniform_layout,
            resolve_uniform_layout,
            texture_layout,
            sampler,
            target_format,
            downsample_uniform_pool: super::UniformSlotPool::default(),
            resolve_uniform_pool: super::UniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pools at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.downsample_uniform_pool.reset();
        self.resolve_uniform_pool.reset();
    }

    fn gamma_space(&self, filter_space: BlendSpace) -> u32 {
        u32::from(
            !BlendSpace::effective_filter_space(
                filter_space,
                BlendSpace::of_format(self.target_format),
            )
            .is_linear(),
        )
    }

    fn texture_bind_group(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Mip Pyramid Source Bind Group"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn uniform_bind_group<T: bytemuck::Pod>(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        binding: u32,
        uniforms: &T,
        label: &str,
    ) -> wgpu::BindGroup {
        let buffer = allocate::buffer_from(device, label, wgpu::BufferUsages::UNIFORM, uniforms);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    fn fullscreen_pass(
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        uniforms: &wgpu::BindGroup,
        source: &wgpu::BindGroup,
        label: &str,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, uniforms, &[]);
        pass.set_bind_group(1, source, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Fills levels `1..n` of `target` from its base level, one pass per level.
    pub fn encode_downsample_chain(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        target: PyramidTarget<'_>,
        filter_space: BlendSpace,
    ) {
        self.encode_downsample_chain_inner(encoder, device, None, target, filter_space, false);
    }

    /// Like [`encode_downsample_chain`](Self::encode_downsample_chain), reusing
    /// pooled uniform slots.
    pub(crate) fn encode_downsample_chain_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        target: PyramidTarget<'_>,
        filter_space: BlendSpace,
    ) {
        self.encode_downsample_chain_inner(encoder, device, queue, target, filter_space, false);
    }

    /// Like [`encode_downsample_chain`](Self::encode_downsample_chain), over
    /// non-sRGB alias views of an sRGB texture.
    pub(crate) fn encode_downsample_chain_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        target: PyramidTarget<'_>,
    ) {
        self.encode_downsample_chain_inner(
            encoder,
            device,
            queue,
            target,
            BlendSpace::Linear,
            true,
        );
    }

    fn encode_downsample_chain_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        target: PyramidTarget<'_>,
        filter_space: BlendSpace,
        raw: bool,
    ) {
        let gamma_space = if raw {
            0
        } else {
            self.gamma_space(filter_space)
        };
        let pipeline = if raw {
            self.downsample_raw.as_ref().unwrap_or(&self.downsample)
        } else {
            &self.downsample
        };
        for level in 1..target.level_views.len() {
            let (src_w, src_h) = target.level_dims(level as u32 - 1);
            let uniforms = DownsampleUniforms {
                texel_size: [1.0 / src_w as f32, 1.0 / src_h as f32],
                gamma_space,
                _pad: 0,
            };
            let uniform_group = match queue {
                Some(queue) => self.downsample_uniform_pool.acquire(
                    device,
                    queue,
                    "Mip Pyramid Downsample Uniform Slot",
                    &uniforms,
                    |buffer| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Mip Pyramid Downsample Uniforms"),
                            layout: &self.downsample_uniform_layout,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buffer.as_entire_binding(),
                            }],
                        })
                    },
                ),
                None => self.uniform_bind_group(
                    device,
                    &self.downsample_uniform_layout,
                    0,
                    &uniforms,
                    "Mip Pyramid Downsample Uniforms",
                ),
            };
            let source_group = self.texture_bind_group(device, &target.level_views[level - 1]);
            Self::fullscreen_pass(
                encoder,
                &target.level_views[level],
                pipeline,
                &uniform_group,
                &source_group,
                "Mip Pyramid Downsample Pass",
            );
        }
    }

    /// Writes the progressively blurred layer into `params.target`.
    pub fn encode_resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &PyramidResolveParams<'_>,
    ) {
        self.encode_resolve_inner(encoder, device, None, params, false);
    }

    /// Like [`encode_resolve`](Self::encode_resolve), reusing pooled uniform
    /// slots.
    pub(crate) fn encode_resolve_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &PyramidResolveParams<'_>,
    ) {
        self.encode_resolve_inner(encoder, device, queue, params, false);
    }

    /// Like [`encode_resolve`](Self::encode_resolve), over non-sRGB alias views
    /// of an sRGB texture.
    pub(crate) fn encode_resolve_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &PyramidResolveParams<'_>,
    ) {
        self.encode_resolve_inner(encoder, device, queue, params, true);
    }

    fn encode_resolve_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &PyramidResolveParams<'_>,
        raw: bool,
    ) {
        let (ramp_a, ramp_kind) = match params.ramp {
            BlurRamp::Linear { from, to } => ([from[0], from[1], to[0], to[1]], 0),
            BlurRamp::Radial {
                center,
                inner,
                outer,
            } => ([center[0], center[1], inner, outer], 1),
        };
        let levels = params.source.level_views.len().max(1) as f32;
        let uniforms = ResolveUniforms {
            ramp_a,
            element: [
                params.element_origin[0],
                params.element_origin[1],
                params.element_size[0].max(1.0),
                params.element_size[1].max(1.0),
            ],
            sigma_px: params.sigma_px.max(0.0),
            max_lod: levels - 1.0,
            variance_scale: params.variance_scale.max(1e-3),
            ramp_kind,
            gamma_space: if raw {
                0
            } else {
                self.gamma_space(params.filter_space)
            },
            _pad: [0; 3],
        };
        let uniform_group = match queue {
            Some(queue) => self.resolve_uniform_pool.acquire(
                device,
                queue,
                "Mip Pyramid Resolve Uniform Slot",
                &uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Mip Pyramid Resolve Uniforms"),
                        layout: &self.resolve_uniform_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 1,
                            resource: buffer.as_entire_binding(),
                        }],
                    })
                },
            ),
            None => self.uniform_bind_group(
                device,
                &self.resolve_uniform_layout,
                1,
                &uniforms,
                "Mip Pyramid Resolve Uniforms",
            ),
        };
        let source_group = self.texture_bind_group(device, params.source.view);
        let pipeline = if raw {
            self.resolve_raw.as_ref().unwrap_or(&self.resolve)
        } else {
            &self.resolve
        };
        Self::fullscreen_pass(
            encoder,
            params.target,
            pipeline,
            &uniform_group,
            &source_group,
            "Mip Pyramid Resolve Pass",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramid_levels_caps_at_max_progressive_levels_and_covers_3x_sigma() {
        // Textures larger than 2^(MAX_PROGRESSIVE_LEVELS - 1) cap at MAX_PROGRESSIVE_LEVELS,
        // while smaller textures keep only their own full mip chain.
        assert_eq!(pyramid_levels(4096, 4096), MAX_PROGRESSIVE_LEVELS);
        assert_eq!(pyramid_levels(1024, 32), MAX_PROGRESSIVE_LEVELS);
        assert_eq!(pyramid_levels(64, 64), 7);
        assert_eq!(pyramid_levels(1, 1), 1);

        // Top level must reach MAX_PROGRESSIVE_SIGMA at 3x HiDPI (192 physical px),
        // while one level fewer falls short of 2x/3x.
        let top_lod = (MAX_PROGRESSIVE_LEVELS - 1) as i32;
        let top_var =
            f64::from(PYRAMID_VARIANCE_SCALE) * (7.0 * 4.0_f64.powi(top_lod) / 12.0 - 0.25);
        let prev_var =
            f64::from(PYRAMID_VARIANCE_SCALE) * (7.0 * 4.0_f64.powi(top_lod - 1) / 12.0 - 0.25);
        let sigma_3x = 3.0 * f64::from(crate::api::MAX_PROGRESSIVE_SIGMA);
        assert!(
            top_var.sqrt() >= sigma_3x,
            "top level {} reaches σ={:.2}, below 3x MAX_PROGRESSIVE_SIGMA ({sigma_3x})",
            top_lod,
            top_var.sqrt()
        );
        assert!(
            prev_var.sqrt() < sigma_3x,
            "level {} already reaches 3x sigma ({:.2}); MAX_PROGRESSIVE_LEVELS would be oversized",
            top_lod - 1,
            prev_var.sqrt()
        );
    }
}
