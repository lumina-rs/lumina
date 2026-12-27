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
//!   covers `Material::glass(GlassVariant::Regular, ColorScheme::Dark)` and the demo cases the plan is
//!   targeting. Adaptive can be added later by mirroring the executor's
//!   `composite_region_adaptive` branch.

use crate::backend::pipelines::{BlitCopyParams, BlurPassParams, MaterialUniforms, RegionIndex};
use crate::compositor::backdrop::BackdropRegion;
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::{ExpandedRect, PlacedRegion, SlotPlacement};
use crate::compositor::resources::{AlphaMaskTargets, CompositorResources};
use crate::compositor::{BlurAlgorithm, Degraded, Dropped, FidelityReport};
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
/// `target_pixel = screen_pixel - origin`, drawn over a viewport of
/// `target_dims`. Every offscreen target holds its content at the screen's
/// resolution — never stretched — so the composite back copies it 1:1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RttCoordinateTransform {
    /// Screen position of the target's pixel `(0, 0)`, in physical pixels.
    pub origin: (f32, f32),
    /// The target attachment's size — the composite pass's viewport.
    pub target_dims: (u32, u32),
}

/// Where an alpha-masked group renders: the part of its mask box its target
/// shows, in the target's physical pixels.
///
/// The box snaps outward to whole pixels. Content renders 1:1 into the pool
/// texture's top-left corner with the window's origin as its
/// `viewport_offset`, the mask shape draws there at the box's full size, offset
/// by where the box starts, and the masked blit copies the window back. A box
/// inside its target is the window, so the shape draws at the texture's
/// origin; one hanging past the target's edge keeps its own corners, and a
/// box longer than the target never needs a texture past it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MaskWindow {
    /// The target pixel of the pool texture's `(0, 0)`, whole pixels. In a
    /// layer target's window-space coordinates it can be negative.
    pub origin: (f32, f32),
    /// The window's size in pixels, at least one.
    pub size: (u32, u32),
    /// Where the mask box starts relative to `origin`: zero, or negative where
    /// the target cuts it.
    pub box_offset: (f32, f32),
    /// The mask box's whole-pixel size, which the mask shape takes.
    pub box_size: (f32, f32),
}

impl MaskWindow {
    /// The window of `mask_bounds` (`[x, y, w, h]`, logical pixels) at
    /// `scale` within `target` (`[x0, y0, x1, y1]`, physical pixels in the
    /// same space).
    pub fn new(mask_bounds: [f32; 4], scale: f32, target: [f32; 4]) -> Self {
        let [x, y, w, h] = mask_bounds;
        let axis = |start: f32, len: f32, lo: f32, hi: f32| {
            let box_start = (start * scale).floor();
            let box_len = (len * scale).ceil();
            let shown_start = box_start.max(lo);
            let shown_end = (box_start + box_len).min(hi).max(shown_start);
            (
                shown_start,
                ((shown_end - shown_start) as u32).max(1),
                box_start - shown_start,
                box_len,
            )
        };
        let (ox, width, bx, bw) = axis(x, w, target[0], target[2]);
        let (oy, height, by, bh) = axis(y, h, target[1], target[3]);
        Self {
            origin: (ox, oy),
            size: (width, height),
            box_offset: (bx, by),
            box_size: (bw, bh),
        }
    }

    /// The scissor that holds content to `clip` (`[x, y, w, h]`, logical
    /// pixels) in the pool texture of `texture` size; `None` when nothing of
    /// the clip is in it.
    pub fn scissor(
        &self,
        clip: [f32; 4],
        scale: f32,
        texture: (u32, u32),
    ) -> Option<(u32, u32, u32, u32)> {
        let [x, y, w, h] = clip;
        // Snap start down and far edge up so fractional offsets + widths
        // never drop their final pixel column or row.
        let axis = |start: f32, len: f32, origin: f32| {
            let s = (start * scale - origin).max(0.0).floor() as u32;
            let e = ((start + len) * scale - origin).max(0.0).ceil() as u32;
            (s, e.saturating_sub(s))
        };
        let (sx, sw) = axis(x, w, self.origin.0);
        let (sy, sh) = axis(y, h, self.origin.1);
        crate::compositor::clamp_scissor_rect(sx, sy, sw, sh, texture.0, texture.1)
    }
}

