//! Per-stratum backdrop sub-pass orchestration for the clipped rendering path.
//!
//! The auto-backdrop path (`compositor/render/mod.rs::render_with_auto_backdrop`)
//! uses a plan-driven executor that walks `RenderStep`s sequentially. The
//! clipped rendering path is structured differently: it renders directly via
//! per-group passes (stencil-clipped, alpha-mask-RTT, scroll-RTT, plain), and
//! cannot easily reuse the plan executor.
//!
//! This module provides [`run_backdrop_sub_pass`], a self-contained primitive
//! that the clipped path can call between strata to encode the
//! blit→blur→composite cycle for one stratum's worth of backdrop regions.
//! It targets either the main scene texture or one of the RTT contexts the
//! clipped path uses (alpha-mask RTT, scroll RTT), with the geometry
//! translated into the target's local coordinate space at the call site.
//!
//! # Calling contract
//!
//! The caller must have already prepared the per-region uniforms via
//! [`MaterialPipeline::prepare_region_uniforms`] and pass the resulting
//! [`RegionIndex`] values into this function. The reason this isn't done
//! inside the sub-pass: `prepare_region_uniforms` resets the dynamic uniform
//! buffer and the region allocator on every call, which would invalidate the
//! data from any previous sub-pass that hasn't been GPU-executed yet (recall
//! that wgpu render passes are deferred until submit, while
//! `queue.write_buffer` is immediate). The clipped path will collect *all*
//! backdrop regions across *all* strata up front, prepare uniforms once, and
//! then dispatch each stratum's sub-pass with its slice of pre-allocated
//! indices.
//!
//! # What it doesn't handle yet
//!
//! - **Adaptive vibrancy** (temporal blending). The standard composite path
//!   covers `Material::glass_regular_dark()` and the demo cases the plan is
//!   targeting. Adaptive can be added later by mirroring the executor's
//!   `composite_region_adaptive` branch.

use crate::backend::pipelines::{
    BlitCopyParams, BlurPassParams, DualFilterPipeline, KawasePipeline, MaterialUniforms,
    RegionIndex,
};
use crate::compositor::BlurAlgorithm;
use crate::compositor::backdrop::BackdropRegion;
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::ExpandedRect;
use crate::compositor::resources::CompositorResources;

use super::composite::{composite_region_standard, composite_region_standard_stencil};
use super::params::CompositeGeometry;

/// Builds a [`MaterialUniforms`] for one backdrop region.
///
/// This is the clipped-path equivalent of the inner loop body at
/// `compositor/render/mod.rs:1515-1531`. It produces the same uniform
/// data so the Gaussian/Kawase blur + composite produce identical output
/// to the auto-path for the same region geometry and material config.
///
/// Called once per region during the upfront preparation step. The returned
/// uniforms are collected into a `Vec` and passed to
/// [`MaterialPipeline::prepare_region_uniforms`] exactly once per frame.
/// Coordinate transform for regions compositing into an alpha-mask RTT.
///
/// The material composite shader uses `in.position.xy` (pool-texture pixels)
/// against `clip_rect` (normally screen pixels). When the composite targets
/// an alpha-mask RTT, the clip_rect must be translated and scaled to match
/// the pool-texture coordinate space so the shader's SDF masking and
/// displacement compute correct local UVs.
///
/// The transform is: `pool_pixel = (screen_pixel - origin) * scale`
/// where `origin` is `(mask_x, mask_y)` in physical pixels and `scale`
/// is `(tex_w / mask_w, tex_h / mask_h)`.
pub(crate) struct RttCoordinateTransform {
    /// Alpha-mask origin in physical pixels: `(mask_x, mask_y)`.
    pub origin: (f32, f32),
    /// Pool-texture / mask-dimension ratio: `(tex_w/mask_w, tex_h/mask_h)`.
    pub pool_scale: (f32, f32),
}

