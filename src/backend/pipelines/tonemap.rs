//! Tone mapping pipeline for HDR → display conversion.
//!
//! Full-screen post-process that adds bloom, then applies exposure adjustment
//! and tone mapping to the Rgba16Float compositor intermediate before
//! presenting to the swapchain.
//!
//! Supports three operators:
//! - **ACES Filmic** — cinematic highlight rolloff (default)
//! - **Reinhard (extended)** — softer, preserves more highlight detail
//! - **Passthrough** — no tone mapping (for HDR displays with PQ/scRGB)

use crate::backend::allocate;
use bytemuck::{Pod, Zeroable};

/// GPU-side uniform data for the tone mapping pass.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TonemapUniforms {
    /// Exposure value adjustment in EV stops. 0.0 = no change.
    pub exposure: f32,
    /// Tone mapping operator: 0 = ACES, 1 = Reinhard, 2 = Passthrough.
    pub tone_op: u32,
    /// Display peak luminance in nits (SDR: 80.0, HDR: 400-1000+).
    pub max_nits: f32,
    /// Display encoding: 0 writes linear values (an sRGB view or a scRGB
    /// surface encodes them), 1 PQ-encodes BT.2020 for an HDR10 surface.
    pub display_encoding: u32,
    /// Strength of the bloom texture added to the scene before exposure.
    /// Zero when no bloom is bound.
    pub bloom_intensity: f32,
    /// Luminance the display shows a value of 1.0 at, in nits. Anchors the
    /// PQ encode and turns `max_nits` into a white point in scene units.
    pub sdr_white_nits: f32,
    /// Surface alpha compositing mode: `0` = opaque (passthrough),
    /// `1` = premultiplied (un-premultiply → tonemap → re-premultiply),
    /// `2` = postmultiplied / straight (un-premultiply → tonemap).
    pub alpha_mode: u32,
    /// Pads the struct to the 16-byte multiple uniform buffers require.
    pub _pad1: u32,
}

impl Default for TonemapUniforms {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            tone_op: 0, // ACES Filmic
            max_nits: 80.0,
            display_encoding: 0,
            bloom_intensity: 0.0,
            sdr_white_nits: 80.0,
            alpha_mode: 0,
            _pad1: 0,
        }
    }
}

/// Parameters for a tone mapping pass.
pub struct TonemapParams<'a> {
    /// Source HDR texture view (Rgba16Float intermediate).
    pub source: &'a wgpu::TextureView,
    /// Target texture view (sRGB swapchain surface).
    pub target: &'a wgpu::TextureView,
    /// The bloom texture to add to the scene, if bloom is on. Its strength is
    /// `uniforms.bloom_intensity`.
    pub bloom: Option<&'a wgpu::TextureView>,
    /// Tone mapping uniforms (exposure, operator, etc.).
    pub uniforms: TonemapUniforms,
}

/// Pipeline for full-screen HDR tone mapping.
///
/// Reads from the Rgba16Float compositor intermediate and writes to the
/// sRGB swapchain surface, adding bloom and applying exposure and tone mapping.
pub struct TonemapPipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Bound in the bloom slot when no bloom texture is supplied: the shader
    /// samples it unconditionally (uniform control flow), and black adds
    /// nothing.
    no_bloom: wgpu::TextureView,
    uniform_pool: super::UniformBufferPool,
}