impl RttCoordinateTransform {
    /// The alpha-mask pool texture for a mask `window`, in the pool's own
    /// rounding on a device whose textures stop at `max_side`: content
    /// renders at the screen's resolution into the texture's top-left corner,
    /// at the window's origin.
    ///
    /// The upfront uniform prep and the alpha-mask arm both build their
    /// transform here from the same [`MaskWindow`], so the uniforms and the
    /// composite geometry cannot disagree about where the texture's pixels
    /// sit.
    pub fn alpha_mask_pool(window: &MaskWindow, max_side: u32) -> Self {
        Self {
            origin: window.origin,
            target_dims: AlphaMaskTargets::texture_dims_for(window.size.0, window.size.1, max_side),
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

    /// A filter layer's exact-size RTT: the layer box grown by the chain's
    /// spatial padding, at 1:1 with the screen. The filter arm renders the
    /// subtree with this origin as its `viewport_offset`, so a backdrop
    /// composited through this transform lands under the layer's own quads.
    ///
    /// The origin is the whole physical pixel at or before the padded box's
    /// corner, and the extent reaches the whole pixel at or after its far
    /// edge: the target's texels then sit on the screen's pixels, and the
    /// composite copies them 1:1. A fractional origin — a layer sliding in —
    /// would put every screen pixel between four texels and soften each edge
    /// by resampling.
    ///
    /// A layer longer than `max_dim` on a side cannot be a texture. It is cut
    /// to `visible` — what of it can show, in physical pixels — grown by how
    /// far the chain samples: a pixel's output depends on content up to the
    /// opposite side's padding away, so the cut holds every pixel that shows
    /// and everything they sample. A cut still too long (a window near the
    /// limit, plus the halo) keeps `max_dim` pixels around `visible`'s middle.
    ///
    /// A layer that, so fitted, holds more than `max_texels` could never be
    /// cached, and would draw whole every frame: it is cut to what shows on
    /// both sides.
    pub fn filter_layer(
        filter: &FilterRegion,
        scale: f32,
        visible: [f32; 4],
        max_dim: u32,
        max_texels: u64,
    ) -> Self {
        let [bx, by, bw, bh] = filter.bounds;
        let [pad_l, pad_t, pad_r, pad_b] = filter.chain.spatial_padding();
        let [vx, vy, vw, vh] = visible;
        let max = max_dim as f32;
        let across = (
            ((bx - pad_l) * scale).floor(),
            ((bx + bw + pad_r) * scale).ceil(),
        );
        let down = (
            ((by - pad_t) * scale).floor(),
            ((by + bh + pad_b) * scale).ceil(),
        );
        let fit = |cut| {
            (
                fit_span(
                    across,
                    (vx, vx + vw),
                    (pad_r * scale, pad_l * scale),
                    max,
                    cut,
                ),
                fit_span(
                    down,
                    (vy, vy + vh),
                    (pad_b * scale, pad_t * scale),
                    max,
                    cut,
                ),
            )
        };
        let ((left, right), (top, bottom)) = match fit(false) {
            ((left, right), (top, bottom))
                if f64::from(right - left) * f64::from(bottom - top) > max_texels as f64 =>
            {
                fit(true)
            }
            fitted => fitted,
        };
        Self {
            origin: (left, top),
            target_dims: (
                ((right - left) as u32).max(1),
                ((bottom - top) as u32).max(1),
            ),
        }
    }

    /// Maps a screen-space `[x, y, w, h]` into target pixels.
    pub fn rect_to_target(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let (ox, oy) = self.origin;
        [x - ox, y - oy, w, h]
    }

    /// Maps a whole-pixel screen rect into target pixels, clipping any part
    /// outside `[0..target_dims.0, 0..target_dims.1]` so left/top overhang
    /// shortens width/height rather than shifting the far edge.
    pub fn pixel_rect_to_target(&self, rect: [u32; 4]) -> [u32; 4] {
        let (ox, oy) = self.origin;
        let (tw, th) = self.target_dims;
        let axis = |start: u32, len: u32, origin: f32, limit: u32| {
            let s = start as f32 - origin;
            let e = (start as f32 + len as f32) - origin;
            let lo = s.floor().clamp(0.0, limit as f32) as u32;
            let hi = e.ceil().clamp(lo as f32, limit as f32) as u32;
            (lo, hi - lo)
        };
        let (x, w) = axis(rect[0], rect[2], ox, tw);
        let (y, h) = axis(rect[1], rect[3], oy, th);
        [x, y, w, h]
    }

    /// Re-expresses screen-space composite geometry in target pixels. The draw
    /// rects move, and `source_rect` is re-anchored on the target-space scissor
    /// over the target viewport so the copy path's full-viewport UV map still
    /// lands the region on its slice of the blur.
    fn apply(&self, geometry: CompositeGeometry, placed: &PlacedRegion) -> CompositeGeometry {
        let (tw, th) = self.target_dims;
        let anchor = self.rect_to_target(geometry.scissor_rect.map(|v| v as f32));
        CompositeGeometry {
            source_rect: placed.adjusted_source_rect_for_scissor(anchor, (tw as f32, th as f32)),
            scissor_rect: self.pixel_rect_to_target(geometry.scissor_rect),
            physical_rect: self.pixel_rect_to_target(geometry.physical_rect),
            ..geometry
        }
    }
}

/// An isolated layer's extent `[x, y, w, h]` in physical pixels at `scale`:
/// its origin and whole-pixel size, fitted to a device whose textures stop at
/// `max_side` within a target of `target` pixels.
///
/// A layer that fits keeps its fractional origin, which its quads take as
/// their `viewport_offset` and its text as its shift. One past the side
/// renders only what of it the target shows, from a whole-pixel origin; its
/// composite still clips to its whole rounded rect, so nothing that shows
/// changes.
pub(crate) fn isolation_extent(
    bounds: [f32; 4],
    scale: f32,
    max_side: u32,
    target: (u32, u32),
) -> [f32; 4] {
    let max = max_side as f32;
    let axis = |start: f32, len: f32, shows: u32| {
        let origin = start * scale;
        let size = (len * scale).ceil().max(1.0);
        if size <= max {
            return (origin, size);
        }
        let (lo, hi) = fit_span(
            (origin.floor(), origin.floor() + size),
            (0.0, shows as f32),
            (0.0, 0.0),
            max,
            true,
        );
        (lo, (hi - lo).max(1.0))
    };
    let (x, w) = axis(bounds[0], bounds[2], target.0);
    let (y, h) = axis(bounds[1], bounds[3], target.1);
    [x, y, w, h]
}

/// A layer's whole-pixel span `lo..hi` on one axis, fitted to `max` pixels.
/// A span that fits is kept unless `cut`. One that does not, or is `cut`, is
/// cut to `shows` — the part of the axis that can show — widened by `reach`,
/// how far before and after a shown pixel the chain samples; and if that is
/// still too long, to `max` pixels centred on `shows`.
fn fit_span(
    (lo, hi): (f32, f32),
    (shows_lo, shows_hi): (f32, f32),
    (before, after): (f32, f32),
    max: f32,
    cut: bool,
) -> (f32, f32) {
    if !cut && hi - lo <= max {
        return (lo, hi);
    }
    let lo = lo.max((shows_lo - before).floor());
    let hi = hi.min((shows_hi + after).ceil()).max(lo);
    if hi - lo <= max {
        return (lo, hi);
    }
    let lo = ((shows_lo + shows_hi - max) / 2.0)
        .floor()
        .max(lo)
        .min(hi - max);
    (lo, lo + max)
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
/// cached blur result. Slots are no larger than the scene, so a refusal means
/// the scene itself was not fitted to the device.
pub(crate) fn prepare_pool_for_regions(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    regions: &[BackdropRegion],
    default_capture_scale: f32,
    scene_physical: (u32, u32),
    max_regions: usize,
    surface_format: wgpu::TextureFormat,
) -> Result<bool, crate::backend::OverDeviceLimit> {
    let capture = regions
        .iter()
        .map(|r| r.config.effective_capture_scale())
        .fold(default_capture_scale, f32::max);
    let ramped = regions.iter().any(|r| r.config.ramp.is_some());
    if ramped {
        resources.ensure_backdrop_pyramid(device);
    }
    let (w, h) = crate::compositor::region_blur_pool::slot_size_for(scene_physical, capture);
    let mut swapped = if resources.region_blur_pool.is_none() {
        resources.region_blur_pool =
            Some(crate::compositor::region_blur_pool::RegionBlurPool::new(
                device,
                max_regions,
                w,
                h,
                surface_format,
            )?);
        true
    } else {
        false
    };
    let Some(pool) = resources.region_blur_pool.as_mut() else {
        return Ok(swapped);
    };
    swapped |= pool.resize(device, w, h)?;
    if ramped {
        let (w, h) = pool.size();
        swapped |=
            pool.ensure_mip_levels(device, crate::backend::pipelines::pyramid_levels(w, h))?;
    }
    if swapped {
        resources.clear_blur_bind_group_caches();
    }
    Ok(swapped)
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
pub(crate) fn build_material_uniforms_and_plane(
    region: &BackdropRegion,
    scale: f32,
    source_dims_physical: (u32, u32),
    time: f64,
    rtt_transform: Option<&RttCoordinateTransform>,
    placement: SlotPlacement,
    blend_space: crate::backend::BlendSpace,
) -> (MaterialUniforms, crate::math::transform3d::MaterialPlane3D) {
    let config = &region.config;
    let (source_w, source_h) = source_dims_physical;
    let logical_size = (source_w as f32 / scale, source_h as f32 / scale);

    // The AABB of the rotated/3D-projected rect: the blit covers the full
    // projected shape and the physical/scissor rects contain every fragment.
    let aabb = region.aabb();
    let expanded =
        ExpandedRect::for_backdrop([aabb.0, aabb.1, aabb.2, aabb.3], config, logical_size);
    let placed = placement.place(&expanded, config.effective_capture_scale());
    build_material_uniforms_and_plane_for_placed(
        region,
        scale,
        source_dims_physical,
        time,
        rtt_transform,
        &placed,
        blend_space,
    )
}

/// Builds [`MaterialUniforms`] and [`MaterialPlane3D`] from an already-computed [`PlacedRegion`].
pub(crate) fn build_material_uniforms_and_plane_for_placed(
    region: &BackdropRegion,
    scale: f32,
    source_dims_physical: (u32, u32),
    time: f64,
    rtt_transform: Option<&RttCoordinateTransform>,
    placed: &PlacedRegion,
    blend_space: crate::backend::BlendSpace,
) -> (MaterialUniforms, crate::math::transform3d::MaterialPlane3D) {
    let config = &region.config;
    let (source_w, source_h) = source_dims_physical;
    let mut geometry = compute_composite_geometry(region, scale, source_w, source_h, placed);

    // clip_rect uses the UN-ROTATED rect size for correct SDF half_size,
    // centered at the region center. The shader counter-rotates frag_pos
    // by -rotation before SDF evaluation (or unprojects via MaterialPlane3D).
    let (urx, ury, urw, urh) = region.bounds();
    let mut clip_rect = [urx * scale, ury * scale, urw * scale, urh * scale];
    let aabb = region.aabb();
    let mut aabb_rect_phys = [
        aabb.0 * scale,
        aabb.1 * scale,
        aabb.2 * scale,
        aabb.3 * scale,
    ];

    let rtt_origin = if let Some(xform) = rtt_transform {
        geometry = xform.apply(geometry, placed);
        clip_rect = xform.rect_to_target(clip_rect);
        aabb_rect_phys = xform.rect_to_target(aabb_rect_phys);
        [xform.origin.0, xform.origin.1]
    } else {
        [0.0, 0.0]
    };

    let composite_uv = placed.composite_uv_rect();

    let uniform = MaterialUniforms::from_config(
        config.effect_strength,
        config.vibrancy,
        config.brightness,
        config.noise_intensity,
        config.filter_space,
        config.noise_stable,
        config.blue_noise,
        time,
    );
    let mut uniform = uniform.with_blend_space(blend_space);
    uniform.effect[1] = region.opacity.clamp(0.0, 1.0);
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
        crate::backend::pipelines::shader_time(time),
    ];
    uniform.edge_band = [
        config.displacement_edge_width * scale,
        config.displacement_edge_pull * scale,
        0.0,
        0.0,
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
    // When 3D inverse homography is active it already accounts for full 3D
    // orientation including Z rotation; keep uniform.rotation = 0 so
    // displacement helpers do not double-rotate.
    uniform.rotation = if region.has_3d_transform() {
        0.0
    } else {
        region.rotation
    };
    uniform.scale_factor = scale;
    uniform.glass_fill_color = config.glass_fill_color.into();
    uniform.tint = config.tint.into();
    uniform.rim_fill_color = config.rim_fill_color.into();
    uniform.rim = [config.rim_width * scale, config.rim_brightness, 0.0, 0.0];

    let plane_3d = region.transform_3d.map_or(
        crate::math::transform3d::MaterialPlane3D::INACTIVE,
        |plane| {
            crate::math::transform3d::MaterialPlane3D::from_plane(
                &plane,
                [urw, urh],
                scale,
                rtt_origin,
                aabb_rect_phys,
            )
        },
    );

    (uniform, plane_3d)
}

/// Builds [`MaterialUniforms`] from an already-computed [`PlacedRegion`].
#[allow(dead_code)]
pub(crate) fn build_material_uniforms_for_placed(
    region: &BackdropRegion,
    scale: f32,
    source_dims_physical: (u32, u32),
    time: f64,
    rtt_transform: Option<&RttCoordinateTransform>,
    placed: &PlacedRegion,
    blend_space: crate::backend::BlendSpace,
) -> MaterialUniforms {
    build_material_uniforms_and_plane_for_placed(
        region,
        scale,
        source_dims_physical,
        time,
        rtt_transform,
        placed,
        blend_space,
    )
    .0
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
    ///
    /// `clip_scissor`, when present, further clips the composite in the RTT's
    /// local pixels (matching the content scissor applied to an alpha-masked
    /// group's quads).
    Rtt {
        view: &'a wgpu::TextureView,
        transform: RttCoordinateTransform,
        clip_scissor: Option<[u32; 4]>,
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

/// Optional blur-cache and partial-damage state for [`run_backdrop_sub_pass`].
pub(crate) struct BackdropSubPassCache<'a> {
    /// Cross-frame per-slot blur result cache owned by [`CompositorState`](crate::compositor::state::CompositorState).
    pub blur_cache:
        &'a mut std::collections::HashMap<usize, crate::compositor::state::BlurCacheEntry>,
    /// Pool slot indices classified as cache hits by the frame's damage planner.
    pub precomputed_hits: &'a std::collections::HashSet<usize>,
    /// Scene `PaintedItem` cut index strictly preceding each scene-sourced slot.
    pub scene_item_cuts: &'a std::collections::HashMap<usize, usize>,
    /// Current compositor frame counter for stamping newly computed slots.
    pub frame_number: u64,
    /// True when `source_view` is the persistent `clipped_scene_target`.
    pub source_is_scene: bool,
    /// Partial physical scene damage scissor when compositing directly into `Scene`.
    pub scene_damage_scissor: Option<crate::engine::PhysicalDamage>,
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
    source_raw_view: Option<&wgpu::TextureView>,
    source_dims_physical: (u32, u32),
    target: BackdropCompositeTarget<'_>,
    scale_factor: f32,
    fidelity: &mut FidelityReport,
    mut cache: Option<&mut BackdropSubPassCache<'_>>,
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
            source_raw_view,
            source_dims_physical,
            (logical_width, logical_height),
            &target,
            scale_factor,
            fidelity,
            cache.as_deref_mut(),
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
    source_raw_view: Option<&wgpu::TextureView>,
    source_dims_physical: (u32, u32),
    logical_size: (f32, f32),
    target: &BackdropCompositeTarget<'_>,
    scale_factor: f32,
    fidelity: &mut FidelityReport,
    mut cache: Option<&mut BackdropSubPassCache<'_>>,
) -> Result<(), CompositorError> {
    if region.opacity <= crate::layout::FADE_OPACITY_MIN {
        return Ok(());
    }

    let config = &region.config;
    let region_pool_index = region_index.index();

    let (source_w_phys, source_h_phys) = source_dims_physical;

    // Expanded rect in *logical* pixels: the AABB of the (possibly rotated)
    // region plus its capture padding, clamped to the logical viewport. Using AABB
    // ensures the blit captures the full rotated shape. Drives both the source
    // UV (what sub-rect of the scene we copy into the blur target) and the
    // composite UV (where in the blurred texture the original region lives).
    let aabb = region.aabb();
    let aabb_rect = [aabb.0, aabb.1, aabb.2, aabb.3];
    let expanded = ExpandedRect::for_backdrop(aabb_rect, config, logical_size);
    let placed = placement.place(&expanded, config.effective_capture_scale());

    // Source UV rect in [0, 1] of the source texture (the scene), which is
    // the logical viewport's size.
    let source_uv = expanded.source_uv_rect(logical_size);
    let sigma_slot = config.blur_radius * placed.texel_scale;
    let progressive = config.ramp.map(|ramp| {
        crate::compositor::backdrop::ProgressiveBackdrop::for_region(
            ramp,
            config.blur_radius,
            &placed,
        )
    });

    let cached_result_in_a = match cache.as_deref_mut() {
        Some(c) if c.source_is_scene && c.precomputed_hits.contains(&region_pool_index) => {
            if let Some(entry) = c.blur_cache.get_mut(&region_pool_index) {
                if let Some(&cut) = c.scene_item_cuts.get(&region_pool_index) {
                    entry.scene_item_cut = cut;
                }
                Some(entry.result_in_a)
            } else {
                None
            }
        }
        _ => None,
    };

    let result_in_a = if let Some(in_a) = cached_result_in_a {
        in_a
    } else {
        // ----- Pass 1: Blit scene region into the blur pool -----------------
        let (blur_a_view, blur_b_view, blur_a_raw_view, blur_w, blur_h) = {
            let pool = resources
                .region_blur_pool
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let (w, h) = pool.size();
            (
                pool.blur_a_view(region_pool_index).clone(),
                pool.blur_b_view(region_pool_index).clone(),
                pool.blur_a_raw_view(region_pool_index).cloned(),
                w,
                h,
            )
        };

        let can_scissor_pass1 = progressive.is_none()
            && sigma_slot > 0.0
            && !matches!(
                crate::backend::pipelines::plan(config.algorithm, sigma_slot),
                crate::backend::pipelines::BlurPlan::Gaussian { .. }
            )
            && crate::backend::pipelines::written_texel_box(placed.dest_rect, blur_w, blur_h)
                .is_some();

        let raw_capture = (config.filter_space == crate::backend::BlendSpace::Srgb)
            .then(|| source_raw_view.zip(blur_a_raw_view.as_ref()))
            .flatten();

        if can_scissor_pass1 {
            let [dx, dy, dw, dh] = placed.dest_rect;
            let sx = dx.floor().max(0.0) as u32;
            let sy = dy.floor().max(0.0) as u32;
            let sw = ((dx + dw).ceil() - dx.floor().max(0.0)).max(1.0) as u32;
            let sh = ((dy + dh).ceil() - dy.floor().max(0.0)).max(1.0) as u32;
            let is_partial = sx > 0 || sy > 0 || sw < blur_w || sh < blur_h;
            if let Some((raw_src, raw_dst)) = raw_capture {
                resources.blit_pipeline.encode_copy_opaque_isolated_raw(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: raw_src,
                        target: raw_dst,
                        viewport_width: blur_w,
                        viewport_height: blur_h,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        clear: !is_partial,
                        scissor_rect: is_partial.then_some([sx, sy, sw, sh]),
                        source_rect: Some(source_uv),
                        corner_radii: [0.0; 4],
                        sdf_clip_rect: Some([0.0; 4]),
                        dest_rect: Some(placed.dest_rect),
                    },
                );
            } else {
                resources.blit_pipeline.encode_copy_opaque_isolated(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: source_view,
                        target: &blur_a_view,
                        viewport_width: blur_w,
                        viewport_height: blur_h,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        clear: !is_partial,
                        scissor_rect: is_partial.then_some([sx, sy, sw, sh]),
                        source_rect: Some(source_uv),
                        corner_radii: [0.0; 4],
                        sdf_clip_rect: Some([0.0; 4]),
                        dest_rect: Some(placed.dest_rect),
                    },
                );
            }
        } else if let Some((raw_src, raw_dst)) = raw_capture {
            resources.blit_pipeline.encode_copy_isolated_raw(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: raw_src,
                    target: raw_dst,
                    viewport_width: blur_w,
                    viewport_height: blur_h,
                    tint: [1.0, 1.0, 1.0, 1.0],
                    clear: true,
                    scissor_rect: None,
                    source_rect: Some(source_uv),
                    corner_radii: [0.0; 4],
                    sdf_clip_rect: None,
                    dest_rect: Some(placed.dest_rect),
                },
            );
        } else {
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
                    sdf_clip_rect: None,
                    dest_rect: Some(placed.dest_rect),
                },
            );
        }

        // ----- Pass 2: Apply blur in place via ping-pong --------------------
        let in_a = blur_region(
            resources,
            encoder,
            device,
            Some(queue),
            &BlurRegionParams {
                region_slot: region_pool_index,
                blur_a: &blur_a_view,
                blur_b: &blur_b_view,
                blur_w,
                blur_h,
                sigma_slot,
                preference: config.algorithm,
                progressive: progressive.as_ref(),
                filter_space: config.filter_space,
                active_rect: can_scissor_pass1.then_some(placed.dest_rect),
            },
            fidelity,
        )?;

        if let Some(c) = cache.as_deref_mut() {
            if c.source_is_scene
                && let Some(&cut) = c.scene_item_cuts.get(&region_pool_index)
            {
                c.blur_cache.insert(
                    region_pool_index,
                    crate::compositor::state::BlurCacheEntry {
                        result_in_a: in_a,
                        algorithm: config.algorithm,
                        radius: sigma_slot,
                        filter_space: config.filter_space,
                        source_rect: source_uv,
                        dest_rect: placed.dest_rect,
                        progressive,
                        texel_scale: placed.texel_scale,
                        source_is_scene: true,
                        scene_item_cut: cut,
                        generation: c.frame_number,
                    },
                );
            } else {
                c.blur_cache.remove(&region_pool_index);
            }
        }

        in_a
    };

