//! Render pipeline definitions.
//!
//! Each pipeline handles a specific rendering task:
//! - `sdf`: Signed Distance Field rendering for shapes
//! - `blur`: Gaussian blur for backdrop blur effects
//! - `blur_plan`: sigma → pass count and offset scale for Kawase and DualFilter
//! - `kawase`: Kawase blur for fast, high-quality backdrop blur (~7× faster)
//! - `dual_filter`: DualFilter blur for ultra-fast large-radius blur (~14× faster)
//! - `mip_pyramid`: mip-chain downsample + per-pixel LOD resolve for progressive blur
//! - `blit`: Full-screen texture copy/composite
//! - `material`: Material composite with vibrancy, brightness, noise
//! - `text`: Text rendering with texture atlas
//! - `color_text`: RGBA color glyph rendering (emoji, COLR, CBDT/sbix)
//! - `styled_text`: Text rendering with outlines and shadows
//! - `vibrant_text`: Backdrop-aware text rendering
//! - `sdf_text`: Resolution-independent SDF text rendering (feature: `text-sdf`)
//! - `tonemap`: HDR intermediate → display, adding bloom first (feature: `hdr`)
//! - `bloom`: HDR threshold bloom mip chain (feature: `hdr`)
//!
//! # Pipeline Pre-warming
//!
//! Use [`PipelineSet`] to specify which pipelines to compile during
//! initialization; the first frame that needs any other compiles it:
//!
//! ```ignore
//! use lumina::{Compositor, PipelineSet};
//!
//! // Default: STANDARD preset (Sdf, Text, Kawase, Material, Blit)
//! let compositor = Compositor::new(&device, &queue, w, h, format, scale)?;
//!
//! // Custom: Use builder for advanced control
//! let compositor = Compositor::builder()
//!     .prewarm(PipelineSet::RICH)
//!     .build(&device, &queue, format)?;
//! ```

use crate::backend::allocate;

mod blit;
mod blur;
mod blur_plan;
mod color_matrix;
mod color_text;
mod drop_shadow;
mod dual_filter;
mod feedback;
mod gamut_resolve;
mod kawase;
mod material;
mod mip_pyramid;
mod region_index;
mod registry;
mod sdf;
mod text;
mod texture_mask;
mod vibrant_text;
mod view_bind_group;

#[cfg(feature = "hdr")]
mod bloom;
#[cfg(feature = "hdr")]
mod tonemap;

#[cfg(feature = "text-sdf")]
mod sdf_text;

pub use registry::{Pipeline, PipelineSet, PipelineSetBuilder};

pub(crate) use blit::{BlitCopyParams, BlitPositionedParams, MaskedBlitParams};
#[doc(hidden)]
pub use blit::{
    BlitPipeline, MaskedBlitPipeline, PremultCompositeParams, PremultCompositePipeline,
};
#[doc(hidden)]
pub use blur::{BlurPassParams, BlurPipeline};
pub(crate) use blur_plan::{BlurPlan, dual_filter_reaches, plan};
#[doc(hidden)]
pub use blur_plan::{
    DUAL_FILTER_MAX_LEVELS, DUAL_FILTER_VARIANCE_SCALE, DualFilterPlan, KAWASE_MAX_ITERATIONS,
    KAWASE_VARIANCE_SCALE, KawasePlan, dual_filter_model_variance, dual_filter_plan,
    kawase_model_variance, kawase_plan,
};
#[doc(hidden)]
pub use color_matrix::{ColorMatrixParams, ColorMatrixPipeline};
pub(crate) use color_text::ColorTextPipeline;
#[doc(hidden)]
pub use drop_shadow::{DropShadowParams, DropShadowPipeline};
#[doc(hidden)]
pub use dual_filter::DualFilterPipeline;
pub(crate) use feedback::{FeedbackPassParams, FeedbackPipeline};
#[doc(hidden)]
pub use gamut_resolve::{GamutOutputEncoding, GamutResolveParams, GamutResolvePipeline};
#[doc(hidden)]
pub use kawase::KawasePipeline;
pub(crate) use material::{
    MaterialCompositeParams, MaterialPipeline, MaterialUniforms, StencilCompositeParams,
    TemporalCompositeParams,
};
#[doc(hidden)]
pub use mip_pyramid::{
    MAX_PROGRESSIVE_LEVELS, MipPyramidPipeline, PYRAMID_VARIANCE_SCALE, PyramidResolveParams,
    PyramidTarget, pyramid_levels,
};
pub(crate) use region_index::RegionIndex;
#[cfg(test)]
pub(crate) use region_index::RegionIndexAllocator;
#[doc(hidden)]
pub use sdf::StencilCompare;
pub(crate) use sdf::{
    SdfFrameUniforms, SdfMaskWritePipeline, SdfPipeline, SdfStencilPipeline, StencilMode,
};
pub(crate) use text::StyledTextPipeline;
#[doc(hidden)]
pub use text::TextPipeline;
#[cfg(feature = "text")]
pub(crate) use text::{ShadowCompositeUniforms, TextUniforms};
pub(crate) use texture_mask::{
    ApplyMaskParams, EvalMaskParams, TextureMaskPipeline, TextureMaskUniforms,
};
pub(crate) use vibrant_text::VibrantTextPipeline;
#[cfg(feature = "text")]
pub(crate) use vibrant_text::VibrantTextUniforms;

