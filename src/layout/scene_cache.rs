//! Scene fragment caching for fine-grained dirty tracking.
//!
//! Caches the scene output (quads + text) of keyed subtrees so that unchanged
//! subtrees can skip traversal entirely during scene generation. This is the
//! core mechanism of Phase 4 (fine-grained dirty tracking).
//!
//! # How It Works
//!
//! 1. **During rebuild** (`build_layout_tree`): visual hashes are compared to detect
//!    style changes, building a set of dirty keys. Dirty flags propagate up through
//!    keyed ancestors so that parent caches are also invalidated.
//!
//! 2. **Before scene generation**: interaction state (hover, pressed, focused, spring
//!    positions) is compared against cached state to detect interaction-driven changes.
//!    These also propagate up through ancestors.
//!
//! 3. **During scene generation**: each keyed view checks the dirty set. Clean views
//!    emit their cached quads/text and skip subtree recursal. Dirty views regenerate
//!    normally and update their cache entry.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use crate::api::Quad;
use crate::math::Spring1D;

use super::interaction_state::InteractionContext;
use super::types::{
    AlphaMaskRegion, ClipRegion, FilterRegion, PositionedText, ScrollContainerInfo,
};

// =============================================================================
// Cache Data Structures
// =============================================================================

/// A single raw quad entry as produced by scene generation.
///
/// This mirrors the tuple `(z, clip, clip_shapes, alpha_mask, filter, quad,
/// scroll_key)` used in `generate_clipped_scene_recursive`, but as a named struct
/// for clarity.
#[derive(Clone, Debug)]
pub(super) struct CachedRawQuad {
    pub z: f32,
    pub clip: Option<[f32; 4]>,
    pub clip_shapes: Vec<ClipRegion>,
    pub alpha_mask: Option<AlphaMaskRegion>,
    pub filter: Option<FilterRegion>,
    pub quad: Quad,
    pub scroll_key: Option<std::sync::Arc<str>>,
    /// Pre-lowered GPU instance when [`Quad::to_instance_pure`] succeeds,
    /// avoiding repeated `to_instance` work on `SceneCache` replays.
    pub lowered: Option<crate::backend::buffers::QuadInstance>,
}

/// Cached scene output for a single keyed subtree.
///
/// A fragment is a pure function of `(view_tree, traversal_context)`. Replay is
/// safe iff every input that produced the cached quads — the view's position
/// and size, the incoming clip chain, the accumulated scale, and interaction
/// state — matches at replay time. Each of those must be captured here and
/// compared at the cache gate in [`generate_clipped_scene_recursive`].
#[derive(Clone, Debug)]
pub(super) struct CachedSceneFragment {
    /// Raw quads produced by this keyed view and all its descendants.
    pub raw_quads: Vec<CachedRawQuad>,
    /// Positioned text items produced by this subtree.
    pub text: Vec<PositionedText>,
    /// Scroll containers discovered in this subtree.
    pub scroll_containers: Vec<ScrollContainerInfo>,
    /// Absolute position (x, y) of the keyed view when this fragment was cached.
    pub position: (f32, f32),
    /// Allocated size (width, height) of the keyed view when this fragment was
    /// cached. A change here means Taffy reflowed the subtree — baked-in
    /// descendant positions and any `Overflow::Hidden` clip this view
    /// contributed are potentially stale.
    pub size: (f32, f32),
    /// Hash of the incoming traversal context (clip rect, clip shapes, alpha
    /// mask, inherited filter, accumulated scale) at cache time. A mismatch means
    /// an ancestor's clip bounds, filter, or scale changed — baked-in composed
    /// clip rects and filter tags inside this fragment are now inconsistent with
    /// the live chain.
    pub context_hash: u64,
    /// Hash of interaction state when this fragment was cached.
    pub interaction_hash: u64,
    /// The regions the keyed view inherited from its ancestors.
    pub inherited: InheritedRegions,
    /// Freshness stamp assigned by [`SceneCache::insert`] from the cache's
    /// monotonic write counter — the single write point, so a larger stamp
    /// always means later content. Consumers that clone fragments across
    /// frames (shared-element morphs) record the stamp they cloned and
    /// re-clone when the cached stamp is newer. Unlike `dirty_keys` (a
    /// per-frame, producer-side invalidation signal, cleared by design),
    /// this is a cross-frame, consumer-side freshness ledger — order-
    /// independent of where in the frame the consumer samples.
    pub generation: u64,
}

/// The regions a keyed subtree inherits at its root, from views outside it.
///
/// Every primitive in the subtree draws under these, narrowed or replaced by
/// the regions the subtree's own views add. A frozen copy of the subtree (an
/// exit ghost) moving away from where it was laid out tells the two apart:
/// its ancestors still stand where they were, so what they add stays, while
/// what its own views add moves with it.
#[derive(Clone, Debug, Default)]
pub(super) struct InheritedRegions {
    /// The clip rect.
    pub clip: Option<[f32; 4]>,
    /// How many clip shapes, from the bottom of a primitive's stack, are
    /// inherited.
    pub clip_shapes: usize,
    /// The alpha mask.
    pub alpha_mask: Option<AlphaMaskRegion>,
    /// The filter layer.
    pub filter: Option<FilterRegion>,
}

