//! Text rendering pipelines.
//!
//! Provides two pipelines for text rendering:
//! - [`TextPipeline`] - Basic text rendering from glyph atlas
//! - [`StyledTextPipeline`] - Extended with outline and shadow effects

use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{QuadVertex, StyledTextInstance, TextInstance};

/// Uniform data passed to the text shader.
///
/// Written per render pass into a dynamic-offset slot (see
/// [`TextPipeline::write_uniforms`]): buffer writes are immediate while render
/// passes are deferred, so two passes with different values — the main pass
/// and any RTT pass — must each own a slot or the last write wins for both.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextUniforms {
    /// Viewport size in pixels [width, height]
    pub viewport_size: [f32; 2],
    /// Content-space origin of the render target in pixels [x, y].
    ///
    /// Subtracted from glyph positions before NDC conversion, so a pass can
    /// render content-space instance data into a texture whose origin isn't
    /// the window's (0,0) — the scroll content-layer RTTs. `[0, 0]` for the
    /// main pass and all window-space targets.
    pub viewport_offset: [f32; 2],
    /// 1 = raw (non-sRGB) target: the shader gamma-encodes output rgb;
    /// 0 = sRGB view (default). Derived from `BlendSpace::of_format`.
    pub blend_space: u32,
    /// Padding to a 16-byte multiple for WebGPU uniform alignment.
    pub _pad: [u32; 3],
}

impl TextUniforms {
    /// Uniforms for a text pass with the given viewport, in the default
    /// (linear) blend space. Chain [`with_blend_space`](Self::with_blend_space)
    /// to tag the render format's implied space.
    pub fn new(viewport_size: [f32; 2], viewport_offset: [f32; 2]) -> Self {
        Self {
            viewport_size,
            viewport_offset,
            blend_space: 0,
            _pad: [0; 3],
        }
    }

    /// Tags the frame with the blend space the render format implies, so the
    /// shader gamma-encodes output on raw (non-sRGB) targets.
    ///
    /// The single place the `BlendSpace` → `blend_space` flag encoding lives —
    /// every text pass derives it here rather than open-coding
    /// `!space.is_linear()`, so a gamma-compositing fix can't reach one pass
    /// and miss another. Mirrors
    /// [`SdfTextUniforms::with_blend_space`](crate::backend::pipelines::SdfTextUniforms::with_blend_space).
    #[must_use]
    pub fn with_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.blend_space = u32::from(!space.is_linear());
        self
    }
}

