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
mod kawase;
mod material;
mod mip_pyramid;
mod region_index;
mod registry;
mod sdf;
mod text;
mod vibrant_text;
mod view_bind_group;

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
pub use color_text::ColorTextPipeline;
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
}