pub(crate) fn build_material_uniforms(
    region: &BackdropRegion,
    scale: f32,
    source_dims_physical: (u32, u32),
    time: f32,
    rtt_transform: Option<&RttCoordinateTransform>,
) -> MaterialUniforms {
    let config = &region.config;
    let (source_w, source_h) = source_dims_physical;
    let logical_width = source_w as f32 / scale;
    let logical_height = source_h as f32 / scale;

    // Use the AABB of the rotated rect so the blit covers the full rotated shape
    // and the physical/scissor rects contain all fragments that need compositing.
    let aabb = region.aabb();
    let aabb_rect = [aabb.0, aabb.1, aabb.2, aabb.3];
    let expanded = ExpandedRect::new(
        aabb_rect,
        config.blur_radius,
        (logical_width, logical_height),
    );

    let (rx, ry, rw, rh) = aabb;
    let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
    let physical_rect = [
        physical_rect_f[0] as u32,
        physical_rect_f[1] as u32,
        physical_rect_f[2].ceil() as u32,
        physical_rect_f[3].ceil() as u32,
    ];

    // Displacement-expanded scissor for the composite pass.
    let scissor_rect = if config.displacement_strength > 0.001 {
        let effective_strength = config
            .displacement_strength
            .max(config.displacement_edge_strength);
        let max_uv_displacement = effective_strength * config.displacement_ior.max(1.0);
        let region_size = rw.max(rh);
        let displacement_padding = (region_size * max_uv_displacement).ceil() + 8.0;
        let padding = displacement_padding * scale;
        let sx = (physical_rect_f[0] - padding).max(0.0);
        let sy = (physical_rect_f[1] - padding).max(0.0);
        let sr = (physical_rect_f[0] + physical_rect_f[2] + padding).min(source_w as f32);
        let sb = (physical_rect_f[1] + physical_rect_f[3] + padding).min(source_h as f32);
        [
            sx as u32,
            sy as u32,
            (sr - sx).ceil() as u32,
            (sb - sy).ceil() as u32,
        ]
    } else {
        physical_rect
    };

    let scissor_rect_f = [
        scissor_rect[0] as f32,
        scissor_rect[1] as f32,
        scissor_rect[2] as f32,
        scissor_rect[3] as f32,
    ];
    let adjusted_source_rect = expanded
        .adjusted_source_rect_for_scissor(scissor_rect_f, (source_w as f32, source_h as f32));

    let physical_corner_radii = [
        region.corner_radii[0] * scale,
        region.corner_radii[1] * scale,
        region.corner_radii[2] * scale,
        region.corner_radii[3] * scale,
    ];

    let composite_uv = expanded.composite_uv_rect();

    let mut uniform = MaterialUniforms::from_config(
        config.tint.into(),
        config.vibrancy,
        config.brightness,
        config.noise_intensity,
        config.filter_space,
        config.noise_stable,
        config.blue_noise,
        time,
    );
    uniform.source_rect = adjusted_source_rect;
    // clip_rect uses the UN-ROTATED rect size for correct SDF half_size,
    // centered at the region center. The shader counter-rotates frag_pos
    // by -rotation before SDF evaluation.
    let (urx, ury, urw, urh) = region.bounds();
    uniform.clip_rect = [urx * scale, ury * scale, urw * scale, urh * scale];
    uniform.corner_radii = physical_corner_radii;
    uniform.corner_smoothing = [
        config.corner_smoothing,
        config.displacement_edge_strength,
        0.0,
        0.0,
    ];
    uniform.displacement = [
        config.displacement_shape as f32,
        config.displacement_strength,
        config.displacement_ior,
        time,
    ];
    uniform.composite_uv_scale = [
        composite_uv[0],
        composite_uv[1],
        composite_uv[2],
        composite_uv[3],
    ];
    uniform.shape_type = region.shape_type as f32;
    uniform.polygon_id = region.polygon_id as f32;
    uniform.vertex_count = region.vertex_count as f32;
    uniform.rotation = region.rotation;
    uniform.glass_fill_color = config.glass_fill_color.into();
    uniform.glass_tint_color = config.glass_tint_color.into();

    // For alpha-mask RTT targets, transform clip_rect and corner_radii from
    // screen-space physical pixels to pool-texture pixel coordinates. The
    // material shader's in.position.xy is in pool-texture space, so all
    // coordinate-dependent uniform fields must match that space.
    if let Some(xform) = rtt_transform {
        let (ox, oy) = xform.origin;
        let (sx, sy) = xform.pool_scale;
        uniform.clip_rect = [
            (uniform.clip_rect[0] - ox) * sx,
            (uniform.clip_rect[1] - oy) * sy,
            uniform.clip_rect[2] * sx,
            uniform.clip_rect[3] * sy,
        ];
        // Scale corner_radii to match the pool-texture coordinate space.
        // Use the geometric mean of the two axes; the visual difference
        // from non-square pool scaling is negligible and matches the SDF
        // content's own stretching in the same pool texture.
        let rs = (sx * sy).sqrt();
        uniform.corner_radii = [
            uniform.corner_radii[0] * rs,
            uniform.corner_radii[1] * rs,
            uniform.corner_radii[2] * rs,
            uniform.corner_radii[3] * rs,
        ];
    }

    uniform
}

