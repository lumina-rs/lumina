//! Text rendering pipelines.
//!
//! Provides two pipelines for text rendering:
//! - [`TextPipeline`] - Basic text rendering from glyph atlas
//! - [`StyledTextPipeline`] - Extended with outline and shadow effects

use std::cell::{Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{QuadVertex, StyledTextInstance, TextInstance};

/// Uniform data passed to the text shader.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextUniforms {
    /// Viewport size in pixels [width, height]
    pub viewport_size: [f32; 2],
    /// Padding to align to 16 bytes
    pub _padding: [f32; 2],
}

impl Default for TextUniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            _padding: [0.0, 0.0],
        }
    }
}

/// Pipeline for rendering text from a glyph atlas.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches atlas bind groups keyed by texture view pointer address.
/// This eliminates per-frame bind group allocations during text rendering.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when the
/// atlas texture is recreated (e.g., after growing the atlas).
pub struct TextPipeline {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Cached atlas bind groups keyed by texture view pointer address.
    /// Uses RefCell for interior mutability to allow caching with &self.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl TextPipeline {
    /// Creates a new text pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Text Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/text.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        // Create atlas bind group layout (group 1)
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Text Atlas Bind Group Layout"),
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
            label: Some("Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&atlas_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Text Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[QuadVertex::LAYOUT, TextInstance::LAYOUT],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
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
            // No depth buffer - we use painter's algorithm (back-to-front rendering)
            // for correct transparency. Depth buffers block transparent content.
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create and initialize vertex buffer with unit quad data
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Vertex Buffer"),
            size: std::mem::size_of_val(&QuadVertex::UNIT_QUAD) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
            &vertex_buffer,
            0,
            bytemuck::cast_slice(&QuadVertex::UNIT_QUAD),
        );

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Uniform Buffer"),
            size: std::mem::size_of::<TextUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Text Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler for glyph atlas
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Text Atlas Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            vertex_buffer,
            uniform_buffer,
            uniform_bind_group,
            uniform_bind_group_layout,
            atlas_bind_group_layout,
            sampler,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Creates a uniform buffer and bind group for RTT rendering.
    ///
    /// RTT text rendering needs its own uniform buffer because buffer writes are
    /// immediate but render passes are deferred. If RTT and main rendering share
    /// the same uniform buffer, the main pass's viewport_size overwrites the RTT
    /// value before the GPU executes.
    pub fn create_rtt_uniform_resources(
        &self,
        device: &wgpu::Device,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("RTT Text Uniform Buffer"),
            size: std::mem::size_of::<TextUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("RTT Text Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });

        (buffer, bind_group)
    }

    /// Creates a bind group for a glyph atlas texture.
    ///
    /// Note: Prefer [`ensure_atlas_bind_group_cached`](Self::ensure_atlas_bind_group_cached)
    /// for cached access.
    pub fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Text Atlas Bind Group"),
            layout: &self.atlas_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Ensures a bind group for the atlas view is cached, creating one if needed.
    ///
    /// This avoids per-frame bind group allocations by caching based on the
    /// texture view pointer address. The atlas texture rarely changes, so
    /// cache hit rate is very high. Uses interior mutability for ergonomic API.
    ///
    /// Returns a cache key that can be passed to [`get_cached_atlas_bind_group`].
    pub fn ensure_atlas_bind_group_cached(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> usize {
        let key = atlas_view as *const _ as usize;
        let mut cache = self.cached_bind_groups.borrow_mut();
        cache.entry(key).or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Text Atlas Bind Group (Cached)"),
                layout: &self.atlas_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(atlas_view),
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

    /// Returns a borrowed reference to a cached bind group.
    ///
    /// Call [`ensure_atlas_bind_group_cached`](Self::ensure_atlas_bind_group_cached) first
    /// to ensure the bind group exists in the cache.
    pub fn get_cached_atlas_bind_group(
        &self,
        cache_key: usize,
    ) -> Option<Ref<'_, wgpu::BindGroup>> {
        Ref::filter_map(self.cached_bind_groups.borrow(), |cache| {
            cache.get(&cache_key)
        })
        .ok()
    }

    /// Clears the bind group cache.
    ///
    /// Call this when the atlas texture is recreated (e.g., after growing
    /// the atlas) to avoid holding references to stale texture views.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    ///
    /// Useful for debugging and performance monitoring.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        &self.vertex_buffer
    }

    /// Returns a reference to the uniform bind group.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    /// Updates the uniform buffer with new values.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &TextUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }
}

/// Pipeline for rendering styled text with outlines and shadows.
///
/// This pipeline uses [`StyledTextInstance`] for extended styling options
/// including text outlines, drop shadows, and affine transforms.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches atlas bind groups keyed by texture view pointer address.
/// This eliminates per-frame bind group allocations during text rendering.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when the
/// atlas texture is recreated (e.g., after growing the atlas).
pub struct StyledTextPipeline {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    /// Kept so RTT passes can mint their own viewport uniform bind group (see
    /// [`StyledTextPipeline::create_rtt_uniform_resources`]).
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Cached atlas bind groups keyed by texture view pointer address.
    /// Uses RefCell for interior mutability to allow caching with &self.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl StyledTextPipeline {
    /// Creates a new styled text pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Styled Text Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/styled_text.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Styled Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        // Create atlas bind group layout (group 1)
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Styled Text Atlas Bind Group Layout"),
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
            label: Some("Styled Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&atlas_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Styled Text Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[QuadVertex::LAYOUT, StyledTextInstance::LAYOUT],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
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
            // No depth buffer - we use painter's algorithm (back-to-front rendering)
            // for correct transparency. Depth buffers block transparent content.
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create and initialize vertex buffer with unit quad data
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Styled Text Vertex Buffer"),
            size: std::mem::size_of_val(&QuadVertex::UNIT_QUAD) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
            &vertex_buffer,
            0,
            bytemuck::cast_slice(&QuadVertex::UNIT_QUAD),
        );

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Styled Text Uniform Buffer"),
            size: std::mem::size_of::<TextUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Styled Text Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler for glyph atlas
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Styled Text Atlas Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            vertex_buffer,
            uniform_buffer,
            uniform_bind_group,
            uniform_bind_group_layout,
            atlas_bind_group_layout,
            sampler,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Creates a bind group for a glyph atlas texture.
    ///
    /// Note: Prefer [`ensure_atlas_bind_group_cached`](Self::ensure_atlas_bind_group_cached)
    /// for cached access.
    pub fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Styled Text Atlas Bind Group"),
            layout: &self.atlas_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Ensures a bind group for the atlas view is cached, creating one if needed.
    ///
    /// This avoids per-frame bind group allocations by caching based on the
    /// texture view pointer address. The atlas texture rarely changes, so
    /// cache hit rate is very high. Uses interior mutability for ergonomic API.
    ///
    /// Returns a cache key that can be passed to [`get_cached_atlas_bind_group`].
    pub fn ensure_atlas_bind_group_cached(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> usize {
        let key = atlas_view as *const _ as usize;
        let mut cache = self.cached_bind_groups.borrow_mut();
        cache.entry(key).or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Styled Text Atlas Bind Group (Cached)"),
                layout: &self.atlas_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(atlas_view),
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

    /// Returns a borrowed reference to a cached bind group.
    ///
    /// Call [`ensure_atlas_bind_group_cached`](Self::ensure_atlas_bind_group_cached) first
    /// to ensure the bind group exists in the cache.
    pub fn get_cached_atlas_bind_group(
        &self,
        cache_key: usize,
    ) -> Option<Ref<'_, wgpu::BindGroup>> {
        Ref::filter_map(self.cached_bind_groups.borrow(), |cache| {
            cache.get(&cache_key)
        })
        .ok()
    }

    /// Clears the bind group cache.
    ///
    /// Call this when the atlas texture is recreated (e.g., after growing
    /// the atlas) to avoid holding references to stale texture views.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    ///
    /// Useful for debugging and performance monitoring.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        &self.vertex_buffer
    }

    /// Returns a reference to the uniform bind group.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    /// Updates the uniform buffer with new values.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &TextUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Creates a fresh uniform buffer and bind group for rendering into an
    /// offscreen target with its own viewport size.
    ///
    /// Same rationale as the plain pipeline's
    /// [`TextPipeline::create_rtt_uniform_resources`]: buffer writes are immediate
    /// but render passes are deferred, so an RTT pass whose viewport differs from
    /// the main pass needs its own uniform — sharing one would let the last write
    /// win for both. Layer-filter text uses one of these per filtered group.
    pub fn create_rtt_uniform_resources(
        &self,
        device: &wgpu::Device,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("RTT Styled Text Uniform Buffer"),
            size: std::mem::size_of::<TextUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("RTT Styled Text Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });

        (buffer, bind_group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_uniforms_default() {
        let uniforms = TextUniforms::default();
        assert_eq!(uniforms.viewport_size, [800.0, 600.0]);
    }

    #[test]
    fn text_uniforms_size() {
        // Verify uniform struct is 16 bytes (4 x f32)
        assert_eq!(std::mem::size_of::<TextUniforms>(), 16);
    }
}
