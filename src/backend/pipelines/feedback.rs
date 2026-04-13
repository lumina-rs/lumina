//! Feedback pipeline for render-to-texture effects.
//!
//! This pipeline enables feedback effects:
//! - Infinite tunnel/zoom effects
//! - Motion blur and trails
//! - Kaleidoscope rotations
//! - Warp distortions (radial, swirl, wave)

use std::cell::{Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use crate::compositor::{FeedbackConfig, WarpMode};

/// Warp mode constants matching the WGSL shader.
mod warp_mode_const {
    pub const NONE: u32 = 0;
    pub const RADIAL: u32 = 1;
    pub const SWIRL: u32 = 2;
    pub const WAVE: u32 = 3;
}

/// Uniform data for feedback operations.
///
/// This struct is laid out to match the WGSL shader exactly.
/// All fields use scalar types to avoid alignment issues.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct FeedbackUniforms {
    /// Alpha decay per frame (0.0 = no persistence, 1.0 = infinite)
    pub decay: f32,
    /// Zoom factor (1.0 = no zoom, >1.0 = zoom in)
    pub zoom: f32,
    /// Rotation in radians
    pub rotation: f32,
    /// Warp mode (0 = none, 1 = radial, 2 = swirl, 3 = wave)
    pub warp_mode: u32,

    /// Translation X
    pub translation_x: f32,
    /// Translation Y
    pub translation_y: f32,
    /// Warp param 1 (strength for radial/swirl, amplitude for wave)
    pub warp_param1: f32,
    /// Warp param 2 (frequency for wave, center.x for swirl)
    pub warp_param2: f32,

    /// Warp param 3 (phase for wave, center.y for swirl)
    pub warp_param3: f32,
    /// Whether to use additive blending (0 = normal, 1 = additive)
    pub additive: u32,
    /// Padding for 16-byte alignment
    pub _padding: [f32; 2],
}

impl Default for FeedbackUniforms {
    fn default() -> Self {
        Self {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.0,
            warp_mode: warp_mode_const::NONE,
            translation_x: 0.0,
            translation_y: 0.0,
            warp_param1: 0.0,
            warp_param2: 0.0,
            warp_param3: 0.0,
            additive: 0,
            _padding: [0.0; 2],
        }
    }
}

impl From<&FeedbackConfig> for FeedbackUniforms {
    fn from(config: &FeedbackConfig) -> Self {
        let (warp_mode, warp_param1, warp_param2, warp_param3) = match config.warp {
            WarpMode::None => (warp_mode_const::NONE, 0.0, 0.0, 0.0),
            WarpMode::Radial { strength } => (warp_mode_const::RADIAL, strength, 0.0, 0.0),
            WarpMode::Swirl { strength, center } => {
                (warp_mode_const::SWIRL, strength, center[0], center[1])
            }
            WarpMode::Wave {
                amplitude,
                frequency,
                phase,
            } => (warp_mode_const::WAVE, amplitude, frequency, phase),
        };

        Self {
            decay: config.decay,
            zoom: config.zoom,
            rotation: config.rotation,
            warp_mode,
            translation_x: config.translation[0],
            translation_y: config.translation[1],
            warp_param1,
            warp_param2,
            warp_param3,
            additive: if config.additive_blend { 1 } else { 0 },
            _padding: [0.0; 2],
        }
    }
}

/// Parameters for a feedback pass.
pub struct FeedbackPassParams<'a> {
    /// Source texture view (previous frame's feedback buffer).
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write transformed feedback to.
    pub target: &'a wgpu::TextureView,
    /// Feedback configuration.
    pub config: &'a FeedbackConfig,
}