/// Hashes the incoming traversal context that produces a keyed subtree's
/// cached output.
///
/// The cached fragment bakes in composed clip rects, clip shape stacks, alpha
/// masks, and scale-adjusted quad sizes. If any of those inputs differ at
/// replay time vs cache time, the cached quads are stale regardless of whether
/// the keyed view itself is dirty.
// Each argument is one inherited input a cached fragment bakes in; the scale
// and opacity are the node's own, not its context's, so the context itself
// can't stand in for the list.
#[allow(clippy::too_many_arguments)]
pub(super) fn hash_traversal_context(
    current_clip: Option<[f32; 4]>,
    current_viewport_clip: Option<[f32; 4]>,
    current_clip_shapes: &[ClipRegion],
    current_alpha_mask: Option<&AlphaMaskRegion>,
    current_filter: Option<&FilterRegion>,
    parent_z: f32,
    accumulated_scale: f32,
    accumulated_rotation: f32,
    accumulated_opacity: f32,
    camera: Option<crate::api::PerspectiveCamera>,
    world_3d: Option<glam::Mat4>,
    preserve_3d: bool,
    in_3d_context: bool,
    scroll_content: super::types::ScrollContent,
    paper: Option<[f32; 3]>,
    inherited_text_color: Option<crate::api::Color>,
    inherited_font_family: Option<&str>,
    inherited_typography: crate::api::TextMetricOverrides,
    inherited_font_features: Option<&crate::api::FontFeatures>,
) -> u64 {
    use std::mem::discriminant;

    let mut hasher = crate::hash::FastHasher::default();

    current_clip.is_some().hash(&mut hasher);
    if let Some(rect) = current_clip {
        for v in rect {
            v.to_bits().hash(&mut hasher);
        }
    }

    current_viewport_clip.is_some().hash(&mut hasher);
    if let Some(rect) = current_viewport_clip {
        for v in rect {
            v.to_bits().hash(&mut hasher);
        }
    }

    current_clip_shapes.len().hash(&mut hasher);
    for region in current_clip_shapes {
        discriminant(&region.shape).hash(&mut hasher);
        for v in region.bounds {
            v.to_bits().hash(&mut hasher);
        }
        for v in region.corner_radii {
            v.to_bits().hash(&mut hasher);
        }
        region.depth.hash(&mut hasher);
    }

    current_alpha_mask.is_some().hash(&mut hasher);
    if let Some(mask) = current_alpha_mask {
        discriminant(&mask.shape).hash(&mut hasher);
        for v in mask.bounds {
            v.to_bits().hash(&mut hasher);
        }
        for v in mask.corner_radii {
            v.to_bits().hash(&mut hasher);
        }
        mask.feather.to_bits().hash(&mut hasher);
    }

    // Inherited filter: a keyed subtree under a filtered ancestor bakes that
    // ancestor's tag into its cached quads, so a change to the ancestor's filter
    // (e.g. an animating blur) must invalidate the cached fragment even when the
    // keyed view itself is otherwise clean.
    current_filter.is_some().hash(&mut hasher);
    if let Some(filter) = current_filter {
        for v in filter.bounds {
            v.to_bits().hash(&mut hasher);
        }
        filter.chain.hash_params(&mut hasher);
    }

    // Inherited stacking depth (`effective_z = parent_z + style.z_index`):
    // cached quads, pre-lowered GPU instances, text runs, and scroll
    // containers all bake in their resolved z, so promoting or demoting an
    // ancestor's `z_index` must miss rather than replaying stale z-order.
    (parent_z + 0.0).to_bits().hash(&mut hasher);

    accumulated_scale.to_bits().hash(&mut hasher);
    accumulated_rotation.to_bits().hash(&mut hasher);

    // Inherited perspective camera: cached quads bake the camera they were
    // emitted under (distance + world-space vanishing point). An ancestor
    // declaring, moving, or removing its camera must invalidate the
    // fragment even when the keyed view itself is clean.
    camera.is_some().hash(&mut hasher);
    if let Some(cam) = camera {
        cam.distance.to_bits().hash(&mut hasher);
        cam.vanishing_point[0].to_bits().hash(&mut hasher);
        cam.vanishing_point[1].to_bits().hash(&mut hasher);
    }

    // Inherited 3D transform state (`preserve-3d` cascade & flattened 3D parents).
    world_3d.is_some().hash(&mut hasher);
    if let Some(mat) = world_3d {
        for v in mat.to_cols_array() {
            v.to_bits().hash(&mut hasher);
        }
    }
    preserve_3d.hash(&mut hasher);
    in_3d_context.hash(&mut hasher);

    // Inherited opacity is a cached-output input just like accumulated_scale: a
    // node's quad/text alpha is `style.alpha * opacity_mult`, and `opacity_mult`
    // folds in this cascade. Omitting it would let a keyed child replay a
    // stale-alpha fragment when only an ancestor's NodeTransform opacity changed
    // (same position/size/scale → no other key shifts). 1.0 for all unfaded
    // content, so steady-state hashes are unchanged.
    accumulated_opacity.to_bits().hash(&mut hasher);

    // A fragment inside a caching scroll container bakes in how that content
    // draws: clipped to its layer's coverage window and keyed to the layer,
    // or clipped to the viewport inline. A tree walked both ways must not
    // replay one walk's fragment in the other.
    scroll_content.hash(&mut hasher);

    // Inherited paper: a keyed subtree's cached text bakes in the colour its
    // ancestors' fills left behind it, so an ancestor recoloured must
    // invalidate the fragment even when the keyed view is clean.
    paper.map(|rgb| rgb.map(f32::to_bits)).hash(&mut hasher);

    // Inherited text color: a keyed subtree's cached text with no explicit
    // color bakes in the color inherited from its ancestors (such as the root
    // theme's primary text color), so changing an ancestor's `Style::text_color`
    // must invalidate the fragment even when `paper` is unchanged or unknown
    // (e.g. inside material/backdrop panels).
    inherited_text_color
        .map(|c| c.to_linear_rgba().map(f32::to_bits))
        .hash(&mut hasher);

    // Inherited font family and typography: a keyed subtree's cached text
    // bakes in the family and metrics inherited from its ancestors, so
    // changing any of them must invalidate the fragment.
    inherited_font_family.hash(&mut hasher);
    inherited_typography.hash_fields(&mut hasher);
    inherited_font_features.hash(&mut hasher);

    hasher.finish()
}

/// Maps keyed views to their nearest keyed ancestor.
///
/// Built during `build_layout_tree` by tracking the key stack during recursion.
/// Used to propagate dirty flags upward: when a key is dirty, all its keyed
/// ancestors are also marked dirty (their cached subtree output is stale).
pub(super) type ParentKeyMap = HashMap<Cow<'static, str>, Option<Cow<'static, str>>>;

