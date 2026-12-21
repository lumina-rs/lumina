//! Drop-shadow composite pipeline — a layer-filter `DropShadow` segment's one
//! genuinely new pass.
//!
//! CSS `drop-shadow(x y blur color)` is: blur the content's alpha, offset it,
//! tint it with `color`, and composite the original content **over** it. The
//! blur half reuses the shared Gaussian [`BlurPipeline`](super::BlurPipeline) —
//! the layer's premultiplied working buffer already carries coverage in its
//! alpha channel, so blurring the whole buffer yields the blurred coverage for
//! free. This pipeline is the other half: one fullscreen pass sampling the
//! blurred buffer at `uv − offset` and the untouched content buffer at `uv`,
//! emitting `content OVER tinted-shadow` with REPLACE (the shader lives in
//! `shaders/drop_shadow.wgsl`). Everything stays premultiplied-linear (§5.8):
//! the tinted shadow is `(color.rgb·color.a·a_blur, color.a·a_blur)` —
//! premultiplied by construction.
//!
//! Each [`encode`](DropShadowPipeline::encode) builds a fresh uniform buffer and
//! bind groups. The offset/tint differ per call and wgpu executes render passes
//! lazily, so a shared uniform would be clobbered by a later call's write before
//! the earlier pass runs, and bind groups are never keyed by texture-view
//! pointer address — stack-local views alias (the `encode_copy_opaque_isolated`
//! lesson). This mirrors `ColorMatrixPipeline::encode`.

use bytemuck::{Pod, Zeroable};

/// GPU uniform block for the drop-shadow shader: the shadow offset in UV
/// units, the compositing-space flag, and the straight-linear tint.
///
/// Mirrors `ShadowUniforms` in `drop_shadow.wgsl`: a `vec2` + flag + pad +
/// `vec4` = 32 bytes, satisfying uniform-buffer alignment (the `vec4` needs a
/// 16-byte offset).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct DropShadowUniforms {
    offset_uv: [f32; 2],
    /// 1 = composite on gamma-encoded values, 0 = premultiplied-linear.
    gamma_space: u32,
    _pad: u32,
    color: [f32; 4],
}

impl DropShadowUniforms {
    /// Packs a pixel-space offset and a straight-linear tint for upload,
    /// converting the offset to UV units of a `width`×`height` buffer, with
    /// the composite running in `filter_space`.
    pub fn new(
        offset_px: [f32; 2],
        width: u32,
        height: u32,
        color: [f32; 4],
        filter_space: crate::backend::BlendSpace,
    ) -> Self {
        Self {
            offset_uv: [
                offset_px[0] / (width.max(1) as f32),
                offset_px[1] / (height.max(1) as f32),
            ],
            gamma_space: u32::from(!filter_space.is_linear()),
            _pad: 0,
            color,
        }
    }
}

/// Parameters for one drop-shadow composite pass.
pub struct DropShadowParams<'a> {
    /// The Gaussian-blurred working buffer; its alpha channel is the blurred
    /// coverage the shadow is cut from. May be the same view as `content` for a
    /// hard (zero-blur) shadow.
    pub blurred: &'a wgpu::TextureView,
    /// The untouched layer content, composited over the shadow.
    pub content: &'a wgpu::TextureView,
    /// Target texture to write. Overwritten verbatim (REPLACE, not blended);
    /// must differ from both sources — a texture can't be sampled and rendered.
    pub target: &'a wgpu::TextureView,
    /// Working-buffer size in physical px (converts `offset` to UV units).
    pub width: u32,
    /// Working-buffer height in physical px.
    pub height: u32,
    /// Shadow offset `[x, y]` in physical px; positive moves right/down.
    pub offset: [f32; 2],
    /// Shadow tint, straight linear RGBA (a [`Color`](crate::api::Color)'s
    /// fields verbatim — it stores linear components).
    pub color: [f32; 4],
    /// Color space the shadow composite runs in (linear light or gamma sRGB).
    pub filter_space: crate::backend::BlendSpace,
}

/// Pipeline compositing a layer's content over its own tinted, offset,
/// blurred-alpha shadow in one fullscreen pass.
pub struct DropShadowPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
    uniform_pool: super::UniformSlotPool,
}

impl DropShadowPipeline {
    /// Creates the pipeline for `target_format` — the layer working format (the
    /// compositor render format, `Rgba16Float` under HDR).
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Drop Shadow Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/drop_shadow.wgsl"))
                    .into(),
            ),
        });

        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Drop Shadow Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Drop Shadow Texture Bind Group Layout"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Drop Shadow Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Drop Shadow Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    // REPLACE: the pass computes the finished content-over-shadow
                    // for every texel; blending against the target would
                    // double-composite.
                    blend: Some(wgpu::BlendState::REPLACE),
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
        });

        // Linear filtering: a fractional offset (logical px × non-integer scale)
        // lands between texels. ClampToEdge composes with the shader's exact
        // out-of-bounds mask.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Drop Shadow Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            target_format,
            pipeline,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            uniform_pool: super::UniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes one drop-shadow composite pass (`blurred` + `content` → `target`).
    ///
    /// Builds an isolated uniform buffer and fresh bind groups so repeated calls
    /// within one frame never clobber each other's offset/tint and never alias a
    /// stale source view.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &DropShadowParams<'_>,
    ) {
        self.encode_inner(encoder, device, None, params);
    }

    /// Like [`encode`](Self::encode), reusing a slot from the per-frame uniform
    /// pool.
    pub(crate) fn encode_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &DropShadowParams<'_>,
    ) {
        self.encode_inner(encoder, device, Some(queue), params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &DropShadowParams<'_>,
    ) {
        let uniforms = DropShadowUniforms::new(
            params.offset,
            params.width,
            params.height,
            params.color,
            crate::backend::BlendSpace::effective_filter_space(
                params.filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            ),
        );
        let uniform_bind_group = match queue {
            Some(queue) => self.uniform_pool.acquire(
                device,
                queue,
                "Drop Shadow Uniform Slot",
                &uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Drop Shadow Uniform Bind Group"),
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
                "Drop Shadow Uniform Bind Group",
                &uniforms,
            ),
        };

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Drop Shadow Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.blurred),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(params.content),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Drop Shadow Pass"),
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

        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &uniform_bind_group, &[]);
        pass.set_bind_group(1, &texture_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniforms_convert_pixel_offset_to_uv() {
        let u = DropShadowUniforms::new(
            [8.0, -4.0],
            160,
            80,
            [0.1, 0.2, 0.3, 0.4],
            crate::backend::BlendSpace::Linear,
        );
        assert_eq!(u.offset_uv, [8.0 / 160.0, -4.0 / 80.0]);
        assert_eq!(u.color, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn uniforms_guard_zero_size() {
        // A degenerate buffer must not divide by zero (no panics, crate-wide).
        let u = DropShadowUniforms::new(
            [5.0, 5.0],
            0,
            0,
            [0.0; 4],
            crate::backend::BlendSpace::Linear,
        );
        assert!(u.offset_uv.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn uniforms_are_a_16_byte_aligned_block() {
        // vec2 + pad + vec4 = 32 bytes, a multiple of 16 (uniform-buffer
        // requirement), with `color` at the 16-byte offset WGSL expects.
        assert_eq!(std::mem::size_of::<DropShadowUniforms>(), 32);
        assert_eq!(std::mem::size_of::<DropShadowUniforms>() % 16, 0);
        assert_eq!(std::mem::offset_of!(DropShadowUniforms, color), 16);
    }
}