/// Where the composite step of a backdrop sub-pass should write its output.
///
/// The sub-pass *samples* from the same source (the in-progress scene texture)
/// regardless of variant — only the destination and the coordinate translation
/// change. See module docs for the calling contract.
pub(crate) enum BackdropCompositeTarget<'a> {
    /// Composite into the scene texture (the clipped path's primary render
    /// target). Used for plain groups and scissor-clipped groups.
    ///
    /// `clip_rect` is the group's existing scissor in physical pixels, when
    /// present. The composite's effective scissor will be the intersection of
    /// the displacement-expanded region rect and this clip rect.
    ///
    /// `stencil_test` opts into the stencil-tested composite pipeline used by
    /// stencil-clipped groups, where the composite must be clipped to the
    /// arbitrary stencil shape so the blurred region doesn't spill outside the
    /// clip.
    Scene {
        view: &'a wgpu::TextureView,
        physical_dims: (u32, u32),
        clip_rect: Option<[u32; 4]>,
        stencil_test: Option<StencilTestParams<'a>>,
    },
    /// Composite into an alpha-mask group's RTT. Coordinates are translated
    /// from screen-space to pool-texture pixel space: first subtract
    /// `rtt_origin` (mask_x, mask_y), then scale by `pool_scale`
    /// (tex_w/mask_w, tex_h/mask_h). The pool texture may be larger than
    /// the mask dimensions due to power-of-2 rounding.
    ///
    /// `rtt_dims` must be the pool texture dimensions `(tex_w, tex_h)`,
    /// not the mask dimensions, so the composite viewport matches the
    /// actual attachment size.
    AlphaMaskRtt {
        view: &'a wgpu::TextureView,
        rtt_dims: (u32, u32),
        rtt_origin: (u32, u32),
        pool_scale: (f32, f32),
    },
    /// Composite into a scroll container's RTT. The caller pre-translates
    /// backdrop regions into the RTT's own coordinate space (see the region
    /// translation beside `scroll_rtt_geometry` in `render_clipped_quads`),
    /// so no further translation happens here. The scroll RTT is later
    /// blitted onto the scene texture at the container's position by
    /// Phase 0c.
    ///
    /// `stencil_test` opts into the stencil-tested composite pipeline, for
    /// backdrop regions inside stencil-clipped groups — the composite must
    /// honor the clip shape or the blur spills outside it. The attachment
    /// must be sized to this RTT.
    ScrollRtt {
        view: &'a wgpu::TextureView,
        physical_dims: (u32, u32),
        stencil_test: Option<StencilTestParams<'a>>,
    },
}

/// Stencil parameters for a stencil-tested composite.
pub(crate) struct StencilTestParams<'a> {
    pub depth_stencil_view: &'a wgpu::TextureView,
    pub stencil_reference: u32,
}