/// Scene fragment cache. Persists across frames on the ViewTree.
#[derive(Debug, Default)]
pub struct SceneCache {
    /// Cached scene fragments keyed by view key.
    pub(super) fragments: HashMap<Cow<'static, str>, CachedSceneFragment>,
    /// Mapping from each key to its nearest keyed ancestor.
    /// Rebuilt during each `build_layout_tree` call.
    pub(super) parent_key_map: ParentKeyMap,
    /// Reverse adjacency index (`parent_key -> direct keyed children`) derived
    /// lazily from `parent_key_map` so [`propagate_dirty_to_descendants`] walks
    /// only the invalidated subtree (`O(subtree)`) instead of scanning every key
    /// in the tree on every invalidation.
    children_key_map: HashMap<Cow<'static, str>, Vec<Cow<'static, str>>>,
    /// True whenever `parent_key_map` changed since `children_key_map` was built.
    children_index_dirty: bool,
    /// Keys marked dirty during the current frame (style changes from rebuild
    /// + interaction state changes). Includes propagated ancestor keys.
    pub(super) dirty_keys: HashSet<Cow<'static, str>>,
    /// Visual hashes from the previous frame, keyed by view key.
    /// Compared during rebuild to detect style changes.
    pub(super) prev_visual_hashes: HashMap<Cow<'static, str>, u64>,
    /// Visual hashes being built for the current frame.
    pub(super) next_visual_hashes: HashMap<Cow<'static, str>, u64>,
    /// Layout dimensions from the last `compute_layout` call.
    /// When these change (window resize), all fragments are invalidated
    /// because baked-in clip rects reflect the old viewport.
    pub(super) last_layout_size: Option<(f32, f32)>,
    /// Keys whose subtrees contain continuous animations (rotate, pulse, breathe).
    ///
    /// Unlike `dirty_keys` which are cleared each frame, this set persists across
    /// frames and is rebuilt during each `build_layout_tree` call. It allows
    /// `force_dirty_animated` to mark these keys dirty on every frame — not just
    /// during rebuilds — so that time-dependent animations keep updating even
    /// when no Signal-driven rebuild occurs.
    pub(super) animated_keys: HashSet<Cow<'static, str>>,
    /// Monotonic counter behind fragment [`generation`](CachedSceneFragment::generation)
    /// stamps. Incremented on every [`insert`](Self::insert); never reset, so
    /// stamps stay comparable across rebuilds and fragment evictions.
    generation_counter: u64,
    /// Keyed subtrees served from cache during the most recent cached scene
    /// generation pass.
    last_hits: usize,
    /// Keyed subtrees regenerated (inserted) during the most recent cached
    /// scene generation pass.
    last_misses: usize,
}

/// Read-only snapshot of [`ViewTree`](super::ViewTree)'s scene-fragment cache
/// counters from the most recent rebuild and scene-generation pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SceneCacheStats {
    /// Number of keyed subtrees currently stored in the scene fragment cache.
    pub cached_fragments: usize,
    /// Number of keyed subtrees currently marked dirty (pending regeneration).
    pub dirty_keys: usize,
    /// Keyed subtrees served from cache (skipping subtree recursion) during
    /// the most recent cached scene generation pass.
    pub last_hits: usize,
    /// Keyed subtrees regenerated during the most recent cached scene
    /// generation pass.
    pub last_misses: usize,
    /// Total monotonic fragment writes across the lifetime of this tree.
    pub total_writes: u64,
}

impl SceneCache {
    /// Creates an empty scene cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true if the given key is in the dirty set.
    pub(super) fn is_dirty(&self, key: &str) -> bool {
        self.dirty_keys.contains(key)
    }

    /// Unconditionally marks a key dirty.
    ///
    /// Used for views with continuous animations whose cached output is
    /// stale every frame (time-dependent rotation, pulse, breathe).
    pub(super) fn force_dirty(&mut self, key: Cow<'static, str>) {
        self.dirty_keys.insert(key);
    }

    /// Records a key as containing a continuous animation.
    ///
    /// Called during `record_visual_hashes` when a keyed view (or its unkeyed
    /// descendants) has a `ContinuousAnimation`. The set persists across frames
    /// so that `force_dirty_animated` can mark these keys dirty every frame.
    pub(super) fn record_animated_key(&mut self, key: Cow<'static, str>) {
        self.animated_keys.insert(key);
    }

    /// Marks all keys with continuous animations as dirty and propagates
    /// to their keyed ancestors.
    ///
    /// Called before scene generation on every frame. This ensures animated
    /// subtrees regenerate even on frames without a Signal-driven rebuild
    /// (where `record_visual_hashes` / `force_dirty` would not run).
    pub(super) fn force_dirty_animated(&mut self) {
        let keys: Vec<Cow<'static, str>> = self.animated_keys.iter().cloned().collect();
        for key in &keys {
            self.dirty_keys.insert(key.clone());
            self.propagate_dirty(key);
        }
    }

    /// Marks a key dirty, propagates to ancestors, and invalidates all descendants.
    ///
    /// Used when scroll offsets change: cached fragments have positions and
    /// clip rects baked in from the old scroll offset. The delta mechanism
    /// shifts clip rects along with content, but clip rects come from the
    /// fixed viewport — they must NOT move. Invalidating descendants forces
    /// regeneration with correct clip rects from the current clip chain.
    pub(crate) fn invalidate_key(&mut self, key: &str) {
        if self.dirty_keys.insert(Cow::Owned(key.to_owned())) {
            self.propagate_dirty(key);
            self.propagate_dirty_to_descendants(key);
        }
    }

    /// Returns the cached fragment for a key, if one exists.
    pub(super) fn get(&self, key: &str) -> Option<&CachedSceneFragment> {
        self.fragments.get(key)
    }

    /// Whether `key`'s subtree contains a continuous animation — the key
    /// itself is recorded animated, or an animated key has it as a keyed
    /// ancestor. This is the complete live-content signal for a tree that
    /// renders with a fixed neutral interaction state and no Signal-driven
    /// rebuilds (a screen-transition tree): only time advances there, and
    /// only continuous animations consume time.
    pub(super) fn key_has_animated_content(&self, key: &str) -> bool {
        self.animated_keys
            .iter()
            .any(|k| k.as_ref() == key || self.key_has_strict_ancestor(k, key))
    }

    /// Stores a scene fragment for the given key, stamping it with the next
    /// generation. Construction-site `generation` values are overwritten here
    /// — this is the single stamp point.
    pub(super) fn insert(&mut self, key: Cow<'static, str>, mut fragment: CachedSceneFragment) {
        self.generation_counter += 1;
        self.last_misses += 1;
        fragment.generation = self.generation_counter;
        self.fragments.insert(key, fragment);
    }

    /// Resets per-pass hit/miss counters at the start of a cached scene walk.
    pub(super) fn begin_scene_pass(&mut self) {
        self.last_hits = 0;
        self.last_misses = 0;
    }