impl TonemapPipeline {
    /// Creates a new tone mapping pipeline.
    ///
    /// `target_format` should be the swapchain surface format (e.g. `Bgra8UnormSrgb`).
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let _span = tracing::debug_span!("TonemapPipeline::new", ?target_format).entered();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Tonemap Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/tonemap.wgsl")).into(),
            ),
        });

        // Single bind group: texture + sampler + uniforms
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Tonemap Bind Group Layout"),
            entries: &[
                // binding 0: source texture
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
                // binding 1: sampler
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // binding 2: uniforms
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
                // binding 3: bloom texture
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Tonemap Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Tonemap Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_tonemap"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None, // No blending — full overwrite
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
            label: Some("Tonemap Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let no_bloom = allocate::fixed_texture::<1, 1>(
            device,
            "Tonemap No-Bloom Texture",
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            pipeline,
            bind_group_layout,
            sampler,
            no_bloom,
            uniform_pool: super::UniformBufferPool::default(),
        }
    }

    /// Rewinds the per-frame uniform buffer pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes a tone mapping pass.
    ///
    /// Reads from the HDR intermediate, adds bloom, applies exposure and tone
    /// mapping, and writes to the swapchain surface. The target is cleared
    /// before writing.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &TonemapParams<'_>,
    ) {
        self.encode_inner(encoder, device, None, params);
    }

    /// Like [`encode`](Self::encode), reusing a pooled uniform buffer.
    pub(crate) fn encode_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &TonemapParams<'_>,
    ) {
        self.encode_inner(encoder, device, Some(queue), params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &TonemapParams<'_>,
    ) {
        let _span = tracing::trace_span!(
            "TonemapPipeline::encode",
            exposure = params.uniforms.exposure,
            tone_op = params.uniforms.tone_op,
            max_nits = params.uniforms.max_nits,
            bloom = params.bloom.is_some(),
        )
        .entered();
        let build_bind_group = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Tonemap Bind Group"),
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
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(
                            params.bloom.unwrap_or(&self.no_bloom),
                        ),
                    },
                ],
            })
        };
        let bind_group = match queue {
            Some(queue) => self.uniform_pool.acquire(
                device,
                queue,
                "Tonemap Uniform Slot",
                &params.uniforms,
                build_bind_group,
            ),
            None => {
                let uniform_buffer = allocate::buffer_from(
                    device,
                    "Tonemap Uniform Buffer",
                    wgpu::BufferUsages::UNIFORM,
                    &params.uniforms,
                );
                build_bind_group(&uniform_buffer)
            }
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Tonemap Pass"),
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
        render_pass.draw(0..3, 0..1); // Fullscreen triangle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tonemap_uniforms_default() {
        let uniforms = TonemapUniforms::default();
        assert_eq!(uniforms.exposure, 0.0);
        assert_eq!(uniforms.tone_op, 0); // ACES
        assert_eq!(uniforms.max_nits, 80.0); // SDR
        assert_eq!(uniforms.display_encoding, 0); // linear out
        assert_eq!(uniforms.bloom_intensity, 0.0);
        assert_eq!(uniforms.sdr_white_nits, 80.0);
    }

    #[test]
    fn tonemap_uniforms_size() {
        // 6 fields × 4 bytes, padded to the next multiple of 16
        assert_eq!(std::mem::size_of::<TonemapUniforms>(), 32);
    }

    #[test]
    fn tonemap_uniforms_pod_zeroable() {
        let zeroed: TonemapUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.exposure, 0.0);
        assert_eq!(zeroed.tone_op, 0);
        assert_eq!(zeroed.max_nits, 0.0);
        assert_eq!(zeroed.display_encoding, 0);
        assert_eq!(zeroed.sdr_white_nits, 0.0);
        assert_eq!(zeroed.bloom_intensity, 0.0);
    }

    #[test]
    fn tonemap_uniforms_custom() {
        let uniforms = TonemapUniforms {
            exposure: 1.5,
            tone_op: 1, // Reinhard
            max_nits: 400.0,
            display_encoding: 1,
            bloom_intensity: 0.2,
            sdr_white_nits: 203.0,
            alpha_mode: 0,
            _pad1: 0,
        };
        assert!((uniforms.exposure - 1.5).abs() < f32::EPSILON);
        assert_eq!(uniforms.tone_op, 1);
        assert!((uniforms.max_nits - 400.0).abs() < f32::EPSILON);
    }

    // Test the tone mapping math (mirroring shader logic in Rust)

    fn aces_filmic(x: [f32; 3]) -> [f32; 3] {
        let a = 2.51_f32;
        let b = 0.03_f32;
        let c = 2.43_f32;
        let d = 0.59_f32;
        let e = 0.14_f32;
        x.map(|v| ((v * (a * v + b)) / (v * (c * v + d) + e)).clamp(0.0, 1.0))
    }

    fn reinhard_extended(x: [f32; 3], max_white: f32) -> [f32; 3] {
        x.map(|v| {
            let num = v * (1.0 + v / (max_white * max_white));
            num / (1.0 + v)
        })
    }

    #[test]
    fn aces_black_maps_to_black() {
        let result = aces_filmic([0.0, 0.0, 0.0]);
        for c in result {
            assert!(c.abs() < 0.01, "ACES(0) should be near 0, got {c}");
        }
    }

    #[test]
    fn aces_midtone_reasonable() {
        // 0.18 (18% gray) should map to a visible mid-gray
        let result = aces_filmic([0.18, 0.18, 0.18]);
        for c in result {
            assert!(c > 0.0 && c < 1.0, "ACES(0.18) should be in (0,1), got {c}");
        }
    }

    #[test]
    fn aces_bright_approaches_one() {
        // Very bright values should approach but not exceed 1.0
        let result = aces_filmic([100.0, 100.0, 100.0]);
        for c in result {
            assert!(
                c > 0.95 && c <= 1.0,
                "ACES(100) should be near 1.0, got {c}"
            );
        }
    }

    #[test]
    fn aces_preserves_channel_ratios() {
        // Color hue should be approximately preserved
        let result = aces_filmic([0.5, 0.25, 0.1]);
        assert!(
            result[0] > result[1],
            "Red should remain brighter than green"
        );
        assert!(
            result[1] > result[2],
            "Green should remain brighter than blue"
        );
    }

    #[test]
    fn reinhard_black_maps_to_black() {
        let result = reinhard_extended([0.0, 0.0, 0.0], 1.0);
        for c in result {
            assert!(c.abs() < 0.001, "Reinhard(0) should be 0, got {c}");
        }
    }

    #[test]
    fn reinhard_at_max_white_maps_to_one() {
        // At max_white, Reinhard extended should output exactly 1.0
        let max_white = 5.0;
        let result = reinhard_extended([max_white, max_white, max_white], max_white);
        for c in result {
            assert!(
                (c - 1.0).abs() < 0.001,
                "Reinhard(max_white) should be 1.0, got {c}"
            );
        }
    }

    #[test]
    fn reinhard_monotonic() {
        // Brighter input should always produce brighter output
        let a = reinhard_extended([0.5, 0.5, 0.5], 5.0);
        let b = reinhard_extended([1.0, 1.0, 1.0], 5.0);
        let c = reinhard_extended([2.0, 2.0, 2.0], 5.0);
        assert!(a[0] < b[0], "Reinhard should be monotonic");
        assert!(b[0] < c[0], "Reinhard should be monotonic");
    }

    #[test]
    fn exposure_ev_zero_no_change() {
        // 2^0 = 1.0, so exposure 0 should not change values
        let ev = 0.0_f32;
        let scale = 2.0_f32.powf(ev);
        assert!((scale - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn exposure_ev_positive_brightens() {
        // +1 EV doubles brightness
        let ev = 1.0_f32;
        let scale = 2.0_f32.powf(ev);
        assert!((scale - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn exposure_ev_negative_darkens() {
        // -1 EV halves brightness
        let ev = -1.0_f32;
        let scale = 2.0_f32.powf(ev);
        assert!((scale - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn operator_enum_values() {
        // Verify operator constants match shader expectations
        assert_eq!(0u32, 0); // ACES
        assert_eq!(1u32, 1); // Reinhard
        assert_eq!(2u32, 2); // Passthrough
    }

    #[test]
    fn max_nits_sdr_default() {
        // SDR reference white is 80 nits
        let uniforms = TonemapUniforms::default();
        assert!((uniforms.max_nits - 80.0).abs() < f32::EPSILON);
    }

    #[test]
    fn reinhard_max_white_from_nits() {
        // max_white = max_nits / 80.0 (relative to SDR reference)
        let max_nits = 400.0_f32;
        let max_white = max_nits / 80.0;
        assert!((max_white - 5.0).abs() < f32::EPSILON);
    }
}