#[cfg(feature = "hdr")]
pub(crate) use bloom::{BloomChain, BloomParams, BloomPipeline, chain_depth};
#[cfg(feature = "hdr")]
pub(crate) use tonemap::{TonemapParams, TonemapPipeline, TonemapUniforms};

#[cfg(feature = "text-sdf")]
pub(crate) use sdf_text::{SdfTextPipeline, SdfTextUniforms};

/// The period, in seconds, at which the time shaders read starts again at 0.
///
/// Frame time is `f64` seconds on the CPU, but uniforms carry `f32`, whose
/// step at `t` seconds is 2^(⌊log₂ t⌋ − 23): 3.9 ms after 9 hours, 62.5 ms
/// after a week. Below 4096 s the step is at most 2⁻¹² s (0.24 ms), a
/// seventeenth of a 240 Hz frame, and the restart comes about once an hour,
/// as Godot's shader `TIME` does by default (3600 s).
pub(crate) const SHADER_TIME_PERIOD: f64 = 4096.0;

/// Frame time as shaders read it: `f64` seconds modulo
/// [`SHADER_TIME_PERIOD`], in `f32`.
pub(crate) fn shader_time(seconds: f64) -> f32 {
    seconds.rem_euclid(SHADER_TIME_PERIOD) as f32
}

/// The layout of the glyph style table an outlined or distance-field glyph
/// pipeline binds (group 2): the frame's
/// [`GlyphStyle`](crate::backend::GlyphStyle) rows, which the vertex stage
/// reads by the row each instance names.
pub(crate) fn glyph_style_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Glyph Style Bind Group Layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<
                    crate::backend::GlyphStyle,
                >() as u64),
            },
            count: None,
        }],
    })
}

/// A bind group over the glyph style `table`, for a
/// [`glyph_style_layout`]. Made for each pass: the table is replaced when it
/// grows, and a group made earlier goes on reading the buffer it was made
/// over.
#[cfg_attr(not(feature = "text"), allow(dead_code))]
pub(crate) fn glyph_style_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    table: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Glyph Style Bind Group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: table.as_entire_binding(),
        }],
    })
}

/// A bind group over a uniform buffer of its own holding `uniforms`, for a
/// `layout` whose one binding is that buffer.
pub(crate) fn uniform_bind_group<T: bytemuck::Pod>(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    uniforms: &T,
) -> wgpu::BindGroup {
    let buffer = allocate::buffer_from(device, label, wgpu::BufferUsages::UNIFORM, uniforms);
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

#[derive(Default)]
struct UniformSlotPoolState {
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup, Vec<u8>)>,
    cursor: usize,
}

struct PairedUniformSlot {
    buf_a: wgpu::Buffer,
    buf_b: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    last_a: Vec<u8>,
    last_b: Vec<u8>,
}

#[derive(Default)]
struct PairedUniformSlotPoolState {
    slots: Vec<PairedUniformSlot>,
    cursor: usize,
}