    /// Records a fragment cache hit (skipped subtree recursion).
    pub(super) fn record_hit(&mut self) {
        self.last_hits += 1;
    }

    /// Returns a read-only snapshot of current cache and last-pass counters.
    pub(super) fn stats(&self) -> SceneCacheStats {
        SceneCacheStats {
            cached_fragments: self.fragments.len(),
            dirty_keys: self.dirty_keys.len(),
            last_hits: self.last_hits,
            last_misses: self.last_misses,
            total_writes: self.generation_counter,
        }
    }

    /// Removes any cached fragment for `key` (used when a walk skipped a
    /// descendant cached scroll container and therefore produced an incomplete
    /// fragment that must not be stored or left stale).
    pub(super) fn remove(&mut self, key: &str) {
        self.fragments.remove(key);
    }

    /// The stamp of the most recently inserted fragment (`0` before any
    /// insert). A consumer that records this and later accepts only fragments
    /// stamped strictly greater is guaranteed content written *after* the
    /// record point — the shared-element initial-bind gate.
    pub(super) fn current_generation(&self) -> u64 {
        self.generation_counter
    }

    /// Records a visual hash for a key during the current rebuild.
    ///
    /// If the hash differs from the previous frame's hash, the key is marked
    /// dirty. Called from `build_layout_tree` for each keyed view.
    pub(super) fn record_visual_hash(&mut self, key: Cow<'static, str>, hash: u64) {
        // Compare with previous frame
        if let Some(&prev_hash) = self.prev_visual_hashes.get(&key) {
            if prev_hash != hash {
                self.dirty_keys.insert(key.clone());
            }
        } else {
            // New key — no previous cache, mark dirty
            self.dirty_keys.insert(key.clone());
        }
        self.next_visual_hashes.insert(key, hash);
    }

    /// Records the parent key mapping for a keyed view.
    pub(super) fn record_parent_key(
        &mut self,
        key: Cow<'static, str>,
        parent: Option<Cow<'static, str>>,
    ) {
        self.parent_key_map.insert(key, parent);
        self.children_index_dirty = true;
    }

    /// Returns true if `ancestor` appears in `key`'s keyed-ancestor chain
    /// (strictly above it — a key is not its own ancestor).
    ///
    /// The parent map is recorded during scene generation, so it reflects the
    /// last generated frame; structural changes go through rebuilds, which
    /// invalidate by epoch before anyone consults ancestry.
    pub(crate) fn key_has_strict_ancestor(&self, key: &str, ancestor: &str) -> bool {
        let mut current: Option<&str> = self.parent_key_map.get(key).and_then(|p| p.as_deref());
        while let Some(parent) = current {
            if parent == ancestor {
                return true;
            }
            current = self.parent_key_map.get(parent).and_then(|p| p.as_deref());
        }
        false
    }

    /// Marks a key dirty and propagates to all keyed ancestors.
    fn propagate_dirty(&mut self, key: &str) {
        let mut current = self.parent_key_map.get(key).cloned();
        while let Some(Some(ancestor)) = current {
            if !self.dirty_keys.insert(ancestor.clone()) {
                break; // Already dirty, ancestors already propagated
            }
            current = self.parent_key_map.get(&ancestor).cloned();
        }
    }

    /// Rebuilds the reverse parent → children adjacency index when
    /// `parent_key_map` has changed since the last descendant walk.
    fn ensure_children_index(&mut self) {
        if !self.children_index_dirty {
            return;
        }
        self.children_key_map.clear();
        for (child, parent) in &self.parent_key_map {
            if let Some(parent_key) = parent {
                self.children_key_map
                    .entry(parent_key.clone())
                    .or_default()
                    .push(child.clone());
            }
        }
        self.children_index_dirty = false;
    }

    /// Marks all descendant keys dirty.
    ///
    /// Uses the lazily built reverse adjacency index so each invalidation walks
    /// only the subtree rooted at `ancestor_key` (`O(subtree)`) rather than
    /// scanning the full tree. This ensures cached fragments within scroll
    /// containers are regenerated with correct clip rects without turning
    /// per-frame texture/transform invalidations quadratic.
    fn propagate_dirty_to_descendants(&mut self, ancestor_key: &str) {
        self.ensure_children_index();
        let Some(direct_children) = self.children_key_map.get(ancestor_key) else {
            return;
        };
        let mut stack: Vec<Cow<'static, str>> = direct_children.clone();
        while let Some(child) = stack.pop() {
            if self.dirty_keys.insert(child.clone())
                && let Some(grandchildren) = self.children_key_map.get(child.as_ref())
            {
                stack.extend(grandchildren.iter().cloned());
            }
        }
    }

    /// Detects interaction state changes and marks affected keys dirty.
    ///
    /// Called before scene generation. Compares the current interaction state
    /// for each cached key against the stored interaction hash. Keys with
    /// changed interaction state are marked dirty and propagated to ancestors.
    pub(super) fn detect_interaction_changes(&mut self, state: &InteractionContext) {
        let changed: Vec<Cow<'static, str>> = self
            .fragments
            .iter()
            .filter_map(|(key, fragment)| {
                let current_hash = compute_interaction_hash(key, state);
                if current_hash != fragment.interaction_hash {
                    Some(key.clone())
                } else {
                    None
                }
            })
            .collect();

        for key in &changed {
            self.dirty_keys.insert(key.clone());
        }
        for key in &changed {
            self.propagate_dirty(key);
        }
    }

    /// Propagates all dirty keys upward through ancestors.
    ///
    /// Must be called after `record_visual_hash` during rebuild, before
    /// `detect_interaction_changes`.
    pub(super) fn propagate_rebuild_dirty(&mut self) {
        let dirty_snapshot: Vec<Cow<'static, str>> = self.dirty_keys.iter().cloned().collect();
        for key in &dirty_snapshot {
            self.propagate_dirty(key);
        }
    }

    /// Finalizes the rebuild phase of the frame.
    ///
    /// Rotates visual hashes (next → prev), removes stale cache entries,
    /// and clears the parent key map. Dirty keys are preserved — they're
    /// consumed during scene generation and cleared by [`clear_dirty`].
    pub(super) fn finish_rebuild(&mut self, live_keys: &HashSet<Cow<'static, str>>) {
        // Remove stale cache entries and dead dirty keys
        self.fragments.retain(|k, _| live_keys.contains(k));
        self.dirty_keys.retain(|k| live_keys.contains(k));

        // Rotate visual hashes
        std::mem::swap(&mut self.prev_visual_hashes, &mut self.next_visual_hashes);
        self.next_visual_hashes.clear();
    }

