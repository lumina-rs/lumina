//! Gaussian blur pipeline for backdrop blur effects.
//!
//! Implements a separable two-pass Gaussian blur:
//! 1. Horizontal pass: blur_a -> blur_b
//! 2. Vertical pass: blur_b -> blur_a
//!
//! The separation reduces complexity from O(n^2) to O(2n) texture samples.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::sdf::StencilCompare;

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
    /// Layout for the per-pass uniform bind group (group 0), built fresh each encode.
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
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

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Uniform Bind Group Layout"),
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

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Texture Bind Group Layout"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Blur Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[], // Full-screen triangle uses vertex_index
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None, // No blending, just write the blurred result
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
            label: Some("Blur Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            target_format,
        }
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
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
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
        self.encode_pass(encoder, device, params, [1.0, 0.0], "Blur Horizontal Pass");
    }

    /// Encodes a vertical blur pass (source → target).
    pub fn encode_vertical_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
    ) {
        self.encode_pass(encoder, device, params, [0.0, 1.0], "Blur Vertical Pass");
    }

    /// Shared body of the horizontal/vertical passes — they differ only in the
    /// separable `direction`. Both the uniform buffer (σ + texel size + direction)
    /// and the source-texture bind group are created per call: the uniform so
    /// concurrent passes in one encoder don't clobber each other, and the source
    /// bind group because callers pass stack-local clones of pool texture views
    /// whose reused addresses would defeat a pointer-keyed cache.
    fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
        direction: [f32; 2],
        label: &str,
    ) {
        let uniforms = BlurUniforms {
            direction,
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            gamma_space: u32::from(
                !crate::backend::BlendSpace::effective_filter_space(
                    params.filter_space,
                    crate::backend::BlendSpace::of_format(self.target_format),
                )
                .is_linear(),
            ),
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blur Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Source Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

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

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &source_bind_group, &[]);
        render_pass.draw(0..3, 0..1); // Full-screen triangle
    }

    /// Creates a stencil-enabled pipeline variant.
    ///
    /// The returned [`BlurStencilPipeline`] can be used to perform blur operations
    /// that are limited to regions marked in a stencil buffer.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `target_format` - The render target format
    /// * `compare` - Stencil comparison function (typically `Equal` to blur only marked regions)
    pub fn create_stencil_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        compare: StencilCompare,
    ) -> BlurStencilPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blur Shader (Stencil)"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/blur.wgsl")).into(),
            ),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Uniform Bind Group Layout (Stencil)"),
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

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blur Texture Bind Group Layout (Stencil)"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout (Stencil)"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Stencil state for test-only (blur only where stencil passes)
        let depth_stencil = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Stencil8,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState {
                front: wgpu::StencilFaceState {
                    compare: compare.to_wgpu(),
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::Keep,
                },
                back: wgpu::StencilFaceState {
                    compare: compare.to_wgpu(),
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::Keep,
                },
                read_mask: 0xFF,
                write_mask: 0x00, // Don't write to stencil
            },
            bias: wgpu::DepthBiasState::default(),
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Blur Pipeline (Stencil)"),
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
            depth_stencil: Some(depth_stencil),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Blur Stencil Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        BlurStencilPipeline {
            target_format,
            pipeline,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            compare,
        }
    }
}

/// A stencil-enabled variant of the Gaussian blur pipeline.
///
/// Created by [`BlurPipeline::create_stencil_variant`]. This variant only processes
/// pixels where the stencil test passes, reducing GPU work for non-rectangular
/// blur regions.
pub struct BlurStencilPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    compare: StencilCompare,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
}

impl BlurStencilPipeline {
    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns the stencil comparison function used by this pipeline.
    #[inline]
    pub fn compare(&self) -> StencilCompare {
        self.compare
    }

    /// Encodes a horizontal blur pass with stencil masking.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_horizontal_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
        stencil_view: &wgpu::TextureView,
        stencil_reference: u32,
    ) {
        let uniforms = BlurUniforms {
            direction: [1.0, 0.0],
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            gamma_space: u32::from(
                !crate::backend::BlendSpace::effective_filter_space(
                    params.filter_space,
                    crate::backend::BlendSpace::of_format(self.target_format),
                )
                .is_linear(),
            ),
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blur Stencil Horizontal Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blur Horizontal Pass (Stencil)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: stencil_view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_stencil_reference(stencil_reference);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a vertical blur pass with stencil masking.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_vertical_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlurPassParams<'_>,
        stencil_view: &wgpu::TextureView,
        stencil_reference: u32,
    ) {
        let uniforms = BlurUniforms {
            direction: [0.0, 1.0],
            texel_size: [1.0 / params.width as f32, 1.0 / params.height as f32],
            sigma: params.sigma,
            gamma_space: u32::from(
                !crate::backend::BlendSpace::effective_filter_space(
                    params.filter_space,
                    crate::backend::BlendSpace::of_format(self.target_format),
                )
                .is_linear(),
            ),
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blur Stencil Vertical Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blur Stencil Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blur Vertical Pass (Stencil)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: stencil_view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_stencil_reference(stencil_reference);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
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