/// Per-frame pool of paired `(Buffer0, Buffer1, BindGroup)` uniform slots for
/// pipelines whose group 0 binds both pass uniforms (binding 0) and a
/// [`PlaneTransform3D`](crate::math::transform3d::PlaneTransform3D) (binding 1).
#[derive(Default)]
pub(crate) struct PairedUniformSlotPool {
    state: std::sync::Mutex<PairedUniformSlotPoolState>,
}

impl PairedUniformSlotPool {
    pub(crate) fn reset(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cursor = 0;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn acquire<A: bytemuck::Pod, B: bytemuck::Pod>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        label: &str,
        a: &A,
        b: &B,
    ) -> wgpu::BindGroup {
        let bytes_a = bytemuck::bytes_of(a);
        let bytes_b = bytemuck::bytes_of(b);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idx = state.cursor;
        state.cursor += 1;
        if let Some(slot) = state.slots.get_mut(idx) {
            if slot.last_a.as_slice() != bytes_a {
                queue.write_buffer(&slot.buf_a, 0, bytes_a);
                slot.last_a.clear();
                slot.last_a.extend_from_slice(bytes_a);
            }
            if slot.last_b.as_slice() != bytes_b {
                queue.write_buffer(&slot.buf_b, 0, bytes_b);
                slot.last_b.clear();
                slot.last_b.extend_from_slice(bytes_b);
            }
            return slot.bind_group.clone();
        }
        let buf_a = allocate::buffer_for::<A>(
            device,
            label,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let buf_b = allocate::buffer_for::<B>(
            device,
            "PlaneTransform3D",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(&buf_a, 0, bytes_a);
        queue.write_buffer(&buf_b, 0, bytes_b);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf_a.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buf_b.as_entire_binding(),
                },
            ],
        });
        state.slots.push(PairedUniformSlot {
            buf_a,
            buf_b,
            bind_group: bind_group.clone(),
            last_a: bytes_a.to_vec(),
            last_b: bytes_b.to_vec(),
        });
        bind_group
    }
}

/// Bind group layout pairing pass uniforms (binding 0) with a
/// [`PlaneTransform3D`](crate::math::transform3d::PlaneTransform3D) (binding 1)
/// in `@group(0)` for text pipelines.
pub(crate) fn uniform_with_plane3d_layout(
    device: &wgpu::Device,
    label: &str,
    visibility: wgpu::ShaderStages,
    base_min_size: Option<u64>,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: base_min_size.and_then(std::num::NonZeroU64::new),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                        crate::math::transform3d::PlaneTransform3D,
                    >() as u64),
                },
                count: None,
            },
        ],
    })
}

/// Per-frame pool of `(Buffer, BindGroup)` uniform slots.
///
/// Each pass within a single submission acquires its own disjoint slot (so
/// writes never overwrite an earlier pass's uniforms in the same submit), and
/// [`reset`](Self::reset) rewinds the cursor at the start of the next frame so
/// buffers and bind groups are reused with zero GPU allocations in steady
/// state. Each slot remembers the bytes last uploaded so unchanged uniforms
/// across frames skip GPU uploads altogether.
///
/// Backed by a [`std::sync::Mutex`] rather than `RefCell` so public pipeline
/// types that embed this pool preserve their `Sync` auto-trait implementation.
#[derive(Default)]
pub(crate) struct UniformSlotPool {
    state: std::sync::Mutex<UniformSlotPoolState>,
}

impl UniformSlotPool {
    /// Rewinds the pool cursor to slot 0 for a new frame submission.
    pub(crate) fn reset(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cursor = 0;
    }

    /// Acquires the next slot, writes `uniforms` into its buffer via `queue`
    /// only when its bytes differ from the slot's last upload, and returns a
    /// clone of its bind group (creating a new slot only when the frame exceeds
    /// the pool's high-water mark).
    pub(crate) fn acquire<T: bytemuck::Pod>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        uniforms: &T,
        build_bind_group: impl FnOnce(&wgpu::Buffer) -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let bytes = bytemuck::bytes_of(uniforms);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idx = state.cursor;
        state.cursor += 1;
        if let Some((buffer, bind_group, last_bytes)) = state.slots.get_mut(idx) {
            if last_bytes.as_slice() != bytes {
                queue.write_buffer(buffer, 0, bytes);
                last_bytes.clear();
                last_bytes.extend_from_slice(bytes);
            }
            return bind_group.clone();
        }
        let buffer = allocate::buffer_for::<T>(
            device,
            label,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(&buffer, 0, bytes);
        let bind_group = build_bind_group(&buffer);
        state
            .slots
            .push((buffer, bind_group.clone(), bytes.to_vec()));
        bind_group
    }

