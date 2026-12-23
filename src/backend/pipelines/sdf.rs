//! SDF (Signed Distance Field) rendering pipeline.
//!
//! Each pass binds its own frame uniforms (bind group 2) for viewport, time,
//! and cursor data, so any number of render contexts (main viewport, RTTs)
//! share a frame.
//!
//! # Bind Groups
//!
//! - Group 0: Texture atlas + sampler
//! - Group 1: Materials + Gradients storage buffers
//! - Group 2: Frame uniforms (viewport, time, cursor) + scene capture
//!
//! # Stencil Operations
//!
//! The pipeline supports stencil-based rendering for advanced techniques like
//! masked blur optimization. Use [`SdfPipeline::create_stencil_variant`] to
//! create a stencil-enabled pipeline variant.

use std::sync::{Arc, OnceLock};

use crate::api::BlendMode;
use crate::backend::allocate;
use bytemuck::{Pod, Zeroable};

use crate::backend::buffers::{CompactInstance, QuadVertex};
use crate::backend::cursors::CursorPosition;

/// Per-frame uniforms for SDF pipeline (48 bytes).
///
/// Contains viewport size, time, cursor position, and debug mode.
/// Each pass binds its own at group 2, through
/// [`SdfPipeline::create_frame_bind_group`].
///
/// The struct is 48 bytes (multiple of 16) for WebGPU uniform buffer alignment.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SdfFrameUniforms {
    /// Viewport size in pixels [width, height]
    pub viewport_size: [f32; 2],
    /// Frame time in seconds for animated effects, starting again at 0 every
    /// 4096 s so `f32` keeps sub-millisecond steps.
    pub time: f32,
    /// Cursor X position in logical pixels
    pub cursor_x: f32,
    /// Cursor Y position in logical pixels
    pub cursor_y: f32,
    /// Cursor pressure (0.0-1.0) for stylus/touch
    pub cursor_pressure: f32,
    /// Viewport offset in pixels (for RTT rendering where quads have world-space positions)
    pub viewport_offset: [f32; 2],
    /// Debug overlay mode (0 = none, 1 = z-index heatmap, 2 = layer view,
    /// 3 = material ID, 4 = wireframe). Set via `Compositor::set_debug_overlay`.
    pub debug_mode: u32,
    /// 1 = the render target is a raw (non-sRGB) view and fragments must
    /// gamma-encode their output; 0 = sRGB view, hardware encodes (default).
    /// Derived from the render format via `BlendSpace::of_format`.
    pub blend_space: u32,
    /// Display scale factor (logical → physical px), so shaders can convert
    /// logical-px lengths like a gradient's pattern period. Defaults to 1.0;
    /// set from the compositor's scale factor via [`Self::with_scale`].
    pub scale: f32,
    /// Bitfield of per-frame flags (see [`Self::FLAG_CURSOR_ACTIVE`]).
    ///
    /// Keeps the struct at 48 bytes (multiple of 16 for WebGPU uniform
    /// alignment) while reserving the remaining 31 bits for future additive
    /// flags.
    pub flags: u32,
}

impl Default for SdfFrameUniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            time: 0.0,
            cursor_x: 0.0,
            cursor_y: 0.0,
            cursor_pressure: 1.0,
            viewport_offset: [0.0, 0.0],
            debug_mode: 0,
            blend_space: 0,
            scale: 1.0,
            flags: 0,
        }
    }
}

impl SdfFrameUniforms {
    /// Size in bytes (48 bytes).
    pub const SIZE: u32 = 48;

    /// Flag bit set when `cursor_x` / `cursor_y` hold a real cursor position.
    ///
    /// When cleared, [`LightingMode::Cursor`](crate::LightingMode::Cursor)
    /// keeps each material's base light position instead of pulling highlights
    /// toward `(0, 0)`.
    pub const FLAG_CURSOR_ACTIVE: u32 = 1 << 0;

    /// Creates frame uniforms with the given parameters. `time` is the
    /// frame's time in seconds.
    ///
    /// Sets [`Self::FLAG_CURSOR_ACTIVE`] only when `cursor` is `Some` and
    /// [`CursorPosition::is_active`] is `true`.
    pub fn new(viewport_size: [f32; 2], time: f64, cursor: Option<&CursorPosition>) -> Self {
        let (cursor_x, cursor_y, cursor_pressure, flags) = match cursor.filter(|c| c.is_active()) {
            Some(c) => {
                let (x, y, pressure) = c.read_with_pressure();
                (x, y, pressure, Self::FLAG_CURSOR_ACTIVE)
            }
            None => (0.0, 0.0, 1.0, 0),
        };
        Self {
            viewport_size,
            time: super::shader_time(time),
            cursor_x,
            cursor_y,
            cursor_pressure,
            viewport_offset: [0.0, 0.0],
            debug_mode: 0,
            blend_space: 0,
            scale: 1.0,
            flags,
        }
    }

    /// Returns `true` when [`Self::FLAG_CURSOR_ACTIVE`] is set in [`Self::flags`].
    #[inline]
    pub const fn has_cursor(&self) -> bool {
        self.flags & Self::FLAG_CURSOR_ACTIVE != 0
    }

    /// Tags the frame with the blend space the render format implies, so
    /// fragments gamma-encode their output when the target view is raw UNORM.
    #[must_use]
    pub fn with_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.blend_space = u32::from(!space.is_linear());
        self
    }

    /// Sets the display scale factor (logical → physical px) so shaders can
    /// convert logical-px lengths — e.g. a gradient's `period_px` — into the
    /// physical pixels the pass renders in.
    #[must_use]
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Creates frame uniforms without an active cursor (`flags` bit 0 clear).
    pub fn without_cursor(viewport_size: [f32; 2], time: f64) -> Self {
        Self {
            viewport_size,
            time: super::shader_time(time),
            cursor_x: 0.0,
            cursor_y: 0.0,
            cursor_pressure: 1.0,
            viewport_offset: [0.0, 0.0],
            debug_mode: 0,
            blend_space: 0,
            scale: 1.0,
            flags: 0,
        }
    }

    /// Sets the debug overlay mode (0=none, 1-4=debug visualization).
    #[inline]
    pub fn with_debug_mode(mut self, mode: u32) -> Self {
        self.debug_mode = mode;
        self
    }

    /// Derives uniforms for an offscreen RTT pass of this frame, preserving
    /// time, cursor, scale, blend space, and debug mode while switching to the
    /// offscreen target's physical dimensions and world-space origin offset.
    #[inline]
    #[must_use]
    pub fn for_rtt(mut self, viewport_size: [f32; 2], viewport_offset: [f32; 2]) -> Self {
        self.viewport_size = viewport_size;
        self.viewport_offset = viewport_offset;
        self
    }

    /// Returns the uniforms as a byte slice.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }
}

