//! Region blur compositing operations.
//!
//! These functions handle the final compositing step of backdrop blur regions,
//! applying material effects (vibrancy, noise, displacement) and optional
//! temporal blending for flicker-free results.

#![allow(clippy::too_many_arguments)]

use crate::backend::pipelines::{
    BlitCopyParams, MaterialCompositeParams, RegionIndex, StencilCompositeParams,
    TemporalCompositeParams,
};
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::compositor::{AdaptiveVibrancyConfig, BackdropConfig};

use super::CompositeGeometry;

/// Composites a region using the standard (non-adaptive) path.
///
/// Note: Uniforms must be prepared via `prepare_region_uniforms()` before calling this.
/// The `region_index` must be from the same `prepare_region_uniforms()` call.
///
/// # Arguments
///
/// * `scissor_rect` - The scissor rect for rendering (region bounds, clamped to target)
/// * `physical_rect` - The original region bounds (used for simple blit path)
pub(super) fn composite_region_standard(
    resources: &CompositorResources,
    physical_size: (u32, u32),
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    region_index: RegionIndex,
    blur_result_in_a: bool,
    config: &BackdropConfig,
    opacity: f32,
    geometry: CompositeGeometry,
) -> Result<(), CompositorError> {
    let pool = resources
        .region_blur_pool
        .as_ref()
        .ok_or(CompositorError::NotInitialized)?;

    let pool_index = region_index.index();
    let blur_result_view = if blur_result_in_a {
        pool.blur_a_view(pool_index)
    } else {
        pool.blur_b_view(pool_index)
    };
    let has_3d_plane = resources
        .material_pipeline
        .as_ref()
        .is_some_and(|mp| mp.region_has_plane_3d(region_index));
    let use_material_pipeline =
        config.has_material_effects() || (opacity - 1.0).abs() > 0.001 || has_3d_plane;

    let (width, height) = physical_size;

    if use_material_pipeline {
        if let Some(ref material_pipeline) = resources.material_pipeline {
            // Use dynamic uniform method to avoid race condition
            // Uniforms were prepared via prepare_region_uniforms() before this loop
            material_pipeline.encode_composite_with_region_index(
                encoder,
                device,
                region_index,
                &MaterialCompositeParams {
                    source: blur_result_view,
                    target: output,
                    viewport_width: width,
                    viewport_height: height,
                    effect_strength: config.effect_strength,
                    clear: false,
                    vibrancy: config.vibrancy,
                    brightness: config.brightness,
                    noise_intensity: config.noise_intensity,
                    filter_space: config.filter_space,
                    stable_noise: config.noise_stable,
                    blue_noise: config.blue_noise,
                    time: 0.0, // Not used - already baked into uniforms
                    scissor_rect: Some(geometry.scissor_rect),
                    corner_radii: geometry.corner_radii,
                    displacement_shape: config.displacement_shape,
                },
                geometry.source_rect, // Not used - already baked into uniforms
            );
        }
    } else {
        // Simple blit with scissor rect and adjusted source_rect UV mapping
        resources.blit_pipeline.encode_copy_isolated(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: blur_result_view,
                target: output,
                viewport_width: width,
                viewport_height: height,
                tint: [1.0, 1.0, 1.0, 1.0],
                clear: false,
                scissor_rect: Some(geometry.scissor_rect),
                source_rect: Some(geometry.source_rect),
                corner_radii: geometry.corner_radii,
                sdf_clip_rect: Some([
                    geometry.physical_rect[0] as f32,
                    geometry.physical_rect[1] as f32,
                    geometry.physical_rect[2] as f32,
                    geometry.physical_rect[3] as f32,
                ]),
                dest_rect: None,
            },
        );
    }

    Ok(())
}

/// Composites a region using the stencil-tested (non-adaptive) path.
///
/// Identical to [`composite_region_standard`] except the composite render pass
/// includes a stencil attachment that clips output to the stencil shape. Used
/// for backdrop blur inside stencil-clipped groups where the blurred region
/// must not spill outside the clip boundary.
///
/// Note: Uniforms must be prepared via `prepare_region_uniforms()` before calling this.
/// The `region_index` must be from the same `prepare_region_uniforms()` call.
/// `ensure_stencil_variants()` must have been called on the material pipeline.
pub(super) fn composite_region_standard_stencil(
    resources: &CompositorResources,
    physical_size: (u32, u32),
    device: &wgpu::Device,
    _queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    region_index: RegionIndex,
    blur_result_in_a: bool,
    config: &BackdropConfig,
    geometry: CompositeGeometry,
    stencil: &StencilCompositeParams<'_>,
) -> Result<(), CompositorError> {
    let pool = resources
        .region_blur_pool
        .as_ref()
        .ok_or(CompositorError::NotInitialized)?;

    let pool_index = region_index.index();
    let blur_result_view = if blur_result_in_a {
        pool.blur_a_view(pool_index)
    } else {
        pool.blur_b_view(pool_index)
    };

    let (width, height) = physical_size;

    if let Some(ref material_pipeline) = resources.material_pipeline {
        material_pipeline.encode_composite_with_region_index_stencil(
            encoder,
            device,
            region_index,
            &MaterialCompositeParams {
                source: blur_result_view,
                target: output,
                viewport_width: width,
                viewport_height: height,
                effect_strength: config.effect_strength,
                clear: false,
                vibrancy: config.vibrancy,
                brightness: config.brightness,
                noise_intensity: config.noise_intensity,
                filter_space: config.filter_space,
                stable_noise: config.noise_stable,
                blue_noise: config.blue_noise,
                time: 0.0,
                scissor_rect: Some(geometry.scissor_rect),
                corner_radii: geometry.corner_radii,
                displacement_shape: config.displacement_shape,
            },
            geometry.source_rect,
            stencil,
        );
    }

    Ok(())
}

