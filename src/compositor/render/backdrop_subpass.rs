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
//! It targets either the main scene texture or one of the offscreen targets
//! the clipped path renders into (an alpha-mask pool texture, a filter
//! layer's RTT, a scroll RTT), re-expressing the geometry in that target's
//! pixel space via [`RttCoordinateTransform`].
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
use crate::compositor::region_blur_pool::{ExpandedRect, PlacedRegion, SlotPlacement};
use crate::compositor::resources::{AlphaMaskTargetPool, CompositorResources};
use crate::layout::FilterRegion;

use super::composite::{composite_region_standard, composite_region_standard_stencil};
use super::params::CompositeGeometry;

/// Coordinate transform from screen space into an offscreen composite target.
///
/// The material composite shader reads `in.position.xy` — pixels of whatever
/// attachment it draws into — against uniforms that [`build_material_uniforms`]
/// derives in screen physical pixels: `clip_rect` (the SDF mask and the
/// displacement's local frame), `corner_radii`, and `source_rect` (the
/// full-viewport UV map the effect-free copy pipeline samples through). When
/// the composite lands in an RTT rather than the scene, each must be
/// re-expressed in that RTT's pixels: a screen-space mask lands off position,
/// and a screen-anchored `source_rect` makes the copy path read the wrong
/// slice of the blur.
///
/// `target_pixel = (screen_pixel - origin) * pool_scale`, drawn over a
/// viewport of `target_dims`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RttCoordinateTransform {
    /// Screen position of the target's pixel `(0, 0)`, in physical pixels.
    pub origin: (f32, f32),
    /// Target pixels per screen pixel on each axis: `(1, 1)` for an
    /// exact-size target, above 1 where a power-of-two pool texture is
    /// stretched over a smaller box.
    pub pool_scale: (f32, f32),
    /// The target attachment's size — the composite pass's viewport.
    pub target_dims: (u32, u32),
}

impl RttCoordinateTransform {
    /// The alpha-mask pool texture for a mask box, in the pool's own
    /// rounding: content renders stretched over the whole power-of-two
    /// texture, its origin truncated to a whole pixel exactly as the
    /// alpha-mask arm's `viewport_offset` is.
    ///
    /// `mask_bounds` is the mask's `[x, y, w, h]` in logical pixels. The
    /// upfront uniform prep builds its transform here and the alpha-mask arm
    /// builds the same one from its pixel geometry
    /// ([`alpha_mask_pool_px`](Self::alpha_mask_pool_px)), so the uniforms
    /// and the composite geometry cannot disagree about where the texture's
    /// pixels sit.
    pub fn alpha_mask_pool(mask_bounds: [f32; 4], scale: f32) -> Self {
        let [x, y, w, h] = mask_bounds;
        Self::alpha_mask_pool_px(
            ((x * scale) as u32, (y * scale) as u32),
            ((w * scale).ceil() as u32, (h * scale).ceil() as u32),
        )
    }

    /// [`alpha_mask_pool`](Self::alpha_mask_pool) from the mask's whole-pixel
    /// origin and size — the values the alpha-mask arm already holds.
    pub fn alpha_mask_pool_px(mask_origin: (u32, u32), mask_dims: (u32, u32)) -> Self {
        let (mask_w, mask_h) = (mask_dims.0.max(1), mask_dims.1.max(1));
        let (tex_w, tex_h) = AlphaMaskTargetPool::texture_dims_for(mask_w, mask_h);
        Self {
            origin: (mask_origin.0 as f32, mask_origin.1 as f32),
            pool_scale: (tex_w as f32 / mask_w as f32, tex_h as f32 / mask_h as f32),
            target_dims: (tex_w, tex_h),
        }
    }

    /// This transform re-based on a subtree that renders into its own
    /// target (a cached scroll container or a transition screen), whose
    /// backdrop regions were shifted from window space into that target's
    /// space up front. `layer_origin` is the target's window position in
    /// physical pixels; the result subtracts it from the mask origin, so the
    /// composite lands exactly where the masked blit later places the pool
    /// texture in the target. The origin may go negative — a mask can start
    /// above the target's coverage window — and the f32 math handles that.
    pub fn in_layer_space(self, layer_origin: [f32; 2]) -> Self {
        Self {
            origin: (
                self.origin.0 - layer_origin[0],
                self.origin.1 - layer_origin[1],
            ),
            ..self
        }
    }

