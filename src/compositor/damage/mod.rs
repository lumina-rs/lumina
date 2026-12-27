//! Automatic scene damage tracking and paint-order item diffing.
//!
//! Tracks everything painted directly into the persistent scene target as an
//! ordered sequence of [`PaintedItem`]s (`fingerprint` + physical `bounds`).
//! Diffing consecutive frames via a prefix/suffix scan and bounded-lookahead
//! monotonic subsequence match guarantees that every pixel outside the union of
//! unmatched bounds receives the exact same sequence of primitives in the exact
//! same paint order as the previous frame.

mod items;

#[cfg(feature = "text-sdf")]
pub(crate) use items::sdf_glyph_painted_item;
pub(crate) use items::{
    ItemHashContext, backdrop_composite_hash, composite_painted_item, hash_f32_slice,
    logical_quad_painted_item, quad_painted_item,
};
#[cfg(feature = "text")]
pub(crate) use items::{
    apply_plane_3d_to_glyph_item, color_glyph_painted_item, physical_glyph_bounds,
    plain_glyph_painted_item, styled_glyph_painted_item, vibrant_glyph_painted_item,
};

use crate::backend::BlendSpace;
use crate::engine::{DamageRegion, DamageStats, DamageTracker, PhysicalDamage};

/// Bounded lookahead window when matching inserted/deleted paint-order items.
const DIFF_LOOKAHEAD: usize = 64;

/// Compact representation of a single primitive or composited offscreen layer
/// painted into a persistent render target, in paint order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PaintedItem {
    /// Content hash of all visual inputs that affect the pixels inside `bounds`.
    pub fingerprint: u64,
    /// Conservative physical-pixel bounding box of all pixels touched by the item.
    pub bounds: DamageRegion,
}

/// Frame-wide rendering settings whose change invalidates the entire scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SceneFrameGlobals {
    pub physical_size: (u32, u32),
    pub scale_bits: u32,
    pub clear_color_bits: [u64; 4],
    pub blend_space: BlendSpace,
    pub text_blend_space: BlendSpace,
    pub debug_mode: u32,
    pub preferences: crate::api::SystemPreferences,
    pub feedback_enabled: bool,
    pub clipped_path: bool,
}

impl SceneFrameGlobals {
    /// Packs a `wgpu::Color` into bit-exact `u64` lanes for equality comparison.
    #[inline]
    pub fn encode_color(color: wgpu::Color) -> [u64; 4] {
        [
            color.r.to_bits(),
            color.g.to_bits(),
            color.b.to_bits(),
            color.a.to_bits(),
        ]
    }
}

/// Persistent cross-frame damage state owned by [`CompositorState`](super::state::CompositorState).
pub(crate) struct SceneDamageState {
    tracker: DamageTracker,
    prev_globals: Option<SceneFrameGlobals>,
    prev_bg_globals: Option<SceneFrameGlobals>,
    persistent_scene_valid: bool,
    persistent_backdrop_scene_valid: bool,
    prev_items: Vec<PaintedItem>,
    curr_items: Vec<PaintedItem>,
    prev_bg_items: Vec<PaintedItem>,
    curr_bg_items: Vec<PaintedItem>,
    curr_transient_damage: Vec<(usize, DamageRegion)>,
    matched_prev: Vec<bool>,
    last_stats: DamageStats,
}