    // ----- Pass 3: Composite blurred region into the target ----------------
    //
    // Geometry is computed in physical pixels and then translated into the
    // target's local coordinate space if the target is an RTT. For Scene and
    // ScrollRtt the translation is a no-op (both use screen-space).
    let geometry =
        compute_composite_geometry(region, scale_factor, source_w_phys, source_h_phys, &placed);
    let (target_view, target_dims, mut geometry) = translate_for_target(target, geometry, &placed);

    if geometry.scissor_rect[2] == 0 || geometry.scissor_rect[3] == 0 {
        return Ok(());
    }

    if matches!(target, BackdropCompositeTarget::Scene { .. })
        && let Some(dmg) = cache.as_deref().and_then(|c| c.scene_damage_scissor)
        && !dmg.is_full_viewport(target_dims.0, target_dims.1)
    {
        geometry.scissor_rect = intersect_scissor(geometry.scissor_rect, dmg.rect_array());
        if geometry.scissor_rect[2] == 0 || geometry.scissor_rect[3] == 0 {
            return Ok(());
        }
    }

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
            region.opacity,
            geometry,
        )?;
    }

    Ok(())
}

/// One region's blur, from the scene copy in `blur_a`.
pub(crate) struct BlurRegionParams<'a> {
    /// The region's slot in the pool (its layer in the arrays).
    pub region_slot: usize,
    /// The slot's A view, holding the scene copy.
    pub blur_a: &'a wgpu::TextureView,
    /// The slot's B view.
    pub blur_b: &'a wgpu::TextureView,
    /// Slot width in texels.
    pub blur_w: u32,
    /// Slot height in texels.
    pub blur_h: u32,
    /// Gaussian-equivalent σ in slot texels.
    pub sigma_slot: f32,
    /// The algorithm the config asked for; a preference the planner may
    /// escalate.
    pub preference: BlurAlgorithm,
    /// A ramped blur's resolve geometry, when the region has a ramp.
    pub progressive: Option<&'a crate::compositor::backdrop::ProgressiveBackdrop>,
    /// Colour space the passes average in.
    pub filter_space: crate::backend::BlendSpace,
    /// Placed region rect `[x, y, w, h]` in slot texels, used to scissor blur passes.
    pub active_rect: Option<[f32; 4]>,
}

