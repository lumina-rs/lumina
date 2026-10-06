//! SDF text rendering pipeline.
//!
//! Renders resolution-independent text using Multi-channel Signed Distance Fields
//! (MTSDF). This pipeline provides sharp text at any scale, making it ideal for:
//! - Animated headlines and titles
//! - Accessibility zoom features
//! - Game UI (damage numbers, floating text)
//! - Any text that needs to scale dynamically
//!
//! # Comparison with Raster Text
//!
//! | Feature | TextPipeline (raster) | SdfTextPipeline |
//! |---------|----------------------|-----------------|
//! | Scaling | Blurs at non-native size | Sharp at any size |
//! | Memory | Lower (~1MB atlas) | Higher (~16MB atlas) |
//! | Effects | Limited (raster effects) | Outline, glow, shadow |
//! | Best for | Body text, fixed-size labels | Headlines, animated text |

use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{QuadVertex, SdfTextInstance};

/// Uniform data passed to the SDF text shader.
///
/// Layout: 48 bytes (3x vec4), matching WGSL alignment requirements.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SdfTextUniforms {
    /// [viewport_width, viewport_height, atlas_width, atlas_height]
    pub viewport_atlas: [f32; 4],
    /// [sdf_range, blend_space (1.0 = raw target, gamma-encode output), pad, pad]
    pub params: [f32; 4],
    /// [offset_x, offset_y, pad, pad] — the render target's origin in content
    /// space. Zero for the main pass; inside a scroll/filter RTT it maps
    /// instance positions (content space) into the target's local space, and
    /// maps fragment positions back for the clip-rect test.
    pub viewport_offset: [f32; 4],
}

impl SdfTextUniforms {
    /// Creates new uniforms with the given parameters.
    pub fn new(viewport_size: [f32; 2], atlas_size: [f32; 2], sdf_range: f32) -> Self {
        Self {
            viewport_atlas: [
                viewport_size[0],
                viewport_size[1],
                atlas_size[0],
                atlas_size[1],
            ],
            params: [sdf_range, 0.0, 0.0, 0.0],
            viewport_offset: [0.0; 4],
        }
    }

    /// Tags the frame with the blend space the render format implies, so the
    /// shader gamma-encodes output on raw (non-sRGB) targets.
    #[must_use]
    pub fn with_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.params[1] = f32::from(u8::from(!space.is_linear()));
        self
    }

    /// Sets the render target's origin in content space (RTT passes).
    #[must_use]
    pub fn with_viewport_offset(mut self, offset: [f32; 2]) -> Self {
        self.viewport_offset = [offset[0], offset[1], 0.0, 0.0];
        self
    }
}

impl Default for SdfTextUniforms {
    fn default() -> Self {
        Self::new([800.0, 600.0], [2048.0, 2048.0], 4.0)
    }
}

