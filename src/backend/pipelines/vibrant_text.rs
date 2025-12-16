//! Vibrant text pipeline for backdrop-aware text rendering.
//!
//! This pipeline renders text that adapts its color based on the
//! luminance of the backdrop behind it, similar to Apple's vibrancy
//! text effects.
//!
//! # Features
//!
//! - Automatic dark/light text adaptation
//! - Luminance-based color transitions
//! - Contrast boost for readability
//! - Support for primary and secondary text colors

use std::cell::RefCell;
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::TextInstance;

/// Uniform data for vibrant text rendering.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct VibrantTextUniforms {
    /// Viewport size for coordinate transformation
    pub viewport_size: [f32; 2],
    /// Padding for alignment
    pub _padding: [f32; 2],
    /// Primary text color (for dark backgrounds)
    pub primary_color: [f32; 4],
    /// Secondary text color (for light backgrounds)
    pub secondary_color: [f32; 4],
    /// Vibrancy parameters:
    /// [0]: min luminance threshold
    /// [1]: max luminance threshold
    /// [2]: contrast boost
    /// [3]: reserved
    pub vibrancy_params: [f32; 4],
}

impl Default for VibrantTextUniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            _padding: [0.0, 0.0],
            // White text for dark backgrounds
            primary_color: [1.0, 1.0, 1.0, 1.0],
            // Dark text for light backgrounds
            secondary_color: [0.1, 0.1, 0.1, 1.0],
            // Default thresholds: switch at 0.5 luminance
            vibrancy_params: [0.3, 0.7, 0.2, 0.0],
        }
    }
}

impl VibrantTextUniforms {
    /// Creates uniforms with custom primary and secondary colors.
    pub fn with_colors(primary: [f32; 4], secondary: [f32; 4]) -> Self {
        Self {
            primary_color: primary,
            secondary_color: secondary,
            ..Default::default()
        }
    }

    /// Sets the luminance thresholds for text color switching.
    ///
    /// - `min`: Below this luminance, use primary color (default: 0.3)
    /// - `max`: Above this luminance, use secondary color (default: 0.7)
    pub fn with_thresholds(mut self, min: f32, max: f32) -> Self {
        self.vibrancy_params[0] = min;
        self.vibrancy_params[1] = max;
        self
    }

    /// Sets the contrast boost factor (0.0-1.0).
    pub fn with_contrast_boost(mut self, boost: f32) -> Self {
        self.vibrancy_params[2] = boost;
        self
    }
}

