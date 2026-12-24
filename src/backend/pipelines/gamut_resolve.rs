//! Wide-gamut SDR gamut-resolve pipeline.
//!
//! Maps linear extended-sRGB pixels from an `Rgba16Float` compositor
//! intermediate into a Display P3 (or DX12 scRGB wide-gamut SDR) swapchain
//! without requiring the `hdr` feature.

use crate::backend::allocate;
use bytemuck::{Pod, Zeroable};

/// How [`GamutResolvePipeline`] encodes linear extended-sRGB scene pixels for
/// the destination swapchain format and color space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GamutOutputEncoding {
    /// Linear Display P3 clamped to `[0, 1]` — for `*Srgb` views whose
    /// hardware store path applies the sRGB OETF (`Bgra8UnormSrgb`,
    /// `Rgba8UnormSrgb`, or WebGPU `Bgra8Unorm` / `Rgba8Unorm` rendered through
    /// their `*Srgb` view format).
    DisplayP3Linear,
    /// sRGB-encoded Display P3 clamped to `[0, 1]` — for non-sRGB Display P3
    /// targets such as 10-bit `Rgb10a2Unorm` or raw `Bgra8Unorm`.
    DisplayP3Encoded,
    /// Linear extended sRGB clamped to the SDR Display P3 gamut cube — for
    /// DX12 `Rgba16Float` + `SurfaceColorSpace::ExtendedSrgbLinear`, where DXGI
    /// exposes wide gamut through scRGB rather than a dedicated Display P3
    /// swapchain color space.
    ScRgbDisplayP3,
    /// Linear sRGB clamped to `[0, 1]` — fallback when an already-initialized
    /// `Rgba16Float` compositor resumes onto an sRGB-only surface.
    SrgbLinear,
}

impl GamutOutputEncoding {
    /// Returns the WGSL uniform discriminant for this encoding.
    #[inline]
    pub(crate) const fn to_u32(self) -> u32 {
        match self {
            Self::DisplayP3Linear => 0,
            Self::DisplayP3Encoded => 1,
            Self::ScRgbDisplayP3 => 2,
            Self::SrgbLinear => 3,
        }
    }
}

/// GPU-side uniform data for [`GamutResolvePipeline`].
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct GamutResolveUniforms {
    /// Output encoding (`GamutOutputEncoding::to_u32`).
    pub encoding: u32,
    /// Surface alpha mode: `0` = opaque, `1` = premultiplied, `2` = postmultiplied.
    pub alpha_mode: u32,
    /// Padding to 16-byte uniform alignment.
    pub _pad0: u32,
    /// Padding to 16-byte uniform alignment.
    pub _pad1: u32,
}

/// Parameters for a [`GamutResolvePipeline`] pass.
pub struct GamutResolveParams<'a> {
    /// Linear extended-sRGB scene intermediate (`Rgba16Float`).
    pub source: &'a wgpu::TextureView,
    /// Destination swapchain or offscreen display view.
    pub target: &'a wgpu::TextureView,
    /// Output encoding matching the destination format and color space.
    pub encoding: GamutOutputEncoding,
    /// Swapchain alpha compositing mode.
    pub alpha_mode: wgpu::CompositeAlphaMode,
}

/// Full-screen resolve pass from linear extended-sRGB (`Rgba16Float`) to a
/// wide-gamut SDR swapchain.
pub struct GamutResolvePipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_pool: super::UniformBufferPool,
}

impl GamutResolvePipeline {
    /// Creates the resolve pipeline targeting `target_format`.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let _span = tracing::debug_span!("GamutResolvePipeline::new", ?target_format).entered();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Gamut Resolve Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/gamut_resolve.wgsl"))
                    .into(),
            ),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Gamut Resolve Bind Group Layout"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Gamut Resolve Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Gamut Resolve Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_resolve"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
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
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Gamut Resolve Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            bind_group_layout,
            sampler,
            uniform_pool: super::UniformBufferPool::default(),
        }
    }

    /// Rewinds the per-frame uniform buffer pool at the start of a new frame.
    #[cfg(not(feature = "hdr"))]
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes the resolve pass into `encoder`.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &GamutResolveParams<'_>,
    ) {
        self.encode_inner(encoder, device, None, params);
    }

    /// Encodes the resolve pass reusing a pooled uniform buffer.
    #[cfg(not(feature = "hdr"))]
    pub(crate) fn encode_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &GamutResolveParams<'_>,
    ) {
        self.reset_uniform_pool();
        self.encode_inner(encoder, device, Some(queue), params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &GamutResolveParams<'_>,
    ) {
        let uniforms = GamutResolveUniforms {
            encoding: params.encoding.to_u32(),
            alpha_mode: alpha_mode_u32(params.alpha_mode),
            _pad0: 0,
            _pad1: 0,
        };
        let build_bind_group = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Gamut Resolve Bind Group"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(params.source),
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
                "Gamut Resolve Uniform Slot",
                &uniforms,
                build_bind_group,
            ),
            None => {
                let buffer = allocate::buffer_from(
                    device,
                    "Gamut Resolve Uniform Buffer",
                    wgpu::BufferUsages::UNIFORM,
                    &uniforms,
                );
                build_bind_group(&buffer)
            }
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Gamut Resolve Pass"),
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

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

fn alpha_mode_u32(mode: wgpu::CompositeAlphaMode) -> u32 {
    match mode {
        wgpu::CompositeAlphaMode::PreMultiplied => 1,
        wgpu::CompositeAlphaMode::PostMultiplied => 2,
        wgpu::CompositeAlphaMode::Opaque
        | wgpu::CompositeAlphaMode::Auto
        | wgpu::CompositeAlphaMode::Inherit => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniforms_size_and_alignment() {
        assert_eq!(std::mem::size_of::<GamutResolveUniforms>(), 16);
    }

    #[test]
    fn encoding_discriminants_match_shader() {
        assert_eq!(GamutOutputEncoding::DisplayP3Linear.to_u32(), 0);
        assert_eq!(GamutOutputEncoding::DisplayP3Encoded.to_u32(), 1);
        assert_eq!(GamutOutputEncoding::ScRgbDisplayP3.to_u32(), 2);
        assert_eq!(GamutOutputEncoding::SrgbLinear.to_u32(), 3);
    }
}