/// Legacy uniform struct for backward compatibility with non-SDF pipelines.
///
/// The SDF pipeline now uses [`SdfFrameUniforms`] instead.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct Uniforms {
    /// Viewport size in pixels [width, height]
    pub viewport_size: [f32; 2],
    /// Time in seconds for animated effects
    pub time: f32,
    /// Padding to align to 16 bytes
    pub _padding: f32,
}

impl Default for Uniforms {
    fn default() -> Self {
        Self {
            viewport_size: [800.0, 600.0],
            time: 0.0,
            _padding: 0.0,
        }
    }
}

/// Stencil operation mode for SDF rendering.
///
/// Used when creating stencil-enabled pipeline variants for advanced
/// rendering techniques like masked blur optimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StencilMode {
    /// No stencil operations (default).
    #[default]
    Disabled,
    /// Write to stencil buffer where fragments pass.
    ///
    /// Use this to mark regions (e.g., glass panel areas) in the stencil buffer.
    Write {
        /// Value to write (1-255). Use different values for different regions.
        reference: u8,
    },
    /// Test against stencil buffer, only render where test passes.
    ///
    /// Use this to limit rendering to previously marked regions.
    Test {
        /// Value to test against.
        reference: u8,
        /// Comparison function.
        compare: StencilCompare,
    },
}

impl StencilMode {
    /// Creates a write mode with the given reference value.
    pub fn write(reference: u8) -> Self {
        Self::Write { reference }
    }

    /// Creates a test mode that passes where stencil equals the reference.
    pub fn test_equal(reference: u8) -> Self {
        Self::Test {
            reference,
            compare: StencilCompare::Equal,
        }
    }

    /// Creates a test mode that passes where stencil does not equal the reference.
    pub fn test_not_equal(reference: u8) -> Self {
        Self::Test {
            reference,
            compare: StencilCompare::NotEqual,
        }
    }

    /// Returns the wgpu stencil state for this mode.
    fn to_wgpu_state(self) -> Option<wgpu::DepthStencilState> {
        match self {
            Self::Disabled => None,
            Self::Write { reference: _ } => Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Stencil8,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState {
                    front: wgpu::StencilFaceState {
                        compare: wgpu::CompareFunction::Always,
                        fail_op: wgpu::StencilOperation::Keep,
                        depth_fail_op: wgpu::StencilOperation::Keep,
                        pass_op: wgpu::StencilOperation::Replace,
                    },
                    back: wgpu::StencilFaceState {
                        compare: wgpu::CompareFunction::Always,
                        fail_op: wgpu::StencilOperation::Keep,
                        depth_fail_op: wgpu::StencilOperation::Keep,
                        pass_op: wgpu::StencilOperation::Replace,
                    },
                    read_mask: 0xFF,
                    write_mask: 0xFF,
                },
                bias: wgpu::DepthBiasState::default(),
            }),
            Self::Test { compare, .. } => Some(wgpu::DepthStencilState {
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
                    write_mask: 0x00, // Don't write when testing
                },
                bias: wgpu::DepthBiasState::default(),
            }),
        }
    }

    /// Returns the stencil reference value, or 0 if disabled.
    pub fn reference(&self) -> u32 {
        match self {
            Self::Disabled => 0,
            Self::Write { reference } | Self::Test { reference, .. } => *reference as u32,
        }
    }
}

/// Stencil comparison function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StencilCompare {
    /// Always pass.
    #[default]
    Always,
    /// Never pass.
    Never,
    /// Pass if stencil == reference.
    Equal,
    /// Pass if stencil != reference.
    NotEqual,
    /// Pass if stencil < reference.
    Less,
    /// Pass if stencil <= reference.
    LessEqual,
    /// Pass if stencil > reference.
    Greater,
    /// Pass if stencil >= reference.
    GreaterEqual,
}

impl StencilCompare {
    /// Converts to wgpu compare function.
    pub fn to_wgpu(self) -> wgpu::CompareFunction {
        match self {
            Self::Always => wgpu::CompareFunction::Always,
            Self::Never => wgpu::CompareFunction::Never,
            Self::Equal => wgpu::CompareFunction::Equal,
            Self::NotEqual => wgpu::CompareFunction::NotEqual,
            Self::Less => wgpu::CompareFunction::Less,
            Self::LessEqual => wgpu::CompareFunction::LessEqual,
            Self::Greater => wgpu::CompareFunction::Greater,
            Self::GreaterEqual => wgpu::CompareFunction::GreaterEqual,
        }
    }
}

/// Lazily compiled SDF blend-mode pipeline variants shared across compositors
/// created from the same [`SharedGpuResources`](crate::SharedGpuResources).
#[derive(Default)]
struct SdfBlendPipelines {
    additive: OnceLock<wgpu::RenderPipeline>,
    multiply: OnceLock<wgpu::RenderPipeline>,
    screen: OnceLock<wgpu::RenderPipeline>,
    shader_blend: OnceLock<wgpu::RenderPipeline>,
}

/// Pipeline for rendering SDF-based shapes.
///
/// Uses instance batching to render many shapes in a single draw call.
/// Per-frame uniforms (viewport, time, cursor) are passed via a dynamic
/// uniform buffer (bind group 2).
///
/// # Bind Groups
///
/// - Group 0: Texture atlas + sampler
/// - Group 1: Materials + Gradients storage buffers
/// - Group 2: Frame uniforms + scene capture
pub struct SdfPipeline {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    /// Texture bind group layout (Group 0)
    texture_bind_group_layout: wgpu::BindGroupLayout,
    /// Dummy texture bind group used when no texture is provided
    dummy_texture_bind_group: wgpu::BindGroup,
    /// Materials, Gradients, Polygons & Styles bind group layout (Group 1)
    materials_gradients_bind_group_layout: wgpu::BindGroupLayout,
    /// Default gradients buffer with single empty gradient (for creating combined bind groups)
    default_gradients_buffer: wgpu::Buffer,
    /// Default gradient stop table: one unread stop, since a binding cannot be empty
    default_gradient_stops_buffer: wgpu::Buffer,
    /// Default polygons buffer with single empty record (for creating combined bind groups)
    default_polygons_buffer: wgpu::Buffer,
    /// Default polygon vertices buffer: one unread vec4, since a binding cannot be empty
    default_polygon_vertices_buffer: wgpu::Buffer,
    /// Default styles buffer with single default style (for creating combined bind groups)
    default_styles_buffer: wgpu::Buffer,
    /// Default (empty) shadow buffer for creating combined bind groups
    default_shadows_buffer: wgpu::Buffer,
    /// Default bind group with single default material, empty gradient, and empty polygon
    default_materials_gradients_bind_group: wgpu::BindGroup,
    /// Frame data bind group layout (Group 2): each pass's uniforms and the
    /// scene capture its caustic shadows tint from
    frame_data_bind_group_layout: wgpu::BindGroupLayout,
    /// The 1x1 transparent scene capture a pass without one binds
    /// (caustic shadows fall back to solid)
    dummy_scene_view: wgpu::TextureView,
    /// Sampler for the scene capture binding (clamp, bilinear)
    scene_capture_sampler: wgpu::Sampler,
    /// Stored for creating pipeline variants
    pipeline_layout: wgpu::PipelineLayout,
    /// Compiled SDF shader module reused across stencil and mask-write variants.
    shader_module: wgpu::ShaderModule,
    /// Surface format for pipeline variants
    surface_format: wgpu::TextureFormat,
    /// Queue handle for updating pooled frame uniform buffers in place.
    queue: wgpu::Queue,
    /// Per-frame pool of `(Buffer, BindGroup)` slots for `scene == None` frame
    /// uniforms, avoiding per-pass buffer and bind-group allocations.
    frame_uniform_pool: super::UniformSlotPool,
    /// Per-frame pool of uniform buffers for `scene == Some(_)` frame bind
    /// groups (the bind group is rebuilt for the live scene view while the
    /// uniform buffer is reused with zero allocations in steady state).
    scene_frame_uniform_pool: super::UniformBufferPool,
    /// Lazily compiled SDF pipeline variants for non-default blend modes.
    blend_pipelines: Arc<SdfBlendPipelines>,
}