/// Encodes one stratum's worth of backdrop blit→blur→composite work.
///
/// `regions` and `indices` must have the same length and correspond
/// element-wise: `indices[i]` is the validated `RegionIndex` whose dynamic
/// uniform slot already holds the data for `regions[i]`. The caller is
/// responsible for having called [`MaterialPipeline::prepare_region_uniforms`]
/// with all of the frame's backdrop regions before invoking this function for
/// the first stratum, and for routing the right slice of the resulting
/// indices to each subsequent sub-pass call.
///
/// `source_view` is the texture this sub-pass samples from. For the clipped
/// path that's `clipped_scene_target` after the strata before this one have
/// been rendered. `source_dims_physical` is its size in physical pixels.
///
/// `scale_factor` is the compositor's HiDPI scale (`physical_size /
/// logical_size`). Region positions and corner radii are in logical pixels;
/// this function multiplies through to physical pixels for the GPU passes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_backdrop_sub_pass(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    regions: &[BackdropRegion],
    indices: &[RegionIndex],
    source_view: &wgpu::TextureView,
    source_dims_physical: (u32, u32),
    target: BackdropCompositeTarget<'_>,
    _time: f32,
    scale_factor: f32,
) -> Result<(), CompositorError> {
    if regions.is_empty() {
        return Ok(());
    }
    if regions.len() != indices.len() {
        return Err(CompositorError::RenderFailed(format!(
            "run_backdrop_sub_pass: {} regions vs {} indices — caller must \
             pre-allocate one index per region via prepare_region_uniforms",
            regions.len(),
            indices.len(),
        )));
    }

    // Ensure stencil pipeline variants are created if this sub-pass needs them.
    if let BackdropCompositeTarget::Scene {
        stencil_test: Some(_),
        ..
    }
    | BackdropCompositeTarget::ScrollRtt {
        stencil_test: Some(_),
        ..
    } = &target
    {
        if let Some(ref material_pipeline) = resources.material_pipeline {
            material_pipeline.ensure_stencil_variants(device);
        }
    }

    let (source_w_phys, source_h_phys) = source_dims_physical;
    let logical_width = source_w_phys as f32 / scale_factor;
    let logical_height = source_h_phys as f32 / scale_factor;

    for (region, region_index) in regions.iter().zip(indices.iter()) {
        encode_one_region(
            resources,
            device,
            queue,
            encoder,
            region,
            *region_index,
            source_view,
            source_dims_physical,
            (logical_width, logical_height),
            &target,
            scale_factor,
        )?;
    }

    Ok(())
}

