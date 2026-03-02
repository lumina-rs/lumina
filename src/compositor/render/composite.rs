//! Region blur compositing operations.
//!
//! These functions handle the final compositing step of backdrop blur regions,
//! applying material effects (vibrancy, noise, displacement) and optional
//! temporal blending for flicker-free results.

use crate::backend::pipelines::{
    BlitCopyParams, MaterialCompositeParams, RegionIndex, TemporalCompositeParams,
};
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::compositor::{AdaptiveVibrancyConfig, BackdropConfig};

/// Composites a region using the standard (non-adaptive) path.
///
/// Note: Uniforms must be prepared via `prepare_region_uniforms()` before calling this.
/// The `region_index` must be from the same `prepare_region_uniforms()` call.
///
/// # Arguments
///
/// * `scissor_rect` - The scissor rect for rendering (may be expanded for displacement)
/// * `physical_rect` - The original region bounds (used for simple blit path)
#[allow(clippy::too_many_arguments)]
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
    source_rect: [f32; 4],
    scissor_rect: [u32; 4],
    physical_rect: [u32; 4],
    physical_corner_radii: [f32; 4],
) -> Result<(), CompositorError> {
    let pool = resources
        .region_blur_pool
        .as_ref()
        .ok_or(CompositorError::NotInitialized)?;

    // Use .index() to get the raw usize for pool access
    let pool_index = region_index.index();
    let blur_result_view = if blur_result_in_a {
        pool.blur_a_view(pool_index)
    } else {
        pool.blur_b_view(pool_index)
    };

    // Check if material effects are needed
    let has_material_effects = (config.vibrancy - 1.0).abs() > 0.001
        || config.brightness.abs() > 0.001
        || config.noise_intensity > 0.001
        || config.displacement_shape > 0;

    let (width, height) = physical_size;

    if has_material_effects {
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
                    tint: config.tint.into(),
                    clear: false,
                    vibrancy: config.vibrancy,
                    brightness: config.brightness,
                    noise_intensity: config.noise_intensity,
                    linear_space: config.linear_space,
                    stable_noise: config.noise_stable,
                    blue_noise: config.blue_noise,
                    time: 0.0, // Not used - already baked into uniforms
                    scissor_rect: Some(scissor_rect),
                    corner_radii: physical_corner_radii,
                    displacement_shape: config.displacement_shape,
                },
                source_rect, // Not used - already baked into uniforms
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
                tint: config.tint.into(),
                clear: false,
                scissor_rect: Some(physical_rect),
                source_rect: Some(source_rect),
                corner_radii: physical_corner_radii,
            },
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
/// * `scissor_rect` - The scissor rect for rendering (may be expanded for displacement)
/// * `physical_rect` - The original region bounds (used for clip_rect in uniforms)
#[allow(clippy::too_many_arguments)]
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
    source_rect: [f32; 4],
    scissor_rect: [u32; 4],
    physical_rect: [u32; 4],
    physical_corner_radii: [f32; 4],
) -> Result<(), CompositorError> {
    // Use .index() to get the raw usize for pool access
    let pool_index = region_index.index();

    // Ensure history texture exists for this region
    {
        let pool = resources
            .region_blur_pool
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        pool.ensure_history_texture(device, pool_index);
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
                    tint: config.tint.into(),
                    clear: false,
                    vibrancy: config.vibrancy,
                    brightness: config.brightness,
                    noise_intensity: config.noise_intensity,
                    linear_space: config.linear_space,
                    stable_noise: config.noise_stable,
                    blue_noise: config.blue_noise,
                    time: 0.0, // Not used - already baked into uniforms
                    scissor_rect: Some(scissor_rect),
                    corner_radii: physical_corner_radii,
                    displacement_shape: config.displacement_shape,
                },
                previous_frame: history_view,
                adaptive_config: &effective_adaptive,
            },
            source_rect, // Not used - already baked into uniforms
        );
    }

    // Note: physical_rect is not used here - clip_rect is already set in uniforms
    let _ = physical_rect;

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