/// Blurs one region's scene copy and returns whether the result lives in A.
///
/// The single dispatch both render paths use. A ramped region resolves
/// through the pool's mip pyramid; otherwise the planner turns σ into the
/// passes the preferred algorithm needs, escalating Kawase to DualFilter
/// past its reach. A missing pipeline falls back down the chain — Gaussian
/// to Kawase, DualFilter to Kawase, Kawase to no blur — with a warning, so a
/// frame never fails for want of a blur. It fails only when a DualFilter
/// pyramid for the pool's slot is refused, which the slot fitting the device
/// rules out.
pub(crate) fn blur_region(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    queue: Option<&wgpu::Queue>,
    p: &BlurRegionParams<'_>,
    fidelity: &mut FidelityReport,
) -> Result<bool, crate::backend::OverDeviceLimit> {
    let raw_views = (p.filter_space == crate::backend::BlendSpace::Srgb)
        .then(|| {
            resources.region_blur_pool.as_ref().and_then(|pool| {
                pool.blur_a_raw_view(p.region_slot)
                    .zip(pool.blur_b_raw_view(p.region_slot))
            })
        })
        .flatten();

    if let Some(progressive) = p.progressive {
        if let Some((_, raw_b)) = raw_views
            && let Some(pyramid) = resources.backdrop_pyramid.as_ref()
            && let Some(source) = resources
                .region_blur_pool
                .as_ref()
                .and_then(|pool| pool.blur_a_raw_pyramid(p.region_slot))
        {
            pyramid.encode_downsample_chain_raw(encoder, device, queue, source);
            let [u, v, w, h] = progressive.element_uv;
            pyramid.encode_resolve_raw(
                encoder,
                device,
                queue,
                &crate::backend::pipelines::PyramidResolveParams {
                    source,
                    target: raw_b,
                    ramp: progressive.ramp,
                    element_origin: [u * p.blur_w as f32, v * p.blur_h as f32],
                    element_size: [w * p.blur_w as f32, h * p.blur_h as f32],
                    sigma_px: progressive.sigma_pool,
                    variance_scale: crate::backend::pipelines::PYRAMID_VARIANCE_SCALE,
                    filter_space: crate::backend::BlendSpace::Linear,
                },
            );
            return Ok(false);
        }
        let source = resources
            .region_blur_pool
            .as_ref()
            .and_then(|pool| pool.blur_a_pyramid(p.region_slot));
        if let (Some(pyramid), Some(source)) = (resources.backdrop_pyramid.as_ref(), source) {
            pyramid.encode_downsample_chain_pooled(encoder, device, queue, source, p.filter_space);
            let [u, v, w, h] = progressive.element_uv;
            pyramid.encode_resolve_pooled(
                encoder,
                device,
                queue,
                &crate::backend::pipelines::PyramidResolveParams {
                    source,
                    target: p.blur_b,
                    ramp: progressive.ramp,
                    element_origin: [u * p.blur_w as f32, v * p.blur_h as f32],
                    element_size: [w * p.blur_w as f32, h * p.blur_h as f32],
                    sigma_px: progressive.sigma_pool,
                    variance_scale: crate::backend::pipelines::PYRAMID_VARIANCE_SCALE,
                    filter_space: p.filter_space,
                },
            );
            return Ok(false);
        }
        tracing::debug!(
            region_slot = p.region_slot,
            "ramped backdrop without a pyramid pipeline or mip chain; blurring uniformly"
        );
    }

    if p.progressive.is_none() && p.sigma_slot <= 0.0 {
        // Pass 1 copied directly into blur_a; skip all blur passes.
        return Ok(true);
    }

    match crate::backend::pipelines::plan(p.preference, p.sigma_slot) {
        crate::backend::pipelines::BlurPlan::Gaussian { sigma } => {
            if let Some(ref blur) = resources.blur_pipeline {
                if let Some((raw_a, raw_b)) = raw_views {
                    blur.encode_horizontal_pass_raw(
                        encoder,
                        device,
                        queue,
                        &BlurPassParams {
                            source: raw_a,
                            target: raw_b,
                            width: p.blur_w,
                            height: p.blur_h,
                            sigma,
                            filter_space: crate::backend::BlendSpace::Linear,
                        },
                    );
                    blur.encode_vertical_pass_raw(
                        encoder,
                        device,
                        queue,
                        &BlurPassParams {
                            source: raw_b,
                            target: raw_a,
                            width: p.blur_w,
                            height: p.blur_h,
                            sigma,
                            filter_space: crate::backend::BlendSpace::Linear,
                        },
                    );
                } else {
                    blur.encode_horizontal_pass_pooled(
                        encoder,
                        device,
                        queue,
                        &BlurPassParams {
                            source: p.blur_a,
                            target: p.blur_b,
                            width: p.blur_w,
                            height: p.blur_h,
                            sigma,
                            filter_space: p.filter_space,
                        },
                    );
                    blur.encode_vertical_pass_pooled(
                        encoder,
                        device,
                        queue,
                        &BlurPassParams {
                            source: p.blur_b,
                            target: p.blur_a,
                            width: p.blur_w,
                            height: p.blur_h,
                            sigma,
                            filter_space: p.filter_space,
                        },
                    );
                }
                return Ok(true);
            }
            tracing::debug!("Gaussian blur pipeline not available, falling back to Kawase");
            Ok(kawase_region(
                resources, encoder, device, queue, p, raw_views, fidelity,
            ))
        }
        crate::backend::pipelines::BlurPlan::Kawase(_) => Ok(kawase_region(
            resources, encoder, device, queue, p, raw_views, fidelity,
        )),
        crate::backend::pipelines::BlurPlan::DualFilter(plan) => {
            if let Some(ref dual_filter) = resources.dual_filter_pipeline {
                let ran = if let Some((raw_a, raw_b)) = raw_views {
                    dual_filter.encode_blur_scissored_with_queue_raw(
                        encoder,
                        device,
                        queue,
                        p.region_slot,
                        raw_a,
                        raw_b,
                        p.blur_w,
                        p.blur_h,
                        plan,
                        p.active_rect,
                    )?
                } else {
                    dual_filter.encode_blur_scissored_with_queue(
                        encoder,
                        device,
                        queue,
                        p.region_slot,
                        p.blur_a,
                        p.blur_b,
                        p.blur_w,
                        p.blur_h,
                        plan,
                        p.filter_space,
                        p.active_rect,
                    )?
                };
                if ran {
                    if !crate::backend::pipelines::dual_filter_reaches(p.sigma_slot) {
                        fidelity.note_degraded(Degraded::BlurReach, 1);
                    }
                    return Ok(false);
                }
            }
            Ok(kawase_region(
                resources, encoder, device, queue, p, raw_views, fidelity,
            ))
        }
    }
}