impl SceneDamageState {
    /// Creates a new scene damage tracker sized to `(width, height)` physical pixels.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            tracker: DamageTracker::new(width, height),
            prev_globals: None,
            prev_bg_globals: None,
            persistent_scene_valid: false,
            persistent_backdrop_scene_valid: false,
            prev_items: Vec::with_capacity(256),
            curr_items: Vec::with_capacity(256),
            prev_bg_items: Vec::with_capacity(64),
            curr_bg_items: Vec::with_capacity(64),
            curr_transient_damage: Vec::new(),
            matched_prev: Vec::new(),
            last_stats: DamageStats::default(),
        }
    }

    /// Resizes the tracker to `(width, height)` physical pixels and invalidates
    /// persistent render targets.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.tracker.resize(width, height);
        self.invalidate_persistent_targets();
    }

    /// Forces a full-viewport redraw on the next frame while keeping persistent
    /// target allocations intact.
    pub fn request_full_redraw(&mut self) {
        self.tracker.request_full_redraw();
        self.prev_items.clear();
        self.prev_bg_items.clear();
        self.prev_bg_globals = None;
    }

    /// Marks persistent offscreen targets as uninitialized (e.g. after recreation).
    pub fn invalidate_persistent_targets(&mut self) {
        self.persistent_scene_valid = false;
        self.persistent_backdrop_scene_valid = false;
        self.request_full_redraw();
    }

    /// Marks the persistent main scene target as holding a complete composed frame.
    #[inline]
    pub fn mark_persistent_scene_valid(&mut self) {
        self.persistent_scene_valid = true;
    }

    /// Whether the persistent main scene target holds a valid prior frame.
    #[inline]
    pub fn is_persistent_scene_valid(&self) -> bool {
        self.persistent_scene_valid
    }

    /// Marks `RenderTarget::Scene` (background-only target on the flat backdrop
    /// path) as holding a complete background frame.
    #[inline]
    pub fn mark_persistent_backdrop_scene_valid(&mut self) {
        self.persistent_backdrop_scene_valid = true;
    }

    /// Whether `RenderTarget::Scene` holds a valid prior background frame.
    #[inline]
    pub fn is_persistent_backdrop_scene_valid(&self) -> bool {
        self.persistent_backdrop_scene_valid
    }

    /// Begins recording a new automatic-damage frame.
    pub fn begin_frame(&mut self, globals: SceneFrameGlobals) {
        self.curr_items.clear();
        self.curr_bg_items.clear();
        self.curr_transient_damage.clear();

        let (w, h) = globals.physical_size;
        if self.tracker.viewport_size() != (w, h) {
            self.tracker.resize(w, h);
        }

        if !self.persistent_scene_valid
            || globals.feedback_enabled
            || self.prev_globals != Some(globals)
        {
            self.tracker.request_full_redraw();
        }
        self.prev_globals = Some(globals);
    }

    /// Appends a painted item to the current frame's main-scene paint list.
    #[inline]
    pub fn push_item(&mut self, item: PaintedItem) {
        if !item.bounds.is_empty() {
            self.curr_items.push(item);
        }
    }

    /// Appends a painted item to the current frame's background-only (`Scene`) list.
    #[inline]
    pub fn push_bg_item(&mut self, item: PaintedItem) {
        if !item.bounds.is_empty() {
            self.curr_bg_items.push(item);
        }
    }

    /// Current item count in `curr_items`, used to record backdrop-region cut points
    /// so prefix damage strictly preceding a backdrop blur can be queried.
    #[inline]
    pub fn current_item_index(&self) -> usize {
        self.curr_items.len()
    }

    /// Records sub-region damage produced at the current paint-order position
    /// (for example, an in-place widget update inside a cached scroll container
    /// whose outer composite fingerprint remains stable across quiescent frames).
    #[inline]
    pub fn push_transient_damage(&mut self, region: DamageRegion) {
        if !region.is_empty() {
            self.curr_transient_damage
                .push((self.curr_items.len(), region));
        }
    }

    /// Diffs `curr_items` against `prev_items`, swaps the buffers, and returns
    /// the resulting physical scene damage before any backdrop-capture expansion.
    pub fn finish_items(&mut self) -> PhysicalDamage {
        diff_painted_items(
            &self.prev_items,
            &self.curr_items,
            &mut self.tracker,
            &mut self.matched_prev,
        );
        for &(_, region) in &self.curr_transient_damage {
            self.tracker.mark_damaged(region);
        }
        self.curr_transient_damage.clear();
        std::mem::swap(&mut self.prev_items, &mut self.curr_items);
        self.curr_items.clear();
        PhysicalDamage(self.tracker.frame_damage())
    }

    /// Diffs `curr_bg_items` against `prev_bg_items` for `RenderTarget::Scene`,
    /// returning the physical background damage on that target.
    pub fn finish_bg_items(&mut self, viewport: (u32, u32)) -> PhysicalDamage {
        let globals_changed = self.prev_bg_globals != self.prev_globals;
        self.prev_bg_globals = self.prev_globals;
        if !self.persistent_backdrop_scene_valid
            || self.tracker.needs_full_redraw()
            || globals_changed
        {
            std::mem::swap(&mut self.prev_bg_items, &mut self.curr_bg_items);
            self.curr_bg_items.clear();
            return PhysicalDamage::full(viewport.0, viewport.1);
        }
        let mut bg_tracker = DamageTracker::new(viewport.0, viewport.1);
        bg_tracker.clear();
        diff_painted_items(
            &self.prev_bg_items,
            &self.curr_bg_items,
            &mut bg_tracker,
            &mut self.matched_prev,
        );
        std::mem::swap(&mut self.prev_bg_items, &mut self.curr_bg_items);
        self.curr_bg_items.clear();
        PhysicalDamage(bg_tracker.frame_damage())
    }

    /// Computes physical damage between `prev_items[..prev_cut]` and
    /// `curr_items[..curr_cut]` — the exact pre-backdrop paint lists from the
    /// cached frame and the current frame.
    pub fn pre_backdrop_damage(
        &mut self,
        prev_cut: usize,
        curr_cut: usize,
        viewport: (u32, u32),
    ) -> DamageRegion {
        if self.tracker.needs_full_redraw() {
            return DamageRegion::full(viewport.0, viewport.1);
        }
        let prev_slice = &self.prev_items[..prev_cut.min(self.prev_items.len())];
        let curr_slice = &self.curr_items[..curr_cut.min(self.curr_items.len())];
        let mut sub_tracker = DamageTracker::new(viewport.0, viewport.1);
        sub_tracker.clear();
        diff_painted_items(
            prev_slice,
            curr_slice,
            &mut sub_tracker,
            &mut self.matched_prev,
        );
        for &(idx, region) in &self.curr_transient_damage {
            if idx <= curr_cut {
                sub_tracker.mark_damaged(region);
            }
        }
        sub_tracker.frame_damage()
    }

    /// Adds an extra physical region (such as a missed backdrop blur's expanded
    /// capture rect `S_R`) into the current frame's tracker, honoring `merge_threshold`.
    pub fn expand_frame_damage(&mut self, region: DamageRegion) -> PhysicalDamage {
        self.tracker.mark_damaged(region);
        PhysicalDamage(self.tracker.frame_damage())
    }

    /// Records the frame's finalized [`DamageStats`] and clears the tracker for
    /// the next frame.
    pub fn record_stats_and_clear(
        &mut self,
        final_damage: PhysicalDamage,
        viewport: (u32, u32),
        blur_hits: u32,
        blur_misses: u32,
    ) {
        let viewport_area = u64::from(viewport.0) * u64::from(viewport.1);
        let full_redraw =
            !final_damage.is_empty() && final_damage.is_full_viewport(viewport.0, viewport.1);
        let region_count = if final_damage.is_empty() {
            0
        } else if full_redraw || self.tracker.region_count() == 0 {
            1
        } else {
            self.tracker.region_count() as u32
        };
        let area_fraction = if viewport_area == 0 || final_damage.is_empty() {
            0.0
        } else if full_redraw {
            1.0
        } else {
            (final_damage.0.area() as f32 / viewport_area as f32).clamp(0.0, 1.0)
        };

        self.last_stats = DamageStats {
            region_count,
            area_fraction,
            scissor_region: final_damage.0,
            full_redraw,
            blur_cache_hits: blur_hits,
            blur_cache_misses: blur_misses,
        };
        self.tracker.clear();
    }

    /// Records stats for a frame driven by caller-supplied explicit `damage`,
    /// resetting automatic `prev_items` so a later switch back to automatic
    /// tracking starts from a clean full redraw rather than stale history.
    pub fn record_explicit_frame(
        &mut self,
        final_damage: PhysicalDamage,
        viewport: (u32, u32),
        blur_hits: u32,
        blur_misses: u32,
    ) {
        self.prev_items.clear();
        self.prev_bg_items.clear();
        self.prev_bg_globals = None;
        self.tracker.request_full_redraw();

        let viewport_area = u64::from(viewport.0) * u64::from(viewport.1);
        let full_redraw =
            !final_damage.is_empty() && final_damage.is_full_viewport(viewport.0, viewport.1);
        let region_count = u32::from(!final_damage.is_empty());
        let area_fraction = if viewport_area == 0 || final_damage.is_empty() {
            0.0
        } else if full_redraw {
            1.0
        } else {
            (final_damage.0.area() as f32 / viewport_area as f32).clamp(0.0, 1.0)
        };
        self.last_stats = DamageStats {
            region_count,
            area_fraction,
            scissor_region: final_damage.0,
            full_redraw,
            blur_cache_hits: blur_hits,
            blur_cache_misses: blur_misses,
        };
    }

    /// Returns the most recent frame's damage statistics.
    #[inline]
    pub fn stats(&self) -> DamageStats {
        self.last_stats
    }
}

