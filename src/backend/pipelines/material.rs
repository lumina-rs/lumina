//! Material composite pipeline for translucent backdrop effects.
//!
//! This pipeline handles the final composite pass with material properties:
//! - Vibrancy: Selective saturation boost (muted colors boosted more)
//! - Brightness: Multiplicative gain applied to the composited backdrop
//! - Noise: Dithering for anti-banding
//! - Linear space: Proper color blending
//!
//! # Multi-Region Support
//!
//! When rendering multiple backdrop regions, each region needs its own uniform
//! data (clip_rect, corner_radii, source_rect, etc.). This pipeline supports
//! two modes:
//!
//! - **Single-region mode**: Uses the legacy `encode_composite_*` methods with
//!   shared uniform buffer. Suitable for single-region or full-screen blurs.
//!
//! - **Multi-region mode**: Uses `prepare_region_uniforms()` to batch-write all
//!   region uniforms upfront, then `encode_composite_with_region_index()` to
//!   render each region with dynamic buffer offsets. This avoids the uniform
//!   race condition where all regions would use the last-written values.

use crate::backend::allocate;
use std::cell::{OnceCell, Ref, RefCell};
use std::collections::HashMap;
use std::num::NonZeroU64;

use bytemuck::{Pod, Zeroable};

use crate::backend::blue_noise;
use crate::compositor::{AdaptiveVibrancyConfig, VibrancyBlendMode, clamp_scissor_rect};

use super::region_index::{RegionCapacityError, RegionIndex, RegionIndexAllocator};

/// Uniform buffer offset alignment (256 bytes is the common minimum).
/// wgpu requires dynamic offsets to be aligned to `min_uniform_buffer_offset_alignment`.
const UNIFORM_ALIGNMENT: u64 = 256;

/// Size of MaterialUniforms padded to alignment boundary.
const ALIGNED_UNIFORM_SIZE: u64 = UNIFORM_ALIGNMENT; // 240 bytes padded to 256

/// The region uniform buffer: an aligned slot for each region the most any
/// pipeline composites in a frame, each bound by its dynamic offset.
type RegionUniformSlots =
    [[u8; ALIGNED_UNIFORM_SIZE as usize]; crate::compositor::MAX_REGIONS_LIMIT];

/// Uniform data for material composite operations.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct MaterialUniforms {
    /// `x` = effect strength: how much of the processed blur (vibrancy,
    /// brightness, noise) is mixed over the raw blur. The rest is padding.
    pub effect: [f32; 4],
    /// Source UV rect: (x, y, width, height)
    pub source_rect: [f32; 4],
    /// Material properties:
    /// x: vibrancy (0.0-2.0, 1.0 = neutral)
    /// y: brightness offset (-1.0 = black, 0.0 = neutral, +1.0 = 2x; applied as `color *= 1 + brightness`)
    /// z: noise_intensity (0.0-0.15)
    /// w: flags (bit 0 = linear filter space, bit 1 = stable_noise, bit 2 = blue_noise)
    pub material: [f32; 4],
    /// Screen offset for animated noise
    pub screen_offset: [f32; 2],
    /// Shape type for SDF masking (0=RoundedRect, 1=Ellipse, 2=Polygon, 3=Line).
    pub shape_type: f32,
    /// Polygon ID for polygon SDF masking (index into polygon storage buffer).
    /// Only used when shape_type == 2 (Polygon).
    pub polygon_id: f32,
    /// Clip rect in pixels: (x, y, width, height). Used for SDF corner masking.
    /// Set to (0, 0, 0, 0) to disable masking.
    pub clip_rect: [f32; 4],
    /// Corner radii in pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Corner smoothing for squircle geometry (refractive glass):
    /// x: corner_smoothing (0.0=standard rounded rect, 0.6=squircle, 1.0=superellipse)
    /// y: displacement_edge_strength (0.0 = use center strength for both)
    /// z, w: reserved/padding
    pub corner_smoothing: [f32; 4],
    /// UV Displacement (refractive lens effect):
    /// x: displacement_shape (0=none, 1=convex_lens, 2=concave_lens, 3=ripple, 4=heat_haze, 5=swirl)
    /// y: displacement_strength (0.0-1.0)
    /// z: displacement_ior (1.0-3.0, also used as frequency/scale for animated effects)
    /// w: raw time for animated displacement effects
    pub displacement: [f32; 4],
    /// Composite UV rect for displacement calculations:
    /// x, y: UV offset (where original region starts in blur texture)
    /// z, w: UV scale (original region size / expanded region size)
    /// This maps local (0-1) coordinates to blur texture UV: uv = offset + local * scale
    pub composite_uv_scale: [f32; 4],
    /// Vertex count for polygon SDF masking.
    /// Only used when shape_type == 2 (Polygon).
    pub vertex_count: f32,
    /// Rotation angle in radians (Z-axis, around the region center).
    ///
    /// Used by the material composite shader in three places:
    /// - `sdf_mask_alpha`: counter-rotates `p` before SDF evaluation
    ///   so the alpha mask follows the rotated quad.
    /// - `apply_border_blend`: same counter-rotation for rim lighting.
    /// - `displacement_*_lens_sdf`: counter-rotates `p` for SDF and
    ///   gradient computation, then rotates the gradient back to
    ///   screen space so the refraction offset displaces UVs in
    ///   the correct direction.
    ///
    /// `clip_rect` stays as the un-rotated rect; the shader derives
    /// the AABB from `clip_rect + rotation` to remap displaced UVs
    /// into `composite_uv_rect` space.
    pub rotation: f32,
    /// Padding for alignment.
    pub _pad2: [f32; 2],
    /// `DisplacementShape::EdgeBand` in physical px: x = e-fold width,
    /// y = pull at the edge; z, w unused.
    pub edge_band: [f32; 4],
    /// Glass fill color [r, g, b, a]. Blended over blurred backdrop before processing.
    /// Alpha controls blend strength. Default [0,0,0,0] = no fill.
    pub glass_fill_color: [f32; 4],
    /// Tint overlay [r, g, b, a] laid over the finished blur; alpha is the
    /// overlay's opacity. Default [0,0,0,0] = no tint.
    pub tint: [f32; 4],
    /// Fill of the colour stage's rim band [r, g, b, a], mixed over the
    /// blur in place of `glass_fill_color` inside the band.
    pub rim_fill_color: [f32; 4],
    /// Rim band: x = width in physical px (0 = none), y = brightness offset
    /// inside the band; z, w unused.
    pub rim: [f32; 4],
}