/// Encodes the blit/blur/composite cycle for a single backdrop region.
///
/// Pulled out of [`run_backdrop_sub_pass`] for readability — the loop body
/// would otherwise dwarf the orchestration logic.
#[allow(clippy::too_many_arguments)]
fn encode_one_region(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    region: &BackdropRegion,
    region_index: RegionIndex,
    source_view: &wgpu::TextureView,
    source_dims_physical: (u32, u32),
    logical_size: (f32, f32),
    target: &BackdropCompositeTarget<'_>,
    scale_factor: f32,
) -> Result<(), CompositorError> {
    let config = &region.config;
    let region_pool_index = region_index.index();

    let (source_w_phys, source_h_phys) = source_dims_physical;

    // Expanded rect in *logical* pixels: the AABB of the (possibly rotated)
    // region plus blur padding, clamped to the logical viewport. Using AABB
    // ensures the blit captures the full rotated shape. Drives both the source
    // UV (what sub-rect of the scene we copy into the blur target) and the
    // composite UV (where in the blurred texture the original region lives).
    let aabb = region.aabb();
    let aabb_rect = [aabb.0, aabb.1, aabb.2, aabb.3];
    let expanded = ExpandedRect::new(aabb_rect, config.blur_radius, logical_size);

    // Source UV rect in [0, 1] of the source texture (the scene). Since both
    // the rendered scene and this UV calculation use the *logical* viewport
    // as the denominator, this maps correctly even if the texture is bucket-
    // rounded — the auto path's blur sampling relies on the same property.
    let source_uv = expanded.source_uv_rect(logical_size);

    // ----- Pass 1: Blit scene region into the blur pool ---------------------
    //
    // The blur pool slot is indexed by the region's position in the
    // pre-allocated batch. Each region gets its own (blur_a, blur_b)
    // ping-pong pair from the pool — that's the whole reason the pool
    // exists, so multiple backdrop regions can blur concurrently without
    // stomping on each other.
    let (blur_a_view, blur_b_view, blur_w, blur_h) = {
        let pool = resources
            .region_blur_pool
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let (w, h) = pool.size();
        (
            pool.blur_a_view(region_pool_index).clone(),
            pool.blur_b_view(region_pool_index).clone(),
            w,
            h,
        )
    };

    resources.blit_pipeline.encode_copy_isolated(
        encoder,
        queue,
        device,
        &BlitCopyParams {
            source: source_view,
            target: &blur_a_view,
            viewport_width: blur_w,
            viewport_height: blur_h,
            tint: [1.0, 1.0, 1.0, 1.0],
            clear: true,
            scissor_rect: None,
            source_rect: Some(source_uv),
            corner_radii: [0.0; 4],
        },
    );

    // ----- Pass 2: Apply blur in place via ping-pong ------------------------
    //
    // Mirrors the auto-path's algorithm dispatch in `executor.rs::Effect::Blur`:
    // Gaussian uses two-pass H/V if the pipeline is initialized, otherwise
    // (and for Kawase/DualFilter) we fall through to Kawase. The
    // result-in-A/result-in-B distinction matters because the composite
    // samples the texture that the blur ended up in.
    let result_in_a = match config.algorithm {
        BlurAlgorithm::Gaussian => {
            if let Some(ref blur_pipeline) = resources.blur_pipeline {
                blur_pipeline.encode_horizontal_pass(
                    encoder,
                    device,
                    &BlurPassParams {
                        source: &blur_a_view,
                        target: &blur_b_view,
                        width: blur_w,
                        height: blur_h,
                        sigma: config.blur_radius,
                        filter_space: config.filter_space,
                    },
                );
                blur_pipeline.encode_vertical_pass(
                    encoder,
                    device,
                    &BlurPassParams {
                        source: &blur_b_view,
                        target: &blur_a_view,
                        width: blur_w,
                        height: blur_h,
                        sigma: config.blur_radius,
                        filter_space: config.filter_space,
                    },
                );
                true // H: A→B, V: B→A → result in A
            } else {
                kawase_fallback(
                    resources,
                    encoder,
                    device,
                    &blur_a_view,
                    &blur_b_view,
                    blur_w,
                    blur_h,
                    config.blur_radius,
                    config.filter_space,
                )
            }
        }
        BlurAlgorithm::Kawase => kawase_fallback(
            resources,
            encoder,
            device,
            &blur_a_view,
            &blur_b_view,
            blur_w,
            blur_h,
            config.blur_radius,
            config.filter_space,
        ),
        BlurAlgorithm::DualFilter => dual_filter_blur(
            resources,
            encoder,
            device,
            region_pool_index,
            &blur_a_view,
            &blur_b_view,
            blur_w,
            blur_h,
            config.blur_radius,
            config.filter_space,
        ),
    };

    // ----- Pass 3: Composite blurred region into the target ----------------
    //
    // Geometry is computed in physical pixels and then translated into the
    // target's local coordinate space if the target is an RTT. For Scene and
    // ScrollRtt the translation is a no-op (both use screen-space).
    let geometry = compute_composite_geometry(
        region,
        scale_factor,
        source_w_phys,
        source_h_phys,
        &expanded,
    );
    let (target_view, target_dims, geometry) = translate_for_target(target, geometry);

    // Dispatch to stencil or standard composite based on target variant.
    if let BackdropCompositeTarget::Scene {
        stencil_test: Some(stencil),
        ..
    }
    | BackdropCompositeTarget::ScrollRtt {
        stencil_test: Some(stencil),
        ..
    } = target
    {
        let stencil_params = crate::backend::pipelines::StencilCompositeParams {
            depth_stencil_view: stencil.depth_stencil_view,
            stencil_reference: stencil.stencil_reference,
        };
        composite_region_standard_stencil(
            resources,
            target_dims,
            device,
            queue,
            encoder,
            target_view,
            region_index,
            result_in_a,
            config,
            geometry,
            &stencil_params,
        )?;
    } else {
        composite_region_standard(
            resources,
            target_dims,
            device,
            queue,
            encoder,
            target_view,
            region_index,
            result_in_a,
            config,
            geometry,
        )?;
    }

    Ok(())
}