/// Pipeline for rendering SDF text from an MTSDF atlas.
///
/// # Features
///
/// - **Resolution independence**: Text remains sharp at any scale
/// - **Outline/stroke effects**: Configurable via true SDF channel
/// - **Drop shadows**: Offset-based shadows from atlas sampling
/// - **Affine transforms**: Skew, rotation, scale
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches atlas bind groups keyed by texture view pointer address.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when the atlas
/// texture is recreated.
pub struct SdfTextPipeline {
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
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl SdfTextPipeline {
    /// Creates a new SDF text pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SDF Text Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/sdf_text.wgsl")).into(),
            ),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Text Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    // Fragment stage reads viewport_offset for the clip test
                    // (content-space mapping inside offset RTTs).
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<SdfTextUniforms>() as u64,
                        ),
                    },
                    count: None,
                }],
            });

        // Create atlas bind group layout (group 1)
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Text Atlas Bind Group Layout"),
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
            label: Some("SDF Text Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&atlas_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("SDF Text Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(QuadVertex::LAYOUT), Some(SdfTextInstance::LAYOUT)],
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
            label: Some("SDF Text Vertex Buffer"),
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
        // The clipped path records SDF text passes at several viewports in
        // one frame (main scene, scroll RTTs, filter RTTs); buffer writes
        // are immediate while passes are deferred, so each pass must own a
        // slot or the last viewport written would win for all of them.
        let uniform_alignment =
            super::uniform_slot_stride(device, std::mem::size_of::<SdfTextUniforms>());
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Text Uniform Buffer"),
            size: (Self::MAX_UNIFORM_SLOTS * uniform_alignment) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group (dynamic offset selects the slot)
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SDF Text Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<SdfTextUniforms>() as u64),
                }),
            }],
        });

        // Create sampler for SDF atlas (linear filtering is required for SDF)
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SDF Text Atlas Sampler"),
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

    /// Upper bound on SDF text passes per frame (main scene plus every
    /// scroll/filter/fade RTT that carries scalable text).
    const MAX_UNIFORM_SLOTS: u32 = 64;

    /// Resets the per-frame overflow counter. Called from
    /// `CompositorResources::begin_frame`.
    ///
    /// Deliberately does NOT reset the slot cursor — passes recorded before
    /// the terminal render call share the submission with passes recorded
    /// after it, so the cursor must keep wrapping continuously to keep
    /// in-flight writes on distinct slots.
    pub(crate) fn begin_frame_uniforms(&self) {
        self.uniform_writes.set(0);
    }

    /// Writes the uniforms into the next dynamic-offset slot of the uniform
    /// buffer and returns the byte offset render passes bind it at.
    ///
    /// Buffer writes are immediate while render passes are deferred, so every
    /// pass must own a slot: sharing one write would let the last pass's
    /// values win for all of them.
    pub fn write_uniforms(&self, queue: &wgpu::Queue, uniforms: &SdfTextUniforms) -> u32 {
        let writes = self.uniform_writes.get() + 1;
        self.uniform_writes.set(writes);
        debug_assert!(
            writes <= Self::MAX_UNIFORM_SLOTS,
            "SDF text pipeline uniform slots exhausted: {writes} writes in one frame (budget {}) — \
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

    /// Creates a bind group for an SDF atlas texture.
    pub fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SDF Text Atlas Bind Group"),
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
    pub fn ensure_atlas_bind_group_cached(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> usize {
        let key = atlas_view as *const _ as usize;
        let mut cache = self.cached_bind_groups.borrow_mut();
        cache.entry(key).or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("SDF Text Atlas Bind Group (Cached)"),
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
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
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
        uniforms: &SdfTextUniforms,
    ) -> wgpu::BindGroup {
        super::isolated_uniform_bind_group(
            device,
            &self.uniform_bind_group_layout,
            "Isolated SdfTextUniforms",
            bytemuck::bytes_of(uniforms),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdf_text_uniforms_default() {
        let uniforms = SdfTextUniforms::default();
        assert_eq!(uniforms.viewport_atlas, [800.0, 600.0, 2048.0, 2048.0]);
        assert_eq!(uniforms.params[0], 4.0); // sdf_range
    }

    #[test]
    fn sdf_text_uniforms_new() {
        let uniforms = SdfTextUniforms::new([1920.0, 1080.0], [4096.0, 4096.0], 8.0);
        assert_eq!(uniforms.viewport_atlas, [1920.0, 1080.0, 4096.0, 4096.0]);
        assert_eq!(uniforms.params[0], 8.0);
    }

    #[test]
    fn sdf_text_uniforms_size() {
        // Verify uniform struct is 48 bytes (12 x f32, aligned to 16)
        assert_eq!(std::mem::size_of::<SdfTextUniforms>(), 48);
    }

    #[test]
    fn sdf_text_instance_size() {
        // SdfTextInstance should be 192 bytes (was 176, added clip_rect)
        assert_eq!(std::mem::size_of::<SdfTextInstance>(), 192);
    }
}