/// Sendable handles for building SDF stencil and mask-write variants off-thread.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct SdfVariantContext {
    pipeline_layout: wgpu::PipelineLayout,
    shader_module: wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
}

#[cfg(not(target_arch = "wasm32"))]
impl SdfVariantContext {
    pub(crate) fn create_stencil_variant(
        &self,
        device: &wgpu::Device,
        mode: StencilMode,
    ) -> SdfStencilPipeline {
        build_sdf_stencil_variant(
            device,
            &self.pipeline_layout,
            &self.shader_module,
            self.surface_format,
            mode,
        )
    }

    pub(crate) fn create_mask_write_variant(&self, device: &wgpu::Device) -> SdfMaskWritePipeline {
        build_sdf_mask_write_variant(device, &self.pipeline_layout, &self.shader_module)
    }
}

impl SdfPipeline {
    /// Creates a new SDF pipeline.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SDF Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/sdf.wgsl")).into(),
            ),
        });

        // Create texture bind group layout (group 0)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Texture Bind Group Layout"),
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

        // Create combined materials + gradients + polygons bind group layout (group 1)
        let materials_gradients_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Materials, Gradients & Polygons Bind Group Layout"),
                entries: &[
                    // Binding 0: Materials storage buffer
                    // Accessible from both vertex (for shadow expansion) and fragment (for effects)
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Binding 1: Gradients storage buffer
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Binding 2: Polygons storage buffer (for shape primitives)
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Binding 3: Styles storage buffer (Phase 15: style-indexed instancing)
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Binding 4: Shadow instances storage buffer.
                    // Read in the vertex stage (quad expansion) and fragment
                    // stage (shadow compositing), so VERTEX_FRAGMENT.
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Binding 5: Gradient stops, which binding 1's records index
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Binding 6: Flat polygon/polyline vertex buffer, which binding 2's records index
                    wgpu::BindGroupLayoutEntry {
                        binding: 6,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        // Frame data bind group layout (group 2): a pass's uniforms, plus the
        // frame's backdrop scene capture for caustic shadows (a 1x1
        // transparent dummy outside backdrop render plans).
        let frame_data_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SDF Frame Data Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(SdfFrameUniforms::SIZE as u64),
                        },
                        count: None,
                    },
                    // Binding 1: backdrop scene capture (caustic shadow tint source)
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // Binding 2: scene capture sampler
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        // 1x1 transparent dummy scene capture. Caustic shadows weight their
        // tint by the sampled alpha, so passes that bind this dummy (simple
        // path, RTT, the scene render itself) degrade caustic to solid.
        let dummy_scene_texture = allocate::fixed_texture::<1, 1>(
            device,
            "SDF Dummy Scene Capture",
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let dummy_scene_view =
            dummy_scene_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_capture_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SDF Scene Capture Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // Pipeline layout with 3 bind groups (no push constants)
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SDF Pipeline Layout"),
            bind_group_layouts: &[
                Some(&texture_bind_group_layout),
                Some(&materials_gradients_bind_group_layout),
                Some(&frame_data_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("SDF Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(QuadVertex::LAYOUT), Some(CompactInstance::LAYOUT)],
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
        let vertex_buffer = allocate::buffer_for::<[QuadVertex; QuadVertex::UNIT_QUAD.len()]>(
            device,
            "SDF Vertex Buffer",
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(
            &vertex_buffer,
            0,
            bytemuck::cast_slice(&QuadVertex::UNIT_QUAD),
        );

        // Create a 1x1 white dummy texture for when no texture is bound
        let dummy_texture = allocate::fixed_texture::<1, 1>(
            device,
            "SDF Dummy Texture",
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &dummy_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8, 255, 255, 255], // White pixel
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );

        let dummy_texture_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let dummy_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SDF Dummy Sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let dummy_texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SDF Dummy Texture Bind Group"),
            layout: &texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&dummy_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&dummy_sampler),
                },
            ],
        });

        // Create default materials buffer with single default material
        // This matches QuadMaterial::DEFAULT for quads with material_id = 0
        let default_material = crate::backend::materials::QuadMaterial::DEFAULT;
        let default_materials_buffer =
            allocate::buffer_for::<crate::backend::materials::QuadMaterial>(
                device,
                "SDF Default Materials Buffer",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );
        queue.write_buffer(
            &default_materials_buffer,
            0,
            bytemuck::bytes_of(&default_material),
        );

        // A single empty gradient at index 0, the "no gradient" placeholder;
        // buffers are zero-initialized, and a zeroed record has no stops.
        let default_gradients_buffer =
            allocate::buffer_for::<crate::backend::gradients::GradientRecord>(
                device,
                "SDF Default Gradients Buffer",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );
        let default_gradient_stops_buffer =
            allocate::buffer_for::<crate::backend::gradients::GradientStop>(
                device,
                "SDF Default Gradient Stops Buffer",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );

        // Create default polygons buffer with a single empty record (index 0)
        // and a single-element flat vertex buffer (storage bindings cannot be empty).
        let default_polygon = crate::backend::polygon_buffer::PolygonRecord::DEFAULT;
        let default_polygons_buffer =
            allocate::buffer_for::<crate::backend::polygon_buffer::PolygonRecord>(
                device,
                "SDF Default Polygons Buffer",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );
        queue.write_buffer(
            &default_polygons_buffer,
            0,
            bytemuck::bytes_of(&default_polygon),
        );
        let default_polygon_vertices_buffer = allocate::buffer_for::<[f32; 4]>(
            device,
            "SDF Default Polygon Vertices Buffer",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );

        // Create default styles buffer with a single default style
        // This is index 0 (default style) - actual styles start at index 0 per-frame
        let default_style = crate::backend::buffers::InstanceStyle::from_quad(
            &crate::backend::buffers::QuadInstance::DEFAULT,
        );
        let default_styles_buffer = allocate::buffer_for::<crate::backend::buffers::InstanceStyle>(
            device,
            "SDF Default Styles Buffer",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(
            &default_styles_buffer,
            0,
            bytemuck::bytes_of(&default_style),
        );

        // Empty default shadow buffer (one slot; never indexed when no material
        // has shadows, but storage buffers must be non-zero-sized).
        let default_shadows_buffer =
            allocate::buffer_for::<crate::backend::materials::ShadowInstance>(
                device,
                "SDF Default Shadows Buffer",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );

        // Create combined materials + gradients + polygons + styles + shadows bind group
        let default_materials_gradients_bind_group =
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(
                    "SDF Default Materials, Gradients, Polygons, Styles & Shadows Bind Group",
                ),
                layout: &materials_gradients_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: default_materials_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: default_gradients_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: default_polygons_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: default_styles_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: default_shadows_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: default_gradient_stops_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: default_polygon_vertices_buffer.as_entire_binding(),
                    },
                ],
            });

        Self {
            pipeline,
            vertex_buffer,
            texture_bind_group_layout,
            dummy_texture_bind_group,
            materials_gradients_bind_group_layout,
            default_gradients_buffer,
            default_gradient_stops_buffer,
            default_polygons_buffer,
            default_polygon_vertices_buffer,
            default_styles_buffer,
            default_shadows_buffer,
            default_materials_gradients_bind_group,
            frame_data_bind_group_layout,
            dummy_scene_view,
            scene_capture_sampler,
            pipeline_layout,
            shader_module: shader,
            surface_format,
            queue: queue.clone(),
            frame_uniform_pool: super::UniformSlotPool::default(),
            scene_frame_uniform_pool: super::UniformBufferPool::default(),
            blend_pipelines: Arc::new(SdfBlendPipelines::default()),
        }
    }

    /// Creates a lightweight compositor-local handle that shares the compiled
    /// render pipelines, shader module, layouts, vertex buffer, and default
    /// GPU resources while owning isolated per-frame uniform pools.
    pub(crate) fn share(&self) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            vertex_buffer: self.vertex_buffer.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            dummy_texture_bind_group: self.dummy_texture_bind_group.clone(),
            materials_gradients_bind_group_layout: self
                .materials_gradients_bind_group_layout
                .clone(),
            default_gradients_buffer: self.default_gradients_buffer.clone(),
            default_gradient_stops_buffer: self.default_gradient_stops_buffer.clone(),
            default_polygons_buffer: self.default_polygons_buffer.clone(),
            default_polygon_vertices_buffer: self.default_polygon_vertices_buffer.clone(),
            default_styles_buffer: self.default_styles_buffer.clone(),
            default_shadows_buffer: self.default_shadows_buffer.clone(),
            default_materials_gradients_bind_group: self
                .default_materials_gradients_bind_group
                .clone(),
            frame_data_bind_group_layout: self.frame_data_bind_group_layout.clone(),
            dummy_scene_view: self.dummy_scene_view.clone(),
            scene_capture_sampler: self.scene_capture_sampler.clone(),
            pipeline_layout: self.pipeline_layout.clone(),
            shader_module: self.shader_module.clone(),
            surface_format: self.surface_format,
            queue: self.queue.clone(),
            frame_uniform_pool: super::UniformSlotPool::default(),
            scene_frame_uniform_pool: super::UniformBufferPool::default(),
            blend_pipelines: Arc::clone(&self.blend_pipelines),
        }
    }

    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns a reference to the queue stored for pooled uniform updates.
    #[inline]
    pub(crate) fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns the render pipeline for a hardware-blendable [`BlendMode`]
    /// (`Normal`, `Additive`, `Multiply`, `Screen`), lazily compiling non-default
    /// variants on first use.
    pub(crate) fn hardware_blend_pipeline(
        &self,
        device: &wgpu::Device,
        mode: BlendMode,
    ) -> &wgpu::RenderPipeline {
        match mode {
            BlendMode::Additive => self.blend_pipelines.additive.get_or_init(|| {
                build_sdf_blend_pipeline(
                    device,
                    &self.pipeline_layout,
                    &self.shader_module,
                    self.surface_format,
                    "SDF Pipeline (Additive)",
                    "fs_main",
                    BlendMode::Additive.to_wgpu_blend_state(),
                    None,
                )
            }),
            BlendMode::Multiply => self.blend_pipelines.multiply.get_or_init(|| {
                build_sdf_blend_pipeline(
                    device,
                    &self.pipeline_layout,
                    &self.shader_module,
                    self.surface_format,
                    "SDF Pipeline (Multiply)",
                    "fs_main_premultiplied",
                    BlendMode::Multiply.to_wgpu_blend_state(),
                    None,
                )
            }),
            BlendMode::Screen => self.blend_pipelines.screen.get_or_init(|| {
                build_sdf_blend_pipeline(
                    device,
                    &self.pipeline_layout,
                    &self.shader_module,
                    self.surface_format,
                    "SDF Pipeline (Screen)",
                    "fs_main_premultiplied",
                    BlendMode::Screen.to_wgpu_blend_state(),
                    None,
                )
            }),
            _ => &self.pipeline,
        }
    }

    /// Returns the render pipeline for shader-composited CSS blend modes
    /// (`fs_main_blend` with `BlendState::REPLACE`), lazily compiled on first use.
    pub(crate) fn shader_blend_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.blend_pipelines.shader_blend.get_or_init(|| {
            build_sdf_blend_pipeline(
                device,
                &self.pipeline_layout,
                &self.shader_module,
                self.surface_format,
                "SDF Pipeline (CSS Shader Blend)",
                "fs_main_blend",
                wgpu::BlendState::REPLACE,
                None,
            )
        })
    }

    /// Returns a reference to the vertex buffer.
    #[inline]
    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        &self.vertex_buffer
    }

    /// Returns a reference to the texture bind group layout (group 0).
    #[inline]
    pub fn texture_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.texture_bind_group_layout
    }

    /// Returns a reference to the dummy texture bind group.
    #[inline]
    pub fn dummy_texture_bind_group(&self) -> &wgpu::BindGroup {
        &self.dummy_texture_bind_group
    }

    /// Returns a reference to the combined materials, gradients & polygons bind group layout.
    ///
    /// Use this layout when creating custom bind groups that are
    /// compatible with this pipeline (bind group 1).
    ///
    /// The layout has three bindings:
    /// - Binding 0: Materials storage buffer
    /// - Binding 1: Gradients storage buffer
    /// - Binding 2: Polygons storage buffer
    #[inline]
    pub fn materials_gradients_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.materials_gradients_bind_group_layout
    }

    /// Returns a reference to the default materials & gradients bind group.
    ///
    /// This bind group contains a single default material (all effects disabled)
    /// and a single empty gradient (all zeros).
    /// Use this when rendering quads that don't need material effects.
    #[inline]
    pub fn default_materials_gradients_bind_group(&self) -> &wgpu::BindGroup {
        &self.default_materials_gradients_bind_group
    }

    /// A group-2 frame data bind group: `uniforms` in a buffer of their own,
    /// and `scene` as the capture caustic shadows tint from (the 1x1
    /// transparent dummy when `None`).
    ///
    /// Each pass binds one of its own. A buffer write lands before the next
    /// submit's passes run, so passes sharing a buffer all read its last
    /// write, and the compositor cannot count the passes a submit holds:
    /// whoever owns the encoder submits it. Never give a scene to a pass that
    /// renders *to* the scene texture: that is a usage conflict.
    pub fn create_frame_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &SdfFrameUniforms,
        scene: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        if scene.is_none() {
            return self.frame_uniform_pool.acquire(
                device,
                &self.queue,
                "SDF Frame Uniforms (Pooled)",
                uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("SDF Frame Data Bind Group (Pooled)"),
                        layout: &self.frame_data_bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buffer.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(
                                    &self.dummy_scene_view,
                                ),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(
                                    &self.scene_capture_sampler,
                                ),
                            },
                        ],
                    })
                },
            );
        }
        let scene_view = scene.unwrap_or(&self.dummy_scene_view);
        self.scene_frame_uniform_pool.acquire(
            device,
            &self.queue,
            "SDF Frame Uniforms (Scene Pooled)",
            uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("SDF Frame Data Bind Group"),
                    layout: &self.frame_data_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(scene_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.scene_capture_sampler),
                        },
                    ],
                })
            },
        )
    }

    /// Like [`create_frame_bind_group`](Self::create_frame_bind_group), staging
    /// changed uniform bytes through `uploader` onto `encoder` so animated
    /// frames avoid per-frame staging-buffer allocations.
    pub(crate) fn create_frame_bind_group_staged(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        uniforms: &SdfFrameUniforms,
        scene: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        if scene.is_none() {
            return self.frame_uniform_pool.acquire_staged(
                device,
                &self.queue,
                encoder,
                uploader,
                "SDF Frame Uniforms (Pooled)",
                uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("SDF Frame Data Bind Group (Pooled)"),
                        layout: &self.frame_data_bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buffer.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(
                                    &self.dummy_scene_view,
                                ),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(
                                    &self.scene_capture_sampler,
                                ),
                            },
                        ],
                    })
                },
            );
        }
        let scene_view = scene.unwrap_or(&self.dummy_scene_view);
        self.scene_frame_uniform_pool.acquire_staged(
            device,
            &self.queue,
            encoder,
            uploader,
            "SDF Frame Uniforms (Scene Pooled)",
            uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("SDF Frame Data Bind Group"),
                    layout: &self.frame_data_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(scene_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.scene_capture_sampler),
                        },
                    ],
                })
            },
        )
    }

    /// Rewinds the per-frame uniform slot pools at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.frame_uniform_pool.reset();
        self.scene_frame_uniform_pool.reset();
    }

    /// Creates a combined materials + gradients + polygons bind group from the provided buffers.
    ///
    /// This is used when materials, gradients, or polygons are synced and the combined bind group
    /// needs to be recreated with the updated buffers.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // After syncing materials, gradients, and polygons
    /// resources.materials.sync(device, queue)?;
    /// resources.gradients.sync(device, queue)?;
    /// resources.polygons.sync(device, queue)?;
    ///
    /// // Rebuild combined bind group
    /// resources.materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
    ///     device,
    ///     resources.materials.gpu_buffer(),
    ///     resources.gradients.gpu_buffer(),
    ///     resources.gradients.stops_gpu_buffer(),
    ///     resources.polygons.gpu_buffer(),
    ///     resources.polygons.vertices_gpu_buffer(),
    ///     resources.styles.gpu_buffer(),
    ///     resources.materials.shadow_gpu_buffer(),
    /// );
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn create_materials_gradients_bind_group(
        &self,
        device: &wgpu::Device,
        materials_buffer: &wgpu::Buffer,
        gradients_buffer: &wgpu::Buffer,
        gradient_stops_buffer: &wgpu::Buffer,
        polygons_buffer: &wgpu::Buffer,
        polygon_vertices_buffer: &wgpu::Buffer,
        styles_buffer: &wgpu::Buffer,
        shadows_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Materials, Gradients, Polygons, Styles & Shadows Bind Group"),
            layout: &self.materials_gradients_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: materials_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: gradients_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: polygons_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: styles_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: shadows_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: gradient_stops_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: polygon_vertices_buffer.as_entire_binding(),
                },
            ],
        })
    }

    /// Creates a combined bind group using custom materials with default (empty) gradients and polygons.
    ///
    /// Use this when you have a custom materials buffer but don't use gradients or polygons.
    /// This is useful for headless rendering and testing scenarios.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let materials = MaterialCache::new(device)?;
    /// let bind_group = sdf_pipeline.create_materials_bind_group_with_defaults(
    ///     device,
    ///     materials.gpu_buffer(),
    /// );
    /// render_pass.set_bind_group(1, &bind_group, &[]);
    /// ```
    pub fn create_materials_bind_group_with_defaults(
        &self,
        device: &wgpu::Device,
        materials_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        self.create_materials_gradients_bind_group(
            device,
            materials_buffer,
            &self.default_gradients_buffer,
            &self.default_gradient_stops_buffer,
            &self.default_polygons_buffer,
            &self.default_polygon_vertices_buffer,
            &self.default_styles_buffer,
            &self.default_shadows_buffer,
        )
    }

    /// Creates a stencil-enabled pipeline variant.
    ///
    /// The returned [`SdfStencilPipeline`] shares bind groups with this pipeline
    /// but has its own render pipeline configured for stencil operations.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `mode` - The stencil operation mode
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create a pipeline variant that writes to stencil buffer
    /// let write_variant = sdf_pipeline.create_stencil_variant(
    ///     &device,
    ///     StencilMode::write(1),
    /// );
    ///
    /// // Create a pipeline variant that tests against stencil buffer
    /// let test_variant = sdf_pipeline.create_stencil_variant(
    ///     &device,
    ///     StencilMode::test_equal(1),
    /// );
    /// ```
    pub fn create_stencil_variant(
        &self,
        device: &wgpu::Device,
        mode: StencilMode,
    ) -> SdfStencilPipeline {
        build_sdf_stencil_variant(
            device,
            &self.pipeline_layout,
            &self.shader_module,
            self.surface_format,
            mode,
        )
    }

    /// Extracts sendable handles for building stencil and mask-write variants
    /// off-thread during post-frame-1 warmup.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn variant_context(&self) -> SdfVariantContext {
        SdfVariantContext {
            pipeline_layout: self.pipeline_layout.clone(),
            shader_module: self.shader_module.clone(),
            surface_format: self.surface_format,
        }
    }

    /// Creates a pipeline variant that writes SDF shapes to an R8 alpha mask texture.
    ///
    /// Unlike `create_stencil_variant` (binary in/out), this variant outputs
    /// smooth alpha values based on SDF distance, enabling feathered mask edges.
    /// The output texture format is `R8Unorm` (single-channel alpha).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mask_pipeline = sdf_pipeline.create_mask_write_variant(&device);
    ///
    /// // Render mask shape to R8 texture
    /// render_pass.set_pipeline(mask_pipeline.pipeline());
    /// render_pass.set_bind_group(0, sdf_pipeline.dummy_texture_bind_group(), &[]);
    /// render_pass.set_bind_group(1, materials_bind_group, &[]);
    /// let frame = sdf_pipeline.create_frame_bind_group(&device, &uniforms, None);
    /// render_pass.set_bind_group(2, &frame, &[]);
    /// // ... draw mask shape quad
    /// ```
    pub fn create_mask_write_variant(&self, device: &wgpu::Device) -> SdfMaskWritePipeline {
        build_sdf_mask_write_variant(device, &self.pipeline_layout, &self.shader_module)
    }

    /// Returns the surface format used by this pipeline.
    #[inline]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.surface_format
    }

    /// Creates a bind group layout compatible with [`TextureArray`].
    ///
    /// Use this layout when creating [`TextureArray`] instances for batched
    /// multi-texture rendering. The layout uses `D2Array` view dimension
    /// instead of `D2`, allowing sampling from multiple texture layers.
    ///
    /// # Shader Integration
    ///
    /// To use texture arrays, create a shader variant that declares:
    /// ```wgsl
    /// @group(0) @binding(0) var texture_array: texture_2d_array<f32>;
    /// @group(0) @binding(1) var texture_sampler: sampler;
    /// ```
    ///
    /// Then sample using the `texture_layer` from the vertex output:
    /// ```wgsl
    /// let color = textureSample(texture_array, texture_sampler, uv, i32(in.texture_layer));
    /// ```
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create array-compatible layout
    /// let array_layout = sdf_pipeline.create_texture_array_bind_group_layout(&device);
    ///
    /// // Create texture array with this layout
    /// let icons = TextureArray::new(&device, &array_layout, 32, 32, 256, Some("Icons"));
    ///
    /// // Add textures
    /// let sword = icons.add(&queue, &sword_pixels)?;
    /// let shield = icons.add(&queue, &shield_pixels)?;
    ///
    /// // Render quads with layer indices
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(32.0, 32.0)
    ///     .with_texture_layer(sword, 1.0);
    /// ```
    ///
    /// [`TextureArray`]: crate::backend::textures::TextureArray
    pub fn create_texture_array_bind_group_layout(
        &self,
        device: &wgpu::Device,
    ) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SDF Texture Array Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
        })
    }
}