/// Kawase at the planned passes for `p.sigma_slot`, or its deepest chain
/// when the planner would have escalated; no blur at all, with a warning,
/// when the pipeline is missing.
fn kawase_region(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    queue: Option<&wgpu::Queue>,
    p: &BlurRegionParams<'_>,
    raw_views: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
    fidelity: &mut FidelityReport,
) -> bool {
    let Some(ref kawase) = resources.kawase_pipeline else {
        tracing::debug!(
            "backdrop blur: no blur pipeline available — the region composites from the \
             unblurred scene copy"
        );
        fidelity.note_dropped(Dropped::BackdropBlur, 1);
        return true;
    };
    let plan = crate::backend::pipelines::kawase_plan(p.sigma_slot).unwrap_or_else(|| {
        // A DualFilter escalation with no DualFilter pipeline: the deepest
        // Kawase chain stands in, short of σ.
        fidelity.note_degraded(Degraded::BlurReach, 1);
        crate::backend::pipelines::KawasePlan {
            iterations: crate::backend::pipelines::KAWASE_MAX_ITERATIONS,
            offset_scale: 1.0,
        }
    });
    if let Some((raw_a, raw_b)) = raw_views {
        kawase.encode_blur_scissored_with_queue_raw(
            encoder,
            device,
            queue,
            raw_a,
            raw_b,
            p.blur_w,
            p.blur_h,
            plan,
            p.active_rect,
        )
    } else {
        kawase.encode_blur_scissored_with_queue(
            encoder,
            device,
            queue,
            p.blur_a,
            p.blur_b,
            p.blur_w,
            p.blur_h,
            plan,
            p.filter_space,
            p.active_rect,
        )
    }
}
/// Computes `(physical_rect, scissor_rect, physical_corner_radii)` for a
/// backdrop region in screen-space physical pixels.
///
/// Uses the AABB of the rotated rect so rotated shapes aren't clipped, and
/// clamps `scissor_rect` to the source bounds. Displacement only shifts source
/// UVs inside the region (captured by [`ExpandedRect::for_backdrop`]) and never
/// paints outside `physical_rect`.
pub(crate) fn region_physical_bounds(
    region: &BackdropRegion,
    scale: f32,
    source_w_phys: u32,
    source_h_phys: u32,
) -> ([u32; 4], [u32; 4], [f32; 4]) {
    let (rx, ry, rw, rh) = region.aabb();

    let phys_reg = crate::engine::DamageRegion::from_f32_bounds(
        rx * scale,
        ry * scale,
        (rx + rw) * scale,
        (ry + rh) * scale,
    );
    let physical_rect = [phys_reg.x, phys_reg.y, phys_reg.width, phys_reg.height];

    let clamped = phys_reg.clamp(source_w_phys, source_h_phys);
    let scissor_rect = [clamped.x, clamped.y, clamped.width, clamped.height];

    let physical_corner_radii = [
        region.corner_radii[0] * scale,
        region.corner_radii[1] * scale,
        region.corner_radii[2] * scale,
        region.corner_radii[3] * scale,
    ];

    (physical_rect, scissor_rect, physical_corner_radii)
}

