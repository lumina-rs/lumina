//! Texture-mask evaluation and premultiplied application pipeline.
//!
//! Uses [`texture_mask.wgsl`](../shaders/texture_mask.wgsl) to:
//! 1. Optionally evaluate a mask texture (`fit`, `offset`, `mode`, out-of-bounds
//!    zeroing) into a scratch target before running [`BlurPipeline`](super::BlurPipeline)
//!    when `blur_radius > 0`.
//! 2. Modulate all four channels of a premultiplied layer RTT by the evaluated
//!    (or blurred) mask, honoring `invert`.

use bytemuck::{Pod, Zeroable};

/// Uniform data uploaded per texture-mask pass (48 bytes, 16-byte aligned).
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextureMaskUniforms {
    /// Element layout box in layer-RTT physical pixels: `[x, y, width, height]`.
    pub element_rect: [f32; 4],
    /// Mask texture natural size in physical pixels (`mask_tex_dims * scale`).
    pub mask_size: [f32; 2],
    /// Mask offset in physical pixels (`offset * scale`).
    pub offset: [f32; 2],
    /// `0 = Fill, 1 = Cover, 2 = Contain, 3 = None`.
    pub fit: u32,
    /// `0 = Alpha, 1 = Straight Luminance, 2 = Premultiplied Luminance`.
    pub mode: u32,
    /// `0 = normal, 1 = inverted`.
    pub invert: u32,
    /// `0 = sample raw mask texture`, `1 = sample pre-evaluated blurred mask (.a)`.
    pub pre_evaluated: u32,
}

const _: () = assert!(std::mem::size_of::<TextureMaskUniforms>() == 48);

/// Parameters for evaluating a mask texture into a scratch RTT (for blurring).
pub struct EvalMaskParams<'a> {
    /// User mask texture view.
    pub mask: &'a wgpu::TextureView,
    /// Scratch target receiving `vec4(m, m, m, m)`.
    pub target: &'a wgpu::TextureView,
    /// Uniform parameters (`pre_evaluated` should be `0`, `invert` should be `0`).
    pub uniforms: TextureMaskUniforms,
}

/// Parameters for applying a mask (raw or pre-blurred) to a premultiplied layer RTT.
pub struct ApplyMaskParams<'a> {
    /// Premultiplied content layer RTT view.
    pub source: &'a wgpu::TextureView,
    /// Raw user mask texture view (when `pre_evaluated == 0`) or pre-blurred
    /// scratch target view (when `pre_evaluated == 1`).
    pub mask: &'a wgpu::TextureView,
    /// Output premultiplied layer RTT view.
    pub target: &'a wgpu::TextureView,
    /// Uniform parameters.
    pub uniforms: TextureMaskUniforms,
}

/// GPU pipeline for evaluating and applying texture-based alpha/luminance masks.
pub struct TextureMaskPipeline {
    eval_pipeline: wgpu::RenderPipeline,
    apply_pipeline: wgpu::RenderPipeline,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_pool: super::UniformSlotPool,
}

impl TextureMaskPipeline {
    /// Creates a new texture-mask pipeline targeting `target_format`.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Texture Mask Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/texture_mask.wgsl"))
                    .into(),
            ),
        });

        let uniform_layout = super::uniform_layout(
            device,
            "Texture Mask Uniform Layout",
            wgpu::ShaderStages::FRAGMENT,
            None,
        );
        let texture_layout = super::sampled_texture_layout(
            device,
            "Texture Mask Texture Layout",
            wgpu::ShaderStages::FRAGMENT,
        );

        let eval_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Texture Mask Eval Pipeline Layout"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let eval_pipeline = super::fullscreen_pipeline(
            device,
            "Texture Mask Eval Pipeline",
            &eval_layout,
            &shader,
            "fs_eval_mask",
            target_format,
            Some(wgpu::BlendState::REPLACE),
            None,
        );

        let apply_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Texture Mask Apply Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_layout),
                Some(&texture_layout),
                Some(&texture_layout),
            ],
            immediate_size: 0,
        });
        let apply_pipeline = super::fullscreen_pipeline(
            device,
            "Texture Mask Apply Pipeline",
            &apply_layout,
            &shader,
            "fs_apply_mask",
            target_format,
            Some(wgpu::BlendState::REPLACE),
            None,
        );

        let sampler = super::linear_clamp_sampler(device, "Texture Mask Sampler");

        Self {
            eval_pipeline,
            apply_pipeline,
            uniform_layout,
            texture_layout,
            sampler,
            uniform_pool: super::UniformSlotPool::default(),
        }
    }

    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Evaluates the raw mask texture into a scratch RTT so [`BlurPipeline`](super::BlurPipeline)
    /// can blur it in linear alpha space.
    pub fn encode_eval_mask_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &EvalMaskParams<'_>,
    ) {
        let uniform_bg = self.uniform_pool.acquire(
            device,
            queue,
            "Texture Mask Eval Uniform Slot",
            &params.uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Texture Mask Eval Uniform BG"),
                    layout: &self.uniform_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            },
        );
        let mask_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture Mask Eval Mask BG"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.mask),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Texture Mask Eval Pass"),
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
        pass.set_pipeline(&self.eval_pipeline);
        pass.set_bind_group(0, &uniform_bg, &[]);
        pass.set_bind_group(1, &mask_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Modulates all four premultiplied channels of `params.source` by the mask
    /// texture, writing the masked result into `params.target`.
    pub fn encode_apply_mask_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &ApplyMaskParams<'_>,
    ) {
        let uniform_bg = self.uniform_pool.acquire(
            device,
            queue,
            "Texture Mask Apply Uniform Slot",
            &params.uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Texture Mask Apply Uniform BG"),
                    layout: &self.uniform_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            },
        );
        let mask_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture Mask Apply Mask BG"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.mask),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let source_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture Mask Apply Source BG"),
            layout: &self.texture_layout,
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

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Texture Mask Apply Pass"),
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
        pass.set_pipeline(&self.apply_pipeline);
        pass.set_bind_group(0, &uniform_bg, &[]);
        pass.set_bind_group(1, &mask_bg, &[]);
        pass.set_bind_group(2, &source_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}