    /// Prepares for a new rebuild by clearing per-rebuild state.
    ///
    /// Called at the beginning of `build_layout_tree`. Preserves `dirty_keys`
    /// across back-to-back rebuilds until scene generation consumes and clears
    /// them, so a second rebuild before rendering cannot drop an unrendered
    /// invalidation from the first rebuild.
    pub(super) fn begin_rebuild(&mut self) {
        self.parent_key_map.clear();
        self.children_key_map.clear();
        self.children_index_dirty = false;
        self.next_visual_hashes.clear();
        self.animated_keys.clear();
    }

    /// Clears dirty keys after scene generation has consumed them.
    pub(super) fn clear_dirty(&mut self) {
        self.dirty_keys.clear();
    }

    /// Clears all cached fragments.
    ///
    /// Called on window resize: layout changes invalidate baked-in absolute
    /// positions and clip rects, so all fragments must be regenerated.
    pub fn clear_fragments(&mut self) {
        self.fragments.clear();
    }

    /// Checks whether the layout viewport has changed and clears fragments
    /// if so. Called automatically from `compute_layout` so that resize
    /// invalidation doesn't depend on the framework remembering to call
    /// `clear_fragments` manually.
    pub(super) fn invalidate_if_viewport_changed(&mut self, width: f32, height: f32) {
        let size = (width, height);
        if self.last_layout_size != Some(size) {
            if self.last_layout_size.is_some() {
                // Not the first layout — viewport actually changed
                self.clear_fragments();
            }
            self.last_layout_size = Some(size);
        }
    }

    /// Whether `key` is dirty. Test-only: the dirty set is an internal
    /// detail everywhere else.
    #[cfg(test)]
    pub(crate) fn is_dirty_for_test(&self, key: &str) -> bool {
        self.is_dirty(key)
    }

    /// Clears the dirty set, standing in for the end of a frame.
    #[cfg(test)]
    pub(crate) fn clear_dirty_for_test(&mut self) {
        self.clear_dirty();
    }

    /// Returns the number of cached fragments.
    #[cfg(test)]
    pub fn cached_count(&self) -> usize {
        self.fragments.len()
    }

    /// Returns true if the cache is empty.
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.fragments.is_empty()
    }

    /// Returns the number of currently dirty keys.
    #[cfg(test)]
    pub fn dirty_count(&self) -> usize {
        self.dirty_keys.len()
    }

    // =========================================================================
    // Targeted subtree update (used by patch_subtree)
    // =========================================================================

    /// Records visual hashes for a subtree without clearing global state.
    ///
    /// Unlike `begin_rebuild` + `record_visual_hash` + `finish_rebuild` (which
    /// operate on the full tree), this updates hashes only for the patched
    /// subtree. Changed keys are marked dirty and propagated to ancestors.
    ///
    /// `prev_visual_hashes` is updated in place so the next full rebuild sees
    /// correct baselines.
    pub(super) fn record_subtree_visual_hashes(
        &mut self,
        view: &crate::api::View,
        resolved_directions: &HashMap<crate::api::ViewId, crate::api::ResolvedDirection>,
        parent_key: Option<&Cow<'static, str>>,
    ) {
        super::tree_helpers::record_visual_hashes_into(
            view,
            &mut self.dirty_keys,
            &mut self.prev_visual_hashes,
            &mut self.parent_key_map,
            resolved_directions,
            parent_key,
        );
        self.children_index_dirty = true;
    }

    /// Removes cache entries for keys that no longer exist in the tree.
    pub(super) fn remove_stale_keys(&mut self, stale_keys: &[Cow<'static, str>]) {
        for key in stale_keys {
            self.fragments.remove(key);
            self.prev_visual_hashes.remove(key);
            if self.parent_key_map.remove(key).is_some() {
                self.children_index_dirty = true;
            }
        }
    }
}

// =============================================================================
// Interaction Hash
// =============================================================================

/// Computes a hash of the interaction state relevant to a keyed view.
///
/// This captures hover/press/focus/selected/disabled state plus animation
/// spring positions. When this hash changes between frames, the view's
/// effective style has changed and its cached scene fragment is stale.
pub(super) fn compute_interaction_hash(key: &str, state: &InteractionContext) -> u64 {
    let mut hasher = crate::hash::FastHasher::default();

    state.is_hovered(key).hash(&mut hasher);
    state.is_pressed(key).hash(&mut hasher);
    state.is_focused(key).hash(&mut hasher);
    state.is_selected(key).hash(&mut hasher);
    state.is_disabled(key).hash(&mut hasher);
    state.is_drag_over(key).hash(&mut hasher);

    // Spring positions (animation progress affects effective style)
    if let Some(anim) = state.get_animation(key) {
        for spring in anim.states() {
            hash_spring(spring, &mut hasher);
        }
        hash_spring(&anim.value, &mut hasher);
    }

    // Cross-rebuild base-style transition progress
    if let Some((generation, pos_bits)) = state.style_transition_hash_parts(key) {
        generation.hash(&mut hasher);
        pos_bits.hash(&mut hasher);
    }

    // Ripple state (affects inline material via inject_interaction_effects)
    if state.has_ripples(key)
        && let Some(ripples) = state.get_ripples(key)
    {
        ripples.ripples.len().hash(&mut hasher);
        for ripple in &ripples.ripples {
            ripple.progress.to_bits().hash(&mut hasher);
            ripple.fade.to_bits().hash(&mut hasher);
            ripple.origin[0].to_bits().hash(&mut hasher);
            ripple.origin[1].to_bits().hash(&mut hasher);
        }
    }

    // Reveal state (affects inline material)
    if let Some(reveal) = state.get_reveal(key) {
        reveal.opacity.to_bits().hash(&mut hasher);
        reveal.position[0].to_bits().hash(&mut hasher);
        reveal.position[1].to_bits().hash(&mut hasher);
    }

    hasher.finish()
}