    /// Like [`acquire`](Self::acquire), staging changed bytes through
    /// `uploader` onto `encoder` instead of allocating a transient staging
    /// buffer per call via `queue.write_buffer`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn acquire_staged<T: bytemuck::Pod>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        label: &str,
        uniforms: &T,
        build_bind_group: impl FnOnce(&wgpu::Buffer) -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let bytes = bytemuck::bytes_of(uniforms);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idx = state.cursor;
        state.cursor += 1;
        if let Some((buffer, bind_group, last_bytes)) = state.slots.get_mut(idx) {
            if last_bytes.as_slice() != bytes {
                uploader.write(encoder, queue, buffer, 0, bytes);
                last_bytes.clear();
                last_bytes.extend_from_slice(bytes);
            }
            return bind_group.clone();
        }
        let buffer = allocate::buffer_for::<T>(
            device,
            label,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        uploader.write(encoder, queue, &buffer, 0, bytes);
        let bind_group = build_bind_group(&buffer);
        state
            .slots
            .push((buffer, bind_group.clone(), bytes.to_vec()));
        bind_group
    }
}

#[derive(Default)]
struct UniformBufferPoolState {
    slots: Vec<(wgpu::Buffer, Vec<u8>)>,
    cursor: usize,
}

/// Per-frame pool of reusable uniform [`wgpu::Buffer`] slots for bind groups
/// that also reference dynamic texture views (so the bind group is built per
/// pass while the GPU buffer is reused with zero allocations in steady state).
///
/// Backed by a [`std::sync::Mutex`] rather than `RefCell` so public pipeline
/// types (`BloomPipeline`, `TonemapPipeline`, `HdrResolve`) preserve `Sync`.
#[derive(Default)]
pub(crate) struct UniformBufferPool {
    state: std::sync::Mutex<UniformBufferPoolState>,
}

impl UniformBufferPool {
    /// Rewinds the pool cursor to slot 0 for a new frame submission.
    pub(crate) fn reset(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cursor = 0;
    }

    /// Acquires the next buffer slot, uploads `uniforms` via `queue` only when
    /// the bytes changed since the slot's last upload, and invokes
    /// `build_bind_group` with the pooled buffer.
    pub(crate) fn acquire<T: bytemuck::Pod>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        uniforms: &T,
        build_bind_group: impl FnOnce(&wgpu::Buffer) -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let bytes = bytemuck::bytes_of(uniforms);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idx = state.cursor;
        state.cursor += 1;
        if let Some((buffer, last_bytes)) = state.slots.get_mut(idx) {
            if last_bytes.as_slice() != bytes {
                queue.write_buffer(buffer, 0, bytes);
                last_bytes.clear();
                last_bytes.extend_from_slice(bytes);
            }
            return build_bind_group(buffer);
        }
        let buffer = allocate::buffer_for::<T>(
            device,
            label,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(&buffer, 0, bytes);
        let bind_group = build_bind_group(&buffer);
        state.slots.push((buffer, bytes.to_vec()));
        bind_group
    }

    /// Like [`acquire`](Self::acquire), staging changed bytes through
    /// `uploader` onto `encoder`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn acquire_staged<T: bytemuck::Pod>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        label: &str,
        uniforms: &T,
        build_bind_group: impl FnOnce(&wgpu::Buffer) -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let bytes = bytemuck::bytes_of(uniforms);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idx = state.cursor;
        state.cursor += 1;
        if let Some((buffer, last_bytes)) = state.slots.get_mut(idx) {
            if last_bytes.as_slice() != bytes {
                uploader.write(encoder, queue, buffer, 0, bytes);
                last_bytes.clear();
                last_bytes.extend_from_slice(bytes);
            }
            return build_bind_group(buffer);
        }
        let buffer = allocate::buffer_for::<T>(
            device,
            label,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        uploader.write(encoder, queue, &buffer, 0, bytes);
        let bind_group = build_bind_group(&buffer);
        state.slots.push((buffer, bytes.to_vec()));
        bind_group
    }
}

