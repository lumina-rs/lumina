//! Frame damage planning and backdrop blur cache classification for the clipped render path.
//!
//! Walks the prepared [`ClippedGroupRange`]s, scroll container RTTs/blits,
//! text bands, edit decorations, and transition screens in exact paint order to:
//! 1. Sub-diff re-rendered scroll container RTTs when their scroll offset and
//!    origin are unchanged, so widget hover/caret updates inside a cached
//!    `ScrollView` damage only that widget's bounds rather than the whole
//!    container,
//! 2. Classify every scene-sourced backdrop blur slot as a cache hit or miss
//!    against the prefix damage strictly preceding it (`BlurCacheEntry::scene_item_cut`),
//!    expanding total frame damage by `S_R` on misses so `clipped_scene_target`
//!    holds freshly rendered pre-backdrop strata across the entire capture halo,
//! 3. Produce the finalized [`ClippedDamagePlan`] driving scissored partial
//!    clears and pass skipping across `render_clipped_quads`.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::textures::TextureManager;
use crate::compositor::Compositor;
use crate::compositor::clip_planning::{
    BandText, ClippedGroupRange, ClippedTextPlan, FilterLayer, PhaseCuts, Stratum,
    collect_filter_span,
};
#[cfg(feature = "text")]
use crate::compositor::clip_planning::{GlyphLane, GlyphRun, TextRun};
#[cfg(feature = "text-sdf")]
use crate::compositor::damage::sdf_glyph_painted_item;
use crate::compositor::damage::{
    ItemHashContext, PaintedItem, backdrop_composite_hash, composite_painted_item,
    diff_painted_items, hash_f32_slice, quad_painted_item,
};
#[cfg(feature = "text")]
use crate::compositor::damage::{
    apply_plane_3d_to_glyph_item, color_glyph_painted_item, plain_glyph_painted_item,
    styled_glyph_painted_item, vibrant_glyph_painted_item,
};
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::{ExpandedRect, SlotPlacement};
use crate::compositor::render::backdrop_subpass::{
    MaskWindow, compute_composite_geometry, intersect_scissor, isolation_extent, slot_placement,
};
use crate::compositor::request::ScreenComposite;
use crate::compositor::resources::ViewTreeTarget;
use crate::compositor::screen_snapshot::SnapshotKey;
use crate::engine::{DamageRegion, DamageTracker, PhysicalDamage};
use crate::hash::FastHasher;

use super::prepare::DecoQuadRange;

/// Tag bytes distinguishing `composite_painted_item` producers in paint order.
const TAG_BACKDROP_COMPOSITE: u8 = 0x30;
const TAG_FILTER_LAYER: u8 = 0x31;
const TAG_ISOLATED_SUM: u8 = 0x32;
const TAG_SCREEN_COMPOSITE: u8 = 0x33;
const TAG_SCROLL_BLIT: u8 = 0x34;

/// Damage and backdrop-cache plan for a single `render_clipped_quads` frame.
pub(super) struct ClippedDamagePlan {
    /// Physical region of `clipped_scene_target` that must be cleared and redrawn.
    pub(super) scene_damage: PhysicalDamage,
    /// Sub-container dirty rects in RTT physical pixels `(0..target.width, 0..target.height)`
    /// for scroll containers re-rendering in place at unchanged scroll offsets.
    /// An empty `DamageRegion` means no items inside the RTT changed and Phase 0b
    /// can skip all GPU passes for that container.
    pub(super) scroll_rtt_damage: HashMap<String, DamageRegion>,
    /// `RegionBlurPool` slot indices whose blurred textures can be reused without
    /// re-running their Blit + Blur passes.
    pub(super) cached_blur_slots: HashSet<usize>,
    /// Scene `PaintedItem` cut index strictly preceding each scene-sourced backdrop slot.
    pub(super) scene_item_cuts: HashMap<usize, usize>,
}

/// Shared, `Copy` handle passed to clipped render arms so they can forward
/// blur-cache hits, cut indices, and partial scene scissors into
/// [`run_backdrop_sub_pass`](crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass)
/// without holding a borrow on `Compositor`.
#[derive(Clone, Copy)]
pub(in crate::compositor) struct ClippedBackdropCache<'a> {
    pub(super) precomputed_hits: &'a HashSet<usize>,
    pub(super) scene_item_cuts: &'a HashMap<usize, usize>,
    pub(super) scene_damage_scissor: Option<PhysicalDamage>,
}

/// Resolved transition-screen target tuple shared with `record_clipped_quads`.
pub(super) type PlannedScreenTarget<'a> = (
    &'a ScreenComposite,
    [f32; 2],
    (u32, u32),
    std::sync::Arc<ViewTreeTarget>,
    bool,
    SnapshotKey,
);

/// Mutable state threaded through the paint-order walk while building a [`ClippedDamagePlan`].
struct PlanWalkState {
    cached_blur_slots: HashSet<usize>,
    scene_item_cuts: HashMap<usize, usize>,
    miss_expanded_rects: Vec<DamageRegion>,
    blur_hits: u32,
    blur_misses: u32,
}

impl Compositor {
    /// Plans physical scene damage and backdrop blur cache hits for `record_clipped_quads`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_clipped_damage(
        &mut self,
        clear_color: Option<wgpu::Color>,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        group_ranges: &[ClippedGroupRange],
        text_plan: &ClippedTextPlan,
        phase_cuts: &PhaseCuts,
        needs_stencil: bool,
        phase_decos: &[Vec<DecoQuadRange>],
        scroll_decos: &HashMap<String, Vec<DecoQuadRange>>,
        scroll_keys: &[String],
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        scroll_rtt_targets: &[(String, std::sync::Arc<ViewTreeTarget>, [f32; 2])],
        direct_scroll_keys: &HashSet<String>,
        screen_targets: &[PlannedScreenTarget<'_>],
        num_screen_layers: usize,
        has_shared_phase: bool,
        num_overlays: usize,
    ) -> Result<ClippedDamagePlan, CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let cursor_xy_bits = Some([
            frame_uniforms.cursor_x.to_bits(),
            frame_uniforms.cursor_y.to_bits(),
        ]);
        let shader_time_bits = frame_uniforms.time.to_bits();

        // `clear_color: None` overlays directly onto whatever `clipped_scene_target`
        // already holds (`LoadOp::Load`), so run all passes un-scissored and mark
        // persistent scene state invalid for the next cleared frame.
        let Some(wgpu_clear) = clear_color else {
            for (key, _, _) in scroll_rtt_targets {
                if let Some(entry) = self.content_layer_cache.get_mut(key) {
                    entry.rtt_items.clear();
                }
            }
            self.state.scene_damage.invalidate_persistent_targets();
            let full = PhysicalDamage::full(width, height);
            self.state
                .scene_damage
                .record_explicit_frame(full, (width, height), 0, 0);
            return Ok(ClippedDamagePlan {
                scene_damage: full,
                scroll_rtt_damage: HashMap::new(),
                cached_blur_slots: HashSet::new(),
                scene_item_cuts: HashMap::new(),
            });
        };

        // Update scroll container RTT item lists and compute sub-container dirty
        // rects for containers re-rendering in place at unchanged scroll offsets.
        let scroll_in_place_damage = self.plan_scroll_rtt_damage(
            frame_uniforms,
            textures,
            group_ranges,
            text_plan,
            scroll_decos,
            phase_cuts,
            needs_stencil,
            scroll_containers,
            scroll_rtt_targets,
        )?;

        let globals = self.scene_frame_globals(wgpu_clear, true);
        self.state.scene_damage.begin_frame(globals);

        let placement_opt = self
            .resources
            .as_ref()
            .and_then(|res| slot_placement(res, scale).ok());
        let max_texture_dim = self.max_texture_side();

        let mut walk = PlanWalkState {
            cached_blur_slots: HashSet::new(),
            scene_item_cuts: HashMap::new(),
            miss_expanded_rects: Vec::new(),
            blur_hits: 0,
            blur_misses: 0,
        };

        // Phase 0a: band-0 main tree quads.
        self.push_clipped_group_items(
            frame_uniforms,
            textures,
            group_ranges,
            needs_stencil,
            placement_opt,
            max_texture_dim,
            &mut walk,
            |gr| {
                gr.overlay_index.is_none()
                    && gr.screen_layer.is_none()
                    && !gr.shared_element
                    && gr.scroll_container_key.is_none()
                    && gr.z_band == 0
            },
        )?;

        // Phase 0c: band-0 scroll container blits + main text band 0.
        let container_band = |key: &str| -> u32 {
            scroll_containers
                .iter()
                .find(|sc| sc.key == key)
                .map(|sc| {
                    crate::compositor::z_band::band_of(
                        &phase_cuts.main,
                        crate::compositor::z_band::ZOrder::new(sc.z, sc.call_order),
                    )
                })
                .unwrap_or(0)
        };
        let fresh_scroll_origins: HashMap<&str, [f32; 2]> = scroll_rtt_targets
            .iter()
            .map(|(k, _, origin)| (k.as_str(), *origin))
            .collect();

        self.push_scroll_container_items(
            scroll_keys.iter().filter(|k| container_band(k) == 0),
            frame_uniforms,
            textures,
            group_ranges,
            text_plan,
            scroll_decos,
            phase_cuts,
            needs_stencil,
            placement_opt,
            max_texture_dim,
            scroll_containers,
            &fresh_scroll_origins,
            direct_scroll_keys,
            &scroll_in_place_damage,
            &mut walk,
        )?;
        let push_deco_range = |state: &mut crate::compositor::state::CompositorState,
                               resources: &crate::compositor::resources::CompositorResources,
                               frame_number: u64,
                               start: u32,
                               count: u32| {
            if count == 0 {
                return;
            }
            let item_ctx = ItemHashContext {
                resources,
                textures,
                has_custom_texture_bind_group: false,
                viewport: (width, height),
                scale_factor: scale,
                debug_mode: state.debug_mode,
                cursor_xy_bits,
                shader_time_bits,
                frame_number,
            };
            let s = start as usize;
            let e = (s + count as usize).min(state.scaled_quad_buffer.len());
            for inst in &state.scaled_quad_buffer[s..e] {
                let item = quad_painted_item(inst, &item_ctx, None);
                state.scene_damage.push_item(item);
            }
        };

        let band0_deco = phase_decos
            .first()
            .and_then(|bands| bands.first())
            .copied()
            .unwrap_or_default();
        if band0_deco.under_count > 0 {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            push_deco_range(
                &mut self.state,
                resources,
                self.frame_number,
                band0_deco.under_start,
                band0_deco.under_count,
            );
        }
        self.push_band_text_items(&text_plan.bands[0][0], (width, height))?;
        if band0_deco.over_count > 0 {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            push_deco_range(
                &mut self.state,
                resources,
                self.frame_number,
                band0_deco.over_start,
                band0_deco.over_count,
            );
        }