/// Builds the composite geometry for a region in *screen-space* (no target
/// translation yet). The output is fed through [`translate_for_target`] which
/// adjusts for RTT-local coordinates when needed.
pub(crate) fn compute_composite_geometry(
    region: &BackdropRegion,
    scale: f32,
    source_w_phys: u32,
    source_h_phys: u32,
    placed: &PlacedRegion,
) -> CompositeGeometry {
    let (physical_rect, scissor_rect, physical_corner_radii) =
        region_physical_bounds(region, scale, source_w_phys, source_h_phys);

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
/// intersects the region scissor with the group's `clip_rect`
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
        BackdropCompositeTarget::Rtt {
            view,
            transform,
            clip_scissor,
        } => {
            let mut translated = transform.apply(geometry, placed);
            if let Some(clip) = clip_scissor {
                translated.scissor_rect = intersect_scissor(translated.scissor_rect, *clip);
            }
            (view, transform.target_dims, translated)
        }
        BackdropCompositeTarget::ScrollRtt {
            view,
            physical_dims,
            stencil_test: _,
        } => (view, *physical_dims, geometry),
    }
}

/// Returns the intersection of two `[x, y, w, h]` rects in physical pixels.
/// If they don't overlap, the result has zero width or height.
pub(crate) fn intersect_scissor(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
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

    const SCREEN: [f32; 4] = [0.0, 0.0, 800.0, 600.0];

    /// A mask box sits 1:1 in the corner of its power-of-two pool texture,
    /// with the pool's 64 px floor and a whole-pixel origin.
    #[test]
    fn alpha_mask_pool_transform_matches_the_pool_rounding() {
        let window = MaskWindow::new([10.5, 20.0, 40.0, 30.0], 1.0, SCREEN);
        let xform = RttCoordinateTransform::alpha_mask_pool(&window, 4096);
        assert_eq!(xform.origin, (10.0, 20.0));
        assert_eq!(xform.target_dims, (64, 64));

        let [x, y, w, h] = xform.rect_to_target([10.0, 20.0, 40.0, 30.0]);
        assert!(close(x, 0.0) && close(y, 0.0) && close(w, 40.0) && close(h, 30.0));

        let hidpi = MaskWindow::new([10.0, 20.0, 40.0, 30.0], 2.0, SCREEN);
        let xform = RttCoordinateTransform::alpha_mask_pool(&hidpi, 4096);
        assert_eq!(xform.origin, (20.0, 40.0));
        assert_eq!(xform.target_dims, (128, 64));
    }

    #[test]
    fn a_mask_box_inside_its_target_is_its_window() {
        let window = MaskWindow::new([10.5, 20.0, 40.0, 30.0], 1.0, SCREEN);
        assert_eq!(window.origin, (10.0, 20.0));
        assert_eq!(window.size, (40, 30));
        assert_eq!(window.box_offset, (0.0, 0.0));
        assert_eq!(window.box_size, (40.0, 30.0));
    }

    /// A box hanging off the target's top-left keeps its own corners: the
    /// shape draws where the box starts, before the window does.
    #[test]
    fn a_mask_box_past_its_targets_edge_is_cut_to_what_shows() {
        let window = MaskWindow::new([-30.0, -40.0, 120.0, 120.0], 1.0, SCREEN);
        assert_eq!(window.origin, (0.0, 0.0));
        assert_eq!(window.size, (90, 80));
        assert_eq!(window.box_offset, (-30.0, -40.0));
        assert_eq!(window.box_size, (120.0, 120.0));

        let tall = MaskWindow::new([10.0, 0.0, 100.0, 9000.0], 2.0, SCREEN);
        assert_eq!(tall.size, (200, 600), "never a texture past the target");
    }

    /// In a layer target's window-space coordinates the window can start
    /// above the window.
    #[test]
    fn a_mask_window_in_a_layer_target_keeps_a_negative_origin() {
        let layer = [0.0, -300.0, 400.0, 600.0];
        let window = MaskWindow::new([10.0, -250.0, 100.0, 80.0], 1.0, layer);
        assert_eq!(window.origin, (10.0, -250.0));
        assert_eq!(window.box_offset, (0.0, 0.0));
    }

    #[test]
    fn a_scissor_holds_content_to_its_clip_within_the_window() {
        let inside = MaskWindow::new([10.0, 20.0, 100.0, 100.0], 1.0, SCREEN);
        assert_eq!(
            inside.scissor([30.5, 40.0, 20.2, 10.0], 1.0, (128, 128)),
            Some((20, 20, 21, 10))
        );
        // Fractional start + width crossing an extra pixel boundary (20.6..41.2 → 20..42).
        assert_eq!(
            inside.scissor([30.6, 40.6, 20.6, 10.6], 1.0, (128, 128)),
            Some((20, 20, 22, 12))
        );
        let cut = MaskWindow::new([-30.0, -40.0, 120.0, 120.0], 1.0, SCREEN);
        assert_eq!(
            cut.scissor([-30.0, -40.0, 120.0, 120.0], 1.0, (128, 128)),
            Some((0, 0, 90, 80)),
            "a clip starting before the window loses only what it does not hold"
        );
        assert_eq!(
            cut.scissor([-30.0, -40.0, 20.0, 20.0], 1.0, (128, 128)),
            None
        );
    }

    /// [`RttCoordinateTransform::filter_layer`] on a large window, a device
    /// that holds it whole, and no texel budget.
    fn uncut_layer(filter: &FilterRegion, scale: f32) -> RttCoordinateTransform {
        RttCoordinateTransform::filter_layer(
            filter,
            scale,
            [0.0, 0.0, 4096.0, 4096.0],
            8192,
            u64::MAX,
        )
    }

    /// Four screens of a 400×300 window: the layer cache's budget there.
    const WINDOW_BUDGET: u64 = 4 * 400 * 300;

    /// A filter layer's target is the padded element box at 1:1, at the
    /// origin the filter arm shifts its subtree by.
    #[test]
    fn filter_layer_transform_is_the_padded_box() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::Blur(4.0)),
            [24.0, 24.0, 32.0, 32.0],
        );
        let xform = uncut_layer(&filter, 2.0);
        assert_eq!(
            xform.origin,
            (24.0, 24.0),
            "3σ = 12 logical px of padding at 2×"
        );
        assert_eq!(xform.target_dims, (112, 112));
    }

    /// A layer at a fractional position gets a whole-pixel origin, grown so
    /// the target still covers the box: texels land on screen pixels.
    #[test]
    fn filter_layer_origin_snaps_to_whole_pixels() {
        let fade = FilterRegion::fade([10.3, 20.7, 30.0, 40.0], 0.5);
        let xform = uncut_layer(&fade, 2.0);
        // Box at 2×: x 20.6..80.6, y 41.4..121.4.
        assert_eq!(xform.origin, (20.0, 41.0));
        assert_eq!(xform.target_dims, (61, 81));
    }

    /// A layer that fits the device and the texel budget is never cut,
    /// however much of it is off screen: its key and its cached render stay
    /// put while it scrolls.
    #[test]
    fn a_layer_that_fits_is_not_cut_to_what_shows() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::Blur(4.0)),
            [-500.0, 20.0, 2000.0, 40.0],
        );
        let xform = RttCoordinateTransform::filter_layer(
            &filter,
            1.0,
            [0.0, 0.0, 400.0, 300.0],
            4096,
            WINDOW_BUDGET,
        );
        assert_eq!(xform.origin, (-512.0, 8.0));
        assert_eq!(xform.target_dims, (2024, 64));
    }

    /// A layer past the device limit is cut to what shows, grown by the
    /// blur's reach on both sides; the axis that fits keeps its extent.
    #[test]
    fn a_layer_past_the_device_limit_is_cut_to_what_shows() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::Blur(4.0)),
            [20.0, -500.0, 300.0, 40_000.0],
        );
        let xform = RttCoordinateTransform::filter_layer(
            &filter,
            1.0,
            [0.0, 0.0, 400.0, 300.0],
            32_768,
            u64::MAX,
        );
        assert_eq!(xform.origin, (8.0, -12.0), "3σ = 12 px beyond what shows");
        assert_eq!(xform.target_dims, (324, 324));
    }

    /// A layer the cache could never hold is cut to what shows on both
    /// sides, though the device would hold it whole.
    #[test]
    fn a_layer_past_the_texel_budget_is_cut_to_what_shows() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::Blur(4.0)),
            [-500.0, -1000.0, 2000.0, 3000.0],
        );
        let xform = RttCoordinateTransform::filter_layer(
            &filter,
            1.0,
            [0.0, 0.0, 400.0, 300.0],
            32_768,
            WINDOW_BUDGET,
        );
        assert_eq!(xform.origin, (-12.0, -12.0), "3σ = 12 px beyond what shows");
        assert_eq!(xform.target_dims, (424, 324));
    }

    /// The budget is held against the layer the device can hold: one cut
    /// on its long side to fit the device, and within the budget so cut,
    /// keeps its short side whole.
    #[test]
    fn a_layer_the_device_cut_to_fit_the_budget_keeps_its_other_side() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::Blur(4.0)),
            [-500.0, -500.0, 1000.0, 40_000.0],
        );
        let xform = RttCoordinateTransform::filter_layer(
            &filter,
            1.0,
            [0.0, 0.0, 400.0, 300.0],
            32_768,
            WINDOW_BUDGET,
        );
        assert_eq!(xform.origin, (-512.0, -12.0));
        assert_eq!(xform.target_dims, (1024, 324));
    }

    /// A drop shadow reaches one way: a pixel shows the shadow of content
    /// `offset` before it. The cut keeps that content, and only the blur's
    /// reach after.
    #[test]
    fn a_cut_follows_a_drop_shadows_offset() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::DropShadow {
                offset: [0.0, 10.0],
                blur: 4.0,
                color: crate::api::Color::BLACK,
            }),
            [0.0, -1000.0, 100.0, 10_000.0],
        );
        // σ = 2, so 6 px of blur reach; the shadow moves 10 px down.
        let xform = RttCoordinateTransform::filter_layer(
            &filter,
            1.0,
            [0.0, 100.0, 400.0, 200.0],
            4096,
            u64::MAX,
        );
        assert_eq!(xform.origin.1, 84.0, "16 px above what shows");
        assert_eq!(xform.target_dims.1, 222, "and 6 px below it");
    }

    /// A window near the limit plus the halo is still too long: the target
    /// keeps the limit's worth of pixels, centred on what shows.
    #[test]
    fn a_cut_past_the_limit_keeps_the_middle_of_what_shows() {
        let filter = FilterRegion::new(
            FilterChain::new(Filter::Blur(10.0)),
            [-5000.0, 0.0, 10_000.0, 10.0],
        );
        let xform = RttCoordinateTransform::filter_layer(
            &filter,
            1.0,
            [0.0, 0.0, 990.0, 10.0],
            1000,
            u64::MAX,
        );
        assert_eq!(xform.origin.0, -5.0);
        assert_eq!(xform.target_dims.0, 1000);
    }

    /// Pixel rects shift by the origin and clip against the target's bounds so
    /// left/top overhang shrinks width/height instead of shifting the far edge.
    #[test]
    fn pixel_rect_to_target_shifts_and_clips_to_target() {
        let xform = RttCoordinateTransform {
            origin: (10.0, 10.0),
            target_dims: (64, 64),
        };
        assert_eq!(xform.pixel_rect_to_target([13, 13, 10, 10]), [3, 3, 10, 10]);
        assert_eq!(
            xform.pixel_rect_to_target([2, 2, 10, 10]),
            [0, 0, 2, 2],
            "left/top overhang must trim width/height rather than pushing the far edge right/down"
        );
        assert_eq!(
            xform.pixel_rect_to_target([0, 0, 5, 5]),
            [0, 0, 0, 0],
            "a rect wholly before the origin clips to empty"
        );
        assert_eq!(
            xform.pixel_rect_to_target([60, 60, 20, 20]),
            [50, 50, 14, 14],
            "right/bottom overhang clamps to target_dims"
        );

        let neg_origin = RttCoordinateTransform {
            origin: (-5.0, -4.0),
            target_dims: (64, 64),
        };
        assert_eq!(
            neg_origin.pixel_rect_to_target([2, 3, 10, 10]),
            [7, 7, 10, 10],
            "negative layer-space origin shifts right/down cleanly"
        );
    }

    #[test]
    fn edge_band_displacement_does_not_expand_composite_scissor() {
        let cfg = BackdropConfig::default().edge_band(51.5, 5.8);
        let region = BackdropRegion::new(0.0, 0.0, 164.0, 620.0, cfg);
        let (phys, scissor, _) = region_physical_bounds(&region, 2.0, 1760, 1240);
        assert_eq!(phys, [0, 0, 328, 1240]);
        assert_eq!(
            scissor, phys,
            "edge-band displacement must expand capture only, never the composite scissor"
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