/// Diffs two paint-ordered [`PaintedItem`] slices into `tracker` using prefix/suffix
/// trimming followed by a bounded-lookahead monotonic subsequence scan.
pub(crate) fn diff_painted_items(
    prev: &[PaintedItem],
    curr: &[PaintedItem],
    tracker: &mut DamageTracker,
    matched_prev: &mut Vec<bool>,
) {
    if tracker.needs_full_redraw() {
        return;
    }

    let mut prefix = 0;
    let min_len = prev.len().min(curr.len());
    while prefix < min_len && prev[prefix] == curr[prefix] {
        prefix += 1;
    }
    if prefix == prev.len() && prefix == curr.len() {
        return;
    }

    let mut prev_end = prev.len();
    let mut curr_end = curr.len();
    while prev_end > prefix && curr_end > prefix && prev[prev_end - 1] == curr[curr_end - 1] {
        prev_end -= 1;
        curr_end -= 1;
    }

    let prev_mid = &prev[prefix..prev_end];
    let curr_mid = &curr[prefix..curr_end];

    matched_prev.clear();
    matched_prev.resize(prev_mid.len(), false);

    let mut prev_cursor = 0;
    for c_item in curr_mid {
        let search_end = (prev_cursor + DIFF_LOOKAHEAD).min(prev_mid.len());
        let mut found = None;
        for (offset, p_item) in prev_mid[prev_cursor..search_end].iter().enumerate() {
            let idx = prev_cursor + offset;
            if !matched_prev[idx] && p_item == c_item {
                found = Some(idx);
                break;
            }
        }

        if let Some(match_idx) = found {
            for k in prev_cursor..match_idx {
                if !matched_prev[k] {
                    matched_prev[k] = true;
                    tracker.mark_damaged(prev_mid[k].bounds);
                    if tracker.needs_full_redraw() {
                        return;
                    }
                }
            }
            matched_prev[match_idx] = true;
            prev_cursor = match_idx + 1;
        } else {
            tracker.mark_damaged(c_item.bounds);
            if tracker.needs_full_redraw() {
                return;
            }
        }
    }

    for k in prev_cursor..prev_mid.len() {
        if !matched_prev[k] {
            tracker.mark_damaged(prev_mid[k].bounds);
            if tracker.needs_full_redraw() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(fp: u64, x: u32, y: u32, w: u32, h: u32) -> PaintedItem {
        PaintedItem {
            fingerprint: fp,
            bounds: DamageRegion::new(x, y, w, h),
        }
    }

    #[test]
    fn diff_identical_items_reports_clean_frame() {
        let items = vec![
            item(1, 0, 0, 800, 600),
            item(2, 20, 20, 100, 40),
            item(3, 20, 80, 100, 40),
        ];
        let mut tracker = DamageTracker::new(800, 600);
        tracker.clear();
        let mut scratch = Vec::new();
        diff_painted_items(&items, &items, &mut tracker, &mut scratch);
        assert!(tracker.is_clean());
        assert!(tracker.frame_damage().is_empty());
    }

    #[test]
    fn diff_single_mutated_widget_marks_old_and_new_bounds_only() {
        let prev = vec![
            item(1, 0, 0, 800, 600),
            item(2, 50, 50, 40, 30),
            item(3, 400, 400, 80, 30),
        ];
        let curr = vec![
            item(1, 0, 0, 800, 600),
            item(99, 60, 50, 40, 30),
            item(3, 400, 400, 80, 30),
        ];
        let mut tracker = DamageTracker::new(800, 600);
        tracker.clear();
        let mut scratch = Vec::new();
        diff_painted_items(&prev, &curr, &mut tracker, &mut scratch);
        assert!(!tracker.needs_full_redraw());
        assert_eq!(tracker.frame_damage(), DamageRegion::new(50, 50, 50, 30));
    }

    #[test]
    fn diff_inserted_and_deleted_middle_items_resyncs_tail_without_full_redraw() {
        let prev = vec![
            item(1, 0, 0, 800, 600),
            item(2, 10, 10, 20, 20),
            item(3, 10, 40, 20, 20),
            item(4, 10, 70, 20, 20),
        ];
        let curr = vec![
            item(1, 0, 0, 800, 600),
            item(2, 10, 10, 20, 20),
            item(99, 300, 300, 25, 25),
            item(3, 10, 40, 20, 20),
            item(4, 10, 70, 20, 20),
        ];
        let mut tracker = DamageTracker::new(800, 600);
        tracker.clear();
        let mut scratch = Vec::new();
        diff_painted_items(&prev, &curr, &mut tracker, &mut scratch);
        assert_eq!(tracker.frame_damage(), DamageRegion::new(300, 300, 25, 25));

        tracker.clear();
        diff_painted_items(&curr, &prev, &mut tracker, &mut scratch);
        assert_eq!(tracker.frame_damage(), DamageRegion::new(300, 300, 25, 25));
    }

    #[test]
    fn diff_paint_order_swap_damages_reordered_region() {
        let a = item(10, 100, 100, 50, 50);
        let b = item(20, 120, 120, 50, 50);
        let prev = vec![a, b];
        let curr = vec![b, a];
        let mut tracker = DamageTracker::new(800, 600);
        tracker.clear();
        let mut scratch = Vec::new();
        diff_painted_items(&prev, &curr, &mut tracker, &mut scratch);
        assert!(
            tracker
                .frame_damage()
                .overlaps(&a.bounds.intersection(&b.bounds).unwrap())
        );
    }

    #[test]
    fn finish_bg_items_invalidates_on_globals_change_and_cross_path_switch() {
        let make_globals = |clear: wgpu::Color| SceneFrameGlobals {
            physical_size: (400, 300),
            scale_bits: 1.0f32.to_bits(),
            clear_color_bits: SceneFrameGlobals::encode_color(clear),
            blend_space: BlendSpace::Linear,
            text_blend_space: BlendSpace::Linear,
            debug_mode: 0,
            preferences: crate::api::SystemPreferences::default(),
            feedback_enabled: false,
            clipped_path: false,
        };
        let bg = item(1, 0, 0, 80, 80);
        let mut state = SceneDamageState::new(400, 300);

        // Frame 1: backdrop frame with BLACK clear populates persistent targets.
        state.begin_frame(make_globals(wgpu::Color::BLACK));
        state.push_bg_item(bg);
        state.push_item(bg);
        assert!(state.finish_bg_items((400, 300)).is_full_viewport(400, 300));
        let dmg1 = state.finish_items();
        state.record_stats_and_clear(dmg1, (400, 300), 0, 1);
        state.mark_persistent_scene_valid();
        state.mark_persistent_backdrop_scene_valid();

        // Frame 2: identical backdrop frame -> clean background damage.
        state.begin_frame(make_globals(wgpu::Color::BLACK));
        state.push_bg_item(bg);
        state.push_item(bg);
        assert!(state.finish_bg_items((400, 300)).is_empty());
        let dmg2 = state.finish_items();
        state.record_stats_and_clear(dmg2, (400, 300), 1, 0);

        // Frame 3: clear_color changes directly on backdrop frame -> full bg redraw.
        state.begin_frame(make_globals(wgpu::Color::RED));
        state.push_bg_item(bg);
        state.push_item(bg);
        assert!(
            state.finish_bg_items((400, 300)).is_full_viewport(400, 300),
            "changing clear_color must invalidate RenderTarget::Scene even when bg quads match"
        );
        let dmg3 = state.finish_items();
        state.record_stats_and_clear(dmg3, (400, 300), 0, 1);

        // Frame 4: non-backdrop simple frame switches clear_color to BLUE (never touches Scene).
        state.begin_frame(make_globals(wgpu::Color::BLUE));
        state.push_item(bg);
        let dmg4 = state.finish_items();
        state.record_stats_and_clear(dmg4, (400, 300), 0, 0);

        // Frame 5: returning to backdrop with BLUE must still invalidate Scene (which holds RED).
        state.begin_frame(make_globals(wgpu::Color::BLUE));
        state.push_bg_item(bg);
        state.push_item(bg);
        assert!(
            state.finish_bg_items((400, 300)).is_full_viewport(400, 300),
            "RenderTarget::Scene still holds RED from Frame 3 and must redraw for BLUE"
        );
        let dmg5 = state.finish_items();
        state.record_stats_and_clear(dmg5, (400, 300), 0, 1);
    }

    #[test]
    fn pre_backdrop_damage_diffs_prefix_only_and_gates_transient_damage_by_cut() {
        let globals = SceneFrameGlobals {
            physical_size: (400, 300),
            scale_bits: 1.0f32.to_bits(),
            clear_color_bits: SceneFrameGlobals::encode_color(wgpu::Color::BLACK),
            blend_space: BlendSpace::Linear,
            text_blend_space: BlendSpace::Linear,
            debug_mode: 0,
            preferences: crate::api::SystemPreferences::default(),
            feedback_enabled: false,
            clipped_path: true,
        };
        let bg = item(1, 0, 0, 100, 100);
        let mid = item(2, 120, 20, 40, 40);
        let fg = item(3, 250, 150, 30, 30);

        let mut state = SceneDamageState::new(400, 300);

        // Frame 1: seed persistent scene with [bg, mid, fg].
        state.begin_frame(globals);
        state.push_item(bg);
        let cut1 = state.current_item_index();
        assert_eq!(cut1, 1);
        state.push_item(mid);
        state.push_item(fg);
        let dmg1 = state.finish_items();
        state.record_stats_and_clear(dmg1, (400, 300), 0, 1);
        state.mark_persistent_scene_valid();

        // Frame 2: only `fg` (after cut = 2) changes -> pre_backdrop_damage(2, 2) must be empty.
        state.begin_frame(globals);
        state.push_item(bg);
        state.push_item(mid);
        let cut2 = state.current_item_index();
        assert_eq!(cut2, 2);
        let pre_clean = state.pre_backdrop_damage(2, cut2, (400, 300));
        assert!(pre_clean.is_empty());
        state.push_item(item(99, 260, 150, 30, 30));
        // Transient damage recorded AFTER cut2 must not pollute pre_backdrop_damage(2, cut2).
        state.push_transient_damage(DamageRegion::new(300, 200, 20, 20));
        assert!(state.pre_backdrop_damage(2, cut2, (400, 300)).is_empty());
        let dmg2 = state.finish_items();
        state.record_stats_and_clear(dmg2, (400, 300), 1, 0);

        // Frame 3: transient damage BEFORE cut2 IS included in pre_backdrop_damage.
        state.begin_frame(globals);
        state.push_item(bg);
        let transient = DamageRegion::new(15, 15, 25, 25);
        state.push_transient_damage(transient);
        state.push_item(mid);
        let cut3 = state.current_item_index();
        assert_eq!(state.pre_backdrop_damage(2, cut3, (400, 300)), transient);
        state.push_item(item(99, 260, 150, 30, 30));
        let dmg3 = state.finish_items();
        assert_eq!(dmg3.0, transient);
        state.record_stats_and_clear(dmg3, (400, 300), 0, 1);

        // Frame 4: mutating an item inside prefix damages only that item's old & new bounds.
        state.begin_frame(globals);
        state.push_item(bg);
        state.push_item(item(200, 130, 20, 40, 40));
        let pre_mut = state.pre_backdrop_damage(2, 2, (400, 300));
        assert_eq!(pre_mut, DamageRegion::new(120, 20, 50, 40));
    }

    #[test]
    fn record_stats_and_explicit_frame_reset_history_and_report_metrics() {
        let globals = SceneFrameGlobals {
            physical_size: (200, 100),
            scale_bits: 1.0f32.to_bits(),
            clear_color_bits: SceneFrameGlobals::encode_color(wgpu::Color::BLACK),
            blend_space: BlendSpace::Srgb,
            text_blend_space: BlendSpace::Srgb,
            debug_mode: 0,
            preferences: crate::api::SystemPreferences::default(),
            feedback_enabled: false,
            clipped_path: false,
        };
        let mut state = SceneDamageState::new(200, 100);

        // Frame 1: full redraw when persistent scene is invalid.
        state.begin_frame(globals);
        state.push_item(item(1, 10, 10, 20, 20));
        let full = state.finish_items();
        state.record_stats_and_clear(full, (200, 100), 0, 2);
        state.mark_persistent_scene_valid();
        let s1 = state.stats();
        assert!(s1.full_redraw);
        assert_eq!(s1.region_count, 1);
        assert!((s1.area_fraction - 1.0).abs() < 1e-6);
        assert_eq!(s1.blur_cache_misses, 2);

        // Frame 2: clean frame reports zero regions and 0.0 area_fraction.
        state.begin_frame(globals);
        state.push_item(item(1, 10, 10, 20, 20));
        let clean = state.finish_items();
        assert!(clean.is_empty());
        state.record_stats_and_clear(clean, (200, 100), 3, 0);
        let s2 = state.stats();
        assert!(!s2.full_redraw);
        assert_eq!(s2.region_count, 0);
        assert_eq!(s2.area_fraction, 0.0);
        assert_eq!(s2.blur_cache_hits, 3);

        // Frame 3: partial damage + expand_frame_damage.
        state.begin_frame(globals);
        state.push_item(item(2, 10, 10, 20, 20));
        let partial = state.finish_items();
        assert_eq!(partial.0, DamageRegion::new(10, 10, 20, 20));
        let expanded = state.expand_frame_damage(DamageRegion::new(30, 10, 20, 20));
        assert_eq!(expanded.0, DamageRegion::new(10, 10, 40, 20));
        state.record_stats_and_clear(expanded, (200, 100), 1, 1);
        let s3 = state.stats();
        assert!(!s3.full_redraw);
        // 40 * 20 / (200 * 100) = 800 / 20000 = 0.04
        assert!((s3.area_fraction - 0.04).abs() < 1e-5);

        // Explicit frame resets prev_items so next automatic frame starts with a full redraw.
        let exp = PhysicalDamage(DamageRegion::new(0, 0, 50, 20));
        state.record_explicit_frame(exp, (200, 100), 2, 1);
        let se = state.stats();
        assert!(!se.full_redraw);
        assert_eq!(se.region_count, 1);
        assert!((se.area_fraction - 0.05).abs() < 1e-5);
        assert_eq!(se.blur_cache_hits, 2);
        assert_eq!(se.blur_cache_misses, 1);

        state.begin_frame(globals);
        state.push_item(item(2, 10, 10, 20, 20));
        let after_explicit = state.finish_items();
        assert!(after_explicit.is_full_viewport(200, 100));
    }

    #[test]
    fn begin_frame_forces_full_redraw_on_feedback_or_resize_or_path_switch() {
        let make = |size: (u32, u32), feedback: bool, clipped: bool| SceneFrameGlobals {
            physical_size: size,
            scale_bits: 1.0f32.to_bits(),
            clear_color_bits: SceneFrameGlobals::encode_color(wgpu::Color::BLACK),
            blend_space: BlendSpace::Linear,
            text_blend_space: BlendSpace::Linear,
            debug_mode: 0,
            preferences: crate::api::SystemPreferences::default(),
            feedback_enabled: feedback,
            clipped_path: clipped,
        };
        let q = item(7, 10, 10, 20, 20);
        let mut state = SceneDamageState::new(200, 200);

        // Prime persistent scene.
        state.begin_frame(make((200, 200), false, false));
        state.push_item(q);
        let d = state.finish_items();
        state.record_stats_and_clear(d, (200, 200), 0, 0);
        state.mark_persistent_scene_valid();

        // Feedback enabled forces full redraw even with identical item.
        state.begin_frame(make((200, 200), true, false));
        state.push_item(q);
        let d_fb = state.finish_items();
        assert!(d_fb.is_full_viewport(200, 200));
        state.record_stats_and_clear(d_fb, (200, 200), 0, 0);

        // Returning to non-feedback changes globals -> full redraw, then steady.
        state.begin_frame(make((200, 200), false, false));
        state.push_item(q);
        let d_off = state.finish_items();
        assert!(d_off.is_full_viewport(200, 200));
        state.record_stats_and_clear(d_off, (200, 200), 0, 0);

        // Switching clipped_path forces full redraw.
        state.begin_frame(make((200, 200), false, true));
        state.push_item(q);
        let d_clip = state.finish_items();
        assert!(d_clip.is_full_viewport(200, 200));
        state.record_stats_and_clear(d_clip, (200, 200), 0, 0);

        // Resize via begin_frame forces full redraw at new dimensions.
        state.begin_frame(make((320, 240), false, true));
        state.push_item(q);
        let d_res = state.finish_items();
        assert!(d_res.is_full_viewport(320, 240));
    }
}
