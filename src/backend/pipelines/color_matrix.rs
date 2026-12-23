//! Colour-matrix post-processing filter pipeline.
//!
//! Applies one folded [`ColorMatrix`] — a whole CSS `filter` colour chain
//! (brightness / contrast / saturate / grayscale / sepia / hue-rotate / invert /
//! custom) — to a source texture in a single fullscreen pass, writing the
//! clamped result to a target. The shader lives in `shaders/color_matrix.wgsl`.
//!
//! Two construction modes select which premultiplication discipline the pass uses,
//! sharing all params, the uniform, and [`encode`](ColorMatrixPipeline::encode):
//! - [`new`](ColorMatrixPipeline::new) — **straight** colour (`fs_main`). The
//!   whole-frame output filter grades the opaque composited scene.
//! - [`new_premultiplied`](ColorMatrixPipeline::new_premultiplied) — **premultiplied**
//!   colour (`fs_premult`), for a layer-filter chain stage whose working buffer is
//!   premultiplied (§5.8). The shader unpremultiplies, applies the matrix on straight
//!   colour, then re-premultiplies by the output alpha — exact for the alpha-identity
//!   named ops, and fringe-free across a transparent edge.
//!
//! Each [`encode`](ColorMatrixPipeline::encode) builds a fresh uniform buffer and
//! bind groups. The matrix differs per call and wgpu executes render passes
//! lazily, so a shared uniform buffer would be overwritten by a later call's
//! write before the earlier pass runs (the deferred-write hazard noted in the
//! crate docs). This mirrors `BlitPipeline::encode_copy_isolated`. Bind groups
//! are never keyed by texture-view pointer address — stack-local views alias.

use bytemuck::{Pod, Zeroable};

use crate::api::ColorMatrix;

/// GPU uniform block for the colour-matrix shader: four matrix rows, a bias,
/// and the application-space flags.
///
/// Mirrors `FilterUniforms` in `color_matrix.wgsl`. Six `vec4`s = 96 bytes, a
/// multiple of 16, so it satisfies uniform-buffer alignment with no padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ColorMatrixUniforms {
    row0: [f32; 4],
    row1: [f32; 4],
    row2: [f32; 4],
    row3: [f32; 4],
    offset: [f32; 4],
    /// x: 1 = matrix on gamma-encoded values, 0 = linear light. yzw unused.
    space_flags: [u32; 4],
}

impl ColorMatrixUniforms {
    /// Packs a [`ColorMatrix`] for upload (rows verbatim, then the bias),
    /// applied in the given color space.
    pub fn from_matrix(m: &ColorMatrix, filter_space: crate::backend::BlendSpace) -> Self {
        Self {
            row0: m.matrix[0],
            row1: m.matrix[1],
            row2: m.matrix[2],
            row3: m.matrix[3],
            offset: m.offset,
            space_flags: [u32::from(!filter_space.is_linear()), 0, 0, 0],
        }
    }
}

impl Default for ColorMatrixUniforms {
    fn default() -> Self {
        Self::from_matrix(&ColorMatrix::identity(), crate::backend::BlendSpace::Linear)
    }
}

/// Parameters for one colour-matrix apply pass.
pub struct ColorMatrixParams<'a> {
    /// Source texture to read.
    pub source: &'a wgpu::TextureView,
    /// Target texture to write. Overwritten verbatim (REPLACE, not blended).
    pub target: &'a wgpu::TextureView,
    /// The folded colour transform to apply.
    pub matrix: &'a ColorMatrix,
    /// Clear the target first, vs. loading its existing contents.
    pub clear: bool,
    /// Color space the matrix is applied in (linear light or gamma sRGB).
    pub filter_space: crate::backend::BlendSpace,
}

/// Pipeline applying a [`ColorMatrix`] to a texture in one fullscreen pass.
pub struct ColorMatrixPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Target format — decides the blend space filter requests clamp against.
    target_format: wgpu::TextureFormat,
    uniform_pool: super::UniformSlotPool,
}