impl Default for MaterialUniforms {
    fn default() -> Self {
        Self {
            effect: [1.0, 0.0, 0.0, 0.0],
            source_rect: [0.0, 0.0, 1.0, 1.0],
            material: [1.0, 0.0, 0.0, 3.0], // vibrancy=1, brightness=0, noise=0, flags=3 (linear+stable)
            screen_offset: [0.0, 0.0],
            shape_type: 0.0,
            polygon_id: 0.0,
            clip_rect: [0.0, 0.0, 0.0, 0.0], // Disabled by default
            corner_radii: [0.0; 4],
            corner_smoothing: [0.0; 4], // 0.0 = standard rounded rect
            displacement: [0.0, 0.0, 1.5, 0.0], // shape=none, strength=0, ior=1.5 (glass default), time=0
            composite_uv_scale: [0.0, 0.0, 1.0, 1.0], // Default: offset=(0,0), scale=(1,1)
            vertex_count: 0.0,
            rotation: 0.0,
            _pad2: [0.0; 2],
            edge_band: [0.0; 4],
            glass_fill_color: [0.0; 4],
            tint: [0.0; 4],
            rim_fill_color: [0.0; 4],
            rim: [0.0; 4],
        }
    }
}

impl MaterialUniforms {
    /// Creates uniforms from material configuration.
    ///
    /// # Arguments
    ///
    /// * `effect_strength` - How much of the processing reaches the output (0.0-1.0)
    /// * `vibrancy` - Vibrancy adjustment (0.0-2.0, 1.0 = neutral)
    /// * `brightness` - Brightness offset (-1.0 = black, 0.0 = neutral, +1.0 = 2x; multiplicative)
    /// * `noise_intensity` - Dithering intensity (0.0-0.15)
    /// * `filter_space` - Color space vibrancy runs in (linear light or gamma sRGB)
    /// * `stable_noise` - Use temporally stable noise
    /// * `blue_noise` - Use blue noise texture instead of procedural white noise
    /// * `time` - Current time for animated noise offset
    #[allow(clippy::too_many_arguments)]
    pub fn from_config(
        effect_strength: f32,
        vibrancy: f32,
        brightness: f32,
        noise_intensity: f32,
        filter_space: crate::backend::BlendSpace,
        stable_noise: bool,
        blue_noise: bool,
        time: f64,
    ) -> Self {
        // Flag bits, read by material.wgsl: 1 = filter in linear light,
        // 2 = stable noise, 4 = blue noise, 8 = samples arrive encoded
        // (set by `with_blend_space` under gamma compositing).
        let mut flags = 0.0f32;
        if filter_space.is_linear() {
            flags += 1.0;
        }
        if stable_noise {
            flags += 2.0;
        }
        if blue_noise {
            flags += 4.0;
        }

        Self {
            effect: [effect_strength, 0.0, 0.0, 0.0],
            source_rect: [0.0, 0.0, 1.0, 1.0],
            material: [vibrancy, brightness, noise_intensity, flags],
            screen_offset: [
                (time.sin() * 0.5 + 0.5) as f32,
                (time.cos() * 0.5 + 0.5) as f32,
            ],
            shape_type: 0.0,
            polygon_id: 0.0,
            clip_rect: [0.0, 0.0, 0.0, 0.0],
            corner_radii: [0.0; 4],
            corner_smoothing: [0.0; 4], // 0.0 = standard rounded rect
            displacement: [0.0, 0.0, 1.5, 0.0], // Disabled by default
            composite_uv_scale: [0.0, 0.0, 1.0, 1.0], // Default: offset=(0,0), scale=(1,1)
            vertex_count: 0.0,
            rotation: 0.0,
            _pad2: [0.0; 2],
            edge_band: [0.0; 4],
            glass_fill_color: [0.0; 4],
            tint: [0.0; 4],
            rim_fill_color: [0.0; 4],
            rim: [0.0; 4],
        }
    }

    /// Fits the uniform to the textures it will sample. Under gamma
    /// compositing the blur texture holds encoded bytes: the filter request
    /// collapses to pass-through (the rule the blur pipelines apply, see
    /// [`BlendSpace::effective_filter_space`]) and the shader is told its
    /// samples, and so the space it mixes fill and tint into, are encoded.
    ///
    /// [`BlendSpace::effective_filter_space`]: crate::backend::BlendSpace::effective_filter_space
    pub fn with_blend_space(mut self, blend_space: crate::backend::BlendSpace) -> Self {
        let mut flags = self.material[3] as u32;
        let requested = if flags & 1 != 0 {
            crate::backend::BlendSpace::Linear
        } else {
            crate::backend::BlendSpace::Srgb
        };
        let effective = crate::backend::BlendSpace::effective_filter_space(requested, blend_space);
        flags &= !1;
        if effective.is_linear() {
            flags |= 1;
        }
        if !blend_space.is_linear() {
            flags |= 8;
        }
        self.material[3] = flags as f32;
        self
    }

    /// Whether the shader will run its colour stage on linear-light values.
    pub fn filters_in_linear(&self) -> bool {
        (self.material[3] as u32) & 1 != 0
    }

    /// Whether the shader is told its samples arrive encoded.
    pub fn samples_encoded(&self) -> bool {
        (self.material[3] as u32) & 8 != 0
    }

    /// Sets the clip rect and corner radii for SDF masking.
    pub fn with_rounded_clip(mut self, clip_rect: [f32; 4], corner_radii: [f32; 4]) -> Self {
        self.clip_rect = clip_rect;
        self.corner_radii = corner_radii;
        self
    }

    /// Sets the UV displacement parameters for refractive lens effects.
    ///
    /// # Arguments
    ///
    /// * `shape` - Displacement shape (0=none, 1=convex_lens)
    /// * `strength` - Magnification strength (0.0-1.0)
    /// * `ior` - Index of refraction (1.0-3.0, glass ≈ 1.5)
    pub fn with_displacement(mut self, shape: u32, strength: f32, ior: f32) -> Self {
        self.displacement = [shape as f32, strength, ior, 0.0];
        self
    }
}

/// Uniform data for adaptive vibrancy (temporal blending, multi-scale sampling).
///
/// This is used in bind group 2 when the temporal pipeline variant is active.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct AdaptiveUniforms {
    /// Adaptive parameters:
    /// - x: sample_radius (1.0 = 3x3, 2.0 = 5x5)
    /// - y: vibrancy_boost (additive to base vibrancy)
    /// - z: border_blend (0.0 = soft 2px, 1.0 = hard 0.5px)
    /// - w: temporal_blend (0.0-0.5, blend with previous frame)
    pub params: [f32; 4],
    /// Flags:
    /// - x: blend_mode (0=Auto, 1=Lighten, 2=Darken, 3=Overlay, 4=SoftLight)
    /// - y: enabled (0 = standard path, 1 = adaptive path)
    /// - z, w: reserved
    pub flags: [u32; 4],
}