/// Pipeline for vibrant text rendering.
///
/// This pipeline requires three bind groups:
/// - Group 0: Uniforms
/// - Group 1: Text atlas texture
/// - Group 2: Backdrop texture
pub struct VibrantTextPipeline {
    pipeline: wgpu::RenderPipeline,
    simple_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    // Stored to keep the layout alive; not read after construction
    #[allow(dead_code)]
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    uniform_bind_group: wgpu::BindGroup,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    backdrop_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    // Stored to keep the buffer alive; not read after construction
    #[allow(dead_code)]
    vertex_buffer: wgpu::Buffer,
    // Stored for consistency; not read after construction
    #[allow(dead_code)]
    instance_buffer_layout: wgpu::VertexBufferLayout<'static>,
    /// Cached bind groups for text atlas textures
    cached_atlas_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
    /// Cached bind groups for backdrop textures
    cached_backdrop_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl VibrantTextPipeline {
    /// Creates a new vibrant text pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Vibrant Text Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/vibrant_text.wgsl").into()),
        });

        // Uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Vibrant Text Uniform Bind Group Layout"),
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

        // Text atlas bind group layout (group 1)
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Vibrant Text Atlas Bind Group Layout"),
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

        // Backdrop texture bind group layout (group 2)
        let backdrop_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Vibrant Text Backdrop Bind Group Layout"),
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
            label: Some("Vibrant Text Pipeline Layout"),
            bind_group_layouts: &[
                &uniform_bind_group_layout,
                &atlas_bind_group_layout,
                &backdrop_bind_group_layout,
            ],
            push_constant_ranges: &[],
        });

        // Instance buffer layout for TextInstance
        let instance_buffer_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<TextInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                // pos
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                // size
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 8,
                    shader_location: 1,
                },
                // uv_pos
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 16,
                    shader_location: 2,
                },
                // uv_size
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 24,
                    shader_location: 3,
                },
                // color
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 32,
                    shader_location: 4,
                },
                // transform
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 48,
                    shader_location: 5,
                },
            ],
        };

        // Main vibrant text pipeline
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Vibrant Text Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: std::slice::from_ref(&instance_buffer_layout),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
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
            multiview: None,
            cache: None,
        });

        // Simple pipeline (without backdrop sampling, uses only groups 0 and 1)
        let simple_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Simple Text Pipeline Layout"),
                bind_group_layouts: &[&uniform_bind_group_layout, &atlas_bind_group_layout],
                push_constant_ranges: &[],
            });

        let simple_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Simple Text Pipeline (Vibrant Fallback)"),
            layout: Some(&simple_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: std::slice::from_ref(&instance_buffer_layout),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_simple"),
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
            multiview: None,
            cache: None,
        });

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Vibrant Text Uniform Buffer"),
            size: std::mem::size_of::<VibrantTextUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Vibrant Text Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Vibrant Text Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        // Empty vertex buffer (we use instancing)
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Vibrant Text Vertex Buffer (Empty)"),
            size: 0,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            simple_pipeline,
            uniform_buffer,
            uniform_bind_group_layout,
            uniform_bind_group,
            atlas_bind_group_layout,
            backdrop_bind_group_layout,
            sampler,
            vertex_buffer,
            instance_buffer_layout,
            cached_atlas_bind_groups: RefCell::new(HashMap::new()),
            cached_backdrop_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Updates the uniform buffer.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &VibrantTextUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Creates or retrieves a cached bind group for a text atlas texture.
    pub fn get_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> usize {
        let key = texture_view as *const _ as usize;
        let mut cache = self.cached_atlas_bind_groups.borrow_mut();
        cache.entry(key).or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Vibrant Text Atlas Bind Group (Cached)"),
                layout: &self.atlas_bind_group_layout,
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
        key
    }

    /// Creates or retrieves a cached bind group for a backdrop texture.
    pub fn get_backdrop_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> usize {
        let key = texture_view as *const _ as usize;
        let mut cache = self.cached_backdrop_bind_groups.borrow_mut();
        cache.entry(key).or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Vibrant Text Backdrop Bind Group (Cached)"),
                layout: &self.backdrop_bind_group_layout,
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
        key
    }

    /// Clears all cached bind groups.
    pub fn clear_bind_group_cache(&self) {
        self.cached_atlas_bind_groups.borrow_mut().clear();
        self.cached_backdrop_bind_groups.borrow_mut().clear();
    }

    /// Returns a reference to the main vibrant text pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the simple fallback pipeline.
    #[inline]
    pub fn simple_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.simple_pipeline
    }

    /// Returns a reference to the uniform bind group.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    /// Returns a reference to the atlas bind group layout.
    #[inline]
    pub fn atlas_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.atlas_bind_group_layout
    }

    /// Returns a reference to the backdrop bind group layout.
    #[inline]
    pub fn backdrop_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.backdrop_bind_group_layout
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibrant_text_uniforms_default() {
        let uniforms = VibrantTextUniforms::default();
        assert_eq!(uniforms.primary_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(uniforms.secondary_color, [0.1, 0.1, 0.1, 1.0]);
    }

    #[test]
    fn vibrant_text_uniforms_size() {
        // Verify struct alignment (64 bytes: 2+2+4+4+4 f32 = 16 f32 = 64 bytes)
        assert_eq!(std::mem::size_of::<VibrantTextUniforms>(), 64);
    }

    #[test]
    fn vibrant_text_uniforms_with_colors() {
        let uniforms =
            VibrantTextUniforms::with_colors([0.5, 0.5, 0.5, 1.0], [0.2, 0.2, 0.2, 1.0]);
        assert_eq!(uniforms.primary_color, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(uniforms.secondary_color, [0.2, 0.2, 0.2, 1.0]);
    }

    #[test]
    fn vibrant_text_uniforms_builder() {
        let uniforms = VibrantTextUniforms::default()
            .with_thresholds(0.2, 0.8)
            .with_contrast_boost(0.5);
        assert!((uniforms.vibrancy_params[0] - 0.2).abs() < 0.001);
        assert!((uniforms.vibrancy_params[1] - 0.8).abs() < 0.001);
        assert!((uniforms.vibrancy_params[2] - 0.5).abs() < 0.001);
    }
}