/// A pipeline variant for writing alpha mask textures.
///
/// Created by [`SdfPipeline::create_mask_write_variant`]. Renders SDF shapes
/// to an R8Unorm texture with smooth alpha falloff (not binary discard).
/// Used for gradient/alpha mask clipping where content should fade at the
/// mask boundary rather than being sharply cut.
///
/// Shares bind groups with the parent [`SdfPipeline`].
pub struct SdfMaskWritePipeline {
    pipeline: wgpu::RenderPipeline,
}

impl SdfMaskWritePipeline {
    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }
}

/// A stencil-enabled variant of the SDF pipeline.
///
/// Created by [`SdfPipeline::create_stencil_variant`]. Shares bind groups
/// with the parent pipeline but has its own render pipeline configured for
/// stencil operations.
///
/// # Usage
///
/// Use the render pipeline from this variant, but use bind groups from the
/// parent [`SdfPipeline`]:
///
/// ```ignore
/// // Create variant
/// let stencil_write = sdf_pipeline.create_stencil_variant(&device, StencilMode::write(1));
///
/// // In render pass (with stencil attachment)
/// let uniforms = SdfFrameUniforms::without_cursor(viewport_size, time);
/// let frame = sdf_pipeline.create_frame_bind_group(&device, &uniforms, None);
/// render_pass.set_pipeline(stencil_write.pipeline());
/// render_pass.set_stencil_reference(stencil_write.stencil_reference());
/// render_pass.set_bind_group(0, sdf_pipeline.dummy_texture_bind_group(), &[]);
/// render_pass.set_bind_group(1, materials_bind_group, &[]);
/// render_pass.set_bind_group(2, &frame, &[]);
/// // ... draw
/// ```
pub struct SdfStencilPipeline {
    pipeline: wgpu::RenderPipeline,
    mode: StencilMode,
    pipeline_layout: wgpu::PipelineLayout,
    shader_module: wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    additive_pipeline: OnceLock<wgpu::RenderPipeline>,
    multiply_pipeline: OnceLock<wgpu::RenderPipeline>,
    screen_pipeline: OnceLock<wgpu::RenderPipeline>,
    shader_blend_pipeline: OnceLock<wgpu::RenderPipeline>,
}