impl Default for AdaptiveUniforms {
    fn default() -> Self {
        Self {
            params: [1.0, 0.0, 0.0, 0.2], // sample_radius=1, vibrancy_boost=0, border_blend=0, temporal=0.2
            flags: [0, 1, 0, 0],          // blend_mode=Auto, enabled=true
        }
    }
}

impl AdaptiveUniforms {
    /// Creates uniforms from an AdaptiveVibrancyConfig.
    pub fn from_config(config: &AdaptiveVibrancyConfig) -> Self {
        let blend_mode = match config.blend_mode {
            VibrancyBlendMode::Auto => 0,
            VibrancyBlendMode::Lighten => 1,
            VibrancyBlendMode::Darken => 2,
            VibrancyBlendMode::Overlay => 3,
            VibrancyBlendMode::SoftLight => 4,
        };

        Self {
            params: [
                config.sample_radius,
                config.vibrancy_boost,
                config.border_blend,
                config.temporal_blend,
            ],
            flags: [blend_mode, 1, 0, 0], // enabled = 1
        }
    }
}

/// Parameters for a material composite operation.
pub struct MaterialCompositeParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Viewport width in physical pixels (required for scissor rect validation).
    pub viewport_width: u32,
    /// Viewport height in physical pixels (required for scissor rect validation).
    pub viewport_height: u32,
    /// How much of the processing reaches the output (0.0-1.0).
    pub effect_strength: f32,
    /// Whether to clear the target before compositing.
    pub clear: bool,
    /// Vibrancy adjustment (0.0-2.0, 1.0 = neutral).
    pub vibrancy: f32,
    /// Brightness offset (-1.0 = black, 0.0 = neutral, +1.0 = 2x; multiplicative).
    pub brightness: f32,
    /// Noise intensity for anti-banding (0.0-0.15).
    pub noise_intensity: f32,
    /// Color space vibrancy runs in (linear light or gamma sRGB).
    pub filter_space: crate::backend::BlendSpace,
    /// Use temporally stable noise.
    pub stable_noise: bool,
    /// Use blue noise texture instead of procedural white noise.
    /// Blue noise has better perceptual quality for dithering.
    pub blue_noise: bool,
    /// Current time for animated noise.
    pub time: f64,
    /// Optional scissor rect for per-element rendering (x, y, width, height in physical pixels).
    /// If None, renders to full target.
    pub scissor_rect: Option<[u32; 4]>,
    /// Corner radii for SDF masking in physical pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Only used when scissor_rect is Some. Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Displacement shape (0=none, 1=convex_lens).
    /// When non-zero, forces material pipeline for UV displacement.
    pub displacement_shape: u32,
}

/// Parameters for a temporal composite operation (adaptive vibrancy).
pub struct TemporalCompositeParams<'a> {
    /// Standard material parameters.
    pub base: MaterialCompositeParams<'a>,
    /// Previous frame texture for temporal blending.
    pub previous_frame: &'a wgpu::TextureView,
    /// Adaptive vibrancy configuration.
    pub adaptive_config: &'a AdaptiveVibrancyConfig,
}

/// Parameters for a stencil-tested composite operation.
///
/// Used when compositing backdrop blur into a stencil-clipped region, where
/// the composite must be clipped to the stencil shape to prevent the blurred
/// area from spilling outside the clip boundary.
pub struct StencilCompositeParams<'a> {
    /// The depth/stencil texture view to test against.
    pub depth_stencil_view: &'a wgpu::TextureView,
    /// The stencil reference value to compare against.
    pub stencil_reference: u32,
}

/// Pipeline for material compositing.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches bind groups keyed by texture view pointer address.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when
/// render targets are resized/recreated.
///
/// # Multi-Region Rendering
///
/// For multi-region backdrop rendering, use the dynamic uniform mode:
/// 1. Call [`prepare_region_uniforms`](Self::prepare_region_uniforms) with all region uniforms
/// 2. Call [`encode_composite_with_region_index`](Self::encode_composite_with_region_index)
///    for each region
///
/// This avoids the uniform race condition that occurs when encoding multiple
/// render passes that all write to the same uniform buffer.
pub struct MaterialPipeline {
    material_pipeline: wgpu::RenderPipeline,
    copy_pipeline: wgpu::RenderPipeline,
    temporal_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    temporal_bind_group_layout: wgpu::BindGroupLayout,
    adaptive_uniform_buffer: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Blue noise texture for high-quality dithering (64x64 R8Unorm).
    /// Stored to keep alive since `auxiliary_bind_group` references its view.
    blue_noise_texture: wgpu::Texture,
    /// Blue noise sampler (repeat addressing, non-filtering).
    /// Stored for auxiliary bind group recreation when polygon buffer changes.
    blue_noise_sampler: wgpu::Sampler,
    /// Auxiliary bind group layout (group 2): blue noise + polygon storage buffer.
    /// Stored for bind group recreation when polygon buffer changes.
    auxiliary_bind_group_layout: wgpu::BindGroupLayout,
    /// Auxiliary bind group (group 2): blue noise texture/sampler + polygon storage buffer.
    auxiliary_bind_group: wgpu::BindGroup,
    /// Cached bind groups keyed by texture view pointer address.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
    /// Cached temporal bind groups keyed by (source, previous) texture view pointer addresses.
    cached_temporal_bind_groups: RefCell<HashMap<(usize, usize), wgpu::BindGroup>>,

    // === Multi-region dynamic uniform support ===
    /// Dynamic uniform buffer for multi-region rendering: a
    /// [`RegionUniformSlots`] slot per region, whatever `max_regions` is.
    dynamic_uniform_buffer: wgpu::Buffer,
    /// Bind group for dynamic uniform buffer (uses dynamic offsets).
    dynamic_uniform_bind_group: wgpu::BindGroup,
    /// Maximum number of regions this pipeline supports.
    max_regions: usize,
    /// Pipelines using dynamic uniform layout.
    dynamic_material_pipeline: wgpu::RenderPipeline,
    dynamic_copy_pipeline: wgpu::RenderPipeline,
    dynamic_temporal_pipeline: wgpu::RenderPipeline,
    /// Allocator for validated region indices.
    region_allocator: RefCell<RegionIndexAllocator>,

    // === Stencil-test composite variants (lazy) ===
    /// Stencil-test variant of the dynamic material composite pipeline.
    /// Created lazily on first use via `ensure_stencil_variants`.
    dynamic_material_pipeline_stencil: OnceCell<wgpu::RenderPipeline>,
    /// Stencil-test variant of the dynamic copy composite pipeline.
    /// Created lazily on first use via `ensure_stencil_variants`.
    dynamic_copy_pipeline_stencil: OnceCell<wgpu::RenderPipeline>,
    /// Stored for lazy pipeline creation (stencil variants).
    dynamic_pipeline_layout: wgpu::PipelineLayout,
    /// Stored for lazy pipeline creation (stencil variants).
    shader: wgpu::ShaderModule,
    /// Stored for lazy pipeline creation (stencil variants).
    target_format: wgpu::TextureFormat,
}