/// Single-binding uniform buffer bind group layout (binding 0, no dynamic offset).
pub(crate) fn uniform_layout(
    device: &wgpu::Device,
    label: &str,
    visibility: wgpu::ShaderStages,
    min_binding_size: Option<u64>,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: min_binding_size.and_then(wgpu::BufferSize::new),
            },
            count: None,
        }],
    })
}

/// Bind group layout for a filterable 2D texture (binding 0) + filtering
/// sampler (binding 1, fragment stage).
pub(crate) fn sampled_texture_layout(
    device: &wgpu::Device,
    label: &str,
    texture_visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: texture_visibility,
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
    })
}

/// Bind group layout for a filterable 2D texture array (binding 0) + filtering
/// sampler (binding 1, fragment stage), used by every paged glyph atlas pipeline.
pub(crate) fn sampled_texture_array_layout(
    device: &wgpu::Device,
    label: &str,
    texture_visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: texture_visibility,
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

/// Bind group pairing a texture view (binding 0) with a sampler (binding 1).
pub(crate) fn sampled_texture_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Clamp-to-edge linear sampler with nearest mipmap filtering.
pub(crate) fn linear_clamp_sampler(device: &wgpu::Device, label: &str) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    })
}

/// Integer texel bounds `(x0, y0, x1, y1)` whose pixel centers `(ix + 0.5, iy + 0.5)`
/// are strictly covered by a positioned quad `[rx, ry, rw, rh]` inside `(width, height)`.
///
/// Returns `None` if fewer than 1 full texel center is covered on either axis.
pub(crate) fn written_texel_box(
    rect: [f32; 4],
    width: u32,
    height: u32,
) -> Option<(u32, u32, u32, u32)> {
    let [rx, ry, rw, rh] = rect;
    if rw <= 0.0 || rh <= 0.0 || width == 0 || height == 0 {
        return None;
    }
    let x0 = ((rx - 0.499).ceil().max(0.0) as u32).min(width);
    let y0 = ((ry - 0.499).ceil().max(0.0) as u32).min(height);
    let x1 = (((rx + rw) - 0.501).ceil().max(0.0) as u32).min(width);
    let y1 = (((ry + rh) - 0.501).ceil().max(0.0) as u32).min(height);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Computes `[min_u, min_v, max_u, max_v]` UV clamp bounds for bilinear sampling
/// from a `(src_w, src_h)` texture where only `valid_box = (x0, y0, x1, y1)` holds
/// initialized pixels (under `LoadOp::Load`), preventing any subtexel weight on
/// unwritten neighbor texels.
pub(crate) fn uv_clamp_for_written_box(
    valid_box: Option<(u32, u32, u32, u32)>,
    src_w: u32,
    src_h: u32,
) -> [f32; 4] {
    let Some((x0, y0, x1, y1)) = valid_box else {
        return [0.0, 0.0, 1.0, 1.0];
    };
    let sw = src_w.max(1) as f32;
    let sh = src_h.max(1) as f32;
    let (min_u, max_u) = if x0 == 0 && x1 >= src_w {
        (0.0, 1.0)
    } else if x1 <= x0 + 1 {
        let c = (x0 as f32 + 0.5) / sw;
        (
            if x0 == 0 { 0.0 } else { c },
            if x1 >= src_w { 1.0 } else { c },
        )
    } else {
        let lo = if x0 == 0 {
            0.0
        } else {
            (x0 as f32 + 0.504) / sw
        };
        let hi = if x1 >= src_w {
            1.0
        } else {
            (x1 as f32 - 0.504) / sw
        };
        (lo, hi.max(lo))
    };
    let (min_v, max_v) = if y0 == 0 && y1 >= src_h {
        (0.0, 1.0)
    } else if y1 <= y0 + 1 {
        let c = (y0 as f32 + 0.5) / sh;
        (
            if y0 == 0 { 0.0 } else { c },
            if y1 >= src_h { 1.0 } else { c },
        )
    } else {
        let lo = if y0 == 0 {
            0.0
        } else {
            (y0 as f32 + 0.504) / sh
        };
        let hi = if y1 >= src_h {
            1.0
        } else {
            (y1 as f32 - 0.504) / sh
        };
        (lo, hi.max(lo))
    };
    [min_u, min_v, max_u, max_v]
}

/// Full-screen triangle render pipeline (vertex-buffer-less `vs_main` + custom
/// `fs_entry`, triangle list, no culling).
#[allow(clippy::too_many_arguments)]
pub(crate) fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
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

/// Shared unit-quad geometry, atlas layout/sampler, and identity-keyed atlas
/// bind-group cache for every glyph-rendering pipeline.
pub(crate) struct GlyphPipelineCommon {
    vertex_buffer: wgpu::Buffer,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas_bind_group: view_bind_group::ViewBindGroup,
    atlas_bind_group_label: &'static str,
}

impl GlyphPipelineCommon {
    /// Creates the shared glyph pipeline resources.
    pub(crate) fn new(
        device: &wgpu::Device,
        vertex_label: &str,
        atlas_layout_label: &str,
        sampler_label: &str,
        atlas_bind_group_label: &'static str,
    ) -> Self {
        let vertex_buffer = allocate::buffer_from(
            device,
            vertex_label,
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            &crate::backend::buffers::QuadVertex::UNIT_QUAD,
        );
        let atlas_bind_group_layout = sampled_texture_array_layout(
            device,
            atlas_layout_label,
            wgpu::ShaderStages::VERTEX_FRAGMENT,
        );
        let sampler = linear_clamp_sampler(device, sampler_label);
        Self {
            vertex_buffer,
            atlas_bind_group_layout,
            sampler,
            atlas_bind_group: view_bind_group::ViewBindGroup::default(),
            atlas_bind_group_label,
        }
    }

    pub(crate) fn vertex_buffer(&self) -> &wgpu::Buffer {
        &self.vertex_buffer
    }

    pub(crate) fn atlas_layout(&self) -> &wgpu::BindGroupLayout {
        &self.atlas_bind_group_layout
    }

    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    pub(crate) fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    pub(crate) fn create_atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        sampled_texture_bind_group(
            device,
            &self.atlas_bind_group_layout,
            self.atlas_bind_group_label,
            atlas_view,
            &self.sampler,
        )
    }

    pub(crate) fn atlas_bind_group(
        &self,
        device: &wgpu::Device,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.atlas_bind_group.get(atlas_view, || {
            self.create_atlas_bind_group(device, atlas_view)
        })
    }

    pub(crate) fn clear_cache(&self) {
        self.atlas_bind_group.clear();
    }

    pub(crate) fn cached_count(&self) -> usize {
        self.atlas_bind_group.len()
    }

    /// Clones immutable GPU handles (`vertex_buffer`, layout, sampler) while
    /// giving the returned instance a fresh bind-group cache slot.
    pub(crate) fn share(&self) -> Self {
        Self {
            vertex_buffer: self.vertex_buffer.clone(),
            atlas_bind_group_layout: self.atlas_bind_group_layout.clone(),
            sampler: self.sampler.clone(),
            atlas_bind_group: view_bind_group::ViewBindGroup::default(),
            atlas_bind_group_label: self.atlas_bind_group_label,
        }
    }
}