fn hash_spring(spring: &Spring1D, hasher: &mut impl Hasher) {
    spring.position().to_bits().hash(hasher);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Quad;

    fn dummy_fragment(x: f32, y: f32) -> CachedSceneFragment {
        CachedSceneFragment {
            raw_quads: vec![CachedRawQuad {
                z: 1.0,
                clip: Some([0.0, 0.0, 800.0, 600.0]),
                clip_shapes: vec![],
                alpha_mask: None,
                filter: None,
                quad: Quad::default(),
                lowered: None,
                scroll_key: None,
            }],
            text: vec![],
            scroll_containers: vec![],
            position: (x, y),
            size: (0.0, 0.0),
            context_hash: 0,
            interaction_hash: 0,
            generation: 0,
            inherited: InheritedRegions::default(),
        }
    }

    // =========================================================================
    // Traversal-context hash: inherited filter
    // =========================================================================

    #[test]
    fn context_hash_tracks_inherited_camera() {
        use crate::api::PerspectiveCamera;
        use crate::layout::types::ScrollContent::Layered;

        use crate::api::TextMetricOverrides;
        let none = hash_traversal_context(
            None,
            None,
            &[],
            None,
            None,
            0.0,
            1.0,
            0.0,
            1.0,
            None,
            None,
            false,
            false,
            Layered,
            None,
            None,
            None,
            TextMetricOverrides::default(),
            None,
        );
        let cam_a = hash_traversal_context(
            None,
            None,
            &[],
            None,
            None,
            0.0,
            1.0,
            0.0,
            1.0,
            Some(PerspectiveCamera {
                distance: 800.0,
                vanishing_point: [200.0, 150.0],
            }),
            None,
            false,
            false,
            Layered,
            None,
            None,
            None,
            TextMetricOverrides::default(),
            None,
        );
        let cam_b = hash_traversal_context(
            None,
            None,
            &[],
            None,
            None,
            0.0,
            1.0,
            0.0,
            1.0,
            Some(PerspectiveCamera {
                distance: 800.0,
                vanishing_point: [200.0, 300.0],
            }),
            None,
            false,
            false,
            Layered,
            None,
            None,
            None,
            TextMetricOverrides::default(),
            None,
        );
        // A cached fragment bakes the camera its quads were emitted under;
        // declaring, moving, or removing an ancestor camera must miss.
        assert_ne!(none, cam_a, "declaring a camera changes the context hash");
        assert_ne!(cam_a, cam_b, "moving the vanishing point changes it");
    }

    #[test]
    fn context_hash_tracks_3d_state() {
        use crate::layout::types::ScrollContent::Layered;
        use glam::{Mat4, Vec3};

        let hash_with = |world_3d, preserve_3d, in_3d_context| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                world_3d,
                preserve_3d,
                in_3d_context,
                Layered,
                None,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        let flat = hash_with(None, false, false);
        let with_mat = hash_with(
            Some(Mat4::from_translation(Vec3::new(0.0, 0.0, 20.0))),
            false,
            false,
        );
        let with_mat2 = hash_with(
            Some(Mat4::from_translation(Vec3::new(0.0, 0.0, 40.0))),
            false,
            false,
        );
        let preserved = hash_with(None, true, true);
        assert_ne!(flat, with_mat);
        assert_ne!(with_mat, with_mat2);
        assert_ne!(flat, preserved);
    }

    #[test]
    fn context_hash_tracks_inherited_filter() {
        use crate::api::Filter;
        use crate::layout::types::ScrollContent::Layered;

        let region_a = FilterRegion::new(Filter::Blur(2.0).into(), [0.0, 0.0, 10.0, 10.0]);
        let region_b = FilterRegion::new(Filter::Blur(4.0).into(), [0.0, 0.0, 10.0, 10.0]);

        let none = hash_traversal_context(
            None,
            None,
            &[],
            None,
            None,
            0.0,
            1.0,
            0.0,
            1.0,
            None,
            None,
            false,
            false,
            Layered,
            None,
            None,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
        );
        let with_a = hash_traversal_context(
            None,
            None,
            &[],
            None,
            Some(&region_a),
            0.0,
            1.0,
            0.0,
            1.0,
            None,
            None,
            false,
            false,
            Layered,
            None,
            None,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
        );
        let with_b = hash_traversal_context(
            None,
            None,
            &[],
            None,
            Some(&region_b),
            0.0,
            1.0,
            0.0,
            1.0,
            None,
            None,
            false,
            false,
            Layered,
            None,
            None,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
        );

        // Gaining a filter, and changing its chain, both shift the hash — so a
        // keyed subtree under an animating filter ancestor re-renders instead of
        // replaying a stale tag.
        assert_ne!(none, with_a, "an inherited filter changes the context hash");
        assert_ne!(with_a, with_b, "a different blur radius changes the hash");
        assert_eq!(
            with_a,
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                Some(&region_a),
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            ),
            "stable for an unchanged region"
        );
    }

    // =========================================================================
    /// A fragment walked with its scroll content layered bakes in layer
    /// clips and keys an inline walk must not replay.
    #[test]
    fn context_hash_tracks_how_scroll_content_draws() {
        use crate::layout::types::ScrollContent;

        let layered = hash_traversal_context(
            None,
            None,
            &[],
            None,
            None,
            0.0,
            1.0,
            0.0,
            1.0,
            None,
            None,
            false,
            false,
            ScrollContent::Layered,
            None,
            None,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
        );
        let inline = hash_traversal_context(
            None,
            None,
            &[],
            None,
            None,
            0.0,
            1.0,
            0.0,
            1.0,
            None,
            None,
            false,
            false,
            ScrollContent::Inline,
            None,
            None,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
        );
        assert_ne!(layered, inline);
    }

    /// A keyed view's cached text bakes in the paper its ancestors left it.
    #[test]
    fn context_hash_tracks_inherited_paper() {
        use crate::layout::types::ScrollContent::Layered;

        let on = |paper| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                paper,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        assert_ne!(on(None), on(Some([1.0; 3])));
        assert_ne!(on(Some([1.0; 3])), on(Some([0.0, 0.0, 0.5])));
        assert_eq!(on(Some([0.2; 3])), on(Some([0.2; 3])));
    }

    /// A keyed view's cached text bakes in the text color inherited from its ancestors.
    #[test]
    fn context_hash_tracks_inherited_text_color() {
        use crate::api::Color;
        use crate::layout::types::ScrollContent::Layered;

        let with_color = |color| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                color,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        assert_ne!(with_color(None), with_color(Some(Color::WHITE)));
        assert_ne!(
            with_color(Some(Color::WHITE)),
            with_color(Some(Color::BLACK))
        );
        assert_eq!(
            with_color(Some(Color::WHITE)),
            with_color(Some(Color::WHITE))
        );
    }

    /// A keyed view's cached text bakes in the font family inherited from its ancestors.
    #[test]
    fn context_hash_tracks_inherited_font_family() {
        use crate::layout::types::ScrollContent::Layered;

        let with_family = |family| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                family,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        assert_ne!(with_family(None), with_family(Some("Inter")));
        assert_ne!(
            with_family(Some("Inter")),
            with_family(Some("JetBrains Mono"))
        );
        assert_eq!(with_family(Some("Inter")), with_family(Some("Inter")));
    }

    /// A keyed view's cached text bakes in inherited OpenType font features.
    #[test]
    fn context_hash_tracks_inherited_font_features() {
        use crate::api::FontFeatures;
        use crate::layout::types::ScrollContent::Layered;

        let with_feats = |feats: Option<&FontFeatures>| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                feats,
            )
        };
        let empty = FontFeatures::new();
        let tnum = FontFeatures::new().tabular_figures();
        let smcp = FontFeatures::new().small_caps();
        assert_ne!(with_feats(None), with_feats(Some(&tnum)));
        assert_ne!(with_feats(None), with_feats(Some(&empty)));
        assert_ne!(with_feats(Some(&tnum)), with_feats(Some(&smcp)));
        assert_eq!(with_feats(Some(&tnum)), with_feats(Some(&tnum)));
    }

    /// A keyed view's cached text bakes in the typography inherited from its ancestors.
    #[test]
    fn context_hash_tracks_inherited_typography() {
        use crate::api::{FontWeight, TextMetricOverrides};
        use crate::layout::types::ScrollContent::Layered;

        let with_typo = |typo| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                None,
                typo,
                None,
            )
        };
        let empty = TextMetricOverrides::default();
        let small = TextMetricOverrides {
            size: Some(12.0),
            line_height: Some(16.0),
            weight: Some(FontWeight::Medium),
            letter_spacing: Some(0.25),
        };
        let large = TextMetricOverrides {
            size: Some(18.0),
            ..small
        };
        assert_ne!(with_typo(empty), with_typo(small));
        assert_ne!(with_typo(small), with_typo(large));
        assert_eq!(with_typo(small), with_typo(small));
    }

    /// A keyed subtree under a rotated ancestor bakes in that rotation.
    #[test]
    fn context_hash_tracks_inherited_rotation() {
        use crate::layout::types::ScrollContent::Layered;

        let at = |rot| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                0.0,
                1.0,
                rot,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        assert_ne!(at(0.0), at(0.5));
        assert_ne!(at(0.5), at(1.0));
        assert_eq!(at(0.5), at(0.5));
    }

    #[test]
    fn context_hash_tracks_viewport_clip() {
        use crate::layout::types::ScrollContent::Layered;

        let with_vp = |vp| {
            hash_traversal_context(
                Some([0.0, -100.0, 200.0, 400.0]),
                vp,
                &[],
                None,
                None,
                0.0,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        assert_ne!(with_vp(None), with_vp(Some([0.0, 0.0, 200.0, 100.0])));
        assert_ne!(
            with_vp(Some([0.0, 0.0, 200.0, 100.0])),
            with_vp(Some([0.0, 20.0, 200.0, 80.0]))
        );
        assert_eq!(
            with_vp(Some([0.0, 0.0, 200.0, 100.0])),
            with_vp(Some([0.0, 0.0, 200.0, 100.0]))
        );
    }

    /// A keyed subtree bakes `parent_z` into every cached quad, text run, and
    /// scroll container; changing an ancestor's `z_index` must change the hash.
    #[test]
    fn context_hash_tracks_parent_z() {
        use crate::layout::types::ScrollContent::Layered;

        let at_z = |z| {
            hash_traversal_context(
                None,
                None,
                &[],
                None,
                None,
                z,
                1.0,
                0.0,
                1.0,
                None,
                None,
                false,
                false,
                Layered,
                None,
                None,
                None,
                crate::api::TextMetricOverrides::default(),
                None,
            )
        };
        assert_ne!(at_z(20.0), at_z(40.0));
        assert_eq!(at_z(30.0), at_z(30.0));
        assert_eq!(at_z(0.0), at_z(-0.0));
    }

    // =========================================================================
    // Viewport change invalidation
    // =========================================================================

    #[test]
    fn first_layout_does_not_clear_fragments() {
        let mut cache = SceneCache::new();
        cache.insert(Cow::Borrowed("card"), dummy_fragment(10.0, 20.0));
        assert_eq!(cache.cached_count(), 1);

        // First layout — no previous size, so nothing to invalidate against
        cache.invalidate_if_viewport_changed(800.0, 600.0);
        assert_eq!(cache.cached_count(), 1);
    }

    #[test]
    fn same_viewport_preserves_fragments() {
        let mut cache = SceneCache::new();
        cache.invalidate_if_viewport_changed(800.0, 600.0);
        cache.insert(Cow::Borrowed("card"), dummy_fragment(10.0, 20.0));
        assert_eq!(cache.cached_count(), 1);

        // Same dimensions — cache should survive
        cache.invalidate_if_viewport_changed(800.0, 600.0);
        assert_eq!(cache.cached_count(), 1);
    }

    #[test]
    fn viewport_resize_clears_fragments() {
        let mut cache = SceneCache::new();
        cache.invalidate_if_viewport_changed(800.0, 600.0);
        cache.insert(Cow::Borrowed("card"), dummy_fragment(10.0, 20.0));
        cache.insert(Cow::Borrowed("header"), dummy_fragment(0.0, 0.0));
        assert_eq!(cache.cached_count(), 2);

        // Different dimensions — all fragments must be cleared
        cache.invalidate_if_viewport_changed(1200.0, 900.0);
        assert_eq!(cache.cached_count(), 0);
    }

    #[test]
    fn viewport_tracks_last_size() {
        let mut cache = SceneCache::new();
        cache.invalidate_if_viewport_changed(800.0, 600.0);
        assert_eq!(cache.last_layout_size, Some((800.0, 600.0)));

        cache.invalidate_if_viewport_changed(1024.0, 768.0);
        assert_eq!(cache.last_layout_size, Some((1024.0, 768.0)));
    }

    // =========================================================================
    // clear_fragments
    // =========================================================================

    #[test]
    fn clear_fragments_empties_cache() {
        let mut cache = SceneCache::new();
        cache.insert(Cow::Borrowed("a"), dummy_fragment(0.0, 0.0));
        cache.insert(Cow::Borrowed("b"), dummy_fragment(10.0, 10.0));
        assert_eq!(cache.cached_count(), 2);

        cache.clear_fragments();
        assert_eq!(cache.cached_count(), 0);
    }

    #[test]
    fn clear_fragments_preserves_visual_hashes() {
        let mut cache = SceneCache::new();
        cache.record_visual_hash(Cow::Borrowed("card"), 42);
        cache.insert(Cow::Borrowed("card"), dummy_fragment(0.0, 0.0));

        cache.clear_fragments();
        assert_eq!(cache.cached_count(), 0);
        // Visual hashes survive — they're needed for dirty detection
        assert!(cache.next_visual_hashes.contains_key("card"));
    }

    // =========================================================================
    // Generation stamping
    // =========================================================================

    #[test]
    fn insert_stamps_monotonic_generations() {
        let mut cache = SceneCache::new();
        assert_eq!(cache.current_generation(), 0);

        cache.insert(Cow::Borrowed("a"), dummy_fragment(0.0, 0.0));
        cache.insert(Cow::Borrowed("b"), dummy_fragment(1.0, 1.0));
        let a1 = cache.get("a").expect("a").generation;
        let b1 = cache.get("b").expect("b").generation;
        assert!(b1 > a1, "later insert, larger stamp");
        assert_eq!(cache.current_generation(), b1);

        // Re-inserting a key rewrites its stamp — the construction-site
        // value is overwritten at the single stamp point.
        cache.insert(Cow::Borrowed("a"), dummy_fragment(2.0, 2.0));
        assert!(cache.get("a").expect("a").generation > b1);
    }

    #[test]
    fn generation_counter_survives_eviction_and_clear() {
        let mut cache = SceneCache::new();
        cache.insert(Cow::Borrowed("a"), dummy_fragment(0.0, 0.0));
        let before = cache.current_generation();
        cache.clear_fragments();
        cache.insert(Cow::Borrowed("a"), dummy_fragment(0.0, 0.0));
        assert!(
            cache.get("a").expect("a").generation > before,
            "stamps stay comparable across fragment clears — never reset"
        );
    }

    // =========================================================================
    // Continuous animation dirty tracking
    // =========================================================================

    #[test]
    fn force_dirty_animated_marks_animated_keys_dirty() {
        let mut cache = SceneCache::new();
        cache.record_animated_key(Cow::Borrowed("spinner"));
        cache.insert(Cow::Borrowed("spinner"), dummy_fragment(10.0, 10.0));

        // After clear_dirty (simulating end of previous frame), dirty set is empty
        cache.clear_dirty();
        assert!(!cache.is_dirty("spinner"));

        // force_dirty_animated re-marks animated keys
        cache.force_dirty_animated();
        assert!(cache.is_dirty("spinner"));
    }

    #[test]
    fn force_dirty_animated_propagates_to_ancestors() {
        let mut cache = SceneCache::new();

        // Set up parent-child key relationship: spinner is inside card
        cache.record_parent_key(Cow::Borrowed("spinner"), Some(Cow::Borrowed("card")));
        cache.record_animated_key(Cow::Borrowed("spinner"));
        cache.insert(Cow::Borrowed("card"), dummy_fragment(0.0, 0.0));
        cache.insert(Cow::Borrowed("spinner"), dummy_fragment(10.0, 10.0));

        cache.clear_dirty();
        assert!(!cache.is_dirty("card"));

        cache.force_dirty_animated();
        assert!(cache.is_dirty("spinner"));
        assert!(
            cache.is_dirty("card"),
            "ancestor of animated key must also be dirty"
        );
    }

    #[test]
    fn animated_keys_survive_clear_dirty() {
        let mut cache = SceneCache::new();
        cache.record_animated_key(Cow::Borrowed("spinner"));

        // Simulate multiple frames without rebuild
        for _ in 0..5 {
            cache.force_dirty_animated();
            assert!(cache.is_dirty("spinner"));
            cache.clear_dirty();
            assert!(!cache.is_dirty("spinner"));
        }

        // Animated keys persist — each frame can re-dirty
        cache.force_dirty_animated();
        assert!(cache.is_dirty("spinner"));
    }

    #[test]
    fn begin_rebuild_clears_animated_keys() {
        let mut cache = SceneCache::new();
        cache.record_animated_key(Cow::Borrowed("spinner"));
        assert!(!cache.animated_keys.is_empty());

        // begin_rebuild clears animated_keys so they're repopulated from
        // the current tree (animation may have been removed)
        cache.begin_rebuild();
        assert!(cache.animated_keys.is_empty());
    }

    #[test]
    fn invalidate_key_propagates_to_ancestors_and_descendants_via_index() {
        let mut cache = SceneCache::new();
        cache.record_parent_key(Cow::Borrowed("root"), None);
        cache.record_parent_key(Cow::Borrowed("panel"), Some(Cow::Borrowed("root")));
        cache.record_parent_key(Cow::Borrowed("list"), Some(Cow::Borrowed("panel")));
        cache.record_parent_key(Cow::Borrowed("row-1"), Some(Cow::Borrowed("list")));
        cache.record_parent_key(Cow::Borrowed("row-2"), Some(Cow::Borrowed("list")));
        cache.record_parent_key(Cow::Borrowed("sibling"), Some(Cow::Borrowed("root")));

        cache.invalidate_key("panel");
        assert!(cache.is_dirty("root"));
        assert!(cache.is_dirty("panel"));
        assert!(cache.is_dirty("list"));
        assert!(cache.is_dirty("row-1"));
        assert!(cache.is_dirty("row-2"));
        assert!(!cache.is_dirty("sibling"));

        // Removing a stale child invalidates the lazy index so later
        // invalidations do not revive removed keys.
        cache.clear_dirty();
        cache.remove_stale_keys(&[Cow::Borrowed("row-2")]);
        cache.invalidate_key("list");
        assert!(cache.is_dirty("row-1"));
        assert!(!cache.is_dirty("row-2"));
    }
}