impl ColorMatrixPipeline {
    /// Creates the **straight-colour** pipeline for `target_format` (the format it
    /// writes to) — the whole-frame output filter over the opaque composited scene.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        Self::with_entry_point(device, target_format, "fs_main")
    }

    /// Creates the **premultiplied-colour** variant for `target_format` — a layer-
    /// filter chain stage. The source/target hold premultiplied colour; the shader
    /// unpremultiplies, applies the matrix on straight colour, and re-premultiplies
    /// by the output alpha (§5.8). Identical params/uniform/[`encode`](Self::encode)
    /// to [`new`](Self::new); only the fragment entry point differs.
    ///
    /// `target_format` must be the layer working format (the compositor render format
    /// — `Rgba16Float` under HDR), not the surface format the whole-frame pass uses.
    pub fn new_premultiplied(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        Self::with_entry_point(device, target_format, "fs_premult")
    }

    /// Shared construction for both modes: identical layouts, sampler, and REPLACE
    /// blend; only `fragment_entry_point` (`fs_main` vs `fs_premult`) varies.
    fn with_entry_point(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        fragment_entry_point: &str,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Color Matrix Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/color_matrix.wgsl"))
                    .into(),
            ),
        });

        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Color Matrix Uniform Bind Group Layout"),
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

        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Color Matrix Texture Bind Group Layout"),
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
            label: Some("Color Matrix Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Color Matrix Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment_entry_point),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    // REPLACE: the filtered result *is* the whole image; blending
                    // it against the target would double-composite.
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

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Color Matrix Sampler"),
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

    /// Shares compiled GPU pipeline, layouts, and sampler with an isolated
    /// per-compositor uniform pool.
    pub(crate) fn share(&self) -> Self {
        Self {
            target_format: self.target_format,
            pipeline: self.pipeline.clone(),
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            sampler: self.sampler.clone(),
            uniform_pool: super::UniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes one colour-matrix apply pass (`source` → `target`).
    ///
    /// Builds an isolated uniform buffer and fresh bind groups so repeated calls
    /// within one frame never clobber each other's matrix.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &ColorMatrixParams<'_>,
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
        params: &ColorMatrixParams<'_>,
    ) {
        self.encode_inner(encoder, device, Some(queue), params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &ColorMatrixParams<'_>,
    ) {
        let uniforms = ColorMatrixUniforms::from_matrix(
            params.matrix,
            crate::backend::BlendSpace::effective_filter_space(
                params.filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            ),
        );
        let uniform_bind_group = match queue {
            Some(queue) => self.uniform_pool.acquire(
                device,
                queue,
                "Color Matrix Uniform Slot",
                &uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Color Matrix Uniform Bind Group"),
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
                "Color Matrix Uniform Bind Group",
                &uniforms,
            ),
        };

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Color Matrix Texture Bind Group"),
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

        let load = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Color Matrix Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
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
    fn uniforms_pack_matrix_rows_then_offset() {
        let m = ColorMatrix::sepia(0.5);
        let u = ColorMatrixUniforms::from_matrix(&m, crate::backend::BlendSpace::Linear);
        assert_eq!(u.row0, m.matrix[0]);
        assert_eq!(u.row1, m.matrix[1]);
        assert_eq!(u.row2, m.matrix[2]);
        assert_eq!(u.row3, m.matrix[3]);
        assert_eq!(u.offset, m.offset);
    }

    #[test]
    fn uniforms_are_a_16_byte_aligned_block() {
        // 5 × vec4 = 80 bytes, a multiple of 16 (uniform-buffer requirement).
        assert_eq!(std::mem::size_of::<ColorMatrixUniforms>(), 96);
        assert_eq!(std::mem::size_of::<ColorMatrixUniforms>() % 16, 0);
    }

    #[test]
    fn default_uniforms_are_identity() {
        let u = ColorMatrixUniforms::default();
        assert_eq!(u.row0, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(u.row1, [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(u.row2, [0.0, 0.0, 1.0, 0.0]);
        assert_eq!(u.row3, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(u.offset, [0.0; 4]);
    }
}