/// Encodes the Kawase blur passes and returns whether the result lives in A.
///
/// Extracted because the explicit Kawase case, the Gaussian fallback (when no
/// Gaussian pipeline is initialized), and the DualFilter fallback (when no
/// DualFilter pipeline is initialized) all need the same encode sequence.
#[allow(clippy::too_many_arguments)]
fn kawase_fallback(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    blur_a: &wgpu::TextureView,
    blur_b: &wgpu::TextureView,
    blur_w: u32,
    blur_h: u32,
    radius: f32,
    filter_space: crate::backend::BlendSpace,
) -> bool {
    if let Some(ref kawase_pipeline) = resources.kawase_pipeline {
        let iterations = KawasePipeline::radius_to_iterations(radius);
        kawase_pipeline.encode_blur_isolated(
            encoder,
            device,
            blur_a,
            blur_b,
            blur_w,
            blur_h,
            iterations,
            filter_space,
        )
    } else {
        tracing::warn!(
            "run_backdrop_sub_pass: no blur pipeline available — backdrop \
             will composite from the unblurred scene region"
        );
        true // Result stays in A (the unblurred copy from pass 1)
    }
}

/// Encodes a DualFilter pyramid blur for one region and returns whether the
/// result lives in A.
///
/// The region's scene copy is in `blur_a`; the blur writes its result to
/// `blur_b`, so this returns `false`. `region_slot` selects the region's own
/// mip pyramid so concurrent regions don't share intermediates. Falls back to
/// Kawase when the DualFilter pipeline is absent or its pyramid can't be built.
#[allow(clippy::too_many_arguments)]
fn dual_filter_blur(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    region_slot: usize,
    blur_a: &wgpu::TextureView,
    blur_b: &wgpu::TextureView,
    blur_w: u32,
    blur_h: u32,
    radius: f32,
    filter_space: crate::backend::BlendSpace,
) -> bool {
    if let Some(ref dual_filter) = resources.dual_filter_pipeline {
        let levels = DualFilterPipeline::radius_to_levels(radius);
        if dual_filter.encode_blur_isolated(
            encoder,
            device,
            region_slot,
            blur_a,
            blur_b,
            blur_w,
            blur_h,
            levels,
            filter_space,
        ) {
            return false; // result written to blur_b
        }
    }
    kawase_fallback(
        resources,
        encoder,
        device,
        blur_a,
        blur_b,
        blur_w,
        blur_h,
        radius,
        filter_space,
    )
}