/// Pipeline for feedback effects.
///
/// # Architecture
///
/// The feedback pipeline maintains two render targets that ping-pong each frame:
/// - Frame N: Read from buffer A, write to buffer B, then blit B to scene
/// - Frame N+1: Read from buffer B, write to buffer A, then blit A to scene
///
/// This is managed by the compositor, which owns the feedback textures.
pub struct FeedbackPipeline {
    /// Normal alpha blend pipeline
    pipeline: wgpu::RenderPipeline,
    /// Additive blend pipeline
    additive_pipeline: wgpu::RenderPipeline,
    /// Uniform buffer
    uniform_buffer: wgpu::Buffer,
    /// Uniform bind group
    uniform_bind_group: wgpu::BindGroup,
    /// Texture bind group layout (for creating source texture bind groups)
    texture_bind_group_layout: wgpu::BindGroupLayout,
    /// Linear sampler for smooth interpolation
    sampler: wgpu::Sampler,
    /// Cached bind groups keyed by texture view pointer address.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl FeedbackPipeline {
    /// Creates a new feedback pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Feedback Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/feedback.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Feedback Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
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
                label: Some("Feedback Texture Bind Group Layout"),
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
            label: Some("Feedback Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Normal alpha blend pipeline
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Feedback Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_feedback"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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

        // Additive blend pipeline (for accumulating bright areas)
        let additive_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Feedback Additive Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_feedback_additive"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Max,
                        },
                    }),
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

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Feedback Uniform Buffer"),
            size: std::mem::size_of::<FeedbackUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Feedback Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler with linear filtering for smooth transforms
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Feedback Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            additive_pipeline,
            uniform_buffer,
            uniform_bind_group,
            texture_bind_group_layout,
            sampler,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Updates the uniform buffer with the given configuration.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, config: &FeedbackConfig) {
        let uniforms = FeedbackUniforms::from(config);
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    }

    /// Gets or creates a cached bind group for the texture view.
    fn get_or_create_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> Option<Ref<'_, wgpu::BindGroup>> {
        let key = texture_view as *const _ as usize;

        // Ensure the bind group exists (mutable borrow scope)
        {
            let mut cache = self.cached_bind_groups.borrow_mut();
            cache.entry(key).or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Feedback Texture Bind Group (Cached)"),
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
            });
        }

        Ref::filter_map(self.cached_bind_groups.borrow(), |cache| cache.get(&key)).ok()
    }

    /// Clears the bind group cache.
    ///
    /// Call this when feedback textures are resized or recreated.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Encodes a feedback pass.
    ///
    /// This reads from `source` (previous frame's feedback), applies transforms
    /// and warp effects, and writes to `target`.
    pub fn encode_feedback(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &FeedbackPassParams<'_>,
    ) {
        // Update uniforms
        self.update_uniforms(queue, params.config);

        // Get or create cached bind group
        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        // Select pipeline based on blend mode
        let pipeline = if params.config.additive_blend {
            &self.additive_pipeline
        } else {
            &self.pipeline
        };

        // Create render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Feedback Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Don't clear - we want to blend with existing content
                    load: wgpu::LoadOp::Load,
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
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a feedback pass that clears the target first.
    ///
    /// Use this for the first frame or when resetting the feedback buffer.
    pub fn encode_feedback_clear(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &FeedbackPassParams<'_>,
        clear_color: wgpu::Color,
    ) {
        // Update uniforms
        self.update_uniforms(queue, params.config);

        // Get or create cached bind group
        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        // Select pipeline based on blend mode
        let pipeline = if params.config.additive_blend {
            &self.additive_pipeline
        } else {
            &self.pipeline
        };

        // Create render pass with clear
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Feedback Pass (Clear)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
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
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_uniforms_default() {
        let uniforms = FeedbackUniforms::default();
        assert!((uniforms.decay - 0.95).abs() < 0.001);
        assert!((uniforms.zoom - 1.0).abs() < 0.001);
        assert!((uniforms.rotation - 0.0).abs() < 0.001);
        assert_eq!(uniforms.warp_mode, warp_mode_const::NONE);
    }

    #[test]
    fn feedback_uniforms_size() {
        // Verify uniform struct is 48 bytes (12 x f32)
        // decay(1) + zoom(1) + rotation(1) + warp_mode(1) +
        // translation_x(1) + translation_y(1) + warp_param1(1) + warp_param2(1) +
        // warp_param3(1) + additive(1) + padding(2) = 12 f32 = 48 bytes
        assert_eq!(std::mem::size_of::<FeedbackUniforms>(), 48);
    }

    #[test]
    fn feedback_uniforms_from_config_default() {
        let config = FeedbackConfig::default();
        let uniforms = FeedbackUniforms::from(&config);
        assert!((uniforms.decay - 0.95).abs() < 0.001);
        assert!((uniforms.zoom - 1.0).abs() < 0.001);
    }

    #[test]
    fn feedback_uniforms_from_config_tunnel() {
        let config = FeedbackConfig::tunnel();
        let uniforms = FeedbackUniforms::from(&config);
        assert!(uniforms.zoom > 1.0);
        assert!(uniforms.rotation > 0.0);
        assert_eq!(uniforms.warp_mode, warp_mode_const::RADIAL);
    }

    #[test]
    fn feedback_uniforms_from_config_psychedelic() {
        let config = FeedbackConfig::psychedelic();
        let uniforms = FeedbackUniforms::from(&config);
        assert_eq!(uniforms.warp_mode, warp_mode_const::SWIRL);
        assert!(uniforms.warp_param1 > 0.0); // strength
        assert!((uniforms.warp_param2 - 0.5).abs() < 0.001); // center.x
        assert!((uniforms.warp_param3 - 0.5).abs() < 0.001); // center.y
    }

    #[test]
    fn feedback_uniforms_from_config_ripple() {
        let config = FeedbackConfig::ripple(1.5);
        let uniforms = FeedbackUniforms::from(&config);
        assert_eq!(uniforms.warp_mode, warp_mode_const::WAVE);
        assert!(uniforms.warp_param1 > 0.0); // amplitude
        assert!(uniforms.warp_param2 > 0.0); // frequency
        assert!((uniforms.warp_param3 - 1.5).abs() < 0.001); // phase
    }

    #[test]
    fn feedback_uniforms_additive_mode() {
        let config = FeedbackConfig {
            additive_blend: true,
            ..Default::default()
        };
        let uniforms = FeedbackUniforms::from(&config);
        assert_eq!(uniforms.additive, 1);
    }

    #[test]
    fn feedback_config_is_active() {
        let active = FeedbackConfig::default();
        assert!(active.is_active());

        let inactive = FeedbackConfig {
            decay: 0.0,
            ..Default::default()
        };
        assert!(!inactive.is_active());
    }

    #[test]
    fn feedback_config_has_transform() {
        let no_transform = FeedbackConfig::default();
        assert!(!no_transform.has_transform());

        let with_zoom = FeedbackConfig {
            zoom: 1.02,
            ..Default::default()
        };
        assert!(with_zoom.has_transform());

        let with_rotation = FeedbackConfig {
            rotation: 0.01,
            ..Default::default()
        };
        assert!(with_rotation.has_transform());
    }

    #[test]
    fn feedback_config_has_warp() {
        let no_warp = FeedbackConfig::default();
        assert!(!no_warp.has_warp());

        let with_warp = FeedbackConfig {
            warp: WarpMode::Radial { strength: 0.01 },
            ..Default::default()
        };
        assert!(with_warp.has_warp());
    }
}