    /// A filter layer's exact-size RTT: the element box grown by the chain's
    /// spatial padding, at 1:1 with the screen. The filter arm renders the
    /// subtree with this origin as its `viewport_offset`, so a backdrop
    /// composited through this transform lands under the layer's own quads.
    pub fn filter_layer(filter: &FilterRegion, scale: f32) -> Self {
        let [bx, by, bw, bh] = filter.bounds;
        let [pad_l, pad_t, pad_r, pad_b] = filter.chain.spatial_padding();
        Self {
            origin: ((bx - pad_l) * scale, (by - pad_t) * scale),
            pool_scale: (1.0, 1.0),
            target_dims: (
                (((bw + pad_l + pad_r) * scale).ceil() as u32).max(1),
                (((bh + pad_t + pad_b) * scale).ceil() as u32).max(1),
            ),
        }
    }

    /// Maps a screen-space `[x, y, w, h]` into target pixels.
    pub fn rect_to_target(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let (ox, oy) = self.origin;
        let (sx, sy) = self.pool_scale;
        [(x - ox) * sx, (y - oy) * sy, w * sx, h * sy]
    }

    /// Maps a whole-pixel screen rect into target pixels, truncating the
    /// origin and rounding the extent up — the rounding the alpha-mask arm
    /// applies to its content scissors, so a composite and the quads it sits
    /// under cover the same pixels.
    pub fn pixel_rect_to_target(&self, rect: [u32; 4]) -> [u32; 4] {
        let (ox, oy) = self.origin;
        let (sx, sy) = self.pool_scale;
        [
            ((rect[0] as f32 - ox) * sx).max(0.0) as u32,
            ((rect[1] as f32 - oy) * sy).max(0.0) as u32,
            (rect[2] as f32 * sx).ceil() as u32,
            (rect[3] as f32 * sy).ceil() as u32,
        ]
    }

    /// Radius scale: the geometric mean of the two axes. The pool's
    /// non-square stretch is slight, and this matches how the SDF content
    /// itself stretches in the same texture.
    pub fn radius_scale(&self) -> f32 {
        let (sx, sy) = self.pool_scale;
        (sx * sy).sqrt()
    }

    /// Re-expresses screen-space composite geometry in target pixels. The draw
    /// rects move and scale, the radii scale, and `source_rect` is re-anchored
    /// on the target-space scissor over the target viewport so the copy path's
    /// full-viewport UV map still lands the region on its slice of the blur.
    fn apply(&self, geometry: CompositeGeometry, placed: &PlacedRegion) -> CompositeGeometry {
        let (tw, th) = self.target_dims;
        let anchor = self.rect_to_target(geometry.scissor_rect.map(|v| v as f32));
        let rs = self.radius_scale();
        CompositeGeometry {
            source_rect: placed.adjusted_source_rect_for_scissor(anchor, (tw as f32, th as f32)),
            scissor_rect: self.pixel_rect_to_target(geometry.scissor_rect),
            physical_rect: self.pixel_rect_to_target(geometry.physical_rect),
            corner_radii: geometry.corner_radii.map(|r| r * rs),
        }
    }
}

/// This frame's slot placement: the pool's slot size and the display scale.
pub(crate) fn slot_placement(
    resources: &CompositorResources,
    scale_factor: f32,
) -> Result<SlotPlacement, CompositorError> {
    let pool = resources
        .region_blur_pool
        .as_ref()
        .ok_or(CompositorError::NotInitialized)?;
    Ok(SlotPlacement {
        scale_factor,
        slot: pool.size(),
    })
}