/// Composites a region using the adaptive (temporal) path.
///
/// This path uses multi-scale sampling and temporal blending for
/// flicker-free vibrancy over dynamic backdrops.
///
/// Note: Uniforms must be prepared via `prepare_region_uniforms()` before calling this.
/// The `region_index` must be from the same `prepare_region_uniforms()` call.
///
/// # Arguments
///
/// * `scissor_rect` - The scissor rect for rendering (region bounds, clamped to target)
/// * `physical_rect` - The original region bounds (used for clip_rect in uniforms)
pub(super) fn composite_region_adaptive(
    resources: &mut CompositorResources,
    physical_size: (u32, u32),
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    region_index: RegionIndex,
    blur_result_in_a: bool,
    config: &BackdropConfig,
    adaptive_config: &AdaptiveVibrancyConfig,
    geometry: CompositeGeometry,
) -> Result<(), CompositorError> {
    let pool_index = region_index.index();

    // Ensure history texture exists for this region
    {
        let pool = resources
            .region_blur_pool
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        pool.ensure_history_texture(device, pool_index)?;
    }

    let pool = resources
        .region_blur_pool
        .as_ref()
        .ok_or(CompositorError::NotInitialized)?;

    let blur_result_view = if blur_result_in_a {
        pool.blur_a_view(pool_index)
    } else {
        pool.blur_b_view(pool_index)
    };

    // Get history view (may be invalid on first frame, that's ok)
    // Use history_view_unchecked so we always have a texture to bind,
    // even if the history isn't valid yet (temporal_blend will be 0 effect)
    let history_view = pool
        .history_view_unchecked(pool_index)
        .ok_or(CompositorError::NotInitialized)?;

    // Determine effective temporal blend - use 0 if history not valid yet
    // (User provides AdaptiveVibrancyConfig pre-scaled via scaled_for_quality() if needed)
    let effective_temporal = if pool.is_history_valid(pool_index) {
        adaptive_config.temporal_blend
    } else {
        0.0 // First frame, no history to blend with
    };

    let effective_adaptive = AdaptiveVibrancyConfig {
        temporal_blend: effective_temporal,
        ..*adaptive_config
    };

    // Use temporal composite pipeline with dynamic uniform method
    // Uniforms were prepared via prepare_region_uniforms() before this loop
    let (width, height) = physical_size;
    if let Some(ref material_pipeline) = resources.material_pipeline {
        material_pipeline.encode_composite_temporal_with_region_index(
            encoder,
            queue,
            device,
            region_index,
            &TemporalCompositeParams {
                base: MaterialCompositeParams {
                    source: blur_result_view,
                    target: output,
                    viewport_width: width,
                    viewport_height: height,
                    effect_strength: config.effect_strength,
                    clear: false,
                    vibrancy: config.vibrancy,
                    brightness: config.brightness,
                    noise_intensity: config.noise_intensity,
                    filter_space: config.filter_space,
                    stable_noise: config.noise_stable,
                    blue_noise: config.blue_noise,
                    time: 0.0, // Not used - already baked into uniforms
                    scissor_rect: Some(geometry.scissor_rect),
                    corner_radii: geometry.corner_radii,
                    displacement_shape: config.displacement_shape,
                },
                previous_frame: history_view,
                adaptive_config: &effective_adaptive,
            },
            geometry.source_rect, // Not used - already baked into uniforms
        );
    }

    // Note: geometry.physical_rect is not used here - clip_rect is already set in uniforms
    let _ = geometry.physical_rect;

    // Copy the blur result to history for next frame's temporal blending
    {
        let pool = resources
            .region_blur_pool
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let (pool_w, pool_h) = pool.size();

        // Re-acquire blur_result_view in this scope
        let blur_result_view = if blur_result_in_a {
            pool.blur_a_view(pool_index)
        } else {
            pool.blur_b_view(pool_index)
        };

        if let Some(history_view) = pool.history_view_unchecked(pool_index) {
            resources.blit_pipeline.encode_copy_isolated(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: blur_result_view,
                    target: history_view,
                    viewport_width: pool_w,
                    viewport_height: pool_h,
                    tint: [1.0, 1.0, 1.0, 1.0],
                    clear: true,
                    scissor_rect: None,
                    source_rect: None,
                    corner_radii: [0.0; 4],
                    sdf_clip_rect: None,
                    dest_rect: None,
                },
            );
        }
    }

    // Mark history as valid
    {
        let pool = resources
            .region_blur_pool
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        pool.mark_history_valid(pool_index);
    }

    Ok(())
}