impl SdfStencilPipeline {
    /// Returns a reference to the render pipeline.
    #[inline]
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    /// Returns the stencil-enabled pipeline variant for a hardware-blendable
    /// [`BlendMode`], lazily compiled on first use.
    pub(crate) fn hardware_blend_pipeline(
        &self,
        device: &wgpu::Device,
        mode: BlendMode,
    ) -> &wgpu::RenderPipeline {
        match mode {
            BlendMode::Additive => self.additive_pipeline.get_or_init(|| {
                build_sdf_blend_pipeline(
                    device,
                    &self.pipeline_layout,
                    &self.shader_module,
                    self.surface_format,
                    "SDF Pipeline (Stencil Additive)",
                    "fs_main",
                    BlendMode::Additive.to_wgpu_blend_state(),
                    self.mode.to_wgpu_state(),
                )
            }),
            BlendMode::Multiply => self.multiply_pipeline.get_or_init(|| {
                build_sdf_blend_pipeline(
                    device,
                    &self.pipeline_layout,
                    &self.shader_module,
                    self.surface_format,
                    "SDF Pipeline (Stencil Multiply)",
                    "fs_main_premultiplied",
                    BlendMode::Multiply.to_wgpu_blend_state(),
                    self.mode.to_wgpu_state(),
                )
            }),
            BlendMode::Screen => self.screen_pipeline.get_or_init(|| {
                build_sdf_blend_pipeline(
                    device,
                    &self.pipeline_layout,
                    &self.shader_module,
                    self.surface_format,
                    "SDF Pipeline (Stencil Screen)",
                    "fs_main_premultiplied",
                    BlendMode::Screen.to_wgpu_blend_state(),
                    self.mode.to_wgpu_state(),
                )
            }),
            _ => &self.pipeline,
        }
    }