        // Main z-bands above 0.
        for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[0]).skip(1) {
            let band_deco = phase_decos
                .first()
                .and_then(|bands| bands.get(band_marker as usize))
                .copied()
                .unwrap_or_default();
            self.push_clipped_group_items(
                frame_uniforms,
                textures,
                group_ranges,
                needs_stencil,
                placement_opt,
                max_texture_dim,
                &mut walk,
                |gr| {
                    gr.overlay_index.is_none()
                        && gr.screen_layer.is_none()
                        && !gr.shared_element
                        && gr.scroll_container_key.is_none()
                        && gr.z_band == band_marker
                },
            )?;
            self.push_scroll_container_items(
                scroll_keys
                    .iter()
                    .filter(|k| container_band(k) == band_marker),
                frame_uniforms,
                textures,
                group_ranges,
                text_plan,
                scroll_decos,
                phase_cuts,
                needs_stencil,
                placement_opt,
                max_texture_dim,
                scroll_containers,
                &fresh_scroll_origins,
                direct_scroll_keys,
                &scroll_in_place_damage,
                &mut walk,
            )?;
            if band_deco.under_count > 0 {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                push_deco_range(
                    &mut self.state,
                    resources,
                    self.frame_number,
                    band_deco.under_start,
                    band_deco.under_count,
                );
            }
            self.push_band_text_items(band_text, (width, height))?;
            if band_deco.over_count > 0 {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                push_deco_range(
                    &mut self.state,
                    resources,
                    self.frame_number,
                    band_deco.over_start,
                    band_deco.over_count,
                );
            }
        }

        // Screen-transition composites.
        for (composite, _, _, _, _, key) in screen_targets {
            let dx = (composite.dest_rect[0] * scale).round();
            let dy = (composite.dest_rect[1] * scale).round();
            let dw = composite.dest_rect[2] * scale;
            let dh = composite.dest_rect[3] * scale;
            let mut bounds =
                DamageRegion::from_f32_bounds(dx, dy, dx + dw, dy + dh).clamp(width, height);
            if let Some([cx, cy, cw, ch]) = composite.clip_rect {
                let clip = DamageRegion::from_f32_bounds(
                    cx * scale,
                    cy * scale,
                    (cx + cw) * scale,
                    (cy + ch) * scale,
                )
                .clamp(width, height);
                match bounds.intersection(&clip) {
                    Some(clipped) => bounds = clipped,
                    None => continue,
                }
            }
            let mut h = FastHasher::default();
            composite.layer.hash(&mut h);
            key.physical_size.hash(&mut h);
            hash_f32_slice(&mut h, &[dx, dy, dw, dh, composite.opacity]);
            if let Some(clip) = composite.clip_rect {
                1u8.hash(&mut h);
                hash_f32_slice(&mut h, &clip);
            } else {
                0u8.hash(&mut h);
            }
            if let Some((rect, radii)) = composite.clip_rounded {
                1u8.hash(&mut h);
                hash_f32_slice(&mut h, &rect);
                hash_f32_slice(&mut h, &radii);
            } else {
                0u8.hash(&mut h);
            }
            if composite.cacheable {
                key.content.hash(&mut h);
            } else {
                self.frame_number.hash(&mut h);
            }
            self.state.scene_damage.push_item(composite_painted_item(
                TAG_SCREEN_COMPOSITE,
                h.finish(),
                bounds,
            ));
        }

        // Shared-element morph phase.
        if has_shared_phase {
            let phase = 1 + num_screen_layers;
            for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[phase]) {
                let band_deco = phase_decos
                    .get(phase)
                    .and_then(|bands| bands.get(band_marker as usize))
                    .copied()
                    .unwrap_or_default();
                self.push_clipped_group_items(
                    frame_uniforms,
                    textures,
                    group_ranges,
                    needs_stencil,
                    placement_opt,
                    max_texture_dim,
                    &mut walk,
                    |gr| gr.shared_element && gr.z_band == band_marker,
                )?;
                if band_deco.under_count > 0 {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    push_deco_range(
                        &mut self.state,
                        resources,
                        self.frame_number,
                        band_deco.under_start,
                        band_deco.under_count,
                    );
                }
                self.push_band_text_items(band_text, (width, height))?;
                if band_deco.over_count > 0 {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    push_deco_range(
                        &mut self.state,
                        resources,
                        self.frame_number,
                        band_deco.over_start,
                        band_deco.over_count,
                    );
                }
            }
        }

        // Overlay phases.
        for overlay_idx in 0..num_overlays {
            let phase = 1 + num_screen_layers + usize::from(has_shared_phase) + overlay_idx;
            for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[phase]) {
                let band_deco = phase_decos
                    .get(phase)
                    .and_then(|bands| bands.get(band_marker as usize))
                    .copied()
                    .unwrap_or_default();
                self.push_clipped_group_items(
                    frame_uniforms,
                    textures,
                    group_ranges,
                    needs_stencil,
                    placement_opt,
                    max_texture_dim,
                    &mut walk,
                    |gr| gr.overlay_index == Some(overlay_idx) && gr.z_band == band_marker,
                )?;
                if band_deco.under_count > 0 {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    push_deco_range(
                        &mut self.state,
                        resources,
                        self.frame_number,
                        band_deco.under_start,
                        band_deco.under_count,
                    );
                }
                self.push_band_text_items(band_text, (width, height))?;
                if band_deco.over_count > 0 {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    push_deco_range(
                        &mut self.state,
                        resources,
                        self.frame_number,
                        band_deco.over_start,
                        band_deco.over_count,
                    );
                }
            }
        }

        let mut scene_damage = self.state.scene_damage.finish_items();
        for miss_rect in walk.miss_expanded_rects {
            scene_damage = self.state.scene_damage.expand_frame_damage(miss_rect);
        }

        self.state.scene_damage.record_stats_and_clear(
            scene_damage,
            (width, height),
            walk.blur_hits,
            walk.blur_misses,
        );

        Ok(ClippedDamagePlan {
            scene_damage,
            scroll_rtt_damage: scroll_in_place_damage,
            cached_blur_slots: walk.cached_blur_slots,
            scene_item_cuts: walk.scene_item_cuts,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_scroll_rtt_damage(
        &mut self,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        group_ranges: &[ClippedGroupRange],
        text_plan: &ClippedTextPlan,
        scroll_decos: &HashMap<String, Vec<DecoQuadRange>>,
        phase_cuts: &PhaseCuts,
        needs_stencil: bool,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        scroll_rtt_targets: &[(String, std::sync::Arc<ViewTreeTarget>, [f32; 2])],
    ) -> Result<HashMap<String, DamageRegion>, CompositorError> {
        let mut in_place_damage = HashMap::new();
        if scroll_rtt_targets.is_empty() {
            return Ok(in_place_damage);
        }

        let scale = self.state.scale_factor;
        let frame_number = self.frame_number;
        let cursor_xy_bits = Some([
            frame_uniforms.cursor_x.to_bits(),
            frame_uniforms.cursor_y.to_bits(),
        ]);
        let shader_time_bits = frame_uniforms.time.to_bits();

        for (key, target, origin) in scroll_rtt_targets {
            let mut new_items: Vec<PaintedItem> = Vec::new();
            let mut has_complex_arm = false;
            let rtt_viewport = (target.width, target.height);
            let rtt_bounds = DamageRegion::full(target.width, target.height);

            let container_text_bands = text_plan
                .scroll
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, bands)| bands.as_slice())
                .unwrap_or(&[]);
            let num_bands = container_text_bands
                .len()
                .max(phase_cuts.scroll.get(key).map(|c| c.len() + 1).unwrap_or(1));

            for band in 0..num_bands {
                let band_marker = band as u32;
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let item_ctx = ItemHashContext {
                    resources,
                    textures,
                    has_custom_texture_bind_group: false,
                    viewport: rtt_viewport,
                    scale_factor: scale,
                    debug_mode: self.state.debug_mode,
                    cursor_xy_bits,
                    shader_time_bits,
                    frame_number,
                };

                for gr in group_ranges {
                    if gr.scroll_container_key.as_deref() != Some(key.as_str())
                        || gr.z_band != band_marker
                    {
                        continue;
                    }
                    if gr.has_backdrop() || gr.filter.is_some() || gr.isolated_layer.is_some() {
                        has_complex_arm = true;
                        break;
                    }
                    let extra_hash = if gr.has_stencil {
                        if !needs_stencil || gr.stencil_count == 0 {
                            continue;
                        }
                        Some(self.hash_stencil_shapes(gr, &item_ctx, *origin))
                    } else {
                        gr.alpha_mask.as_ref().map(|mask| {
                            (
                                hash_alpha_mask(mask),
                                DamageRegion::from_f32_bounds(
                                    mask.bounds[0] * scale - origin[0],
                                    mask.bounds[1] * scale - origin[1],
                                    (mask.bounds[0] + mask.bounds[2]) * scale - origin[0],
                                    (mask.bounds[1] + mask.bounds[3]) * scale - origin[1],
                                )
                                .clamp(target.width, target.height),
                            )
                        })
                    };

                    let start = gr.content_start() as usize;
                    let end = (start + gr.content_count() as usize)
                        .min(self.state.scaled_quad_buffer.len());
                    for inst in &self.state.scaled_quad_buffer[start..end] {
                        let shifted = shift_quad_to_rtt(inst, *origin);
                        let mut item = quad_painted_item(&shifted, &item_ctx, None);
                        if let Some((clip_fp, ref clip_bounds)) = extra_hash {
                            item = fold_clip_into_item(item, clip_fp, clip_bounds);
                        }
                        item.bounds = item
                            .bounds
                            .intersection(&rtt_bounds)
                            .unwrap_or_else(DamageRegion::empty);
                        if !item.bounds.is_empty() {
                            new_items.push(item);
                        }
                    }
                }

                let band_deco = scroll_decos
                    .get(key.as_str())
                    .and_then(|v| v.get(band))
                    .copied()
                    .unwrap_or_default();

                if !has_complex_arm && band_deco.under_count > 0 {
                    let start = band_deco.under_start as usize;
                    let end = (start + band_deco.under_count as usize)
                        .min(self.state.scaled_quad_buffer.len());
                    for inst in &self.state.scaled_quad_buffer[start..end] {
                        let shifted = shift_quad_to_rtt(inst, *origin);
                        let mut item = quad_painted_item(&shifted, &item_ctx, None);
                        item.bounds = item
                            .bounds
                            .intersection(&rtt_bounds)
                            .unwrap_or_else(DamageRegion::empty);
                        if !item.bounds.is_empty() {
                            new_items.push(item);
                        }
                    }
                }

                #[cfg(feature = "text")]
                if !has_complex_arm
                    && let Some(band_text) = container_text_bands.get(band)
                    && self.collect_band_text_items_into(
                        band_text,
                        rtt_viewport,
                        *origin,
                        &rtt_bounds,
                        &mut new_items,
                    )?
                {
                    has_complex_arm = true;
                }

                if !has_complex_arm && band_deco.over_count > 0 {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let item_ctx = ItemHashContext {
                        resources,
                        textures,
                        has_custom_texture_bind_group: false,
                        viewport: rtt_viewport,
                        scale_factor: scale,
                        debug_mode: self.state.debug_mode,
                        cursor_xy_bits,
                        shader_time_bits,
                        frame_number,
                    };
                    let start = band_deco.over_start as usize;
                    let end = (start + band_deco.over_count as usize)
                        .min(self.state.scaled_quad_buffer.len());
                    for inst in &self.state.scaled_quad_buffer[start..end] {
                        let shifted = shift_quad_to_rtt(inst, *origin);
                        let mut item = quad_painted_item(&shifted, &item_ctx, None);
                        item.bounds = item
                            .bounds
                            .intersection(&rtt_bounds)
                            .unwrap_or_else(DamageRegion::empty);
                        if !item.bounds.is_empty() {
                            new_items.push(item);
                        }
                    }
                }
            }

            let info = scroll_containers.iter().find(|sc| sc.key == *key);
            let entry = self.content_layer_cache.get_or_create(key);
            let same_placement = info.is_some_and(|sc| {
                entry
                    .target
                    .as_ref()
                    .is_some_and(|prev| std::sync::Arc::ptr_eq(prev, target))
                    && entry.rendered_offset == sc.offset
                    && entry.rendered_bounds_origin == (sc.bounds[0], sc.bounds[1])
                    && entry.coverage == sc.overscan
            });

            if !has_complex_arm && same_placement && !entry.rtt_items.is_empty() {
                let mut sub_tracker = DamageTracker::new(target.width, target.height);
                sub_tracker.clear();
                let mut scratch = Vec::new();
                diff_painted_items(&entry.rtt_items, &new_items, &mut sub_tracker, &mut scratch);
                if entry.rtt_generation == 0 {
                    entry.rtt_generation = 1;
                }
                let dirty = if sub_tracker.is_clean() {
                    DamageRegion::empty()
                } else {
                    sub_tracker
                        .frame_damage()
                        .expand(1)
                        .clamp(target.width, target.height)
                };
                in_place_damage.insert(key.clone(), dirty);
            } else {
                entry.rtt_generation = frame_number;
            }
            if has_complex_arm {
                entry.rtt_items.clear();
            } else {
                entry.rtt_items = new_items;
            }
        }

        Ok(in_place_damage)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_scroll_container_items<'k>(
        &mut self,
        keys: impl Iterator<Item = &'k String>,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        group_ranges: &[ClippedGroupRange],
        text_plan: &ClippedTextPlan,
        scroll_decos: &HashMap<String, Vec<DecoQuadRange>>,
        phase_cuts: &PhaseCuts,
        needs_stencil: bool,
        placement: Option<SlotPlacement>,
        max_texture_dim: u32,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        fresh_scroll_origins: &HashMap<&str, [f32; 2]>,
        direct_scroll_keys: &HashSet<String>,
        scroll_in_place_damage: &HashMap<String, DamageRegion>,
        walk: &mut PlanWalkState,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        for key in keys {
            if direct_scroll_keys.contains(key.as_str()) {
                let container_text_bands = text_plan
                    .scroll
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, bands)| bands.as_slice())
                    .unwrap_or(&[]);
                let num_container_bands = container_text_bands
                    .len()
                    .max(phase_cuts.scroll.get(key).map(|c| c.len() + 1).unwrap_or(1));
                for band in 0..num_container_bands {
                    let band_marker = band as u32;
                    let band_deco = scroll_decos
                        .get(key.as_str())
                        .and_then(|v| v.get(band))
                        .copied()
                        .unwrap_or_default();
                    self.push_clipped_group_items(
                        frame_uniforms,
                        textures,
                        group_ranges,
                        needs_stencil,
                        placement,
                        max_texture_dim,
                        walk,
                        |gr| {
                            gr.scroll_container_key.as_deref() == Some(key.as_str())
                                && gr.z_band == band_marker
                        },
                    )?;
                    if band_deco.under_count > 0 {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let item_ctx = ItemHashContext {
                            resources,
                            textures,
                            has_custom_texture_bind_group: false,
                            viewport: (width, height),
                            scale_factor: scale,
                            debug_mode: self.state.debug_mode,
                            cursor_xy_bits: Some([
                                frame_uniforms.cursor_x.to_bits(),
                                frame_uniforms.cursor_y.to_bits(),
                            ]),
                            shader_time_bits: frame_uniforms.time.to_bits(),
                            frame_number: self.frame_number,
                        };
                        let start = band_deco.under_start as usize;
                        let end = (start + band_deco.under_count as usize)
                            .min(self.state.scaled_quad_buffer.len());
                        for inst in &self.state.scaled_quad_buffer[start..end] {
                            let item = quad_painted_item(inst, &item_ctx, None);
                            self.state.scene_damage.push_item(item);
                        }
                    }
                    if let Some(band_text) = container_text_bands.get(band) {
                        self.push_band_text_items(band_text, (width, height))?;
                    }
                    if band_deco.over_count > 0 {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let item_ctx = ItemHashContext {
                            resources,
                            textures,
                            has_custom_texture_bind_group: false,
                            viewport: (width, height),
                            scale_factor: scale,
                            debug_mode: self.state.debug_mode,
                            cursor_xy_bits: Some([
                                frame_uniforms.cursor_x.to_bits(),
                                frame_uniforms.cursor_y.to_bits(),
                            ]),
                            shader_time_bits: frame_uniforms.time.to_bits(),
                            frame_number: self.frame_number,
                        };
                        let start = band_deco.over_start as usize;
                        let end = (start + band_deco.over_count as usize)
                            .min(self.state.scaled_quad_buffer.len());
                        for inst in &self.state.scaled_quad_buffer[start..end] {
                            let item = quad_painted_item(inst, &item_ctx, None);
                            self.state.scene_damage.push_item(item);
                        }
                    }
                }
                continue;
            }

            let Some(info) = scroll_containers.iter().find(|sc| sc.key == *key) else {
                continue;
            };
            let Some(entry) = self.content_layer_cache.get(key) else {
                continue;
            };
            // A container is blitted in Phase 0c iff it already has a target OR
            // Phase 0b is about to assign one.
            let fresh_origin = fresh_scroll_origins.get(key.as_str()).copied();
            if entry.target.is_none() && fresh_origin.is_none() {
                continue;
            }

            let [cx, cy, cw, ch] = info.clip;
            let px = cx * scale;
            let py = cy * scale;
            let pw = cw * scale;
            let ph = ch * scale;
            let dest_bounds =
                DamageRegion::from_f32_bounds(px, py, px + pw, py + ph).clamp(width, height);
            if dest_bounds.is_empty() {
                continue;
            }

            // Reconstruct the exact source window Phase 0c's `blit_scroll_containers`
            // will sample after Phase 0b calls `entry.mark_rendered(...)`.
            let src = if let Some([origin_x, origin_y]) = fresh_origin {
                [px - origin_x, py - origin_y, pw, ph]
            } else {
                entry.blit_source_window(
                    info.offset,
                    [px, py, pw, ph],
                    (info.bounds[0], info.bounds[1]),
                    scale,
                )
            };

            let mut h = FastHasher::default();
            key.hash(&mut h);
            entry.rtt_generation.hash(&mut h);
            hash_f32_slice(&mut h, &src);
            hash_f32_slice(&mut h, &[px, py, pw, ph]);
            info.clip_rounded_rect.is_some().hash(&mut h);
            if let Some((mb, mr)) = info.clip_rounded_rect {
                hash_f32_slice(&mut h, &mb);
                hash_f32_slice(&mut h, &mr);
            }

            self.state.scene_damage.push_item(composite_painted_item(
                TAG_SCROLL_BLIT,
                h.finish(),
                dest_bounds,
            ));

            if let Some(sub_dirty) = scroll_in_place_damage.get(key)
                && !sub_dirty.is_empty()
            {
                let [origin_x, origin_y] = fresh_origin.unwrap_or_else(|| {
                    [
                        ((info.bounds[0] - info.overscan[0]) * scale).floor(),
                        ((info.bounds[1] - info.overscan[1]) * scale).floor(),
                    ]
                });
                let win_dirty = DamageRegion::from_f32_bounds(
                    sub_dirty.x as f32 + origin_x,
                    sub_dirty.y as f32 + origin_y,
                    (sub_dirty.x + sub_dirty.width) as f32 + origin_x,
                    (sub_dirty.y + sub_dirty.height) as f32 + origin_y,
                );
                if let Some(clipped) = win_dirty.intersection(&dest_bounds) {
                    self.state.scene_damage.push_transient_damage(clipped);
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn push_clipped_group_items(
        &mut self,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        group_ranges: &[ClippedGroupRange],
        needs_stencil: bool,
        placement: Option<SlotPlacement>,
        max_texture_dim: u32,
        walk: &mut PlanWalkState,
        filter: impl Fn(&ClippedGroupRange) -> bool,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let cursor_xy_bits = Some([
            frame_uniforms.cursor_x.to_bits(),
            frame_uniforms.cursor_y.to_bits(),
        ]);
        let shader_time_bits = frame_uniforms.time.to_bits();
        let mut open_sum: Option<(u64, FastHasher)> = None;

        let mut gi = 0;
        while gi < group_ranges.len() {
            let gr = &group_ranges[gi];
            if !filter(gr) {
                gi += 1;
                continue;
            }

            if let Some(layer) = gr.isolated_layer.as_ref() {
                let mut sum_hasher = match open_sum.take() {
                    Some((sum_id, h)) if sum_id == layer.sum => h,
                    _ => FastHasher::default(),
                };
                self.hash_isolated_layer_member(
                    gr,
                    layer,
                    frame_uniforms,
                    textures,
                    &mut sum_hasher,
                )?;
                if layer.last {
                    let bounds = isolated_layer_composite_bounds(
                        layer,
                        scale,
                        max_texture_dim,
                        (width, height),
                    );
                    self.state.scene_damage.push_item(composite_painted_item(
                        TAG_ISOLATED_SUM,
                        sum_hasher.finish(),
                        bounds,
                    ));
                } else {
                    open_sum = Some((layer.sum, sum_hasher));
                }
                gi += 1;
                continue;
            }

            if let Some(filter_layer) = gr.filter.as_ref() {
                let (span_indices, next_gi) = collect_filter_span(group_ranges, gi, &filter);
                self.push_filter_layer_span(
                    group_ranges,
                    &span_indices,
                    filter_layer,
                    needs_stencil,
                    frame_uniforms,
                    textures,
                    placement,
                    walk,
                )?;
                gi = next_gi;
                continue;
            }

            if gr.has_stencil {
                if !needs_stencil || gr.stencil_count == 0 {
                    gi += 1;
                    continue;
                }
                let (stencil_fp, stencil_bounds) = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let item_ctx = ItemHashContext {
                        resources,
                        textures,
                        has_custom_texture_bind_group: false,
                        viewport: (width, height),
                        scale_factor: scale,
                        debug_mode: self.state.debug_mode,
                        cursor_xy_bits,
                        shader_time_bits,
                        frame_number: self.frame_number,
                    };
                    self.hash_stencil_shapes(gr, &item_ctx, [0.0, 0.0])
                };
                self.push_strata_items(
                    &gr.strata,
                    gr.clip_rect,
                    Some((stencil_fp, stencil_bounds)),
                    frame_uniforms,
                    textures,
                    placement,
                    walk,
                )?;
                gi += 1;
                continue;
            }

            if gr.has_alpha_mask {
                let Some(mask) = gr.alpha_mask.as_ref() else {
                    gi += 1;
                    continue;
                };
                let mask_w = (mask.bounds[2] * scale).ceil() as u32;
                let mask_h = (mask.bounds[3] * scale).ceil() as u32;
                if gr.content_count() == 0 || mask_w == 0 || mask_h == 0 {
                    gi += 1;
                    continue;
                }
                let window =
                    MaskWindow::new(mask.bounds, scale, [0.0, 0.0, width as f32, height as f32]);
                let mask_bounds = DamageRegion::from_f32_bounds(
                    window.origin.0,
                    window.origin.1,
                    window.origin.0 + window.size.0 as f32,
                    window.origin.1 + window.size.1 as f32,
                )
                .clamp(width, height);
                let mask_fp = hash_alpha_mask(mask);
                self.push_strata_items(
                    &gr.strata,
                    gr.clip_rect,
                    Some((mask_fp, mask_bounds)),
                    frame_uniforms,
                    textures,
                    placement,
                    walk,
                )?;
                gi += 1;
                continue;
            }

            // Plain or backdrop-strata group on the main scene.
            self.push_strata_items(
                &gr.strata,
                gr.clip_rect,
                None,
                frame_uniforms,
                textures,
                placement,
                walk,
            )?;
            gi += 1;
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn push_strata_items(
        &mut self,
        strata: &[Stratum],
        clip_rect: Option<[f32; 4]>,
        extra_clip: Option<(u64, DamageRegion)>,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        placement: Option<SlotPlacement>,
        walk: &mut PlanWalkState,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let logical_dims = (width as f32 / scale, height as f32 / scale);
        let cursor_xy_bits = Some([
            frame_uniforms.cursor_x.to_bits(),
            frame_uniforms.cursor_y.to_bits(),
        ]);
        let shader_time_bits = frame_uniforms.time.to_bits();

        let group_scissor_phys = clip_rect.map(|[x, y, w, h]| {
            DamageRegion::from_f32_bounds(x * scale, y * scale, (x + w) * scale, (y + h) * scale)
                .rect_array()
        });

        for stratum in strata {
            if stratum.count > 0 {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let item_ctx = ItemHashContext {
                    resources,
                    textures,
                    has_custom_texture_bind_group: false,
                    viewport: (width, height),
                    scale_factor: scale,
                    debug_mode: self.state.debug_mode,
                    cursor_xy_bits,
                    shader_time_bits,
                    frame_number: self.frame_number,
                };
                let start = stratum.start as usize;
                let end = (start + stratum.count as usize).min(self.state.scaled_quad_buffer.len());
                for inst in &self.state.scaled_quad_buffer[start..end] {
                    let mut item = quad_painted_item(inst, &item_ctx, None);
                    if let Some((clip_fp, ref clip_bounds)) = extra_clip {
                        item = fold_clip_into_item(item, clip_fp, clip_bounds);
                    }
                    self.state.scene_damage.push_item(item);
                }
            }

            if !stratum.backdrop_regions.is_empty()
                && let Some(placement) = placement
            {
                let curr_cut = self.state.scene_damage.current_item_index();
                for (region, region_index) in stratum
                    .backdrop_regions
                    .iter()
                    .zip(stratum.region_indices.iter())
                {
                    let slot = region_index.index();
                    let blur_gen = self.classify_scene_backdrop_slot(
                        slot,
                        region,
                        placement,
                        logical_dims,
                        curr_cut,
                        walk,
                    );

                    let aabb = region.aabb();
                    let expanded = ExpandedRect::for_backdrop(
                        [aabb.0, aabb.1, aabb.2, aabb.3],
                        &region.config,
                        logical_dims,
                    );
                    let placed =
                        placement.place(&expanded, region.config.effective_capture_scale());
                    let mut geometry =
                        compute_composite_geometry(region, scale, width, height, &placed);
                    if let Some(clip) = group_scissor_phys {
                        geometry.scissor_rect = intersect_scissor(geometry.scissor_rect, clip);
                    }

                    let mut bounds = DamageRegion::new(
                        geometry.scissor_rect[0],
                        geometry.scissor_rect[1],
                        geometry.scissor_rect[2],
                        geometry.scissor_rect[3],
                    )
                    .clamp(width, height);
                    let mut kh = FastHasher::default();
                    blur_gen.hash(&mut kh);
                    region.opacity.to_bits().hash(&mut kh);
                    if let Some(ref plane) = region.transform_3d {
                        plane.hash_bits(&mut kh);
                    }
                    if let Some((clip_fp, ref clip_bounds)) = extra_clip {
                        clip_fp.hash(&mut kh);
                        bounds = bounds
                            .intersection(clip_bounds)
                            .unwrap_or_else(DamageRegion::empty);
                    }
                    let extra_key = kh.finish();

                    let comp_hash = backdrop_composite_hash(
                        &region.config,
                        geometry.physical_rect,
                        geometry.scissor_rect,
                        geometry.corner_radii,
                        extra_key,
                        shader_time_bits,
                        self.frame_number,
                    );
                    self.state.scene_damage.push_item(composite_painted_item(
                        TAG_BACKDROP_COMPOSITE,
                        comp_hash,
                        bounds,
                    ));
                }
            }
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn push_filter_layer_span(
        &mut self,
        group_ranges: &[ClippedGroupRange],
        span_indices: &[usize],
        filter_layer: &FilterLayer,
        needs_stencil: bool,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        placement: Option<SlotPlacement>,
        walk: &mut PlanWalkState,
    ) -> Result<(), CompositorError> {
        if filter_layer.region.opacity <= crate::layout::FADE_OPACITY_MIN {
            return Ok(());
        }

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let logical_dims = (width as f32 / scale, height as f32 / scale);
        let cursor_xy_bits = Some([
            frame_uniforms.cursor_x.to_bits(),
            frame_uniforms.cursor_y.to_bits(),
        ]);
        let shader_time_bits = frame_uniforms.time.to_bits();
        let (origin_x, origin_y) = filter_layer.target.origin;
        let (rtt_w, rtt_h) = filter_layer.target.target_dims;

        let mut dest_bounds = DamageRegion::from_f32_bounds(
            origin_x,
            origin_y,
            origin_x + rtt_w as f32,
            origin_y + rtt_h as f32,
        )
        .clamp(width, height);
        if let Some(clip) = filter_layer.ancestor_clip {
            let sc = crate::compositor::pixel_centre_scissor(clip, scale);
            let sc_reg = DamageRegion::new(sc[0], sc[1], sc[2], sc[3]);
            dest_bounds = dest_bounds
                .intersection(&sc_reg)
                .unwrap_or_else(DamageRegion::empty);
        }
        if let Some(mask) = filter_layer.ancestor_alpha_mask.as_ref() {
            let mask_reg = DamageRegion::from_f32_bounds(
                mask.bounds[0] * scale,
                mask.bounds[1] * scale,
                (mask.bounds[0] + mask.bounds[2]) * scale,
                (mask.bounds[1] + mask.bounds[3]) * scale,
            );
            dest_bounds = dest_bounds
                .intersection(&mask_reg)
                .unwrap_or_else(DamageRegion::empty);
        }

        let span_has_backdrop = span_indices
            .iter()
            .any(|&gi| group_ranges[gi].has_backdrop());

        // Classify any scene-sourced backdrop regions inside this filter layer
        // (groups targeting the filter RTT as a layer surface sample the RTT,
        // not the scene, so they stay out of the scene blur cache).
        let mut backdrop_hash = 0_u64;
        if span_has_backdrop {
            let mut bh = FastHasher::default();
            for &gi in span_indices {
                let gr = &group_ranges[gi];
                if !gr.has_backdrop() {
                    continue;
                }
                let scene_sourced = !gr.uses_filter_rtt_as_layer(needs_stencil);
                let curr_cut = self.state.scene_damage.current_item_index();
                for stratum in &gr.strata {
                    for (region, region_index) in stratum
                        .backdrop_regions
                        .iter()
                        .zip(stratum.region_indices.iter())
                    {
                        let blur_gen = if scene_sourced && let Some(placement) = placement {
                            self.classify_scene_backdrop_slot(
                                region_index.index(),
                                region,
                                placement,
                                logical_dims,
                                curr_cut,
                                walk,
                            )
                        } else {
                            0
                        };
                        let mut kh = FastHasher::default();
                        blur_gen.hash(&mut kh);
                        region.opacity.to_bits().hash(&mut kh);
                        if let Some(ref plane) = region.transform_3d {
                            plane.hash_bits(&mut kh);
                        }
                        let ch = backdrop_composite_hash(
                            &region.config,
                            [0; 4],
                            [0; 4],
                            region.corner_radii,
                            kh.finish(),
                            shader_time_bits,
                            self.frame_number,
                        );
                        ch.hash(&mut bh);
                    }
                }
            }
            backdrop_hash = bh.finish();
        }

        let mut h = FastHasher::default();
        hash_f32_slice(&mut h, &[origin_x, origin_y, filter_layer.region.opacity]);
        (rtt_w, rtt_h).hash(&mut h);
        if let Some(clip) = filter_layer.ancestor_clip {
            1_u8.hash(&mut h);
            hash_f32_slice(&mut h, &clip);
        } else {
            0_u8.hash(&mut h);
        }
        if let Some(mask) = filter_layer.ancestor_alpha_mask.as_ref() {
            1_u8.hash(&mut h);
            hash_alpha_mask(mask).hash(&mut h);
        } else {
            0_u8.hash(&mut h);
        }

        if let Some(cache_key) = filter_layer.cache_key {
            cache_key.hash(&mut h);
        } else if span_has_backdrop {
            // Un-cached solely because of backdrop regions: hash every member
            // group's quads, inner clips/masks, text, and backdrop_hash.
            backdrop_hash.hash(&mut h);
            filter_layer.region.chain.hash_params(&mut h);
            if let Some(mask) = filter_layer.region.texture_mask() {
                1_u8.hash(&mut h);
                mask.hash_params(&mut h);
                hash_f32_slice(&mut h, &filter_layer.region.element);
                match textures.map(|tm| tm.texture_stamp(mask.texture)) {
                    Some(crate::backend::textures::TextureStamp::None) => 0_u8.hash(&mut h),
                    Some(crate::backend::textures::TextureStamp::Versioned { id, generation }) => {
                        (1_u8, id, generation).hash(&mut h);
                    }
                    Some(crate::backend::textures::TextureStamp::Dynamic) | None => {
                        (2_u8, self.frame_number).hash(&mut h);
                    }
                }
            } else {
                0_u8.hash(&mut h);
            }
            if let Some(vm) = filter_layer.region.view_mask() {
                1_u8.hash(&mut h);
                vm.content_hash.hash(&mut h);
                hash_f32_slice(&mut h, &filter_layer.region.element);
                for mg in &vm.quad_groups {
                    for q in &mg.quads {
                        if q.style.shows_texture() {
                            match textures.map(|tm| tm.texture_stamp(q.style.texture_id())) {
                                Some(crate::backend::textures::TextureStamp::None) => {
                                    0_u8.hash(&mut h)
                                }
                                Some(crate::backend::textures::TextureStamp::Versioned {
                                    id,
                                    generation,
                                }) => (1_u8, id, generation).hash(&mut h),
                                Some(crate::backend::textures::TextureStamp::Dynamic) | None => {
                                    (2_u8, self.frame_number).hash(&mut h)
                                }
                            }
                        }
                    }
                }
            } else {
                0_u8.hash(&mut h);
            }
            span_indices.len().hash(&mut h);
            for &gi in span_indices {
                let gr = &group_ranges[gi];
                if let Some(clip) = gr.clip_rect {
                    1_u8.hash(&mut h);
                    hash_f32_slice(&mut h, &clip);
                } else {
                    0_u8.hash(&mut h);
                }
                if let Some(mask) = gr.alpha_mask.as_ref() {
                    1_u8.hash(&mut h);
                    hash_alpha_mask(mask).hash(&mut h);
                } else {
                    0_u8.hash(&mut h);
                }
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let item_ctx = ItemHashContext {
                    resources,
                    textures,
                    has_custom_texture_bind_group: false,
                    viewport: (rtt_w, rtt_h),
                    scale_factor: scale,
                    debug_mode: self.state.debug_mode,
                    cursor_xy_bits,
                    shader_time_bits,
                    frame_number: self.frame_number,
                };
                let start = gr.content_start() as usize;
                let end =
                    (start + gr.content_count() as usize).min(self.state.scaled_quad_buffer.len());
                for inst in &self.state.scaled_quad_buffer[start..end] {
                    quad_painted_item(inst, &item_ctx, None)
                        .fingerprint
                        .hash(&mut h);
                }
                #[cfg(feature = "text")]
                for run in &gr.filter_text {
                    self.hash_glyph_run_into(*run, (rtt_w, rtt_h), &mut h)?;
                }
            }
        } else {
            // Dynamic/foreign texture inside the filter layer: always redraw.
            self.frame_number.hash(&mut h);
        }

        self.state.scene_damage.push_item(composite_painted_item(
            TAG_FILTER_LAYER,
            h.finish(),
            dest_bounds,
        ));
        Ok(())
    }

    fn classify_scene_backdrop_slot(
        &mut self,
        slot: usize,
        region: &crate::compositor::backdrop::BackdropRegion,
        placement: SlotPlacement,
        logical_dims: (f32, f32),
        curr_cut: usize,
        walk: &mut PlanWalkState,
    ) -> u64 {
        let (width, height) = self.state.physical_size;
        walk.scene_item_cuts.insert(slot, curr_cut);

        let aabb = region.aabb();
        let expanded = ExpandedRect::for_backdrop(
            [aabb.0, aabb.1, aabb.2, aabb.3],
            &region.config,
            logical_dims,
        );
        let placed = placement.place(&expanded, region.config.effective_capture_scale());
        let source_uv = expanded.source_uv_rect(logical_dims);
        let sigma_slot = region.config.blur_radius * placed.texel_scale;
        let progressive = region.config.ramp.map(|ramp| {
            crate::compositor::backdrop::ProgressiveBackdrop::for_region(
                ramp,
                region.config.blur_radius,
                &placed,
            )
        });

        let cached_entry = self
            .state
            .blur_cache
            .get(&slot)
            .filter(|entry| {
                entry.source_is_scene
                    && entry.algorithm == region.config.algorithm
                    && (entry.radius - sigma_slot).abs() < 0.01
                    && entry.filter_space == region.config.filter_space
                    && entry.source_rect == source_uv
                    && entry.dest_rect == placed.dest_rect
                    && entry.progressive == progressive
                    && (entry.texel_scale - placed.texel_scale).abs() < 1e-5
            })
            .map(|entry| (entry.scene_item_cut, entry.generation));

        let hit_gen = cached_entry.and_then(|(prev_cut, generation)| {
            if !self.state.scene_damage.is_persistent_scene_valid() {
                return None;
            }
            let pre_dmg =
                self.state
                    .scene_damage
                    .pre_backdrop_damage(prev_cut, curr_cut, (width, height));
            if pre_dmg.overlaps_uv_rect(source_uv, width, height) {
                None
            } else {
                Some(generation)
            }
        });

        if let Some(generation) = hit_gen {
            // Keep the cached cut aligned with this frame's `curr_items` even if
            // the owning alpha-mask or filter-layer group skips `run_backdrop_sub_pass`
            // on a disjoint partial-damage frame.
            if let Some(entry) = self.state.blur_cache.get_mut(&slot) {
                entry.scene_item_cut = curr_cut;
            }
            walk.cached_blur_slots.insert(slot);
            walk.blur_hits += 1;
            generation
        } else {
            walk.blur_misses += 1;
            let miss_rect = uv_rect_to_physical(source_uv, width, height);
            if !miss_rect.is_empty() {
                walk.miss_expanded_rects.push(miss_rect);
            }
            self.frame_number
        }
    }

    fn hash_stencil_shapes(
        &self,
        gr: &ClippedGroupRange,
        item_ctx: &ItemHashContext<'_>,
        origin: [f32; 2],
    ) -> (u64, DamageRegion) {
        let mut h = FastHasher::default();
        let mut bounds = DamageRegion::empty();
        let start = gr.stencil_start as usize;
        let end = (start + gr.stencil_count as usize).min(self.state.scaled_quad_buffer.len());
        for inst in &self.state.scaled_quad_buffer[start..end] {
            let shifted = shift_quad_to_rtt(inst, origin);
            let item = quad_painted_item(&shifted, item_ctx, None);
            item.fingerprint.hash(&mut h);
            bounds = bounds.union(&item.bounds);
        }
        (h.finish(), bounds)
    }

    fn hash_isolated_layer_member(
        &self,
        gr: &ClippedGroupRange,
        layer: &crate::layout::IsolatedLayer,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
        hasher: &mut FastHasher,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let cursor_xy_bits = Some([
            frame_uniforms.cursor_x.to_bits(),
            frame_uniforms.cursor_y.to_bits(),
        ]);
        let shader_time_bits = frame_uniforms.time.to_bits();
        layer.id.hash(hasher);
        layer.last.hash(hasher);
        hash_f32_slice(hasher, &layer.bounds);
        hash_f32_slice(hasher, &[layer.weight]);
        hash_f32_slice(hasher, &layer.corner_radii);

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let item_ctx = ItemHashContext {
            resources,
            textures,
            has_custom_texture_bind_group: false,
            viewport: (width, height),
            scale_factor: scale,
            debug_mode: self.state.debug_mode,
            cursor_xy_bits,
            shader_time_bits,
            frame_number: self.frame_number,
        };
        let start = gr.content_start() as usize;
        let end = (start + gr.content_count() as usize).min(self.state.scaled_quad_buffer.len());
        for inst in &self.state.scaled_quad_buffer[start..end] {
            quad_painted_item(inst, &item_ctx, None)
                .fingerprint
                .hash(hasher);
        }
        #[cfg(feature = "text")]
        for run in &gr.layer_text {
            self.hash_glyph_run_into(*run, (width, height), hasher)?;
        }
        Ok(())
    }

    #[cfg(not(feature = "text"))]
    fn push_band_text_items(
        &mut self,
        _band: &BandText,
        _viewport: (u32, u32),
    ) -> Result<(), CompositorError> {
        Ok(())
    }

    #[cfg(feature = "text")]
    fn push_band_text_items(
        &mut self,
        band: &BandText,
        viewport: (u32, u32),
    ) -> Result<(), CompositorError> {
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let atlas_gen = resources
            .text
            .glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        let color_atlas_gen = resources
            .text
            .color_glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        #[cfg(feature = "text-sdf")]
        let sdf_atlas_gen = resources
            .text
            .sdf_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        let glyph_styles = resources.text.glyph_styles.as_ref();
        let debug_mode = self.state.debug_mode;

        for run in band.runs() {
            match run {
                TextRun::Glyphs(glyphs) => match glyphs.lane {
                    GlyphLane::Plain => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_text_buffer.len());
                        for inst in &self.state.text.scaled_text_buffer[start..end] {
                            let item = apply_plane_3d_to_glyph_item(
                                plain_glyph_painted_item(
                                    inst, atlas_gen, viewport, debug_mode, None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                viewport,
                                None,
                                glyphs.plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                        }
                    }
                    GlyphLane::Color => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_color_text_buffer.len());
                        for inst in &self.state.text.scaled_color_text_buffer[start..end] {
                            let item = apply_plane_3d_to_glyph_item(
                                color_glyph_painted_item(
                                    inst,
                                    color_atlas_gen,
                                    viewport,
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                viewport,
                                None,
                                glyphs.plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                        }
                    }
                    GlyphLane::Styled => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_styled_text_buffer.len());
                        for inst in &self.state.text.scaled_styled_text_buffer[start..end] {
                            let item = apply_plane_3d_to_glyph_item(
                                styled_glyph_painted_item(
                                    inst,
                                    glyph_styles,
                                    atlas_gen,
                                    viewport,
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                viewport,
                                None,
                                glyphs.plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                        }
                    }
                    #[cfg(feature = "text-sdf")]
                    GlyphLane::Scalable => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_sdf_text_buffer.len());
                        for inst in &self.state.text.scaled_sdf_text_buffer[start..end] {
                            let item = apply_plane_3d_to_glyph_item(
                                sdf_glyph_painted_item(
                                    inst,
                                    glyph_styles,
                                    sdf_atlas_gen,
                                    viewport,
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                viewport,
                                None,
                                glyphs.plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                        }
                    }
                },
                TextRun::Vibrant(lines) => {
                    for &(start, count, ref config, plane_3d) in lines {
                        let s = start as usize;
                        let e = (s + count as usize)
                            .min(self.state.text.scaled_vibrant_text_buffer.len());
                        for inst in &self.state.text.scaled_vibrant_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                vibrant_glyph_painted_item(
                                    inst, config, atlas_gen, viewport, debug_mode, None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                viewport,
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Collects a scroll container band's text items into `out` (returning `true`
    /// if vibrant text is present, since vibrant text samples the container RTT's
    /// backdrop).
    #[cfg(feature = "text")]
    fn collect_band_text_items_into(
        &self,
        band: &BandText,
        viewport: (u32, u32),
        origin: [f32; 2],
        rtt_bounds: &DamageRegion,
        out: &mut Vec<PaintedItem>,
    ) -> Result<bool, CompositorError> {
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let atlas_gen = resources
            .text
            .glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        let color_atlas_gen = resources
            .text
            .color_glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        #[cfg(feature = "text-sdf")]
        let sdf_atlas_gen = resources
            .text
            .sdf_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        let glyph_styles = resources.text.glyph_styles.as_ref();
        let debug_mode = self.state.debug_mode;

        for run in band.runs() {
            match run {
                TextRun::Glyphs(glyphs) => match glyphs.lane {
                    GlyphLane::Plain => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_text_buffer.len());
                        for inst in &self.state.text.scaled_text_buffer[start..end] {
                            let mut shifted = *inst;
                            shifted.translate([-origin[0], -origin[1]]);
                            shifted
                                .set_clip_rect(shift_clip_rect_to_rtt(shifted.clip_rect(), origin));
                            let mut item = plain_glyph_painted_item(
                                &shifted, atlas_gen, viewport, debug_mode, None,
                            );
                            item.bounds = item
                                .bounds
                                .intersection(rtt_bounds)
                                .unwrap_or_else(DamageRegion::empty);
                            if !item.bounds.is_empty() {
                                out.push(item);
                            }
                        }
                    }
                    GlyphLane::Color => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_color_text_buffer.len());
                        for inst in &self.state.text.scaled_color_text_buffer[start..end] {
                            let mut shifted = *inst;
                            shifted.translate([-origin[0], -origin[1]]);
                            shifted
                                .set_clip_rect(shift_clip_rect_to_rtt(shifted.clip_rect(), origin));
                            let mut item = color_glyph_painted_item(
                                &shifted,
                                color_atlas_gen,
                                viewport,
                                debug_mode,
                                None,
                            );
                            item.bounds = item
                                .bounds
                                .intersection(rtt_bounds)
                                .unwrap_or_else(DamageRegion::empty);
                            if !item.bounds.is_empty() {
                                out.push(item);
                            }
                        }
                    }
                    GlyphLane::Styled => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_styled_text_buffer.len());
                        for inst in &self.state.text.scaled_styled_text_buffer[start..end] {
                            let mut shifted = *inst;
                            shifted.translate([-origin[0], -origin[1]]);
                            shifted
                                .set_clip_rect(shift_clip_rect_to_rtt(shifted.clip_rect(), origin));
                            let mut item = styled_glyph_painted_item(
                                &shifted,
                                glyph_styles,
                                atlas_gen,
                                viewport,
                                debug_mode,
                                None,
                            );
                            item.bounds = item
                                .bounds
                                .intersection(rtt_bounds)
                                .unwrap_or_else(DamageRegion::empty);
                            if !item.bounds.is_empty() {
                                out.push(item);
                            }
                        }
                    }
                    #[cfg(feature = "text-sdf")]
                    GlyphLane::Scalable => {
                        let start = glyphs.start as usize;
                        let end = (start + glyphs.count as usize)
                            .min(self.state.text.scaled_sdf_text_buffer.len());
                        for inst in &self.state.text.scaled_sdf_text_buffer[start..end] {
                            let mut shifted = *inst;
                            let pos = shifted.position();
                            shifted.set_position([pos[0] - origin[0], pos[1] - origin[1]]);
                            shifted
                                .set_clip_rect(shift_clip_rect_to_rtt(shifted.clip_rect(), origin));
                            let mut item = sdf_glyph_painted_item(
                                &shifted,
                                glyph_styles,
                                sdf_atlas_gen,
                                viewport,
                                debug_mode,
                                None,
                            );
                            item.bounds = item
                                .bounds
                                .intersection(rtt_bounds)
                                .unwrap_or_else(DamageRegion::empty);
                            if !item.bounds.is_empty() {
                                out.push(item);
                            }
                        }
                    }
                },
                TextRun::Vibrant(_) => return Ok(true),
            }
        }
        Ok(false)
    }

    #[cfg(feature = "text")]
    fn hash_glyph_run_into(
        &self,
        run: GlyphRun,
        viewport: (u32, u32),
        hasher: &mut FastHasher,
    ) -> Result<(), CompositorError> {
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let atlas_gen = resources
            .text
            .glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        let color_atlas_gen = resources
            .text
            .color_glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        #[cfg(feature = "text-sdf")]
        let sdf_atlas_gen = resources
            .text
            .sdf_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        let glyph_styles = resources.text.glyph_styles.as_ref();
        let debug_mode = self.state.debug_mode;

        if let Some(plane) = run.plane_3d {
            bytemuck::bytes_of(&plane).hash(hasher);
        }
        match run.lane {
            GlyphLane::Plain => {
                let s = run.start as usize;
                let e = (s + run.count as usize).min(self.state.text.scaled_text_buffer.len());
                for inst in &self.state.text.scaled_text_buffer[s..e] {
                    plain_glyph_painted_item(inst, atlas_gen, viewport, debug_mode, None)
                        .fingerprint
                        .hash(hasher);
                }
            }
            GlyphLane::Color => {
                let s = run.start as usize;
                let e =
                    (s + run.count as usize).min(self.state.text.scaled_color_text_buffer.len());
                for inst in &self.state.text.scaled_color_text_buffer[s..e] {
                    color_glyph_painted_item(inst, color_atlas_gen, viewport, debug_mode, None)
                        .fingerprint
                        .hash(hasher);
                }
            }
            GlyphLane::Styled => {
                let s = run.start as usize;
                let e =
                    (s + run.count as usize).min(self.state.text.scaled_styled_text_buffer.len());
                for inst in &self.state.text.scaled_styled_text_buffer[s..e] {
                    styled_glyph_painted_item(
                        inst,
                        glyph_styles,
                        atlas_gen,
                        viewport,
                        debug_mode,
                        None,
                    )
                    .fingerprint
                    .hash(hasher);
                }
            }
            #[cfg(feature = "text-sdf")]
            GlyphLane::Scalable => {
                let s = run.start as usize;
                let e = (s + run.count as usize).min(self.state.text.scaled_sdf_text_buffer.len());
                for inst in &self.state.text.scaled_sdf_text_buffer[s..e] {
                    sdf_glyph_painted_item(
                        inst,
                        glyph_styles,
                        sdf_atlas_gen,
                        viewport,
                        debug_mode,
                        None,
                    )
                    .fingerprint
                    .hash(hasher);
                }
            }
        }
        Ok(())
    }
}

#[inline]
fn shift_clip_rect_to_rtt(clip_rect: [f32; 4], origin: [f32; 2]) -> [f32; 4] {
    if clip_rect != crate::backend::buffers::NO_CLIP && clip_rect[2] < f32::MAX * 0.25 {
        [
            clip_rect[0] - origin[0],
            clip_rect[1] - origin[1],
            clip_rect[2],
            clip_rect[3],
        ]
    } else {
        clip_rect
    }
}

#[inline]
fn shift_quad_to_rtt(
    inst: &crate::backend::buffers::QuadInstance,
    origin: [f32; 2],
) -> crate::backend::buffers::QuadInstance {
    if origin == [0.0, 0.0] {
        return *inst;
    }
    let mut shifted = *inst;
    shifted.position[0] -= origin[0];
    shifted.position[1] -= origin[1];
    shifted.vanishing_point[0] -= origin[0];
    shifted.vanishing_point[1] -= origin[1];
    shifted.clip_rect = shift_clip_rect_to_rtt(shifted.clip_rect, origin);
    if shifted.rounded_clip_rect[2] > 0.0 && shifted.rounded_clip_rect[3] > 0.0 {
        shifted.rounded_clip_rect[0] -= origin[0];
        shifted.rounded_clip_rect[1] -= origin[1];
    }
    shifted
}

#[inline]
fn fold_clip_into_item(
    item: PaintedItem,
    clip_fingerprint: u64,
    clip_bounds: &DamageRegion,
) -> PaintedItem {
    let mut h = FastHasher::default();
    item.fingerprint.hash(&mut h);
    clip_fingerprint.hash(&mut h);
    let bounds = item
        .bounds
        .intersection(clip_bounds)
        .unwrap_or_else(DamageRegion::empty);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

fn hash_alpha_mask(mask: &crate::layout::AlphaMaskRegion) -> u64 {
    let mut h = FastHasher::default();
    hash_f32_slice(&mut h, &mask.bounds);
    hash_f32_slice(&mut h, &mask.corner_radii);
    hash_f32_slice(&mut h, &[mask.feather]);
    std::mem::discriminant(&mask.shape).hash(&mut h);
    match &mask.shape {
        crate::api::Shape::RoundedRect => {}
        crate::api::Shape::Ellipse => {}
        crate::api::Shape::Polygon(poly) => {
            poly.len().hash(&mut h);
            for (v, &r) in poly.vertices().iter().zip(poly.radii()) {
                hash_f32_slice(&mut h, &[v.0, v.1, r]);
            }
        }
        crate::api::Shape::Polyline(poly) => {
            poly.len().hash(&mut h);
            hash_f32_slice(&mut h, &[poly.width()]);
            std::mem::discriminant(&poly.join()).hash(&mut h);
            for v in poly.points() {
                hash_f32_slice(&mut h, &[v.0, v.1]);
            }
        }
        crate::api::Shape::Line {
            start,
            end,
            cap,
            thickness,
        } => {
            hash_f32_slice(&mut h, &[start.0, start.1, end.0, end.1, *thickness]);
            (*cap as u8).hash(&mut h);
        }
        crate::api::Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
            cap,
        } => {
            hash_f32_slice(
                &mut h,
                &[*start_angle, *sweep_angle, *inner_radius, *outer_radius],
            );
            (*cap as u8).hash(&mut h);
        }
        crate::api::Shape::Path(path) => {
            match path.mode() {
                crate::api::PathMode::Fill(rule) => {
                    0u8.hash(&mut h);
                    std::mem::discriminant(&rule).hash(&mut h);
                }
                crate::api::PathMode::Stroke(stroke) => {
                    1u8.hash(&mut h);
                    hash_f32_slice(&mut h, &[stroke.width, stroke.miter_limit]);
                    (stroke.cap as u8).hash(&mut h);
                    (stroke.join as u8).hash(&mut h);
                }
            }
            path.segment_count().hash(&mut h);
            for seg in path.segments() {
                hash_f32_slice(
                    &mut h,
                    &[
                        seg.p0[0], seg.p0[1], seg.p1[0], seg.p1[1], seg.p2[0], seg.p2[1],
                    ],
                );
                seg.flags.hash(&mut h);
            }
        }
    }
    h.finish()
}

pub(super) fn isolated_layer_composite_bounds(
    layer: &crate::layout::IsolatedLayer,
    scale: f32,
    max_texture_dim: u32,
    (width, height): (u32, u32),
) -> DamageRegion {
    let [bx, by, bw, bh] = layer.bounds;
    let [origin_x, origin_y, _, _] =
        isolation_extent(layer.bounds, scale, max_texture_dim, (width, height));
    let sx = origin_x.max(0.0);
    let sy = origin_y.max(0.0);
    let ex = ((bx + bw) * scale).min(width as f32);
    let ey = ((by + bh) * scale).min(height as f32);
    if ex - sx < 1.0 || ey - sy < 1.0 {
        DamageRegion::empty()
    } else {
        DamageRegion::from_f32_bounds(sx, sy, ex, ey).clamp(width, height)
    }
}

fn uv_rect_to_physical(uv: [f32; 4], width: u32, height: u32) -> DamageRegion {
    let x0 = uv[0] * width as f32;
    let y0 = uv[1] * height as f32;
    let x1 = (uv[0] + uv[2]) * width as f32;
    let y1 = (uv[1] + uv[3]) * height as f32;
    DamageRegion::from_f32_bounds(x0, y0, x1, y1).clamp(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{CapStyle, Color, Quad, Shape};
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};
    use crate::backend::pipelines::RegionIndexAllocator;
    use crate::compositor::backdrop::BackdropRegion;
    use crate::compositor::config::BackdropConfig;
    use crate::compositor::state::BlurCacheEntry;
    use crate::layout::{AlphaMaskRegion, IsolatedLayer};

    fn empty_phase_cuts() -> PhaseCuts {
        PhaseCuts {
            main: Vec::new(),
            screen: Vec::new(),
            shared: Vec::new(),
            overlay: Vec::new(),
            scroll: HashMap::new(),
        }
    }

    #[test]
    fn fold_clip_into_item_intersects_bounds_and_mixes_fingerprint() {
        let base = PaintedItem {
            fingerprint: 0xDEAD_BEEF,
            bounds: DamageRegion::new(10, 10, 80, 60),
        };
        let clip_a = DamageRegion::new(30, 20, 40, 40);
        let folded_a = fold_clip_into_item(base, 111, &clip_a);
        assert_eq!(folded_a.bounds, DamageRegion::new(30, 20, 40, 40));
        assert_ne!(folded_a.fingerprint, base.fingerprint);

        // Distinct clip fingerprint produces distinct item fingerprint.
        let folded_b = fold_clip_into_item(base, 222, &clip_a);
        assert_ne!(folded_a.fingerprint, folded_b.fingerprint);

        // Disjoint clip yields empty bounds.
        let disjoint = DamageRegion::new(200, 200, 10, 10);
        assert!(fold_clip_into_item(base, 111, &disjoint).bounds.is_empty());
    }

    #[test]
    fn hash_alpha_mask_distinguishes_geometry_feather_and_shape_variants() {
        let base = AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [10.0, 20.0, 100.0, 50.0],
            corner_radii: [8.0; 4],
            feather: 1.0,
        };
        let h_rr = hash_alpha_mask(&base);

        let mut ellipse = base.clone();
        ellipse.shape = Shape::Ellipse;
        let h_ellipse = hash_alpha_mask(&ellipse);

        let mut feather = base.clone();
        feather.feather = 2.0;
        let h_feather = hash_alpha_mask(&feather);

        let mut radii = base.clone();
        radii.corner_radii[0] = 12.0;
        let h_radii = hash_alpha_mask(&radii);

        let poly_a = AlphaMaskRegion {
            shape: Shape::triangle_custom((0.0, 0.0), (1.0, 0.0), (0.5, 1.0)),
            ..base.clone()
        };
        let poly_b = AlphaMaskRegion {
            shape: Shape::triangle_custom((0.0, 0.0), (1.0, 0.0), (0.6, 1.0)),
            ..base.clone()
        };

        let line_a = AlphaMaskRegion {
            shape: Shape::Line {
                start: (0.0, 0.0),
                end: (1.0, 1.0),
                cap: CapStyle::Round,
                thickness: 2.0,
            },
            ..base.clone()
        };
        let line_b = AlphaMaskRegion {
            shape: Shape::Line {
                start: (0.0, 0.0),
                end: (1.0, 1.0),
                cap: CapStyle::Flat,
                thickness: 2.0,
            },
            ..base.clone()
        };

        let arc_a = AlphaMaskRegion {
            shape: Shape::Arc {
                start_angle: 0.0,
                sweep_angle: 1.5,
                inner_radius: 0.2,
                outer_radius: 0.8,
                cap: crate::api::CapStyle::Flat,
            },
            ..base.clone()
        };
        let arc_b = AlphaMaskRegion {
            shape: Shape::Arc {
                start_angle: 0.0,
                sweep_angle: 2.0,
                inner_radius: 0.2,
                outer_radius: 0.8,
                cap: crate::api::CapStyle::Flat,
            },
            ..base
        };

        assert_ne!(h_rr, h_ellipse);
        assert_ne!(h_rr, h_feather);
        assert_ne!(h_rr, h_radii);
        assert_ne!(hash_alpha_mask(&poly_a), hash_alpha_mask(&poly_b));
        assert_ne!(hash_alpha_mask(&line_a), hash_alpha_mask(&line_b));
        assert_ne!(hash_alpha_mask(&arc_a), hash_alpha_mask(&arc_b));
        assert_ne!(h_rr, hash_alpha_mask(&poly_a));
        assert_ne!(hash_alpha_mask(&line_a), hash_alpha_mask(&arc_a));
    }

    #[test]
    fn isolated_layer_composite_bounds_clamps_and_handles_offscreen() {
        let make_layer = |bounds: [f32; 4]| IsolatedLayer {
            sum: 1,
            id: 1,
            bounds,
            weight: 1.0,
            corner_radii: [0.0; 4],
            last: true,
        };

        // On-screen layer at 2x scale.
        let on = isolated_layer_composite_bounds(
            &make_layer([10.0, 20.0, 50.0, 30.0]),
            2.0,
            2048,
            (400, 300),
        );
        assert_eq!(on, DamageRegion::new(20, 40, 100, 60));

        // Partially off-screen layer clamps cleanly to viewport.
        let clipped = isolated_layer_composite_bounds(
            &make_layer([-10.0, 120.0, 50.0, 100.0]),
            2.0,
            2048,
            (400, 300),
        );
        assert_eq!(clipped, DamageRegion::new(0, 240, 80, 60));

        // Completely off-screen layer returns empty.
        let off = isolated_layer_composite_bounds(
            &make_layer([500.0, 500.0, 40.0, 40.0]),
            1.0,
            2048,
            (400, 300),
        );
        assert!(off.is_empty());
    }

    #[test]
    fn uv_rect_to_physical_maps_and_clamps() {
        assert_eq!(
            uv_rect_to_physical([0.5, 0.25, 0.25, 0.5], 400, 200),
            DamageRegion::new(200, 50, 100, 100)
        );
        assert_eq!(
            uv_rect_to_physical([-0.2, 0.9, 1.5, 0.5], 400, 200),
            DamageRegion::new(0, 180, 400, 20)
        );
    }

    fn plain_group(strata: Vec<Stratum>) -> ClippedGroupRange {
        ClippedGroupRange {
            clip_rect: None,
            has_stencil: false,
            has_alpha_mask: false,
            alpha_mask: None,
            filter: None,
            stencil_start: 0,
            stencil_count: 0,
            strata,
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
            z_band: 0,
            #[cfg(feature = "text")]
            min_z: 0.0,
            #[cfg(feature = "text")]
            filter_text: Vec::new(),
            #[cfg(feature = "text")]
            layer_text: Vec::new(),
        }
    }

    #[test]
    fn plan_clipped_damage_none_clear_color_invalidates_and_returns_full_damage() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 150).software(),
        ))
        .expect("headless context");
        let uniforms = SdfFrameUniforms::new([200.0, 150.0], 0.0, None);
        let text_plan = ClippedTextPlan {
            bands: vec![vec![BandText::default()]],
            scroll: Vec::new(),
        };
        let phase_cuts = empty_phase_cuts();
        let empty_direct = HashSet::new();

        let comp = ctx.compositor_mut();
        comp.state.scene_damage.mark_persistent_scene_valid();
        assert!(comp.state.scene_damage.is_persistent_scene_valid());

        let plan = comp
            .plan_clipped_damage(
                None,
                &uniforms,
                None,
                &[],
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &[],
                &[],
                &[],
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("plan with None clear_color");

        assert!(plan.scene_damage.is_full_viewport(200, 150));
        assert!(plan.cached_blur_slots.is_empty());
        assert!(plan.scene_item_cuts.is_empty());
        assert!(!comp.state.scene_damage.is_persistent_scene_valid());
    }

    #[test]
    fn plan_clipped_damage_automatic_diff_and_scene_backdrop_cache_classification() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 200).software(),
        ))
        .expect("headless context");
        let uniforms = SdfFrameUniforms::new([200.0, 200.0], 0.0, None);
        let text_plan = ClippedTextPlan {
            bands: vec![vec![BandText::default()]],
            scroll: Vec::new(),
        };
        let phase_cuts = empty_phase_cuts();
        let empty_direct = HashSet::new();

        // Quads: [0] pre-backdrop quad overlapping backdrop [100..140, 100..140],
        //        [1] post-backdrop foreground quad at [10..30, 10..30].
        let pre_quad_a = Quad::new()
            .at(95.0, 95.0)
            .size(50.0, 50.0)
            .background(Color::RED)
            .to_instance(ctx.compositor_mut());
        let pre_quad_b = Quad::new()
            .at(95.0, 95.0)
            .size(50.0, 50.0)
            .background(Color::GREEN)
            .to_instance(ctx.compositor_mut());
        let post_quad_a = Quad::new()
            .at(10.0, 10.0)
            .size(20.0, 20.0)
            .background(Color::BLUE)
            .to_instance(ctx.compositor_mut());
        let post_quad_b = Quad::new()
            .at(14.0, 10.0)
            .size(20.0, 20.0)
            .background(Color::BLUE)
            .to_instance(ctx.compositor_mut());

        let cfg = BackdropConfig {
            blur_radius: 4.0,
            ..Default::default()
        };
        let region = BackdropRegion::new(100.0, 100.0, 40.0, 40.0, cfg);

        let mut alloc = RegionIndexAllocator::new(4);
        alloc.begin_frame();
        let region_idx = alloc.allocate().expect("region index");

        let group = plain_group(vec![
            Stratum {
                start: 0,
                count: 1,
                backdrop_regions: vec![region],
                region_indices: vec![region_idx],
            },
            Stratum {
                start: 1,
                count: 1,
                backdrop_regions: Vec::new(),
                region_indices: Vec::new(),
            },
        ]);

        let device = ctx.device().clone();
        let comp = ctx.compositor_mut();
        comp.set_max_backdrop_regions(&device, 4)
            .expect("set backdrop region budget");
        let format = comp.state.surface_format.expect("surface format");
        crate::compositor::render::backdrop_subpass::prepare_pool_for_regions(
            comp.resources.as_mut().expect("resources"),
            &device,
            &[region],
            comp.state.backdrop_config.effective_capture_scale(),
            comp.state.physical_size,
            comp.state.max_backdrop_regions,
            format,
        )
        .expect("init lazy region blur pool");
        let placement = slot_placement(
            comp.resources.as_ref().expect("resources"),
            comp.state.scale_factor,
        )
        .expect("slot placement");
        let expanded =
            ExpandedRect::for_backdrop([100.0, 100.0, 40.0, 40.0], &region.config, (200.0, 200.0));
        let placed = placement.place(&expanded, region.config.effective_capture_scale());
        let source_uv = expanded.source_uv_rect((200.0, 200.0));
        let sigma_slot = region.config.blur_radius * placed.texel_scale;

        // Frame 1: cold cache -> full damage, blur miss, records cut = 1 (one pre-backdrop quad).
        comp.frame_number = 1;
        comp.state.scaled_quad_buffer = vec![pre_quad_a, post_quad_a];
        let plan1 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &[],
                &[],
                &[],
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 1");
        assert!(plan1.scene_damage.is_full_viewport(200, 200));
        assert!(plan1.cached_blur_slots.is_empty());
        assert_eq!(plan1.scene_item_cuts.get(&0), Some(&1));

        // Simulate Frame 1 completing: persistent scene valid and slot 0 populated in blur_cache.
        comp.state.scene_damage.mark_persistent_scene_valid();
        comp.state.blur_cache.insert(
            0,
            BlurCacheEntry {
                result_in_a: true,
                algorithm: region.config.algorithm,
                radius: sigma_slot,
                filter_space: region.config.filter_space,
                source_rect: source_uv,
                dest_rect: placed.dest_rect,
                progressive: None,
                texel_scale: placed.texel_scale,
                source_is_scene: true,
                scene_item_cut: 1,
                generation: 1,
            },
        );

        // Frame 2: identical scene -> clean damage and blur cache HIT.
        comp.frame_number = 2;
        let plan2 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &[],
                &[],
                &[],
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 2");
        assert!(plan2.scene_damage.is_empty());
        assert!(plan2.cached_blur_slots.contains(&0));

        // Frame 3: only post-backdrop quad moves -> backdrop slot 0 MUST still HIT because
        // pre-backdrop prefix [0..1] is untouched!
        comp.frame_number = 3;
        comp.state.scaled_quad_buffer = vec![pre_quad_a, post_quad_b];
        let plan3 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &[],
                &[],
                &[],
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 3");
        assert!(
            plan3.cached_blur_slots.contains(&0),
            "mutating a post-backdrop quad must not invalidate pre-backdrop blur slot"
        );
        assert_eq!(plan3.scene_damage.0, DamageRegion::new(8, 8, 28, 24));

        // Frame 4: pre-backdrop quad overlapping source_uv mutates -> blur cache MISS
        // and scene_damage covers the capture halo S_R.
        comp.frame_number = 4;
        comp.state.scaled_quad_buffer = vec![pre_quad_b, post_quad_b];
        let plan4 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &[],
                &[],
                &[],
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 4");
        assert!(
            plan4.cached_blur_slots.is_empty(),
            "mutating pre-backdrop quad overlapping source_uv must miss blur cache"
        );
        let capture_rect = uv_rect_to_physical(source_uv, 200, 200);
        assert!(
            plan4.scene_damage.0.x <= capture_rect.x
                && plan4.scene_damage.0.y <= capture_rect.y
                && plan4.scene_damage.0.x + plan4.scene_damage.0.width
                    >= capture_rect.x + capture_rect.width
                && plan4.scene_damage.0.y + plan4.scene_damage.0.height
                    >= capture_rect.y + capture_rect.height,
            "miss scene_damage {:?} must cover capture halo {:?}",
            plan4.scene_damage.0,
            capture_rect
        );
    }

    #[test]
    fn scroll_rtt_damage_tracks_overscan_in_rtt_space_and_translates_to_window_damage() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 200).software(),
        ))
        .expect("headless context");
        let device = ctx.device().clone();
        let uniforms = SdfFrameUniforms::new([200.0, 200.0], 0.0, None);
        let text_plan = ClippedTextPlan {
            bands: vec![vec![BandText::default()]],
            scroll: Vec::new(),
        };
        let phase_cuts = empty_phase_cuts();
        let empty_direct = HashSet::new();

        // Scroll container visible at y = 0..100, with 200px leading & trailing
        // overscan: RTT spans window y = -200..300 (origin = [0.0, -200.0], size = 200x500).
        let target = std::sync::Arc::new(
            ViewTreeTarget::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb, 200, 500)
                .expect("scroll rtt target"),
        );
        let scroll_keys = vec!["scroller".to_string()];
        let scroll_info = crate::layout::ScrollContainerInfo {
            key: "scroller".to_string(),
            bounds: [0.0, 0.0, 200.0, 100.0],
            clip: [0.0, 0.0, 200.0, 100.0],
            offset: (0.0, -200.0),
            overscan: [0.0, 200.0, 0.0, 200.0],
            z: 0.0,
            clip_rounded_rect: None,
            nested_filters: 0,
            call_order: 0,
        };
        let scroll_targets = vec![(
            "scroller".to_string(),
            std::sync::Arc::clone(&target),
            [0.0, -200.0],
        )];

        let mut scroll_group = plain_group(vec![Stratum {
            start: 0,
            count: 2,
            backdrop_regions: Vec::new(),
            region_indices: Vec::new(),
        }]);
        scroll_group.scroll_container_key = Some(std::sync::Arc::from("scroller"));

        // Quad 0 lives strictly inside the negative top overscan margin (window y = -120..-100,
        // RTT y = 80..100). Quad 1 lives in the visible viewport (window y = 20..40, RTT y = 220..240).
        let overscan_red = Quad::new()
            .at(10.0, -120.0)
            .size(30.0, 20.0)
            .background(Color::RED)
            .to_instance(ctx.compositor_mut());
        let overscan_green = Quad::new()
            .at(10.0, -120.0)
            .size(30.0, 20.0)
            .background(Color::GREEN)
            .to_instance(ctx.compositor_mut());
        let visible_blue = Quad::new()
            .at(10.0, 20.0)
            .size(30.0, 20.0)
            .background(Color::BLUE)
            .to_instance(ctx.compositor_mut());
        let visible_white = Quad::new()
            .at(10.0, 20.0)
            .size(30.0, 20.0)
            .background(Color::WHITE)
            .to_instance(ctx.compositor_mut());

        let comp = ctx.compositor_mut();

        // Frame 1: cold render populates `entry.rtt_items`.
        comp.frame_number = 1;
        comp.state.scaled_quad_buffer = vec![overscan_red, visible_blue];
        let plan1 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&scroll_group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &scroll_keys,
                std::slice::from_ref(&scroll_info),
                &scroll_targets,
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 1");
        assert!(!plan1.scroll_rtt_damage.contains_key("scroller"));

        // Simulate Phase 0b completing on Frame 1.
        {
            let entry = comp.content_layer_cache.get_or_create("scroller");
            entry.target = Some(std::sync::Arc::clone(&target));
            entry.rendered_bounds_size = (200.0, 100.0);
            entry.mark_rendered(
                scroll_info.offset,
                (0.0, 0.0),
                scroll_info.overscan,
                1,
                true,
            );
        }
        comp.state.scene_damage.mark_persistent_scene_valid();

        // Frame 2: identical items at same placement -> empty RTT damage (Phase 0b skips!)
        // and empty window scene damage!
        comp.frame_number = 2;
        let plan2 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&scroll_group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &scroll_keys,
                std::slice::from_ref(&scroll_info),
                &scroll_targets,
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 2");
        assert_eq!(
            plan2.scroll_rtt_damage.get("scroller"),
            Some(&DamageRegion::empty()),
            "unchanged RTT at same placement must yield empty scroll_rtt_damage so Phase 0b skips"
        );
        assert!(plan2.scene_damage.is_empty());

        // Frame 3: mutate ONLY the negative-coordinate overscan item (window y = -120..-100,
        // RTT y = 80..100). Phase 0b MUST receive RTT-space damage around y = 80..100, while
        // window-space `scene_damage` stays empty because that margin is currently offscreen!
        comp.frame_number = 3;
        comp.state.scaled_quad_buffer = vec![overscan_green, visible_blue];
        let plan3 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&scroll_group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &scroll_keys,
                std::slice::from_ref(&scroll_info),
                &scroll_targets,
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 3");
        let rtt_dmg3 = plan3
            .scroll_rtt_damage
            .get("scroller")
            .copied()
            .expect("in-place RTT damage");
        assert!(
            rtt_dmg3.y <= 80 && rtt_dmg3.y + rtt_dmg3.height >= 100 && rtt_dmg3.height < 40,
            "expected tight RTT-space damage around y=80..100, got {rtt_dmg3:?}"
        );
        assert!(
            plan3.scene_damage.is_empty(),
            "offscreen overscan mutation must not dirty visible window scene_damage, got {:?}",
            plan3.scene_damage
        );

        // Frame 4: mutate the visible item (window y = 20..40, RTT y = 220..240).
        // Phase 0b receives RTT-space damage around y = 220..240, and Phase 0c receives
        // translated window-space damage around y = 20..40!
        comp.frame_number = 4;
        comp.state.scaled_quad_buffer = vec![overscan_green, visible_white];
        let plan4 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&scroll_group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &HashMap::new(),
                &scroll_keys,
                std::slice::from_ref(&scroll_info),
                &scroll_targets,
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 4");
        let rtt_dmg4 = plan4
            .scroll_rtt_damage
            .get("scroller")
            .copied()
            .expect("in-place RTT damage");
        assert!(
            rtt_dmg4.y <= 220 && rtt_dmg4.y + rtt_dmg4.height >= 240 && rtt_dmg4.height < 40,
            "expected tight RTT-space damage around y=220..240, got {rtt_dmg4:?}"
        );
        assert!(
            plan4.scene_damage.0.y <= 20
                && plan4.scene_damage.0.y + plan4.scene_damage.0.height >= 40
                && plan4.scene_damage.0.height < 40,
            "expected translated window-space damage around y=20..40, got {:?}",
            plan4.scene_damage.0
        );
    }

    #[test]
    fn scroll_rtt_damage_tracks_scroll_text_decoration_quads() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 200).software(),
        ))
        .expect("headless context");
        let device = ctx.device().clone();
        let uniforms = SdfFrameUniforms::new([200.0, 200.0], 0.0, None);
        let text_plan = ClippedTextPlan {
            bands: vec![vec![BandText::default()]],
            scroll: Vec::new(),
        };
        let phase_cuts = empty_phase_cuts();
        let empty_direct = HashSet::new();

        let target = std::sync::Arc::new(
            ViewTreeTarget::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb, 200, 100)
                .expect("scroll rtt target"),
        );
        let scroll_keys = vec!["scroller".to_string()];
        let scroll_info = crate::layout::ScrollContainerInfo {
            key: "scroller".to_string(),
            bounds: [0.0, 50.0, 200.0, 100.0],
            clip: [0.0, 50.0, 200.0, 100.0],
            offset: (0.0, 0.0),
            overscan: [0.0; 4],
            z: 0.0,
            clip_rounded_rect: None,
            nested_filters: 0,
            call_order: 0,
        };
        let scroll_targets = vec![(
            "scroller".to_string(),
            std::sync::Arc::clone(&target),
            [0.0, 50.0],
        )];
        let mut scroll_group = plain_group(vec![Stratum {
            start: 0,
            count: 1,
            backdrop_regions: Vec::new(),
            region_indices: Vec::new(),
        }]);
        scroll_group.scroll_container_key = Some(std::sync::Arc::from("scroller"));

        let bg_quad = Quad::new()
            .at(0.0, 50.0)
            .size(200.0, 100.0)
            .background(Color::BLACK)
            .to_instance(ctx.compositor_mut());
        let underline_cyan = Quad::new()
            .at(20.0, 80.0)
            .size(80.0, 2.0)
            .background(Color::BLUE)
            .to_instance(ctx.compositor_mut());
        let underline_yellow = Quad::new()
            .at(20.0, 80.0)
            .size(80.0, 2.0)
            .background(Color::GREEN)
            .to_instance(ctx.compositor_mut());

        let mut scroll_decos = HashMap::new();
        scroll_decos.insert(
            "scroller".to_string(),
            vec![DecoQuadRange {
                under_start: 0,
                under_count: 0,
                over_start: 1,
                over_count: 1,
            }],
        );

        let comp = ctx.compositor_mut();
        comp.frame_number = 1;
        comp.state.scaled_quad_buffer = vec![bg_quad, underline_cyan];
        let _ = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&scroll_group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &scroll_decos,
                &scroll_keys,
                std::slice::from_ref(&scroll_info),
                &scroll_targets,
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 1");
        {
            let entry = comp.content_layer_cache.get_or_create("scroller");
            entry.target = Some(std::sync::Arc::clone(&target));
            entry.rendered_bounds_size = (200.0, 100.0);
            entry.mark_rendered(
                scroll_info.offset,
                (0.0, 50.0),
                scroll_info.overscan,
                1,
                true,
            );
        }
        comp.state.scene_damage.mark_persistent_scene_valid();

        // Frame 2: only the scroll container's text decoration quad changes color.
        comp.frame_number = 2;
        comp.state.scaled_quad_buffer = vec![bg_quad, underline_yellow];
        let plan2 = comp
            .plan_clipped_damage(
                Some(wgpu::Color::BLACK),
                &uniforms,
                None,
                std::slice::from_ref(&scroll_group),
                &text_plan,
                &phase_cuts,
                false,
                &[],
                &scroll_decos,
                &scroll_keys,
                std::slice::from_ref(&scroll_info),
                &scroll_targets,
                &empty_direct,
                &[],
                0,
                false,
                0,
            )
            .expect("frame 2");
        let rtt_dmg = plan2
            .scroll_rtt_damage
            .get("scroller")
            .copied()
            .expect("changing a scroll decoration quad must produce RTT damage");
        assert!(
            rtt_dmg.x <= 20
                && rtt_dmg.x + rtt_dmg.width >= 100
                && rtt_dmg.y <= 30
                && rtt_dmg.y + rtt_dmg.height >= 32,
            "expected RTT damage covering underline at (20..100, 30..32), got {rtt_dmg:?}"
        );
        assert!(
            !plan2.scene_damage.is_empty(),
            "visible scroll decoration change must also dirty scene_damage"
        );
    }

    #[test]
    fn isolated_layer_composite_bounds_keeps_fractional_last_column_and_row() {
        // Fractional origin + width crossing an extra pixel boundary:
        // x: 10.6..21.2 -> pixels 10..22 (width 12, not floor(10.6)+ceil(10.6) = 10..21).
        let layer = crate::layout::IsolatedLayer {
            sum: 1,
            id: 1,
            bounds: [10.6, 20.6, 10.6, 10.6],
            corner_radii: [0.0; 4],
            weight: 1.0,
            last: true,
        };
        let bounds = isolated_layer_composite_bounds(&layer, 1.0, 4096, (200, 200));
        assert_eq!(bounds, DamageRegion::new(10, 20, 12, 12));
    }
}