impl Default for TextUniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            viewport_offset: [0.0, 0.0],
            blend_space: 0,
            _pad: [0; 3],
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
    /// Layout of the uniform bind group, kept to build
    /// [isolated](Self::isolated_uniform_bind_group) ones.
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    /// Alignment of one uniform slot (device minimum, ≥ struct size).
    uniform_alignment: u32,
    /// Next slot for [`write_uniforms`](Self::write_uniforms); wraps modulo
    /// [`MAX_UNIFORM_SLOTS`](Self::MAX_UNIFORM_SLOTS).
    uniform_slot: Cell<u32>,
    /// Slots written since [`begin_frame_uniforms`](Self::begin_frame_uniforms)
    /// — the overflow detector.
    uniform_writes: Cell<u32>,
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
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/text.wgsl")).into(),
            ),
        });

        // Create uniform bind group layout (group 0) — dynamic offset so each
        // pass (main, RTT) selects its own slot in one shared buffer.
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    // Fragment stage reads viewport_offset for the clip test
                    // (content-space mapping inside offset RTTs).
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<TextUniforms>() as u64,
                        ),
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
                buffers: &[Some(QuadVertex::LAYOUT), Some(TextInstance::LAYOUT)],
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

        // Create the slotted uniform buffer: one aligned slot per pass.
        let uniform_alignment =
            super::uniform_slot_stride(device, std::mem::size_of::<TextUniforms>());
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Uniform Buffer"),
            size: (Self::MAX_UNIFORM_SLOTS * uniform_alignment) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group (dynamic offset selects the slot)
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Text Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<TextUniforms>() as u64),
                }),
            }],
        });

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
            uniform_alignment,
            uniform_slot: Cell::new(0),
            uniform_writes: Cell::new(0),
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

    /// Returns the uniform bind group (group 0).
    ///
    /// Use with a dynamic offset from [`Self::write_uniforms`]:
    /// `render_pass.set_bind_group(0, pipeline.uniform_bind_group(), &[offset])`.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    /// A uniform bind group of its own holding `uniforms`, bound at dynamic
    /// offset `0` in place of [`uniform_bind_group`](Self::uniform_bind_group).
    ///
    /// For a pass whose number per frame has no bound — one per filter
    /// layer — which must not take one of the shared buffer's slots: there
    /// is a fixed number a frame, and a slot written twice changes what the
    /// pass that bound it first reads.
    pub fn isolated_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        super::isolated_uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "Isolated TextUniforms",
            bytemuck::bytes_of(uniforms),
        )
    }

    /// Maximum uniform slots per submission.
    ///
    /// Each render pass that draws with this pipeline consumes one slot —
    /// main pass, overlays, and one per scroll/filter/alpha-mask RTT — so the
    /// budget is sized well above any realistic pass count per frame.
    const MAX_UNIFORM_SLOTS: u32 = 64;

    /// Writes uniforms to the next buffer slot and returns the dynamic
    /// offset to pass to `set_bind_group(0, ..., &[offset])`.
    ///
    /// Buffer writes are immediate while render passes are deferred, so every
    /// pass must own a slot: sharing one write would let the last pass's
    /// values win for all of them. The slot counter wraps after
    /// [`Self::MAX_UNIFORM_SLOTS`].
    /// Resets the per-frame overflow counter. Called from
    /// `CompositorResources::begin_frame`.
    ///
    /// Deliberately does NOT reset the slot cursor — passes recorded before
    /// the terminal render call (transformed trees' RTT passes) share the
    /// submission with passes recorded after it, so the cursor must keep
    /// wrapping continuously to keep in-flight writes on distinct slots.
    #[cfg(feature = "text")]
    pub(crate) fn begin_frame_uniforms(&self) {
        self.uniform_writes.set(0);
    }

    /// Writes the uniforms into the next dynamic-offset slot of the uniform
    /// buffer and returns the byte offset render passes bind it at.
    pub fn write_uniforms(&self, queue: &wgpu::Queue, uniforms: &TextUniforms) -> u32 {
        let writes = self.uniform_writes.get() + 1;
        self.uniform_writes.set(writes);
        debug_assert!(
            writes <= Self::MAX_UNIFORM_SLOTS,
            "text pipeline uniform slots exhausted: {writes} writes in one frame (budget {}) — \
             the wrap would clobber an earlier pass's viewport; raise MAX_UNIFORM_SLOTS",
            Self::MAX_UNIFORM_SLOTS,
        );
        let slot = self.uniform_slot.get();
        let offset = slot * self.uniform_alignment;
        queue.write_buffer(
            &self.uniform_buffer,
            offset as u64,
            bytemuck::bytes_of(uniforms),
        );
        self.uniform_slot.set((slot + 1) % Self::MAX_UNIFORM_SLOTS);
        offset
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
    /// Layout of the uniform bind group, kept to build
    /// [isolated](Self::isolated_uniform_bind_group) ones.
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    /// Alignment of one uniform slot (device minimum, ≥ struct size).
    uniform_alignment: u32,
    /// Next slot for [`write_uniforms`](Self::write_uniforms); wraps modulo
    /// [`MAX_UNIFORM_SLOTS`](Self::MAX_UNIFORM_SLOTS).
    uniform_slot: Cell<u32>,
    /// Slots written since [`begin_frame_uniforms`](Self::begin_frame_uniforms)
    /// — the overflow detector.
    uniform_writes: Cell<u32>,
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
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/styled_text.wgsl"))
                    .into(),
            ),
        });

        // Create uniform bind group layout (group 0) — dynamic offset so each
        // pass (main, RTT) selects its own slot in one shared buffer.
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Styled Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    // Fragment stage reads viewport_offset for the clip test
                    // (content-space mapping inside offset RTTs).
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<TextUniforms>() as u64,
                        ),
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
                buffers: &[Some(QuadVertex::LAYOUT), Some(StyledTextInstance::LAYOUT)],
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

        // Create the slotted uniform buffer: one aligned slot per pass.
        let uniform_alignment =
            super::uniform_slot_stride(device, std::mem::size_of::<TextUniforms>());
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Styled Text Uniform Buffer"),
            size: (Self::MAX_UNIFORM_SLOTS * uniform_alignment) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group (dynamic offset selects the slot)
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Styled Text Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<TextUniforms>() as u64),
                }),
            }],
        });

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
            uniform_alignment,
            uniform_slot: Cell::new(0),
            uniform_writes: Cell::new(0),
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

    /// Returns the uniform bind group (group 0).
    ///
    /// Use with a dynamic offset from [`Self::write_uniforms`]:
    /// `render_pass.set_bind_group(0, pipeline.uniform_bind_group(), &[offset])`.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    /// A uniform bind group of its own holding `uniforms`, bound at dynamic
    /// offset `0` in place of [`uniform_bind_group`](Self::uniform_bind_group).
    ///
    /// For a pass whose number per frame has no bound — one per filter
    /// layer — which must not take one of the shared buffer's slots: there
    /// is a fixed number a frame, and a slot written twice changes what the
    /// pass that bound it first reads.
    pub fn isolated_uniform_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &TextUniforms,
    ) -> wgpu::BindGroup {
        super::isolated_uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "Isolated TextUniforms",
            bytemuck::bytes_of(uniforms),
        )
    }

    /// Maximum uniform slots per submission.
    ///
    /// Each render pass that draws with this pipeline consumes one slot —
    /// main pass, overlays, and one per scroll/filter/alpha-mask RTT — so the
    /// budget is sized well above any realistic pass count per frame.
    const MAX_UNIFORM_SLOTS: u32 = 64;

    /// Writes uniforms to the next buffer slot and returns the dynamic
    /// offset to pass to `set_bind_group(0, ..., &[offset])`.
    ///
    /// Buffer writes are immediate while render passes are deferred, so every
    /// pass must own a slot: sharing one write would let the last pass's
    /// values win for all of them. The slot counter wraps after
    /// [`Self::MAX_UNIFORM_SLOTS`].
    /// Resets the per-frame overflow counter. Called from
    /// `CompositorResources::begin_frame`.
    ///
    /// Deliberately does NOT reset the slot cursor — passes recorded before
    /// the terminal render call (transformed trees' RTT passes) share the
    /// submission with passes recorded after it, so the cursor must keep
    /// wrapping continuously to keep in-flight writes on distinct slots.
    #[cfg(feature = "text")]
    pub(crate) fn begin_frame_uniforms(&self) {
        self.uniform_writes.set(0);
    }

    /// Writes the uniforms into the next dynamic-offset slot of the uniform
    /// buffer and returns the byte offset render passes bind it at.
    pub fn write_uniforms(&self, queue: &wgpu::Queue, uniforms: &TextUniforms) -> u32 {
        let writes = self.uniform_writes.get() + 1;
        self.uniform_writes.set(writes);
        debug_assert!(
            writes <= Self::MAX_UNIFORM_SLOTS,
            "text pipeline uniform slots exhausted: {writes} writes in one frame (budget {}) — \
             the wrap would clobber an earlier pass's viewport; raise MAX_UNIFORM_SLOTS",
            Self::MAX_UNIFORM_SLOTS,
        );
        let slot = self.uniform_slot.get();
        let offset = slot * self.uniform_alignment;
        queue.write_buffer(
            &self.uniform_buffer,
            offset as u64,
            bytemuck::bytes_of(uniforms),
        );
        self.uniform_slot.set((slot + 1) % Self::MAX_UNIFORM_SLOTS);
        offset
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
        // Verify uniform struct is 32 bytes (2 vec2 + flag + pad, 16-byte aligned)
        assert_eq!(std::mem::size_of::<TextUniforms>(), 32);
    }

    #[test]
    fn new_carries_viewport_and_defaults_to_linear() {
        let uniforms = TextUniforms::new([1920.0, 1080.0], [10.0, 20.0]);
        assert_eq!(uniforms.viewport_size, [1920.0, 1080.0]);
        assert_eq!(uniforms.viewport_offset, [10.0, 20.0]);
        // No blend space chained → linear (flag 0), matching the shader default.
        assert_eq!(uniforms.blend_space, 0);
    }

    #[test]
    fn with_blend_space_encodes_the_gamma_flag() {
        use crate::backend::BlendSpace;
        // The single home for the BlendSpace → flag encoding every text pass
        // shares: linear compositing leaves the shader alone, gamma (sRGB)
        // compositing asks it to encode output. Mirrors SdfTextUniforms.
        let base = TextUniforms::new([800.0, 600.0], [0.0, 0.0]);
        assert_eq!(base.with_blend_space(BlendSpace::Linear).blend_space, 0);
        assert_eq!(base.with_blend_space(BlendSpace::Srgb).blend_space, 1);
    }
}