    /// Returns the stencil-enabled pipeline variant for shader-composited CSS
    /// blend modes (`fs_main_blend` with `BlendState::REPLACE`), lazily compiled
    /// on first use.
    pub(crate) fn shader_blend_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.shader_blend_pipeline.get_or_init(|| {
            build_sdf_blend_pipeline(
                device,
                &self.pipeline_layout,
                &self.shader_module,
                self.surface_format,
                "SDF Pipeline (Stencil CSS Shader Blend)",
                "fs_main_blend",
                wgpu::BlendState::REPLACE,
                self.mode.to_wgpu_state(),
            )
        })
    }

    /// Returns the stencil mode this pipeline was created with.
    #[inline]
    pub fn mode(&self) -> StencilMode {
        self.mode
    }

    /// Returns the stencil reference value for `set_stencil_reference()`.
    #[inline]
    pub fn stencil_reference(&self) -> u32 {
        self.mode.reference()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_sdf_blend_pipeline(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    label: &str,
    fragment_entry: &str,
    blend: wgpu::BlendState,
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(QuadVertex::LAYOUT), Some(CompactInstance::LAYOUT)],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(blend),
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
        depth_stencil,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn build_sdf_stencil_variant(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    mode: StencilMode,
) -> SdfStencilPipeline {
    let is_write = matches!(mode, StencilMode::Write { .. });
    let (fragment_entry, color_writes) = if is_write {
        ("fs_stencil_write", wgpu::ColorWrites::empty())
    } else {
        ("fs_main", wgpu::ColorWrites::ALL)
    };

    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("SDF Pipeline (Stencil Variant)"),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(QuadVertex::LAYOUT), Some(CompactInstance::LAYOUT)],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: color_writes,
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
        depth_stencil: mode.to_wgpu_state(),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });

    SdfStencilPipeline {
        pipeline,
        mode,
        pipeline_layout: pipeline_layout.clone(),
        shader_module: shader.clone(),
        surface_format,
        additive_pipeline: OnceLock::new(),
        multiply_pipeline: OnceLock::new(),
        screen_pipeline: OnceLock::new(),
        shader_blend_pipeline: OnceLock::new(),
    }
}

