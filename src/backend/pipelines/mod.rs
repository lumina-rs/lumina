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
//! - `styled_text`: Text rendering with outlines and shadows
//! - `vibrant_text`: Backdrop-aware text rendering
//! - `sdf_text`: Resolution-independent SDF text rendering (feature: `text-sdf`)
//! - `tonemap`: HDR intermediate → display, adding bloom first (feature: `hdr`)
//! - `bloom`: HDR threshold bloom mip chain (feature: `hdr`)
//!
//! # Pipeline Pre-warming
//!
//! Use [`PipelineSet`] to specify which pipelines to compile during initialization:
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

mod blit;
mod blur;
mod blur_plan;
mod color_matrix;
mod drop_shadow;
mod dual_filter;
mod feedback;
mod kawase;
mod material;
mod mip_pyramid;
mod region_index;
mod registry;
mod sdf;
mod text;
mod vibrant_text;

#[cfg(feature = "hdr")]
mod bloom;
#[cfg(feature = "hdr")]
mod tonemap;

#[cfg(feature = "text-sdf")]
mod sdf_text;

pub use blit::{
    BlitCopyParams, BlitPipeline, BlitPositionedParams, BlitUniforms, MaskedBlitParams,
    MaskedBlitPipeline, PremultCompositeParams, PremultCompositePipeline,
};
pub use blur::{BlurPassParams, BlurPipeline, BlurStencilPipeline, BlurUniforms};
pub use blur_plan::{
    BlurPlan, DUAL_FILTER_MAX_LEVELS, DUAL_FILTER_VARIANCE_SCALE, DualFilterPlan,
    KAWASE_MAX_ITERATIONS, KAWASE_VARIANCE_SCALE, KawasePlan, dual_filter_model_variance,
    dual_filter_plan, dual_filter_reaches, dual_filter_variance, kawase_model_variance,
    kawase_plan, kawase_variance, plan,
};
pub use color_matrix::{ColorMatrixParams, ColorMatrixPipeline, ColorMatrixUniforms};
pub use drop_shadow::{DropShadowParams, DropShadowPipeline, DropShadowUniforms};
pub use dual_filter::{DualFilterPipeline, DualFilterStencilPipeline, DualFilterUniforms};
pub use feedback::{FeedbackPassParams, FeedbackPipeline, FeedbackUniforms};
pub use kawase::{KawaseBlurParams, KawasePipeline, KawaseStencilPipeline, KawaseUniforms};
pub use material::{
    AdaptiveUniforms, MaterialCompositeParams, MaterialPipeline, MaterialUniforms,
    StencilCompositeParams, TemporalCompositeParams,
};
pub use mip_pyramid::{
    MAX_PROGRESSIVE_LEVELS, MipPyramidPipeline, PYRAMID_VARIANCE_SCALE, PyramidResolveParams,
    PyramidTarget, pyramid_levels,
};
pub use region_index::{
    RegionCapacityError, RegionIndex, RegionIndexAllocator, StaleRegionIndexError,
};
pub use registry::{Pipeline, PipelineSet, PipelineSetBuilder};
pub use sdf::{
    SdfFrameUniforms, SdfMaskWritePipeline, SdfPipeline, SdfStencilPipeline, StencilCompare,
    StencilMode, Uniforms,
};
pub use text::{StyledTextPipeline, TextPipeline, TextUniforms};
pub use vibrant_text::{VibrantTextPipeline, VibrantTextUniforms};

#[cfg(feature = "hdr")]
pub use bloom::{BloomChain, BloomParams, BloomPipeline, BloomUniforms, chain_depth};
#[cfg(feature = "hdr")]
pub use tonemap::{TonemapParams, TonemapPipeline, TonemapUniforms};

#[cfg(feature = "text-sdf")]
pub use sdf_text::{SdfTextPipeline, SdfTextUniforms};

/// Byte stride between dynamic-offset uniform slots holding a `size`-byte
/// struct on this device.
///
/// A dynamic offset must be a multiple of the device's
/// `min_uniform_buffer_offset_alignment`, and a slot must hold the whole
/// struct, so the stride is the size rounded *up to a multiple of* the
/// alignment — not the larger of the two, which leaves every slot after the
/// first misaligned whenever the struct outgrows the alignment (an 80-byte
/// struct on a 64-byte device puts slot 1 at 80).
pub(crate) fn uniform_slot_stride(device: &wgpu::Device, size: usize) -> u32 {
    slot_stride(
        size as u32,
        device.limits().min_uniform_buffer_offset_alignment,
    )
}

fn slot_stride(size: u32, alignment: u32) -> u32 {
    size.max(1).next_multiple_of(alignment.max(1))
}

/// A bind group over a uniform buffer of its own holding `bytes`, for a
/// `layout` whose one binding is a dynamic-offset uniform buffer: bind it at
/// offset `0`.
pub(crate) fn isolated_uniform_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    bytes: &[u8],
) -> wgpu::BindGroup {
    use wgpu::util::DeviceExt;
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

#[cfg(test)]
mod uniform_slot_tests {
    use super::slot_stride;

    #[test]
    fn stride_is_the_size_rounded_up_to_the_alignment() {
        assert_eq!(slot_stride(80, 64), 128);
        assert_eq!(slot_stride(64, 64), 64);
        assert_eq!(slot_stride(48, 32), 64);
        assert_eq!(slot_stride(48, 256), 256);
        assert_eq!(slot_stride(160, 256), 256);
    }

    #[test]
    fn every_slot_offset_respects_the_alignment() {
        for (size, align) in [(80, 64), (48, 32), (200, 256), (300, 256)] {
            let stride = slot_stride(size, align);
            for slot in 0..8 {
                assert_eq!(
                    (slot * stride) % align,
                    0,
                    "size {size} align {align} slot {slot}"
                );
                assert!(stride >= size);
            }
        }
    }

    #[test]
    fn degenerate_inputs_never_yield_zero() {
        assert_eq!(slot_stride(0, 0), 1);
        assert_eq!(slot_stride(0, 64), 64);
    }
}