/// Instanced unit-quad render pipeline for glyph shaders (`vs_main` + `fs_entry`).
/// Returns a read-only `Stencil8` test state (`CompareFunction::Equal`,
/// `write_mask: 0x00`) shared by stencil-clipped glyph and composite passes.
pub(crate) fn stencil_equal_test_state() -> wgpu::DepthStencilState {
    let face = wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::Equal,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: wgpu::StencilOperation::Keep,
    };
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Stencil8,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 0xFF,
            write_mask: 0x00,
        },
        bias: wgpu::DepthBiasState::default(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn glyph_render_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    instance_layout: wgpu::VertexBufferLayout<'static>,
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    glyph_render_pipeline_with_depth_stencil(
        device,
        label,
        layout,
        shader,
        fs_entry,
        instance_layout,
        format,
        blend,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn glyph_render_pipeline_with_depth_stencil(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    instance_layout: wgpu::VertexBufferLayout<'static>,
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[
                Some(crate::backend::buffers::QuadVertex::LAYOUT),
                Some(instance_layout),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_time_steps_by_the_frame_after_a_week() {
        // A minute of 240 Hz frames a week in, 2688 s into a period: each step
        // is the frame's 4.17 ms to within the f32 step below the period.
        let week = 7.0 * 24.0 * 3600.0;
        let frame = 1.0 / 240.0;
        let mut previous = shader_time(week);
        for k in 1..=240 * 60 {
            let now = shader_time(week + f64::from(k) * frame);
            let step = f64::from(now) - f64::from(previous);
            assert!(
                (step - frame).abs() <= 2f64.powi(-12),
                "frame {k}: shader time stepped {step} s, not {frame} s"
            );
            previous = now;
        }
    }

    #[test]
    fn shader_time_starts_again_each_period() {
        assert_eq!(shader_time(3.0 * SHADER_TIME_PERIOD + 1.5), 1.5);
        assert_eq!(shader_time(0.0), 0.0);
    }

    #[test]
    fn written_texel_box_matches_top_left_pixel_center_coverage() {
        assert_eq!(
            written_texel_box([0.0, 0.0, 200.0, 100.0], 1024, 768),
            Some((0, 0, 200, 100))
        );
        // 200.3 does not cover pixel center 200.5 -> right edge stays 200.
        assert_eq!(
            written_texel_box([0.0, 0.0, 200.3, 100.5], 1024, 768),
            Some((0, 0, 200, 100))
        );
        // 200.6 covers pixel center 200.5 -> right edge advances to 201.
        assert_eq!(
            written_texel_box([0.0, 0.0, 200.6, 100.6], 1024, 768),
            Some((0, 0, 201, 101))
        );
        // Sub-pixel strip covering zero pixel centers returns None.
        assert_eq!(written_texel_box([0.0, 0.0, 0.3, 100.0], 1024, 768), None);
    }

    #[test]
    fn uv_clamp_for_written_box_prevents_unwritten_neighbor_taps() {
        assert_eq!(
            uv_clamp_for_written_box(None, 1000, 500),
            [0.0, 0.0, 1.0, 1.0]
        );
        assert_eq!(
            uv_clamp_for_written_box(Some((0, 0, 1000, 500)), 1000, 500),
            [0.0, 0.0, 1.0, 1.0]
        );

        let clamp = uv_clamp_for_written_box(Some((0, 0, 200, 100)), 1000, 500);
        assert_eq!(clamp[0], 0.0);
        assert_eq!(clamp[1], 0.0);
        // At max_u, hardware bilinear coordinate `u * src_w - 0.5` must stay strictly
        // below 199.0 so unwritten texel 200 gets zero bilinear weight.
        assert!(clamp[2] * 1000.0 - 0.5 < 198.999);
        assert!(clamp[2] * 1000.0 - 0.5 > 198.990);
        assert!(clamp[3] * 500.0 - 0.5 < 98.999);

        // 1-texel wide interior box clamps to exact texel center.
        let thin = uv_clamp_for_written_box(Some((50, 20, 51, 21)), 1000, 500);
        assert!((thin[0] - 50.5 / 1000.0).abs() < 1e-6);
        assert!((thin[2] - 50.5 / 1000.0).abs() < 1e-6);
        assert!((thin[1] - 20.5 / 500.0).abs() < 1e-6);
        assert!((thin[3] - 20.5 / 500.0).abs() < 1e-6);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn public_pipelines_remain_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<BlurPipeline>();
        assert_send_sync::<ColorMatrixPipeline>();
        assert_send_sync::<DropShadowPipeline>();
        assert_send_sync::<GamutResolvePipeline>();
        assert_send_sync::<MaskedBlitPipeline>();
        assert_send_sync::<MipPyramidPipeline>();
        assert_send_sync::<PremultCompositePipeline>();
        #[cfg(feature = "hdr")]
        {
            assert_send_sync::<BloomPipeline>();
            assert_send_sync::<TonemapPipeline>();
            assert_send_sync::<crate::backend::HdrResolve>();
        }
    }
}