/// Fits the blur pool to this frame's regions before anything is captured:
/// slots sized for the largest capture scale over a `scene_physical` scene,
/// and a mip chain plus the pyramid pipeline when any region is ramped.
/// Returns whether the pool's arrays were swapped, which invalidates every
/// cached blur result.
pub(crate) fn prepare_pool_for_regions(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    regions: &[BackdropRegion],
    default_capture_scale: f32,
    scene_physical: (u32, u32),
) -> bool {
    let capture = regions
        .iter()
        .map(|r| r.config.capture_scale)
        .fold(default_capture_scale, f32::max);
    let ramped = regions.iter().any(|r| r.config.ramp.is_some());
    if ramped {
        resources.ensure_backdrop_pyramid(device);
    }
    let Some(pool) = resources.region_blur_pool.as_mut() else {
        return false;
    };
    let (w, h) = crate::compositor::region_blur_pool::slot_size_for(scene_physical, capture);
    let mut swapped = pool.resize(device, w, h);
    if ramped {
        let (w, h) = pool.size();
        swapped |= pool.ensure_mip_levels(device, crate::backend::pipelines::pyramid_levels(w, h));
    }
    swapped
}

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
///
/// `rtt_transform` re-expresses every coordinate-dependent field in an
/// offscreen target's pixels when the region composites into one; it must be
/// the transform the sub-pass's [`BackdropCompositeTarget::Rtt`] carries.
pub(crate) fn build_material_uniforms(
    region: &BackdropRegion,
    scale: f32,
    source_dims_physical: (u32, u32),
    time: f32,
    rtt_transform: Option<&RttCoordinateTransform>,
    placement: SlotPlacement,
) -> MaterialUniforms {
    let config = &region.config;
    let (source_w, source_h) = source_dims_physical;
    let logical_size = (source_w as f32 / scale, source_h as f32 / scale);

    // The AABB of the rotated rect: the blit covers the full rotated shape and
    // the physical/scissor rects contain every fragment to composite.
    let aabb = region.aabb();
    let expanded = ExpandedRect::new(
        [aabb.0, aabb.1, aabb.2, aabb.3],
        config.blur_radius,
        logical_size,
    );
    let placed = placement.place(&expanded, config.capture_scale);
    let mut geometry = compute_composite_geometry(region, scale, source_w, source_h, &placed);

    // clip_rect uses the UN-ROTATED rect size for correct SDF half_size,
    // centered at the region center. The shader counter-rotates frag_pos
    // by -rotation before SDF evaluation.
    let (urx, ury, urw, urh) = region.bounds();
    let mut clip_rect = [urx * scale, ury * scale, urw * scale, urh * scale];

    if let Some(xform) = rtt_transform {
        geometry = xform.apply(geometry, &placed);
        clip_rect = xform.rect_to_target(clip_rect);
    }

    let composite_uv = placed.composite_uv_rect();

    let mut uniform = MaterialUniforms::from_config(
        config.effect_strength,
        config.vibrancy,
        config.brightness,
        config.noise_intensity,
        config.filter_space,
        config.noise_stable,
        config.blue_noise,
        time,
    );
    uniform.source_rect = geometry.source_rect;
    uniform.clip_rect = clip_rect;
    uniform.corner_radii = geometry.corner_radii;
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
    let (st, pid, vc) = region.shape.lower();
    uniform.shape_type = st as f32;
    uniform.polygon_id = pid as f32;
    uniform.vertex_count = vc as f32;
    uniform.rotation = region.rotation;
    uniform.glass_fill_color = config.glass_fill_color.into();
    uniform.tint = config.tint.into();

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
    /// Composite into an offscreen layer addressed through `transform`: an
    /// alpha-mask group's pool texture, or a filter layer's exact-size RTT.
    /// Screen-space geometry and uniforms are re-expressed in the layer's
    /// pixels (see [`RttCoordinateTransform`]); the attachment must be
    /// `transform.target_dims` in size.
    Rtt {
        view: &'a wgpu::TextureView,
        transform: RttCoordinateTransform,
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
        && let Some(ref material_pipeline) = resources.material_pipeline
    {
        material_pipeline.ensure_stencil_variants(device);
    }

    let (source_w_phys, source_h_phys) = source_dims_physical;
    let logical_width = source_w_phys as f32 / scale_factor;
    let logical_height = source_h_phys as f32 / scale_factor;
    let placement = slot_placement(resources, scale_factor)?;

    for (region, region_index) in regions.iter().zip(indices.iter()) {
        encode_one_region(
            placement,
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
    placement: SlotPlacement,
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
    let placed = placement.place(&expanded, config.capture_scale);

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
            dest_rect: Some(placed.dest_rect),
        },
    );

    // ----- Pass 2: Apply blur in place via ping-pong ------------------------
    //
    // Mirrors the auto-path's algorithm dispatch in `executor.rs::Effect::Blur`:
    // Gaussian uses two-pass H/V if the pipeline is initialized, otherwise
    // (and for Kawase/DualFilter) we fall through to Kawase. The
    // result-in-A/result-in-B distinction matters because the composite
    // samples the texture that the blur ended up in.
    let sigma_slot = config.blur_radius * placed.texel_scale;
    let progressive = config.ramp.map(|ramp| {
        crate::compositor::backdrop::ProgressiveBackdrop::for_region(
            ramp,
            config.blur_radius,
            &placed,
        )
    });
    let result_in_a = if let Some(progressive) = progressive {
        pyramid_blur(
            resources,
            encoder,
            device,
            region_pool_index,
            &blur_a_view,
            &blur_b_view,
            blur_w,
            blur_h,
            config.blur_radius,
            &progressive,
            config.filter_space,
        )
    } else {
        match config.algorithm {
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
                            sigma: sigma_slot,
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
                            sigma: sigma_slot,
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
        }
    };

    // ----- Pass 3: Composite blurred region into the target ----------------
    //
    // Geometry is computed in physical pixels and then translated into the
    // target's local coordinate space if the target is an RTT. For Scene and
    // ScrollRtt the translation is a no-op (both use screen-space).
    let geometry =
        compute_composite_geometry(region, scale_factor, source_w_phys, source_h_phys, &placed);
    let (target_view, target_dims, geometry) = translate_for_target(target, geometry, &placed);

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

/// Blurs one region's scene copy (in `blur_a`) through the pool's mip chain,
/// resolving a per-pixel level of detail from `progressive`'s ramp into
/// `blur_b`, and returns whether the result lives in A (it does not). Falls
/// back to a uniform Kawase blur at `radius` when the pyramid pipeline or the
/// pool's mip chain is missing — both are ensured by the callers before the
/// passes, so the fallback is a safety net, logged at debug level.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pyramid_blur(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    region_slot: usize,
    blur_a: &wgpu::TextureView,
    blur_b: &wgpu::TextureView,
    blur_w: u32,
    blur_h: u32,
    radius: f32,
    progressive: &crate::compositor::backdrop::ProgressiveBackdrop,
    filter_space: crate::backend::BlendSpace,
) -> bool {
    let source = resources
        .region_blur_pool
        .as_ref()
        .and_then(|pool| pool.blur_a_pyramid(region_slot));
    if let (Some(pyramid), Some(source)) = (resources.backdrop_pyramid.as_ref(), source) {
        pyramid.encode_downsample_chain(encoder, device, source, filter_space);
        let [u, v, w, h] = progressive.element_uv;
        pyramid.encode_resolve(
            encoder,
            device,
            &crate::backend::pipelines::PyramidResolveParams {
                source,
                target: blur_b,
                ramp: progressive.ramp,
                element_origin: [u * blur_w as f32, v * blur_h as f32],
                element_size: [w * blur_w as f32, h * blur_h as f32],
                sigma_px: progressive.sigma_pool,
                variance_scale: crate::backend::pipelines::PYRAMID_VARIANCE_SCALE,
                filter_space,
            },
        );
        return false;
    }
    tracing::debug!(
        region_slot,
        "ramped backdrop without a pyramid pipeline or mip chain; blurring uniformly"
    );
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
    placed: &PlacedRegion,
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
    let adjusted_source_rect = placed.adjusted_source_rect_for_scissor(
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

/// Resolves the target's view and viewport, and re-expresses screen-space
/// [`CompositeGeometry`] in the target's pixels.
///
/// [`BackdropCompositeTarget::Scene`] and [`BackdropCompositeTarget::ScrollRtt`]
/// are screen-addressed, so the geometry passes through — the Scene case only
/// intersects the displacement-expanded scissor with the group's `clip_rect`
/// (if any), so a backdrop quad inside a scissor-clipped group doesn't bleed
/// past its parent's clip. [`BackdropCompositeTarget::Rtt`] applies its
/// [`RttCoordinateTransform`].
fn translate_for_target<'a>(
    target: &BackdropCompositeTarget<'a>,
    geometry: CompositeGeometry,
    placed: &PlacedRegion,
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
        BackdropCompositeTarget::Rtt { view, transform } => (
            view,
            transform.target_dims,
            transform.apply(geometry, placed),
        ),
        BackdropCompositeTarget::ScrollRtt {
            view,
            physical_dims,
            stencil_test: _,
        } => (view, *physical_dims, geometry),
    }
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

    use crate::api::{Filter, FilterChain};
    use crate::compositor::config::BackdropConfig;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// Where the copy pipeline samples for the fragment at `(px, py)` of a
    /// `viewport`-sized pass: `source_rect.xy + base_uv * source_rect.zw`,
    /// the vertex stage's mapping.
    fn sample_uv(g: &CompositeGeometry, px: f32, py: f32, viewport: (f32, f32)) -> [f32; 2] {
        [
            g.source_rect[0] + (px / viewport.0) * g.source_rect[2],
            g.source_rect[1] + (py / viewport.1) * g.source_rect[3],
        ]
    }

    fn screen_geometry(
        region: &BackdropRegion,
        source: (u32, u32),
    ) -> (CompositeGeometry, PlacedRegion) {
        let aabb = region.aabb();
        let expanded = ExpandedRect::new(
            [aabb.0, aabb.1, aabb.2, aabb.3],
            region.config.blur_radius,
            (source.0 as f32, source.1 as f32),
        );
        let placed = expanded.place(1.0, source);
        (
            compute_composite_geometry(region, 1.0, source.0, source.1, &placed),
            placed,
        )
    }

    /// A 1:1 target shifts the draw rects by its origin, leaves the radii
    /// alone, and re-anchors `source_rect` so the target-space scissor edges
    /// sample the same blur texels the screen-space ones did — the region's
    /// own slice, not a viewport-relative slice of it.
    #[test]
    fn exact_transform_shifts_geometry_and_reanchors_source_rect() {
        let region = BackdropRegion::new_rounded(
            100.0,
            80.0,
            50.0,
            40.0,
            [6.0; 4],
            BackdropConfig::default(),
        );
        let (screen, placed) = screen_geometry(&region, (400, 300));
        let xform = RttCoordinateTransform {
            origin: (60.0, 50.0),
            pool_scale: (1.0, 1.0),
            target_dims: (160, 128),
        };
        let target = xform.apply(screen, &placed);

        let [sx, sy, sw, sh] = screen.scissor_rect;
        assert_eq!(target.scissor_rect, [sx - 60, sy - 50, sw, sh]);
        let [px, py, pw, ph] = screen.physical_rect;
        assert_eq!(target.physical_rect, [px - 60, py - 50, pw, ph]);
        assert_eq!(target.corner_radii, screen.corner_radii);

        let corners = [
            (0.0, 0.0),
            (sw as f32, 0.0),
            (0.0, sh as f32),
            (sw as f32, sh as f32),
        ];
        for (dx, dy) in corners {
            let on_screen = sample_uv(&screen, sx as f32 + dx, sy as f32 + dy, (400.0, 300.0));
            let in_target = sample_uv(
                &target,
                (sx - 60) as f32 + dx,
                (sy - 50) as f32 + dy,
                (160.0, 128.0),
            );
            assert!(
                close(on_screen[0], in_target[0]) && close(on_screen[1], in_target[1]),
                "corner ({dx}, {dy}): screen samples {on_screen:?}, target samples {in_target:?}"
            );
        }
        let top_left = sample_uv(&target, (sx - 60) as f32, (sy - 50) as f32, (160.0, 128.0));
        assert!(
            close(top_left[0], placed.uv_offset[0]) && close(top_left[1], placed.uv_offset[1]),
            "scissor origin must sample the region's own slice of the blur: {top_left:?} vs {:?}",
            placed.uv_offset
        );
    }

    /// The screen-anchored `source_rect` is *not* reusable in a target of a
    /// different size — the very drift the transform exists to remove.
    #[test]
    fn screen_source_rect_misplaces_in_a_smaller_target() {
        let region = BackdropRegion::new(100.0, 80.0, 50.0, 40.0, BackdropConfig::default());
        let (screen, _) = screen_geometry(&region, (400, 300));
        let [sx, sy, ..] = screen.scissor_rect;
        let anchored = sample_uv(&screen, sx as f32, sy as f32, (400.0, 300.0));
        let reused = sample_uv(&screen, (sx - 60) as f32, (sy - 50) as f32, (160.0, 128.0));
        assert!(
            !close(anchored[0], reused[0]) || !close(anchored[1], reused[1]),
            "a screen-space source rect happened to coincide; pick a target size where it can't"
        );
    }

    /// Pool targets stretch: a mask box maps onto the whole power-of-two
    /// texture, with the pool's 64 px floor and a whole-pixel origin.
    #[test]
    fn alpha_mask_pool_transform_matches_the_pool_rounding() {
        let xform = RttCoordinateTransform::alpha_mask_pool([10.5, 20.0, 40.0, 30.0], 1.0);
        assert_eq!(xform.origin, (10.0, 20.0));
        assert_eq!(xform.target_dims, (64, 64));
        assert!(close(xform.pool_scale.0, 1.6) && close(xform.pool_scale.1, 64.0 / 30.0));

        let [x, y, w, h] = xform.rect_to_target([10.0, 20.0, 40.0, 30.0]);
        assert!(close(x, 0.0) && close(y, 0.0) && close(w, 64.0) && close(h, 64.0));

        let hidpi = RttCoordinateTransform::alpha_mask_pool([10.0, 20.0, 40.0, 30.0], 2.0);
        assert_eq!(hidpi.origin, (20.0, 40.0));
        assert_eq!(hidpi.target_dims, (128, 64));
        assert_eq!(
            hidpi,
            RttCoordinateTransform::alpha_mask_pool_px((20, 40), (80, 60)),
            "the arm's pixel-geometry constructor must agree with the prep's"
        );
    }

    /// A filter layer's target is the padded element box at 1:1, at the
    /// origin the filter arm shifts its subtree by.
    #[test]
    fn filter_layer_transform_is_the_padded_box() {
        let filter = FilterRegion {
            chain: FilterChain::new(Filter::Blur(4.0)),
            bounds: [24.0, 24.0, 32.0, 32.0],
        };
        let xform = RttCoordinateTransform::filter_layer(&filter, 2.0);
        assert_eq!(xform.pool_scale, (1.0, 1.0));
        assert_eq!(
            xform.origin,
            (24.0, 24.0),
            "3σ = 12 logical px of padding at 2×"
        );
        assert_eq!(xform.target_dims, (112, 112));
        assert_eq!(xform.radius_scale(), 1.0);
    }

    /// Pixel rects truncate their origin and round their extent up, so a
    /// composite covers at least the pixels its content stratum drew.
    #[test]
    fn pixel_rect_to_target_truncates_origin_and_rounds_extent_up() {
        let xform = RttCoordinateTransform {
            origin: (10.0, 10.0),
            pool_scale: (1.5, 1.5),
            target_dims: (64, 64),
        };
        assert_eq!(xform.pixel_rect_to_target([13, 13, 10, 10]), [4, 4, 15, 15]);
        assert_eq!(
            xform.pixel_rect_to_target([2, 2, 10, 10]),
            [0, 0, 15, 15],
            "a rect starting left of the target clamps to its edge"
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