fn build_sdf_mask_write_variant(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> SdfMaskWritePipeline {
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("SDF Pipeline (Mask Write)"),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(QuadVertex::LAYOUT), Some(CompactInstance::LAYOUT)],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_mask_write"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::R8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::RED,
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

    SdfMaskWritePipeline { pipeline }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stencil_mode_default() {
        let mode = StencilMode::default();
        assert_eq!(mode, StencilMode::Disabled);
    }

    #[test]
    fn stencil_mode_write() {
        let mode = StencilMode::write(42);
        assert_eq!(mode, StencilMode::Write { reference: 42 });
        assert_eq!(mode.reference(), 42);
    }

    #[test]
    fn stencil_mode_test_equal() {
        let mode = StencilMode::test_equal(1);
        assert_eq!(
            mode,
            StencilMode::Test {
                reference: 1,
                compare: StencilCompare::Equal
            }
        );
        assert_eq!(mode.reference(), 1);
    }

    #[test]
    fn stencil_mode_test_not_equal() {
        let mode = StencilMode::test_not_equal(5);
        assert_eq!(
            mode,
            StencilMode::Test {
                reference: 5,
                compare: StencilCompare::NotEqual
            }
        );
        assert_eq!(mode.reference(), 5);
    }

    #[test]
    fn stencil_mode_disabled_reference() {
        let mode = StencilMode::Disabled;
        assert_eq!(mode.reference(), 0);
    }

    #[test]
    fn stencil_mode_to_wgpu_state_disabled() {
        let mode = StencilMode::Disabled;
        assert!(mode.to_wgpu_state().is_none());
    }

    #[test]
    fn stencil_mode_to_wgpu_state_write() {
        let mode = StencilMode::write(1);
        let state = mode.to_wgpu_state().expect("should have stencil state");
        assert_eq!(state.format, wgpu::TextureFormat::Stencil8);
        assert_eq!(state.stencil.front.pass_op, wgpu::StencilOperation::Replace);
        assert_eq!(state.stencil.write_mask, 0xFF);
    }

    #[test]
    fn stencil_mode_to_wgpu_state_test() {
        let mode = StencilMode::test_equal(1);
        let state = mode.to_wgpu_state().expect("should have stencil state");
        assert_eq!(state.format, wgpu::TextureFormat::Stencil8);
        assert_eq!(state.stencil.front.compare, wgpu::CompareFunction::Equal);
        assert_eq!(state.stencil.write_mask, 0x00); // Don't write when testing
    }

    #[test]
    fn stencil_compare_default() {
        let compare = StencilCompare::default();
        assert_eq!(compare, StencilCompare::Always);
    }

    #[test]
    fn stencil_compare_to_wgpu() {
        assert_eq!(
            StencilCompare::Always.to_wgpu(),
            wgpu::CompareFunction::Always
        );
        assert_eq!(
            StencilCompare::Never.to_wgpu(),
            wgpu::CompareFunction::Never
        );
        assert_eq!(
            StencilCompare::Equal.to_wgpu(),
            wgpu::CompareFunction::Equal
        );
        assert_eq!(
            StencilCompare::NotEqual.to_wgpu(),
            wgpu::CompareFunction::NotEqual
        );
        assert_eq!(StencilCompare::Less.to_wgpu(), wgpu::CompareFunction::Less);
        assert_eq!(
            StencilCompare::LessEqual.to_wgpu(),
            wgpu::CompareFunction::LessEqual
        );
        assert_eq!(
            StencilCompare::Greater.to_wgpu(),
            wgpu::CompareFunction::Greater
        );
        assert_eq!(
            StencilCompare::GreaterEqual.to_wgpu(),
            wgpu::CompareFunction::GreaterEqual
        );
    }

    // --- SdfFrameUniforms tests ---

    #[test]
    fn frame_uniforms_size_matches_struct() {
        assert_eq!(
            SdfFrameUniforms::SIZE as usize,
            std::mem::size_of::<SdfFrameUniforms>()
        );
        assert_eq!(SdfFrameUniforms::SIZE, 48);
    }

    #[test]
    fn frame_uniforms_default() {
        let u = SdfFrameUniforms::default();
        assert_eq!(u.viewport_size, [800.0, 600.0]);
        assert_eq!(u.time, 0.0);
        assert_eq!(u.cursor_x, 0.0);
        assert_eq!(u.cursor_y, 0.0);
        assert_eq!(u.cursor_pressure, 1.0);
        assert_eq!(u.viewport_offset, [0.0, 0.0]);
    }

    #[test]
    fn frame_uniforms_without_cursor() {
        let u = SdfFrameUniforms::without_cursor([1920.0, 1080.0], 3.5);
        assert_eq!(u.viewport_size, [1920.0, 1080.0]);
        assert_eq!(u.time, 3.5);
        assert_eq!(u.cursor_x, 0.0);
        assert_eq!(u.cursor_y, 0.0);
        assert_eq!(u.cursor_pressure, 1.0);
    }

    #[test]
    fn frame_uniforms_new_without_cursor() {
        let u = SdfFrameUniforms::new([1280.0, 720.0], 1.0, None);
        assert_eq!(u.viewport_size, [1280.0, 720.0]);
        assert_eq!(u.time, 1.0);
        assert_eq!(u.cursor_x, 0.0);
        assert_eq!(u.cursor_y, 0.0);
        assert_eq!(u.cursor_pressure, 1.0);
    }

    #[test]
    fn frame_uniforms_new_with_cursor() {
        let cursor = CursorPosition::new();
        assert!(!cursor.is_active());
        let untouched = SdfFrameUniforms::new([800.0, 600.0], 1.0, Some(&cursor));
        assert!(!untouched.has_cursor());

        cursor.update(100.0, 200.0);
        assert!(cursor.is_active());
        let u = SdfFrameUniforms::new([800.0, 600.0], 2.0, Some(&cursor));
        assert_eq!(u.viewport_size, [800.0, 600.0]);
        assert_eq!(u.time, 2.0);
        assert_eq!(u.cursor_x, 100.0);
        assert_eq!(u.cursor_y, 200.0);
        assert!(u.has_cursor());

        cursor.clear();
        assert!(!cursor.is_active());
        let cleared = SdfFrameUniforms::new([800.0, 600.0], 3.0, Some(&cursor));
        assert!(!cleared.has_cursor());

        let at = CursorPosition::at(12.0, 34.0);
        assert!(at.is_active());
        let u_at = SdfFrameUniforms::new([800.0, 600.0], 4.0, Some(&at));
        assert!(u_at.has_cursor());
    }

    #[test]
    fn frame_uniforms_as_bytes_length() {
        let u = SdfFrameUniforms::default();
        assert_eq!(u.as_bytes().len(), 48);
    }

    #[test]
    fn frame_uniforms_as_bytes_roundtrip() {
        let original = SdfFrameUniforms::without_cursor([1920.0, 1080.0], 5.25);
        let bytes = original.as_bytes();
        let restored: &SdfFrameUniforms = bytemuck::from_bytes(bytes);
        assert_eq!(restored.viewport_size, original.viewport_size);
        assert_eq!(restored.time, original.time);
        assert_eq!(restored.cursor_x, original.cursor_x);
        assert_eq!(restored.cursor_y, original.cursor_y);
        assert_eq!(restored.cursor_pressure, original.cursor_pressure);
    }

    #[test]
    fn frame_uniforms_is_pod_and_zeroable() {
        // Verify zeroed is valid (Zeroable)
        let zeroed: SdfFrameUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.viewport_size, [0.0, 0.0]);
        assert_eq!(zeroed.time, 0.0);
        assert_eq!(zeroed.cursor_pressure, 0.0);
    }

    #[test]
    fn frame_uniforms_viewport_offset_defaults_to_zero() {
        let u = SdfFrameUniforms::without_cursor([800.0, 600.0], 0.0);
        assert_eq!(u.viewport_offset, [0.0, 0.0]);
    }

    #[test]
    fn frame_uniforms_viewport_offset_settable() {
        let mut u = SdfFrameUniforms::without_cursor([280.0, 280.0], 0.0);
        u.viewport_offset = [100.0, 200.0];
        assert_eq!(u.viewport_offset, [100.0, 200.0]);
        assert_eq!(u.viewport_size, [280.0, 280.0]);
    }

    #[test]
    fn frame_uniforms_viewport_offset_preserved_in_bytes() {
        let mut u = SdfFrameUniforms::without_cursor([512.0, 512.0], 1.5);
        u.viewport_offset = [150.0, 300.0];
        let bytes = u.as_bytes();
        let restored: &SdfFrameUniforms = bytemuck::from_bytes(bytes);
        assert_eq!(restored.viewport_offset, [150.0, 300.0]);
        assert_eq!(restored.viewport_size, [512.0, 512.0]);
        assert_eq!(restored.time, 1.5);
    }

    #[test]
    fn frame_uniforms_viewport_offset_at_correct_byte_offset() {
        // viewport_offset occupies bytes 24-31 (replaces former _padding)
        // Layout: viewport_size(8) + time(4) + cursor_x(4) + cursor_y(4) + cursor_pressure(4) = 24
        let mut u = SdfFrameUniforms::without_cursor([0.0, 0.0], 0.0);
        u.viewport_offset = [1.0, 2.0];
        let bytes = u.as_bytes();
        // Bytes 24-27 should be f32 1.0 = 0x3F800000
        let offset_x = f32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let offset_y = f32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
        assert_eq!(offset_x, 1.0);
        assert_eq!(offset_y, 2.0);
    }

    #[test]
    fn frame_uniforms_for_rtt_preserves_cursor_time_and_scale() {
        let cursor = CursorPosition::new();
        cursor.update_with_pressure(240.0, 180.0, 0.75);
        let base = SdfFrameUniforms::new([1600.0, 1200.0], 4.25, Some(&cursor))
            .with_debug_mode(2)
            .with_scale(2.0);
        let rtt = base.for_rtt([320.0, 240.0], [100.0, 50.0]);
        assert_eq!(rtt.viewport_size, [320.0, 240.0]);
        assert_eq!(rtt.viewport_offset, [100.0, 50.0]);
        assert_eq!(rtt.cursor_x, 240.0);
        assert_eq!(rtt.cursor_y, 180.0);
        assert_eq!(rtt.cursor_pressure, 0.75);
        assert_eq!(rtt.time, base.time);
        assert_eq!(rtt.scale, 2.0);
        assert_eq!(rtt.debug_mode, 2);
        assert_eq!(rtt.blend_space, base.blend_space);
        assert!(rtt.has_cursor());
        assert_eq!(rtt.flags, base.flags);
    }
}