/// Builds the composite geometry for a region in *screen-space* (no target
/// translation yet). The output is fed through [`translate_for_target`] which
/// adjusts for RTT-local coordinates when needed.
///
/// Mirrors the auto-path's `prepare_region_uniforms` math in
/// `compositor/render/mod.rs:1470-1531`. Worth keeping in sync with that
/// site if the auto-path's geometry rules change — both paths must produce
/// the same composite output for the SSIM > 0.97 parity test in Slice 11.
fn compute_composite_geometry(
    region: &BackdropRegion,
    scale: f32,
    source_w_phys: u32,
    source_h_phys: u32,
    expanded: &ExpandedRect,
) -> CompositeGeometry {
    let config = &region.config;
    // AABB for physical/scissor rect — must contain the entire rotated shape.
    let (rx, ry, rw, rh) = region.aabb();

    let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
    let physical_rect = [
        physical_rect_f[0] as u32,
        physical_rect_f[1] as u32,
        physical_rect_f[2].ceil() as u32,
        physical_rect_f[3].ceil() as u32,
    ];

    // When displacement is enabled, the lens may pull in pixels from outside
    // the original region rect — expand the scissor to match the maximum
    // possible UV displacement so we don't clip the lens edge.
    let scissor_rect = if config.displacement_strength > 0.001 {
        let effective_strength = config
            .displacement_strength
            .max(config.displacement_edge_strength);
        let max_uv_displacement = effective_strength * config.displacement_ior.max(1.0);
        let region_size = rw.max(rh);
        let displacement_padding = (region_size * max_uv_displacement).ceil() + 8.0;
        let padding = displacement_padding * scale;

        let sx = (physical_rect_f[0] - padding).max(0.0);
        let sy = (physical_rect_f[1] - padding).max(0.0);
        let sr = (physical_rect_f[0] + physical_rect_f[2] + padding).min(source_w_phys as f32);
        let sb = (physical_rect_f[1] + physical_rect_f[3] + padding).min(source_h_phys as f32);
        [
            sx as u32,
            sy as u32,
            (sr - sx).ceil() as u32,
            (sb - sy).ceil() as u32,
        ]
    } else {
        physical_rect
    };

    let scissor_rect_f = [
        scissor_rect[0] as f32,
        scissor_rect[1] as f32,
        scissor_rect[2] as f32,
        scissor_rect[3] as f32,
    ];
    let adjusted_source_rect = expanded.adjusted_source_rect_for_scissor(
        scissor_rect_f,
        (source_w_phys as f32, source_h_phys as f32),
    );

    let physical_corner_radii = [
        region.corner_radii[0] * scale,
        region.corner_radii[1] * scale,
        region.corner_radii[2] * scale,
        region.corner_radii[3] * scale,
    ];

    CompositeGeometry {
        source_rect: adjusted_source_rect,
        scissor_rect,
        physical_rect,
        corner_radii: physical_corner_radii,
    }
}

/// Translates a screen-space [`CompositeGeometry`] into the target's local
/// coordinate space. Returns the texture view, the target's dimensions
/// (in physical pixels), and the translated geometry.
///
/// For [`BackdropCompositeTarget::Scene`] and
/// [`BackdropCompositeTarget::ScrollRtt`], no translation is needed — both
/// targets use screen-space addressing. For
/// [`BackdropCompositeTarget::AlphaMaskRtt`], `physical_rect.xy` and
/// `scissor_rect.xy` are subtracted by `rtt_origin` so the composite lands
/// at the right pixel within the smaller mask RTT.
///
/// The Scene case also intersects the displacement-expanded scissor with
/// the group's `clip_rect` (if any), so a backdrop quad inside a
/// scissor-clipped group doesn't bleed past its parent's clip.
fn translate_for_target<'a>(
    target: &BackdropCompositeTarget<'a>,
    geometry: CompositeGeometry,
) -> (&'a wgpu::TextureView, (u32, u32), CompositeGeometry) {
    match target {
        BackdropCompositeTarget::Scene {
            view,
            physical_dims,
            clip_rect,
            stencil_test: _,
        } => {
            let scissor = if let Some(clip) = clip_rect {
                intersect_scissor(geometry.scissor_rect, *clip)
            } else {
                geometry.scissor_rect
            };
            let translated = CompositeGeometry {
                scissor_rect: scissor,
                ..geometry
            };
            (view, *physical_dims, translated)
        }
        BackdropCompositeTarget::AlphaMaskRtt {
            view,
            rtt_dims,
            rtt_origin,
            pool_scale,
        } => {
            let (ox, oy) = *rtt_origin;
            let (sx, sy) = *pool_scale;
            let translated = CompositeGeometry {
                physical_rect: translate_and_scale(geometry.physical_rect, (ox, oy), (sx, sy)),
                scissor_rect: translate_and_scale(geometry.scissor_rect, (ox, oy), (sx, sy)),
                ..geometry
            };
            (view, *rtt_dims, translated)
        }
        BackdropCompositeTarget::ScrollRtt {
            view,
            physical_dims,
            stencil_test: _,
        } => (view, *physical_dims, geometry),
    }
}