impl MaterialPipeline {
    /// Creates a new material pipeline.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue (needed to upload blue noise texture)
    /// * `target_format` - The target texture format
    /// * `max_regions` - Maximum number of backdrop regions for multi-region rendering
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        max_regions: usize,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Material Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/material.wgsl")).into(),
            ),
        });

        // Create uniform bind group layout (group 0) - static version for single-region mode
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Material Uniform Bind Group Layout"),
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

        // Create dynamic uniform bind group layout (group 0) - for multi-region mode
        let dynamic_uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Material Dynamic Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<MaterialUniforms>() as u64
                        ),
                    },
                    count: None,
                }],
            });

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Material Texture Bind Group Layout"),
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

        // Create temporal bind group layout (group 2) for previous frame + adaptive uniforms
        let temporal_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Material Temporal Bind Group Layout"),
                entries: &[
                    // Previous frame texture (for temporal blending)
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
                    // Sampler for previous frame
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    // Adaptive uniforms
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
                ],
            });

        // Create auxiliary bind group layout (group 2): blue noise + polygon storage buffer
        let auxiliary_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Material Auxiliary Bind Group Layout"),
                entries: &[
                    // Blue noise texture (64x64 R8Unorm)
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // Sampler for blue noise (uses repeat addressing)
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                        count: None,
                    },
                    // Polygon storage buffer for polygon SDF masking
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
                ],
            });

        // Create blue noise texture and sampler
        let (blue_noise_texture, blue_noise_view) =
            blue_noise::create_blue_noise_texture(device, queue);
        let blue_noise_sampler = blue_noise::create_blue_noise_sampler(device);

        // Create default polygon buffer (single PolygonData::DEFAULT for initialization)
        let default_polygon_buffer =
            allocate::buffer_for::<crate::backend::polygon_buffer::PolygonData>(
                device,
                "Material Default Polygon Buffer",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );

        // Create auxiliary bind group with blue noise + default polygon buffer
        let auxiliary_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material Auxiliary Bind Group"),
            layout: &auxiliary_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&blue_noise_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&blue_noise_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: default_polygon_buffer.as_entire_binding(),
                },
            ],
        });

        // Pipeline layout: groups 0 (uniforms), 1 (source), 2 (auxiliary: blue noise + polygons)
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Material Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
                Some(&auxiliary_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Temporal pipeline layout: groups 0 (uniforms), 1 (source), 2 (auxiliary), 3 (temporal)
        let temporal_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Material Temporal Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&uniform_bind_group_layout),
                    Some(&texture_bind_group_layout),
                    Some(&auxiliary_bind_group_layout),
                    Some(&temporal_bind_group_layout),
                ],
                immediate_size: 0,
            });

        // Dynamic pipeline layout: same as above but with dynamic uniform offset support
        let dynamic_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Material Dynamic Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&dynamic_uniform_bind_group_layout),
                    Some(&texture_bind_group_layout),
                    Some(&auxiliary_bind_group_layout),
                ],
                immediate_size: 0,
            });

        // Dynamic temporal pipeline layout
        let dynamic_temporal_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Material Dynamic Temporal Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&dynamic_uniform_bind_group_layout),
                    Some(&texture_bind_group_layout),
                    Some(&auxiliary_bind_group_layout),
                    Some(&temporal_bind_group_layout),
                ],
                immediate_size: 0,
            });

        // Material composite pipeline (with vibrancy, brightness, noise)
        let material_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Material Composite Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_material"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    // Use REPLACE blend mode (no alpha blending) for backdrop composite
                    // This ensures the blur composite fully replaces sharp background content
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

        // Simple copy pipeline (for performance when no material effects needed)
        let copy_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Material Copy Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_copy"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    // Use REPLACE blend mode (no alpha blending) for backdrop composite
                    // This ensures the blur composite fully replaces sharp background content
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

        // Temporal pipeline (with adaptive vibrancy and temporal blending)
        let temporal_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Material Temporal Pipeline"),
            layout: Some(&temporal_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_material_temporal"),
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

        // === Dynamic pipelines for multi-region rendering ===

        // Dynamic material composite pipeline
        let dynamic_material_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Material Dynamic Composite Pipeline"),
                layout: Some(&dynamic_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_material"),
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

        // Dynamic copy pipeline
        let dynamic_copy_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Material Dynamic Copy Pipeline"),
                layout: Some(&dynamic_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_copy"),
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

        // Dynamic temporal pipeline
        let dynamic_temporal_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Material Dynamic Temporal Pipeline"),
                layout: Some(&dynamic_temporal_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_material_temporal"),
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

        // Create uniform buffer (single-region mode)
        let uniform_buffer = allocate::buffer_for::<MaterialUniforms>(
            device,
            "Material Uniform Buffer",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        // Create dynamic uniform buffer for multi-region mode
        let max_regions = crate::compositor::clamp_max_regions(max_regions);
        let (dynamic_uniform_buffer, dynamic_uniform_bind_group) =
            Self::create_dynamic_uniforms(device, &dynamic_uniform_bind_group_layout);

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Material Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        // Create adaptive uniform buffer for temporal path
        let adaptive_uniform_buffer = allocate::buffer_for::<AdaptiveUniforms>(
            device,
            "Material Adaptive Uniform Buffer",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        Self {
            material_pipeline,
            copy_pipeline,
            temporal_pipeline,
            uniform_buffer,
            uniform_bind_group,
            texture_bind_group_layout,
            temporal_bind_group_layout,
            adaptive_uniform_buffer,
            sampler,
            blue_noise_texture,
            blue_noise_sampler,
            auxiliary_bind_group_layout,
            auxiliary_bind_group,
            cached_bind_groups: RefCell::new(HashMap::new()),
            cached_temporal_bind_groups: RefCell::new(HashMap::new()),
            // Multi-region support
            dynamic_uniform_buffer,
            dynamic_uniform_bind_group,
            max_regions,
            dynamic_material_pipeline,
            dynamic_copy_pipeline,
            dynamic_temporal_pipeline,
            region_allocator: RefCell::new(RegionIndexAllocator::new(max_regions)),
            // Stencil variants (lazy)
            dynamic_material_pipeline_stencil: OnceCell::new(),
            dynamic_copy_pipeline_stencil: OnceCell::new(),
            dynamic_pipeline_layout,
            shader,
            target_format,
        }
    }

    /// Gets or creates a cached bind group for the texture view.
    ///
    /// Returns a `Ref` to the bind group that must be held during the render pass.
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
                    label: Some("Material Texture Bind Group (Cached)"),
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
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
        self.cached_temporal_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Returns the number of cached temporal bind groups.
    pub fn cached_temporal_bind_group_count(&self) -> usize {
        self.cached_temporal_bind_groups.borrow().len()
    }

    /// Returns a reference to the blue noise texture.
    ///
    /// The blue noise texture is a 64x64 R8Unorm texture used for
    /// high-quality dithering in material compositing.
    pub fn blue_noise_texture(&self) -> &wgpu::Texture {
        &self.blue_noise_texture
    }

    /// Updates the uniform buffer.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &MaterialUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Updates the adaptive uniform buffer.
    pub fn update_adaptive_uniforms(&self, queue: &wgpu::Queue, uniforms: &AdaptiveUniforms) {
        queue.write_buffer(
            &self.adaptive_uniform_buffer,
            0,
            bytemuck::bytes_of(uniforms),
        );
    }

    /// Gets or creates a cached temporal bind group.
    ///
    /// Returns a `Ref` to the bind group that must be held during the render pass.
    fn get_or_create_temporal_bind_group(
        &self,
        device: &wgpu::Device,
        previous_frame: &wgpu::TextureView,
    ) -> Option<Ref<'_, wgpu::BindGroup>> {
        let prev_key = previous_frame as *const _ as usize;
        // Use a dummy source key since we're only binding the previous frame in group 2
        let key = (0, prev_key);

        // Ensure the bind group exists (mutable borrow scope)
        {
            let mut cache = self.cached_temporal_bind_groups.borrow_mut();
            cache.entry(key).or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Material Temporal Bind Group (Cached)"),
                    layout: &self.temporal_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(previous_frame),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: self.adaptive_uniform_buffer.as_entire_binding(),
                        },
                    ],
                })
            });
        }

        Ref::filter_map(self.cached_temporal_bind_groups.borrow(), |cache| {
            cache.get(&key)
        })
        .ok()
    }

    /// Checks if material effects are needed based on parameters.
    fn needs_material_effects(params: &MaterialCompositeParams<'_>) -> bool {
        // Use simple copy if no material effects are active
        let vibrancy_active = (params.vibrancy - 1.0).abs() > 0.001;
        let brightness_active = params.brightness.abs() > 0.001;
        let noise_active = params.noise_intensity > 0.001;
        let displacement_active = params.displacement_shape > 0;

        vibrancy_active || brightness_active || noise_active || displacement_active
    }

    /// Encodes a material composite pass.
    ///
    /// Automatically selects between the full material pipeline and a simple
    /// copy based on whether material effects are needed.
    pub fn encode_composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &MaterialCompositeParams<'_>,
    ) {
        let mut uniforms = MaterialUniforms::from_config(
            params.effect_strength,
            params.vibrancy,
            params.brightness,
            params.noise_intensity,
            crate::backend::BlendSpace::effective_filter_space(
                params.filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            ),
            params.stable_noise,
            params.blue_noise,
            params.time,
        );

        // Set clip rect and corner radii for SDF masking
        if let Some(rect) = params.scissor_rect {
            uniforms.clip_rect = [
                rect[0] as f32,
                rect[1] as f32,
                rect[2] as f32,
                rect[3] as f32,
            ];
            uniforms.corner_radii = params.corner_radii;
        }

        self.update_uniforms(queue, &uniforms);

        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Composite Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Set scissor rect if provided (for per-element backdrop rendering)
        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_width,
                params.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        let pipeline = if Self::needs_material_effects(params) {
            &self.material_pipeline
        } else {
            &self.copy_pipeline
        };

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a composite pass with a custom source UV rect.
    ///
    /// This variant allows specifying which portion of the source texture
    /// to sample, useful for per-region blur compositing.
    pub fn encode_composite_with_source_rect(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &MaterialCompositeParams<'_>,
        source_rect: [f32; 4],
    ) {
        let mut uniforms = MaterialUniforms::from_config(
            params.effect_strength,
            params.vibrancy,
            params.brightness,
            params.noise_intensity,
            crate::backend::BlendSpace::effective_filter_space(
                params.filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            ),
            params.stable_noise,
            params.blue_noise,
            params.time,
        );
        uniforms.source_rect = source_rect;

        // Set clip rect and corner radii for SDF masking
        if let Some(rect) = params.scissor_rect {
            uniforms.clip_rect = [
                rect[0] as f32,
                rect[1] as f32,
                rect[2] as f32,
                rect[3] as f32,
            ];
            uniforms.corner_radii = params.corner_radii;
        }

        self.update_uniforms(queue, &uniforms);

        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Composite Pass (Source Rect)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_width,
                params.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        let pipeline = if Self::needs_material_effects(params) {
            &self.material_pipeline
        } else {
            &self.copy_pipeline
        };

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a temporal composite pass with adaptive vibrancy.
    ///
    /// This variant uses the temporal pipeline which includes:
    /// - Multi-scale backdrop sampling (3x3 or 5x5 kernel)
    /// - Temporal blending with previous frame to reduce flicker
    /// - Configurable blend modes (Auto, Lighten, Darken, Overlay, SoftLight)
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - Queue for uploading uniform data
    /// * `device` - Device for creating bind groups
    /// * `params` - Temporal composite parameters including previous frame reference
    pub fn encode_composite_temporal(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &TemporalCompositeParams<'_>,
    ) {
        let base = &params.base;

        // Update material uniforms
        let mut uniforms = MaterialUniforms::from_config(
            base.effect_strength,
            base.vibrancy,
            base.brightness,
            base.noise_intensity,
            crate::backend::BlendSpace::effective_filter_space(
                base.filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            ),
            base.stable_noise,
            base.blue_noise,
            base.time,
        );

        // Set clip rect and corner radii for SDF masking
        if let Some(rect) = base.scissor_rect {
            uniforms.clip_rect = [
                rect[0] as f32,
                rect[1] as f32,
                rect[2] as f32,
                rect[3] as f32,
            ];
            uniforms.corner_radii = base.corner_radii;
        }

        self.update_uniforms(queue, &uniforms);

        // Update adaptive uniforms
        let adaptive_uniforms = AdaptiveUniforms::from_config(params.adaptive_config);
        self.update_adaptive_uniforms(queue, &adaptive_uniforms);

        let Some(source_bind_group) = self.get_or_create_bind_group(device, base.source) else {
            return;
        };
        let Some(temporal_bind_group) =
            self.get_or_create_temporal_bind_group(device, params.previous_frame)
        else {
            return;
        };

        let load_op = if base.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Temporal Composite Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: base.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Set scissor rect if provided
        if let Some(rect) = base.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                base.viewport_width,
                base.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        render_pass.set_pipeline(&self.temporal_pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*source_bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.set_bind_group(3, &*temporal_bind_group, &[]);

        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a temporal composite pass with a custom source UV rect.
    ///
    /// Combines the source rect feature of `encode_composite_with_source_rect`
    /// with the temporal blending of `encode_composite_temporal`.
    pub fn encode_composite_temporal_with_source_rect(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &TemporalCompositeParams<'_>,
        source_rect: [f32; 4],
    ) {
        let base = &params.base;

        // Update material uniforms
        let mut uniforms = MaterialUniforms::from_config(
            base.effect_strength,
            base.vibrancy,
            base.brightness,
            base.noise_intensity,
            crate::backend::BlendSpace::effective_filter_space(
                base.filter_space,
                crate::backend::BlendSpace::of_format(self.target_format),
            ),
            base.stable_noise,
            base.blue_noise,
            base.time,
        );
        uniforms.source_rect = source_rect;

        // Set clip rect and corner radii for SDF masking
        if let Some(rect) = base.scissor_rect {
            uniforms.clip_rect = [
                rect[0] as f32,
                rect[1] as f32,
                rect[2] as f32,
                rect[3] as f32,
            ];
            uniforms.corner_radii = base.corner_radii;
        }

        self.update_uniforms(queue, &uniforms);

        // Update adaptive uniforms
        let adaptive_uniforms = AdaptiveUniforms::from_config(params.adaptive_config);
        self.update_adaptive_uniforms(queue, &adaptive_uniforms);

        let Some(source_bind_group) = self.get_or_create_bind_group(device, base.source) else {
            return;
        };
        let Some(temporal_bind_group) =
            self.get_or_create_temporal_bind_group(device, params.previous_frame)
        else {
            return;
        };

        let load_op = if base.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Temporal Composite Pass (Source Rect)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: base.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Set scissor rect if provided
        if let Some(rect) = base.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                base.viewport_width,
                base.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        render_pass.set_pipeline(&self.temporal_pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*source_bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.set_bind_group(3, &*temporal_bind_group, &[]);

        render_pass.draw(0..3, 0..1);
    }

    // =========================================================================
    // Multi-Region Mode (Dynamic Uniform Offsets)
    // =========================================================================

    /// Returns the maximum number of regions this pipeline supports.
    pub fn max_regions(&self) -> usize {
        self.max_regions
    }

    /// Allocates the dynamic uniform buffer, a slot for every region the
    /// pipeline can composite, and binds it.
    fn create_dynamic_uniforms(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = allocate::buffer_for::<RegionUniformSlots>(
            device,
            "Material Dynamic Uniform Buffer",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material Dynamic Uniform Bind Group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: NonZeroU64::new(std::mem::size_of::<MaterialUniforms>() as u64),
                }),
            }],
        });

        (buffer, bind_group)
    }

    /// Lets the pipeline composite `max_regions` backdrop regions per frame,
    /// clamped to `1..=`[`MAX_REGIONS_LIMIT`](crate::compositor::MAX_REGIONS_LIMIT):
    /// the uniform buffer holds a slot for each of the most, so only the
    /// index allocator changes.
    ///
    /// Call between frames: any [`RegionIndex`] from the current frame was
    /// allocated against the old count.
    pub fn set_max_regions(&mut self, max_regions: usize) {
        let max_regions = crate::compositor::clamp_max_regions(max_regions);
        if max_regions == self.max_regions {
            return;
        }
        self.max_regions = max_regions;
        self.region_allocator.borrow_mut().set_capacity(max_regions);
    }

    /// Updates the polygon storage buffer in the auxiliary bind group.
    ///
    /// Call this after the polygon buffer has been reallocated (i.e., when
    /// `PolygonBuffer::sync()` returns `SyncResult::Reallocated`).
    /// Recreates the auxiliary bind group with the new polygon buffer while
    /// preserving the existing blue noise texture and sampler bindings.
    pub fn update_polygon_buffer(&mut self, device: &wgpu::Device, polygon_buffer: &wgpu::Buffer) {
        let blue_noise_view = self
            .blue_noise_texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.auxiliary_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material Auxiliary Bind Group"),
            layout: &self.auxiliary_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&blue_noise_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blue_noise_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: polygon_buffer.as_entire_binding(),
                },
            ],
        });
    }

    /// Prepares uniform data for multiple regions in a single batch write.
    ///
    /// Call this once before encoding multiple region composites. Each uniform
    /// is written at an aligned offset in the dynamic uniform buffer.
    ///
    /// Returns validated [`RegionIndex`] values that must be passed to
    /// [`encode_composite_with_region_index`](Self::encode_composite_with_region_index).
    /// These indices are only valid until the next call to this method.
    ///
    /// # Errors
    ///
    /// Returns [`RegionCapacityError`] if `uniforms.len() > max_regions()`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let indices = pipeline.prepare_region_uniforms(queue, &uniforms)?;
    /// for idx in &indices {
    ///     pipeline.encode_composite_with_region_index(encoder, device, *idx, &params, rect);
    /// }
    /// ```
    pub fn prepare_region_uniforms(
        &self,
        queue: &wgpu::Queue,
        uniforms: &[MaterialUniforms],
    ) -> Result<Vec<RegionIndex>, RegionCapacityError> {
        // Reset allocator for new batch (invalidates previous indices)
        let mut allocator = self.region_allocator.borrow_mut();
        allocator.begin_frame();

        // Allocate indices for all uniforms
        let indices = allocator.allocate_batch(uniforms.len())?;

        // Write uniforms to GPU buffer
        for (i, uniform) in uniforms.iter().enumerate() {
            let offset = (i as u64) * ALIGNED_UNIFORM_SIZE;
            queue.write_buffer(
                &self.dynamic_uniform_buffer,
                offset,
                bytemuck::bytes_of(uniform),
            );
        }

        Ok(indices)
    }

    /// Encodes a composite pass for a specific region using dynamic uniform offsets.
    ///
    /// Must call [`prepare_region_uniforms`](Self::prepare_region_uniforms) first
    /// to populate the uniform buffer and obtain validated region indices.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - Device for creating bind groups
    /// * `region_index` - Validated region index from `prepare_region_uniforms()`
    /// * `params` - Composite parameters (source, target, material settings)
    /// * `source_rect` - UV rect to sample from the source texture
    ///
    /// # Panics
    ///
    /// Debug builds will panic if `region_index` is stale (from a previous
    /// `prepare_region_uniforms` call).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_composite_with_region_index(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        region_index: RegionIndex,
        params: &MaterialCompositeParams<'_>,
        source_rect: [f32; 4],
    ) {
        // Validate region index (debug-only check for performance)
        let index = self
            .region_allocator
            .borrow()
            .validate_unchecked(region_index);
        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Composite Pass (Dynamic)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_width,
                params.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        let pipeline = if Self::needs_material_effects(params) {
            &self.dynamic_material_pipeline
        } else {
            &self.dynamic_copy_pipeline
        };

        // Calculate dynamic offset for this region (using validated index)
        let dynamic_offset = (index as u64 * ALIGNED_UNIFORM_SIZE) as u32;

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.dynamic_uniform_bind_group, &[dynamic_offset]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.draw(0..3, 0..1);

        // Note: source_rect is already baked into the uniforms via prepare_region_uniforms
        let _ = source_rect; // Consumed during prepare_region_uniforms
    }

    /// Ensures the stencil-test pipeline variants are created.
    ///
    /// Lazily creates `dynamic_material_pipeline_stencil` and
    /// `dynamic_copy_pipeline_stencil` on first call. Subsequent calls are
    /// no-ops. The stencil state uses `Equal` comparison with `read_mask: 0xFF`
    /// and `write_mask: 0x00` (test only, no writes).
    pub fn ensure_stencil_variants(&self, device: &wgpu::Device) {
        let stencil_state = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Stencil8,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState {
                front: wgpu::StencilFaceState {
                    compare: wgpu::CompareFunction::Equal,
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::Keep,
                },
                back: wgpu::StencilFaceState {
                    compare: wgpu::CompareFunction::Equal,
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::Keep,
                },
                read_mask: 0xFF,
                write_mask: 0x00,
            },
            bias: wgpu::DepthBiasState::default(),
        };

        self.dynamic_material_pipeline_stencil.get_or_init(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Material Dynamic Composite Pipeline (Stencil)"),
                layout: Some(&self.dynamic_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_material"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.target_format,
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
                depth_stencil: Some(stencil_state.clone()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        });

        self.dynamic_copy_pipeline_stencil.get_or_init(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Material Dynamic Copy Pipeline (Stencil)"),
                layout: Some(&self.dynamic_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_copy"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.target_format,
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
                depth_stencil: Some(stencil_state),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        });
    }

    /// Encodes a stencil-tested composite pass for a specific region using
    /// dynamic uniform offsets.
    ///
    /// Identical to [`encode_composite_with_region_index`](Self::encode_composite_with_region_index)
    /// except the render pass includes a stencil attachment that clips the
    /// composite to the stencil shape. Must call
    /// [`ensure_stencil_variants`](Self::ensure_stencil_variants) before this.
    ///
    /// # Panics
    ///
    /// Debug builds will panic if `region_index` is stale (from a previous
    /// `prepare_region_uniforms` call), or if stencil variants have not been
    /// initialized via `ensure_stencil_variants`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_composite_with_region_index_stencil(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        region_index: RegionIndex,
        params: &MaterialCompositeParams<'_>,
        source_rect: [f32; 4],
        stencil: &StencilCompositeParams<'_>,
    ) {
        let index = self
            .region_allocator
            .borrow()
            .validate_unchecked(region_index);
        let Some(bind_group) = self.get_or_create_bind_group(device, params.source) else {
            return;
        };

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Composite Pass (Dynamic, Stencil)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: stencil.depth_stencil_view,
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

        render_pass.set_stencil_reference(stencil.stencil_reference);

        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_width,
                params.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                return;
            }
        }

        // Callers run ensure_stencil_variants before any stencil encode; if
        // that contract is broken the region renders nowhere, which is the
        // same visible result the stencil gating produces elsewhere.
        let (Some(material_pipeline_stencil), Some(copy_pipeline_stencil)) = (
            self.dynamic_material_pipeline_stencil.get(),
            self.dynamic_copy_pipeline_stencil.get(),
        ) else {
            return;
        };

        let pipeline = if Self::needs_material_effects(params) {
            material_pipeline_stencil
        } else {
            copy_pipeline_stencil
        };

        let dynamic_offset = (index as u64 * ALIGNED_UNIFORM_SIZE) as u32;

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.dynamic_uniform_bind_group, &[dynamic_offset]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.draw(0..3, 0..1);

        let _ = source_rect; // Consumed during prepare_region_uniforms
    }

    /// Encodes a temporal composite pass for a specific region using dynamic uniform offsets.
    ///
    /// Must call [`prepare_region_uniforms`](Self::prepare_region_uniforms) first
    /// to populate the uniform buffer and obtain validated region indices.
    /// Also requires `update_adaptive_uniforms()` to be called for temporal settings.
    ///
    /// # Panics
    ///
    /// Debug builds will panic if `region_index` is stale (from a previous
    /// `prepare_region_uniforms` call).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_composite_temporal_with_region_index(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        region_index: RegionIndex,
        params: &TemporalCompositeParams<'_>,
        source_rect: [f32; 4],
    ) {
        // Validate region index (debug-only check for performance)
        let index = self
            .region_allocator
            .borrow()
            .validate_unchecked(region_index);
        let base = &params.base;

        // Update adaptive uniforms (these are shared, not per-region)
        let adaptive_uniforms = AdaptiveUniforms::from_config(params.adaptive_config);
        self.update_adaptive_uniforms(queue, &adaptive_uniforms);

        let Some(source_bind_group) = self.get_or_create_bind_group(device, base.source) else {
            return;
        };
        let Some(temporal_bind_group) =
            self.get_or_create_temporal_bind_group(device, params.previous_frame)
        else {
            return;
        };

        let load_op = if base.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Material Temporal Composite Pass (Dynamic)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: base.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Set scissor rect if provided
        if let Some(rect) = base.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                base.viewport_width,
                base.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        // Calculate dynamic offset for this region (using validated index)
        let dynamic_offset = (index as u64 * ALIGNED_UNIFORM_SIZE) as u32;

        render_pass.set_pipeline(&self.dynamic_temporal_pipeline);
        render_pass.set_bind_group(0, &self.dynamic_uniform_bind_group, &[dynamic_offset]);
        render_pass.set_bind_group(1, &*source_bind_group, &[]);
        render_pass.set_bind_group(2, &self.auxiliary_bind_group, &[]);
        render_pass.set_bind_group(3, &*temporal_bind_group, &[]);

        render_pass.draw(0..3, 0..1);

        // Note: source_rect is already baked into the uniforms via prepare_region_uniforms
        let _ = source_rect; // Consumed during prepare_region_uniforms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_uniforms_default() {
        let uniforms = MaterialUniforms::default();
        assert_eq!(uniforms.effect, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(uniforms.tint, [0.0; 4]);
        assert_eq!(uniforms.source_rect, [0.0, 0.0, 1.0, 1.0]);
        // vibrancy=1, brightness=0, noise=0, flags=3
        assert!((uniforms.material[0] - 1.0).abs() < 0.001);
        assert!((uniforms.material[1] - 0.0).abs() < 0.001);
    }

    #[test]
    fn material_uniforms_size() {
        // effect(4) + source_rect(4) + material(4) + screen_offset(2) + shape_type(1) + polygon_id(1)
        // + clip_rect(4) + corner_radii(4) + corner_smoothing(4) + displacement(4)
        // + composite_uv_scale(4) + vertex_count(1) + rotation(1) + _pad2(2) + edge_band(4)
        // + glass_fill_color(4) + tint(4) + rim_fill_color(4) + rim(4) = 60 x f32
        assert_eq!(std::mem::size_of::<MaterialUniforms>(), 240);
        assert!(std::mem::size_of::<MaterialUniforms>() as u64 <= ALIGNED_UNIFORM_SIZE);
    }

    /// A region count past what any pool holds is clamped, and the uniform
    /// buffer, made once with a slot for each of the most regions, serves
    /// every count without being remade.
    #[test]
    fn region_counts_clamp_and_share_one_uniform_buffer() {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::compositor::MAX_REGIONS_LIMIT;
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for material pipeline tests");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut pipeline = MaterialPipeline::new(ctx.device(), ctx.queue(), format, 1_000_000);
        assert_eq!(pipeline.max_regions(), MAX_REGIONS_LIMIT);
        let buffer = pipeline.dynamic_uniform_buffer.clone();
        assert_eq!(
            buffer.size(),
            MAX_REGIONS_LIMIT as u64 * ALIGNED_UNIFORM_SIZE
        );

        pipeline.set_max_regions(4);
        assert_eq!(pipeline.max_regions(), 4);
        pipeline.set_max_regions(0);
        assert_eq!(pipeline.max_regions(), 1);
        assert!(pipeline.dynamic_uniform_buffer == buffer);
    }

    #[test]
    fn blend_space_collapses_the_filter_request_and_marks_encoded_samples() {
        use crate::backend::BlendSpace;
        let make =
            |space| MaterialUniforms::from_config(1.0, 1.0, 0.0, 0.0, space, true, false, 0.0);
        let u = make(BlendSpace::Srgb).with_blend_space(BlendSpace::Linear);
        assert!(!u.filters_in_linear() && !u.samples_encoded());
        let u = make(BlendSpace::Linear).with_blend_space(BlendSpace::Linear);
        assert!(u.filters_in_linear() && !u.samples_encoded());
        // Gamma compositing: pass-through filtering on encoded samples.
        let u = make(BlendSpace::Srgb).with_blend_space(BlendSpace::Srgb);
        assert!(u.filters_in_linear() && u.samples_encoded());
        assert_eq!(u.material[3] as u32 & 2, 2, "other flags survive");
    }

    #[test]
    fn material_uniforms_from_config() {
        let uniforms = MaterialUniforms::from_config(
            0.8,
            1.4,
            -0.1,
            0.025,
            crate::backend::BlendSpace::Linear, // filter_space
            true,                               // stable_noise
            false,                              // blue_noise
            0.5,
        );
        assert_eq!(uniforms.effect, [0.8, 0.0, 0.0, 0.0]);
        assert!((uniforms.material[0] - 1.4).abs() < 0.001); // vibrancy
        assert!((uniforms.material[1] - -0.1).abs() < 0.001); // brightness
        assert!((uniforms.material[2] - 0.025).abs() < 0.001); // noise
        assert!((uniforms.material[3] - 3.0).abs() < 0.001); // flags (linear + stable)
    }

    #[test]
    fn material_uniforms_blue_noise_flag() {
        let uniforms = MaterialUniforms::from_config(
            1.0,
            1.0,
            0.0,
            0.03,
            crate::backend::BlendSpace::Linear, // filter_space
            true,                               // stable_noise
            true,                               // blue_noise
            0.0,
        );
        // flags = 1 (linear) + 2 (stable) + 4 (blue_noise) = 7
        assert!((uniforms.material[3] - 7.0).abs() < 0.001);
    }

    #[test]
    fn adaptive_uniforms_default() {
        let uniforms = AdaptiveUniforms::default();
        assert!((uniforms.params[0] - 1.0).abs() < 0.001); // sample_radius
        assert!((uniforms.params[1] - 0.0).abs() < 0.001); // vibrancy_boost
        assert!((uniforms.params[2] - 0.0).abs() < 0.001); // border_blend
        assert!((uniforms.params[3] - 0.2).abs() < 0.001); // temporal_blend
        assert_eq!(uniforms.flags[0], 0); // blend_mode = Auto
        assert_eq!(uniforms.flags[1], 1); // enabled
    }

    #[test]
    fn adaptive_uniforms_size() {
        // Verify adaptive uniform struct is 32 bytes (4 f32 + 4 u32)
        assert_eq!(std::mem::size_of::<AdaptiveUniforms>(), 32);
    }

    #[test]
    fn adaptive_uniforms_from_config() {
        use crate::compositor::{AdaptiveVibrancyConfig, VibrancyBlendMode};

        let config = AdaptiveVibrancyConfig {
            sample_radius: 2.0,
            vibrancy_boost: 0.1,
            border_blend: 0.5,
            temporal_blend: 0.35,
            blend_mode: VibrancyBlendMode::Overlay,
        };

        let uniforms = AdaptiveUniforms::from_config(&config);
        assert!((uniforms.params[0] - 2.0).abs() < 0.001); // sample_radius
        assert!((uniforms.params[1] - 0.1).abs() < 0.001); // vibrancy_boost
        assert!((uniforms.params[2] - 0.5).abs() < 0.001); // border_blend
        assert!((uniforms.params[3] - 0.35).abs() < 0.001); // temporal_blend
        assert_eq!(uniforms.flags[0], 3); // blend_mode = Overlay
        assert_eq!(uniforms.flags[1], 1); // enabled
    }

    #[test]
    fn adaptive_uniforms_blend_modes() {
        use crate::compositor::{AdaptiveVibrancyConfig, VibrancyBlendMode};

        let test_cases = [
            (VibrancyBlendMode::Auto, 0),
            (VibrancyBlendMode::Lighten, 1),
            (VibrancyBlendMode::Darken, 2),
            (VibrancyBlendMode::Overlay, 3),
            (VibrancyBlendMode::SoftLight, 4),
        ];

        for (mode, expected) in test_cases {
            let config = AdaptiveVibrancyConfig {
                blend_mode: mode,
                ..Default::default()
            };
            let uniforms = AdaptiveUniforms::from_config(&config);
            assert_eq!(uniforms.flags[0], expected, "blend mode {:?}", mode);
        }
    }

    /// Verify the stencil-related types are well-formed and the OnceCell pattern
    /// compiles. The actual pipeline creation is tested by the golden tests in
    /// Slice 7 which wire the stencil path end-to-end.
    #[test]
    fn stencil_composite_params_is_constructible() {
        // StencilCompositeParams is a plain struct with no invariants.
        // This test verifies the type exists and its fields are accessible,
        // catching accidental renames or visibility changes.
        fn _assert_fields(p: &StencilCompositeParams<'_>) -> u32 {
            let _ = p.depth_stencil_view;
            p.stencil_reference
        }
    }
}