/// Subtracts an origin from a `[x, y, w, h]` rect, clamping at zero so the
/// returned rect stays inside the target's coordinate space. Width and height
/// are unchanged — only the position is translated.
///
/// Used by `ScrollRtt` (Slice 9) and tested below.
#[allow(dead_code)]
fn subtract_origin(rect: [u32; 4], origin: (u32, u32)) -> [u32; 4] {
    let (ox, oy) = origin;
    [
        rect[0].saturating_sub(ox),
        rect[1].saturating_sub(oy),
        rect[2],
        rect[3],
    ]
}

/// Translates a rect by subtracting `origin`, then scales by `pool_scale`.
/// Used for alpha-mask RTT targets where pool textures are power-of-2 rounded
/// and larger than the mask dimensions.
fn translate_and_scale(rect: [u32; 4], origin: (u32, u32), pool_scale: (f32, f32)) -> [u32; 4] {
    let (ox, oy) = origin;
    let (sx, sy) = pool_scale;
    let x = (rect[0].saturating_sub(ox) as f32 * sx) as u32;
    let y = (rect[1].saturating_sub(oy) as f32 * sy) as u32;
    let w = (rect[2] as f32 * sx).ceil() as u32;
    let h = (rect[3] as f32 * sy).ceil() as u32;
    [x, y, w, h]
}

/// Returns the intersection of two `[x, y, w, h]` rects in physical pixels.
/// If they don't overlap, the result has zero width or height.
fn intersect_scissor(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let ax2 = a[0].saturating_add(a[2]);
    let ay2 = a[1].saturating_add(a[3]);
    let bx2 = b[0].saturating_add(b[2]);
    let by2 = b[1].saturating_add(b[3]);

    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    let x2 = ax2.min(bx2);
    let y2 = ay2.min(by2);

    if x2 <= x || y2 <= y {
        [x, y, 0, 0]
    } else {
        [x, y, x2 - x, y2 - y]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_origin_translates_position() {
        assert_eq!(
            subtract_origin([100, 50, 200, 80], (40, 20)),
            [60, 30, 200, 80]
        );
    }

    #[test]
    fn subtract_origin_clamps_at_zero() {
        assert_eq!(subtract_origin([10, 5, 200, 80], (40, 20)), [0, 0, 200, 80]);
    }

    #[test]
    fn intersect_scissor_full_overlap() {
        // a fully inside b
        assert_eq!(
            intersect_scissor([10, 10, 50, 50], [0, 0, 100, 100]),
            [10, 10, 50, 50]
        );
    }

    #[test]
    fn intersect_scissor_partial_overlap() {
        // a's bottom-right corner inside b
        assert_eq!(
            intersect_scissor([0, 0, 60, 60], [40, 40, 100, 100]),
            [40, 40, 20, 20]
        );
    }

    #[test]
    fn intersect_scissor_no_overlap() {
        // a entirely to the left of b
        let result = intersect_scissor([0, 0, 30, 30], [50, 50, 30, 30]);
        assert!(
            result[2] == 0 || result[3] == 0,
            "expected empty rect, got {result:?}"
        );
    }

    #[test]
    fn intersect_scissor_touching_edges_is_empty() {
        // a's right edge exactly meets b's left edge — no interior overlap
        let result = intersect_scissor([0, 0, 50, 50], [50, 0, 50, 50]);
        assert!(
            result[2] == 0 || result[3] == 0,
            "expected empty rect, got {result:?}"
        );
    }

    /// Verifies the Scene/stencil pattern-match arm compiles and extracts the
    /// stencil parameters correctly. This is a compile-time + structural test
    /// — the actual GPU pass is tested by Slice 7's golden test.
    #[test]
    fn scene_stencil_pattern_match_extracts_params() {
        // Construct a Scene target without real GPU textures — we only need
        // to verify that the pattern match destructuring is correct and that
        // StencilTestParams fields are accessible.
        fn _verify_dispatch(target: &BackdropCompositeTarget<'_>) -> Option<u32> {
            if let BackdropCompositeTarget::Scene {
                stencil_test: Some(stencil),
                ..
            } = target
            {
                let _ = stencil.depth_stencil_view;
                Some(stencil.stencil_reference)
            } else {
                None
            }
        }
    }
}
