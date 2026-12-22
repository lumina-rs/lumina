//! Overlay animation updates and animated scene/quad generation on [`ViewTree`](super::ViewTree).

use super::*;

/// Per-frame quiescence classification for scroll-container content-layer caching.
pub(crate) enum ContentCacheQuiescence {
    /// No animation, interaction flip, or post-rebuild content change is active.
    AllQuiescent,
    /// A global condition requires every scroll container to bypass its cache.
    NoneQuiescent,
    /// Only scroll containers intersecting these keys are non-quiescent.
    DirtyKeys {
        interaction_keys: std::collections::HashSet<String>,
        content_keys: std::collections::HashSet<String>,
        /// Snapshot of `ViewTree::offset_only_transform_keys` taken before
        /// `generate_clipped_scene_with_cache` consumes and clears the tree's
        /// per-frame dirty sets, so pre-walk cache selection and post-walk
        /// non-quiescent container classification always agree.
        offset_only_transform_keys: std::collections::HashSet<String>,
        /// Scroll containers that directly contain (or sit inside) a view with
        /// a continuous animation or foreign texture. Checked by exact key
        /// match so a spinner inside an outer scroller does not poison a
        /// nested child scroller that does not contain the spinner.
        live_scroll_keys: std::collections::HashSet<String>,
    },
}

impl ViewTree {
    // ==========================================================================
    // Overlay Animation Updates
    // ==========================================================================

    /// Updates overlay entry/exit animations.
    ///
    /// Call this once per frame. Interaction state animations are managed by
    /// [`InteractionContext::update_animations`](crate::layout::InteractionContext::update_animations) - this only handles overlay
    /// spring animations.
    ///
    /// Returns `true` if any overlay animations are in progress.
    pub fn update_overlay_animations(&mut self, dt: f32) -> bool {
        let mut any_animating = false;

        // Tick overlay entry/exit animations
        for overlay in &mut self.overlays {
            match overlay.interactive_dismiss {
                Some(InteractiveDismiss {
                    progress,
                    released: None,
                }) => {
                    // Finger-driven: pin progress and mirror it into the
                    // spring's position so a release springs from where the
                    // finger left it. Keep frames flowing while held.
                    overlay.animation_progress = progress.clamp(0.0, 1.0);
                    overlay
                        .animation_spring
                        .set_position(overlay.animation_progress);
                    any_animating = true;
                    continue;
                }
                Some(InteractiveDismiss {
                    progress,
                    released: Some(velocity),
                }) => {
                    // The record's progress is the finger's FINAL position —
                    // the lift may land past the last pinned frame — so pin it
                    // before deciding. A decisive fling wins in its own
                    // direction (negative = toward dismiss); only a slow
                    // release falls back to position vs threshold. The spring
                    // takes over below in this same frame.
                    overlay.animation_progress = progress.clamp(0.0, 1.0);
                    overlay
                        .animation_spring
                        .set_position(overlay.animation_progress);
                    overlay.is_closing = if velocity.abs() > FLING_DECISIVE {
                        velocity < 0.0
                    } else {
                        overlay.animation_progress < DISMISS_THRESHOLD
                    };
                    overlay.animation_spring.set_velocity(velocity);
                    overlay.interactive_dismiss = None;
                }
                None => {}
            }

            // Set spring target based on closing state
            if overlay.is_closing {
                overlay.animation_spring.set_target(0.0);
            } else {
                overlay.animation_spring.set_target(1.0);
            }

            // Update spring and track if animating
            if overlay.animation_spring.update(dt) {
                any_animating = true;
            }
            overlay.animation_progress = overlay.animation_spring.current;

            // Note: Overlay interaction state animations are managed separately by the
            // application's InteractionContext. This method only handles overlay entry/exit
            // spring animations.
        }

        // Remove overlays that finished closing once their spring reaches the
        // `REST_1D` (0.001) rest threshold rather than 0.01 — a 280–900 px
        // drawer or sheet is still 3–9 px on screen at 1% progress. Their
        // trees die with them, so any presence state living under their keys is
        // reported for release — otherwise a toast still entering when its host
        // overlay settles closed would hold its frozen spring (and the redraw
        // loop) open forever.
        let mut index = 0;
        while index < self.overlays.len() {
            let overlay = &self.overlays[index];
            if overlay.is_closing && overlay.animation_progress < 0.001 {
                let layer = self.overlays.remove(index);
                self.absorb_dropped_overlay_presence(&layer.tree);
            } else {
                index += 1;
            }
        }
        self.drop_orphaned_overlays();

        any_animating
    }

    // ==========================================================================
    // Animated Quad Generation
    // ==========================================================================

    /// Generates quads as [`generate_quads`](Self::generate_quads) does, with
    /// the hover, press and focus styles, continuous animations and ripples
    /// held in `state`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // External state pattern
    /// let mut state = InteractionContext::new();
    /// state.update_animations(dt);
    ///
    /// let quads = view_tree.generate_animated_quads(&state);
    /// ```
    pub fn generate_animated_quads(&self, state: &crate::layout::InteractionContext) -> Vec<Quad> {
        self.generate_animated_render_data(state).0
    }

    /// Generates the complete scene (quads + text) for a tree borrowed
    /// immutably, without the persistent scene-fragment cache.
    ///
    /// This is the `&self` counterpart to
    /// [`generate_clipped_scene_with_cache`](Self::generate_clipped_scene_with_cache):
    /// it serves overlay layers and the two screens of a
    /// [`ScreenTransition`](super::ScreenTransition), which are read out of a
    /// parent tree as `&ViewTree` and so cannot reach the `&mut self` cached
    /// path. See the underlying free function for the caching / scroll-key
    /// contract.
    pub fn generate_clipped_scene_uncached(
        &self,
        state: &crate::layout::InteractionContext,
        alpha: f32,
    ) -> crate::layout::SceneOutput {
        crate::layout::view_tree_scene::generate_clipped_scene_uncached(self, state, alpha)
    }

    /// Generates the complete scene for this tree rendered as overlay content:
    /// the cached walk of
    /// [`generate_clipped_scene_with_cache`](Self::generate_clipped_scene_with_cache)
    /// (so exit-ghost capture has warm fragments to freeze when a rebuild
    /// removes a presence-managed child), with its scroll content inline:
    /// overlay trees never join the main tree's scroll content-layer cache.
    pub(crate) fn generate_clipped_scene_for_overlay(
        &mut self,
        state: &crate::layout::InteractionContext,
        alpha: f32,
    ) -> crate::layout::SceneOutput {
        self.generate_cached_scene(
            state,
            alpha,
            crate::layout::types::ScrollContent::Inline,
            &std::collections::HashSet::new(),
        )
    }

    /// Generates the complete scene (quads + text) from a single tree traversal.
    ///
    /// Producing both in one walk halves the tree traversals, layout lookups, and
    /// effective-style computations versus generating clipped quads and
    /// positioned text in two separate passes.
    pub fn generate_clipped_scene(
        &mut self,
        state: &crate::layout::InteractionContext,
        alpha: f32,
    ) -> crate::layout::SceneOutput {
        self.generate_clipped_scene_with_cache(state, alpha, &std::collections::HashSet::new())
    }

    /// Generates the complete scene, skipping scroll containers with valid caches.
    ///
    /// `cached_scroll_keys` contains keys of scroll containers whose content layer
    /// RTT is still valid. Their subtrees are skipped entirely — the compositor
    /// will blit the cached texture instead.
    ///
    /// Uses scene fragment caching: keyed subtrees whose style and interaction
    /// state haven't changed since the previous frame reuse their cached scene
    /// output, skipping subtree traversal entirely.
    pub fn generate_clipped_scene_with_cache(
        &mut self,
        state: &crate::layout::InteractionContext,
        alpha: f32,
        cached_scroll_keys: &std::collections::HashSet<String>,
    ) -> crate::layout::SceneOutput {
        self.generate_cached_scene(
            state,
            alpha,
            crate::layout::types::ScrollContent::Layered,
            cached_scroll_keys,
        )
    }

    /// Populates the scene-fragment cache for the main tree and every active
    /// overlay tree without submitting GPU draw calls.
    ///
    /// Headless CPU harnesses call this once per frame so presence exit ghosts
    /// and shared-element morphs capture frozen fragments identically to the
    /// live GPU frame loop.
    pub fn warm_scene_caches(&mut self, state: &crate::layout::InteractionContext) {
        let empty = std::collections::HashSet::new();
        let _ = self.generate_clipped_scene_with_cache(state, 1.0, &empty);
        for overlay in self.overlays_mut() {
            let _ = overlay.tree.generate_clipped_scene_for_overlay(state, 1.0);
        }
    }

    /// The fragment-cached walk, drawing caching scroll containers' content
    /// as `scroll_content` says.
    fn generate_cached_scene(
        &mut self,
        state: &crate::layout::InteractionContext,
        alpha: f32,
        scroll_content: crate::layout::types::ScrollContent,
        cached_scroll_keys: &std::collections::HashSet<String>,
    ) -> crate::layout::SceneOutput {
        // Continuous animations are time-dependent: their cached output is stale
        // every frame. During rebuilds, `record_visual_hashes` calls `force_dirty`
        // for these keys — but on frames without a rebuild (no Signal change),
        // nothing marks them dirty. Re-dirty them here so animated subtrees
        // regenerate every frame regardless of whether a rebuild occurred.
        self.scene_cache.force_dirty_animated();

        // Detect interaction state changes since last frame
        self.scene_cache.detect_interaction_changes(state);

        // Settle re-render: fragments bake positions from the interpolated
        // scroll offset at generation time. When this frame's interpolated
        // offset differs from what a container's fragments were baked with —
        // during motion, and once more on the first frame after motion stops
        // (in-motion renders at alpha < 1 rest short of the final offset) —
        // those fragments must regenerate. Without this, the frame after a
        // scroll settles replays content frozen at the last in-motion
        // position, forever.
        //
        // Containers served from the content-layer cache this frame are left
        // untouched: their subtrees are skipped (fragments aren't consulted)
        // and their `baked` offset must keep describing what the fragments
        // actually hold — the canonical render offset — so that when the
        // container falls out of coverage, the mismatch regenerates them.
        let stale_scrolled: Vec<ViewId> = self
            .scroll_views_with_unbaked_offsets(alpha)
            .into_iter()
            .filter(|id| {
                !self
                    .key_for_view_id(*id)
                    .is_some_and(|key| cached_scroll_keys.contains(key))
            })
            .collect();
        for id in &stale_scrolled {
            self.invalidate_scene_cache_for_view(*id);
        }
        for id in stale_scrolled {
            if let Some(off) = self.scroll_offsets.get_mut(&id) {
                off.baked = Some(off.interpolate(alpha));
            }
        }

        // Take scene cache to avoid borrow conflicts (self is borrowed by
        // the scene generation which reads layout/style data from ViewTree)
        let mut scene_cache = std::mem::take(&mut self.scene_cache);
        scene_cache.begin_scene_pass();

        let result = crate::layout::view_tree_scene::generate_clipped_scene(
            self,
            state,
            alpha,
            scroll_content,
            cached_scroll_keys,
            Some(&mut scene_cache),
        );

        // Dirty keys have been consumed — clear for the next frame
        scene_cache.clear_dirty();
        self.scene_cache = scene_cache;
        self.scroll_offsets_changed = false;
        self.content_changed_after_rebuild = false;
        self.content_changed_keys.clear();
        self.scale_changed_keys.clear();
        self.offset_only_transform_keys.clear();
        self.viewport_resized = false;
        self.content_changed_global = false;
        result
    }

    /// Regenerates one keyed subtree's scene fragment in place — the
    /// subtree-scoped counterpart of
    /// [`generate_clipped_scene_with_cache`](Self::generate_clipped_scene_with_cache):
    /// the same walk and the same dirty bookkeeping, bounded to `key`.
    /// Ancestors on the root→target path contribute traversal context (clip
    /// chain, scale, opacity, camera, text color) but neither replay from nor
    /// write to the cache; off-path siblings are skipped entirely; the target
    /// subtree runs the normal cache gates and re-inserts its fragment with a
    /// fresh generation stamp. A clean (non-dirty) target replays and inserts
    /// nothing, so calling this on static content costs one path walk.
    ///
    /// Screen-synced shared-element morphs call this per tick to keep an
    /// animated hero's endpoint fragment live during the flight: screen trees
    /// render through the uncached path, which never rewrites their fragment
    /// caches, so without it both frozen endpoints stutter (§5.3). The
    /// per-frame scroll-settle bookkeeping of the tree-wide entry point is
    /// deliberately absent — this refreshes content in a laid-out, non-
    /// scrolling tree, it is not a frame pipeline.
    ///
    /// Returns `false` when `key` has no laid-out view in this tree.
    pub(in crate::layout) fn generate_scoped_fragment(
        &mut self,
        key: &str,
        state: &crate::layout::InteractionContext,
        alpha: f32,
    ) -> bool {
        let Some(target) = self.find_view_by_key(key) else {
            return false;
        };
        let Some(indices) = self.view_paths.get(&target) else {
            return false;
        };
        let mut path = std::collections::HashSet::new();
        let mut view = &self.root;
        path.insert(view.id());
        for &i in indices {
            let Some(child) = view.children.get(i) else {
                return false;
            };
            view = child;
            path.insert(view.id());
        }
        self.scene_cache.force_dirty_animated();
        self.scene_cache.detect_interaction_changes(state);
        let mut scene_cache = std::mem::take(&mut self.scene_cache);
        let scope = crate::layout::view_tree_scene::ScopedTarget { path, target };
        crate::layout::view_tree_scene::generate_scoped_fragment(
            self,
            state,
            alpha,
            &scope,
            &mut scene_cache,
        );
        scene_cache.clear_dirty();
        self.scene_cache = scene_cache;
        true
    }

    /// Whether `key`'s subtree contains a continuous animation (see
    /// [`SceneCache::key_has_animated_content`](crate::layout::scene_cache::SceneCache::key_has_animated_content)).
    /// Screen-synced morphs use this to skip the scoped refresh for static
    /// heroes entirely.
    pub(in crate::layout) fn key_has_animated_content(&self, key: &str) -> bool {
        self.scene_cache.key_has_animated_content(key)
    }

    /// Takes the pending request to bring a view into the visible region —
    /// the key of the view an assistive technology asked for
    /// ([`AccessibilityAction::Reveal`](crate::a11y::AccessibilityAction)).
    ///
    /// Scroll position belongs to whoever drives it: an app's own signals, or
    /// lumina-ui's scroll registry. So a reveal is a request rather than
    /// something the tree does, and the frame loop performs it — the geometry
    /// is [`reveal_delta`](crate::layout::reveal_delta) and the containers to adjust
    /// are [`scroll_ancestors_of_key`](Self::scroll_ancestors_of_key).
    /// Drain it once per frame; a request nobody takes is dropped on the next.
    pub fn take_reveal_request(&mut self) -> Option<std::borrow::Cow<'static, str>> {
        self.reveal_request.take()
    }

    /// Returns the rebuild counter, incremented on each `set_root()` call.
    ///
    /// Used by content layer caching to detect when scroll container content
    /// has changed. All content changes (style, children, text) flow through
    /// Signal-driven rebuilds that call `set_root()`.
    #[inline]
    pub fn rebuild_counter(&self) -> u64 {
        self.rebuild_counter
    }

    /// Returns the content epoch for a keyed subtree (such as a cached scroll
    /// container): advances on whole-tree rebuilds or when `patch_subtree`
    /// touches this key, an ancestor, or a descendant, while staying unchanged
    /// when unrelated sibling components patch.
    pub fn content_epoch_for_key(&self, key: &str) -> u64 {
        self.key_content_epochs
            .get(key)
            .copied()
            .unwrap_or(0)
            .max(self.global_content_epoch)
    }

    /// Returns true if any view in the current tree has a [`ContinuousAnimation`](crate::api::ContinuousAnimation).
    ///
    /// Used by the renderer to bypass content layer caches when time-dependent
    /// animations (rotation, pulse, breathe) are present — these change every
    /// frame without triggering a view tree rebuild.
    #[inline]
    pub fn has_continuous_animations(&self) -> bool {
        !self.live_content.continuous_animations.is_empty()
    }

    /// Returns true if any view in the current tree shows a foreign texture.
    ///
    /// Its producer redraws it without the tree knowing, so a content cache
    /// holding it would freeze it: the renderer bypasses them all.
    #[inline]
    pub fn has_foreign_textures(&self) -> bool {
        !self.live_content.foreign_textures.is_empty()
    }

    /// Returns true if any overlay still owes frames to its entry or exit
    /// animation — i.e. its progress hasn't reached the resting target.
    ///
    /// This includes overlays that were just inserted this frame (progress
    /// starts at `0.0`, target will be `1.0` once `update_overlay_animations`
    /// runs). Without checking this from the frame scheduler, a newly-resolved
    /// overlay (e.g. a context menu opened by right-click) would render at
    /// opacity 0 on its first frame, and no further frame would be requested
    /// until the next external input event arrived. An overlay under an
    /// interactive dismiss drag always owes a frame — the pin (or the pending
    /// release decision) is applied by `update_overlay_animations`, even when
    /// progress happens to sit at a resting value.
    pub fn has_pending_overlay_animation(&self) -> bool {
        const EPSILON: f32 = 1e-3;
        self.overlays.iter().any(|o| {
            if o.interactive_dismiss.is_some() {
                return true;
            }
            if o.is_closing {
                // Any closing overlay still in `self.overlays` owes at least
                // one `update_overlay_animations` pass to finish its exit
                // spring and/or be removed — even if it was closed at
                // `animation_progress == 0.0` before its first entry tick.
                true
            } else {
                o.animation_progress < 1.0 - EPSILON
            }
        })
    }

    /// Clears the scene cache's dirty key set.
    ///
    /// In production, this happens implicitly at the end of every frame
    /// when `generate_clipped_scene` consumes the dirty set for cache
    /// invalidation and then calls `clear_dirty`. Custom event loops or
    /// headless harnesses that call [`patch_subtree`](Self::patch_subtree)
    /// without rendering must call this explicitly once per simulated
    /// frame — otherwise `dirty_keys` accumulates entries from the
    /// initial build and `propagate_rebuild_dirty` walks the entire
    /// stale set on every subsequent patch, producing an O(tree)
    /// artifact that doesn't exist in real frame loops.
    pub fn clear_scene_cache_dirty(&mut self) {
        self.scene_cache.clear_dirty();
    }

    /// Returns true if any scroll offset has changed since the last scene
    /// generation.
    ///
    /// This is a *frame-scheduling* signal, not a cache-validity one: scroll
    /// frames served entirely from the content-layer cache (a moving blit,
    /// zero fresh quad groups) still need to be rendered and presented. OR
    /// this into your `ActivityState::needs_frame` inputs so a scroll that
    /// changes nothing but an offset still schedules a frame. Cache validity
    /// itself is per container — see
    /// [`Compositor::valid_content_layer_keys_for_frame`](crate::compositor::Compositor::valid_content_layer_keys_for_frame).
    #[inline]
    pub fn scroll_offsets_changed(&self) -> bool {
        self.scroll_offsets_changed
    }

    /// Returns true if cached scroll content layers must not be served this
    /// frame — some per-frame update would make the cached texture differ
    /// from a fresh render.
    ///
    /// This is the renderer's single bypass decision for the content-layer
    /// cache, combining every signal that changes effective styles or
    /// positions without a tree rebuild:
    ///
    /// * interaction springs in motion ([`InteractionContext::is_animating`](crate::layout::InteractionContext::is_animating))
    /// * a size transition moving the layout
    ///   ([`ViewTree::has_animating_sizes`])
    /// * an interaction state flip this frame
    ///   ([`InteractionContext::state_changed`](crate::layout::InteractionContext::state_changed)) — the only observable signal
    ///   for instant transitions, which snap before any spring is seen moving
    /// * ripples or reveals in flight
    ///   ([`InteractionContext::has_active_ripples_or_reveals`](crate::layout::InteractionContext::has_active_ripples_or_reveals)) — time-driven,
    ///   never reported by `is_animating`
    /// * time-driven continuous animations (rotate/pulse/breathe) anywhere in
    ///   the tree
    /// * presence (enter/exit/FLIP) animations in progress
    /// * a content change made after the rebuild
    ///   (`ViewTree::record_content_change_after_rebuild`) — a resolved
    ///   image texture, a node transform, a scroll-timeline progress flip
    ///
    /// Scroll motion is deliberately absent: cache validity is per container
    /// (offset within recorded coverage — see
    /// `ContentLayerCache::valid_keys_for_frame`), so scrolling one container
    /// doesn't invalidate the others, and scrolling within coverage doesn't
    /// re-render at all.
    pub fn should_bypass_content_caches(&self, state: &crate::layout::InteractionContext) -> bool {
        state.is_animating()
            || self.has_animating_sizes()
            || state.state_changed()
            || state.has_active_ripples_or_reveals()
            || self.has_continuous_animations()
            || self.has_foreign_textures()
            || self.has_active_presence(state)
            || self.content_changed_after_rebuild
    }

    /// Computes per-container content-layer cache quiescence for this frame.
    ///
    /// Unlike [`should_bypass_content_caches`](Self::should_bypass_content_caches),
    /// keyed interaction animations, state flips, ripples/reveals, and
    /// post-rebuild node transforms only mark the scroll container(s) that
    /// intersect those keys as non-quiescent, allowing untouched sibling scroll
    /// containers to keep serving from their cached textures.
    pub(crate) fn content_cache_quiescence(
        &self,
        state: &crate::layout::InteractionContext,
    ) -> ContentCacheQuiescence {
        // Overlay-only size animations and overlay presence ghosts render in
        // separate overlay trees and never modify main-tree scroll containers.
        if self.sizes_in_motion || !self.presence_ghosts.is_empty() || self.content_changed_global {
            return ContentCacheQuiescence::NoneQuiescent;
        }
        let mut interaction_keys = std::collections::HashSet::new();
        if !state.collect_dirty_content_keys(&mut interaction_keys) {
            return ContentCacheQuiescence::NoneQuiescent;
        }
        let mut content_keys = self.content_changed_keys.clone();
        if state.has_animating_presence() {
            let mut presence_keys = std::collections::HashSet::new();
            state.collect_animating_presence_keys(&mut presence_keys);
            for key in presence_keys {
                if self.find_view_by_key(&key).is_some() {
                    content_keys.insert(key);
                }
            }
        }
        let mut live_scroll_keys = std::collections::HashSet::new();
        if self.has_continuous_animations() || self.has_foreign_textures() {
            for &live_id in self
                .live_content
                .continuous_animations
                .iter()
                .chain(self.live_content.foreign_textures.iter())
            {
                self.collect_scroll_containers_for_live_view(live_id, &mut live_scroll_keys);
            }
        }
        if interaction_keys.is_empty() && content_keys.is_empty() && live_scroll_keys.is_empty() {
            return ContentCacheQuiescence::AllQuiescent;
        }
        ContentCacheQuiescence::DirtyKeys {
            interaction_keys,
            content_keys,
            offset_only_transform_keys: self.offset_only_transform_keys.clone(),
            live_scroll_keys,
        }
    }

    /// Records every cached scroll container whose subtree contains `live_id`
    /// or sits inside `live_id`'s own subtree.
    fn collect_scroll_containers_for_live_view(
        &self,
        live_id: ViewId,
        out: &mut std::collections::HashSet<String>,
    ) {
        let Some(path) = self.view_paths.get(&live_id) else {
            return;
        };
        let mut cursor = &self.root;
        let mut pending: Vec<String> = Vec::new();
        let record_if_scroll = |view: &View, list: &mut Vec<String>| {
            if view.style.overflow == crate::api::Overflow::Scroll
                && view.style.cache_scroll_content
                && let Some(key) = view
                    .key
                    .as_deref()
                    .or_else(|| self.key_for_view_id(view.id()))
            {
                list.push(key.to_string());
            }
        };
        record_if_scroll(cursor, &mut pending);
        for &idx in path {
            let Some(next) = cursor.children.get(idx) else {
                return;
            };
            cursor = next;
            if cursor.style.exclude_from_scroll_cache {
                // Live content inside an excluded subtree renders in the main
                // pass, not inside any ancestor scroll container's RTT.
                pending.clear();
            }
            record_if_scroll(cursor, &mut pending);
        }
        out.extend(pending);
        if !cursor.children.is_empty() {
            let mut stack: Vec<&View> = cursor.children.iter().collect();
            while let Some(v) = stack.pop() {
                if v.style.overflow == crate::api::Overflow::Scroll
                    && v.style.cache_scroll_content
                    && let Some(key) = v.key.as_deref().or_else(|| self.key_for_view_id(v.id()))
                {
                    out.insert(key.to_string());
                }
                stack.extend(v.children.iter());
            }
        }
    }

    /// Returns whether scroll container `container_key` is quiescent on this
    /// frame under `quiescence`.
    pub(crate) fn is_scroll_container_quiescent(
        &self,
        container_key: &str,
        quiescence: &ContentCacheQuiescence,
        state: &crate::layout::InteractionContext,
    ) -> bool {
        match quiescence {
            ContentCacheQuiescence::AllQuiescent => true,
            ContentCacheQuiescence::NoneQuiescent => false,
            ContentCacheQuiescence::DirtyKeys {
                interaction_keys,
                content_keys,
                offset_only_transform_keys,
                live_scroll_keys,
            } => {
                if live_scroll_keys.contains(container_key) {
                    return false;
                }
                for key in content_keys {
                    if self.key_bakes_into_scroll_container(key, container_key) {
                        return false;
                    }
                    if (key == container_key
                        || self.key_is_strict_descendant_of(container_key, key))
                        && !offset_only_transform_keys.contains(key)
                    {
                        return false;
                    }
                }
                for key in interaction_keys {
                    if key == container_key
                        || self.key_bakes_into_scroll_container(key, container_key)
                    {
                        return false;
                    }
                    if self.key_is_strict_descendant_of(container_key, key)
                        && (state.key_has_visual_state(key)
                            || self.key_has_interactive_or_keyframes(key))
                    {
                        return false;
                    }
                }
                true
            }
        }
    }

    /// Returns true if the view keyed `key` sits strictly inside the subtree of
    /// `ancestor_key`, using exact `view_paths` prefix matching (independent of
    /// whether `scene_cache` cached the leaf) with a `scene_cache` fallback for
    /// keys removed from the current tree.
    pub(crate) fn key_is_strict_descendant_of(&self, key: &str, ancestor_key: &str) -> bool {
        if let (Some(id), Some(anc_id)) = (
            self.find_view_by_key(key),
            self.find_view_by_key(ancestor_key),
        ) && let (Some(path), Some(anc_path)) =
            (self.view_paths.get(&id), self.view_paths.get(&anc_id))
        {
            return path.len() > anc_path.len() && path.starts_with(anc_path);
        }
        self.scene_cache.key_has_strict_ancestor(key, ancestor_key)
    }

    /// Returns true if `id` sits strictly inside `container_key`'s subtree and
    /// no view from `container_key`'s child down to `id` (inclusive) opts out
    /// of ancestor scroll caching via [`Style::exclude_from_scroll_cache`].
    pub(crate) fn view_bakes_into_scroll_container(&self, id: ViewId, container_key: &str) -> bool {
        let Some(anc_id) = self.find_view_by_key(container_key) else {
            return false;
        };
        let (Some(path), Some(anc_path)) = (self.view_paths.get(&id), self.view_paths.get(&anc_id))
        else {
            return self.view_is_strict_descendant_of(id, container_key);
        };
        if path.len() <= anc_path.len() || !path.starts_with(anc_path) {
            return false;
        }
        let Some(mut cursor) = view_at_in(&self.root, &self.view_paths, anc_id) else {
            return false;
        };
        for &idx in &path[anc_path.len()..] {
            let Some(child) = cursor.children.get(idx) else {
                return false;
            };
            if child.style.exclude_from_scroll_cache {
                return false;
            }
            cursor = child;
        }
        true
    }

    /// Keyed counterpart of [`view_bakes_into_scroll_container`](Self::view_bakes_into_scroll_container),
    /// falling back to `scene_cache` ancestry when `key` is no longer in the tree.
    pub(crate) fn key_bakes_into_scroll_container(&self, key: &str, container_key: &str) -> bool {
        match self.find_view_by_key(key) {
            Some(id) => self.view_bakes_into_scroll_container(id, container_key),
            None => self.scene_cache.key_has_strict_ancestor(key, container_key),
        }
    }

    /// Returns true if the view keyed `key` declares interactive styles or
    /// scroll keyframes (so a state flip on it could cascade opacity/scale
    /// into a descendant scroll container).
    fn key_has_interactive_or_keyframes(&self, key: &str) -> bool {
        let Some(id) = self.find_view_by_key(key) else {
            return false;
        };
        view_at_in(&self.root, &self.view_paths, id)
            .is_some_and(|v| v.interactive_styles().is_some() || v.has_scroll_timeline())
    }

    /// Returns the views whose scroll offsets differ from what the last
    /// generated scene was baked with, at this frame's interpolation `alpha`.
    ///
    /// This is the level check behind both the settle re-render (fragments
    /// baked at a stale offset regenerate) and per-container cache validity
    /// (a cached container with a *descendant* in this set holds stale
    /// content — decision 5: descendant offsets are content). Empty at steady
    /// state.
    pub(crate) fn scroll_views_with_unbaked_offsets(&self, alpha: f32) -> Vec<ViewId> {
        self.scroll_offsets
            .iter()
            .filter(|(_, off)| off.baked != Some(off.interpolate(alpha)))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Returns true if the view's scroll offset is at rest — no
    /// interpolation in flight (`prev == current`, so the interpolated
    /// offset equals the target at any alpha). Views that never scrolled
    /// rest at the origin.
    pub(crate) fn scroll_offset_at_rest(&self, id: ViewId) -> bool {
        self.scroll_offsets
            .get(&id)
            .is_none_or(|o| o.prev == o.current)
    }

    /// Reverse lookup: the stable key of the view with this id, if any.
    pub(crate) fn key_for_view_id(&self, id: ViewId) -> Option<&str> {
        self.key_to_id
            .iter()
            .find(|&(_, &vid)| vid == id)
            .map(|(k, _)| k.as_ref())
    }

    /// Returns true if the view sits strictly inside the subtree of the view
    /// keyed `container_key` (the container itself doesn't count).
    ///
    /// Uses the keyed-ancestor chain recorded during the last scene
    /// generation; structural changes rebuild the tree and invalidate caches
    /// by epoch before anyone asks.
    pub(crate) fn view_is_strict_descendant_of(&self, id: ViewId, container_key: &str) -> bool {
        self.key_for_view_id(id)
            .is_some_and(|key| self.scene_cache.key_has_strict_ancestor(key, container_key))
    }

    /// Returns true if `key`'s keyed-ancestor chain passes through
    /// `ancestor_key` (strictly above it).
    pub(crate) fn key_has_strict_ancestor(&self, key: &str, ancestor_key: &str) -> bool {
        self.scene_cache.key_has_strict_ancestor(key, ancestor_key)
    }

    /// Computes the effective style for a view using external interaction state.
    ///
    /// This applies style overrides in precedence order:
    /// selected → hover → focused → pressed → disabled
    ///
    /// Each override is interpolated by its animation progress (0.0 to 1.0).
    /// Animation state is looked up from the provided [`InteractionContext`]
    /// using the view's stable key.
    ///
    /// Used by `generate_animated_quads` and related methods.
    pub(crate) fn compute_effective_style(
        &self,
        view: &View,
        state: &crate::layout::InteractionContext,
    ) -> Style {
        let mut style = self
            .style_overrides(view, state)
            .unwrap_or_else(|| view.style.clone());
        style.resolve_logical_visual_edges_in_place(self.resolved_direction(view.id()));
        style
    }

    /// [`compute_effective_style`](Self::compute_effective_style), or `None`
    /// when no override applies to `view` and its own style is the effective
    /// one, so a caller that only reads the style can borrow it.
    pub(crate) fn style_overrides(
        &self,
        view: &View,
        state: &crate::layout::InteractionContext,
    ) -> Option<Style> {
        let dir = self.resolved_direction(view.id());
        let mut style: Option<Style> = None;

        // Cross-rebuild base-style transition sits at the very bottom so
        // scroll keyframes and interactive overrides (hover/pressed/focused/
        // selected) still layer cleanly on top.
        if let Some(key) = view.get_key()
            && let Some((from, t)) = state.active_style_transition(key)
        {
            let target_text_color = view.text_content.as_ref().and_then(|tc| tc.color);
            style = Some(from.blend_into_for(&view.style, target_text_color, t, dir));
        }

        // Scroll keyframes sit at the lowest precedence: a hover highlight
        // still wins on a parallax card.
        if let Some(frames) = view.scroll_keyframes.as_deref()
            && let Some(key) = view.get_key()
            && let Some(t) = state.scroll_progress(key)
        {
            style = Some(frames.apply(style.as_ref().unwrap_or(&view.style), t));
        }

        // If view has interactive styles and a stable key, look up animation from external state
        if let Some(interactive) = &view.interactive
            && let Some(key) = view.get_key()
            && let Some(anim_state) = state.get_animation(key)
        {
            // Value-driven override first (lowest precedence), then the
            // states in CSS-specificity order: later overrides earlier. The
            // relative adjustments are overridden the same way, so they fold
            // as values and land once, on the style the states resolve.
            let state_order = [
                crate::api::InteractionState::Selected,
                crate::api::InteractionState::Hover,
                crate::api::InteractionState::Focused,
                crate::api::InteractionState::Pressed,
                crate::api::InteractionState::Disabled,
            ];
            let overrides =
                std::iter::once((interactive.value.as_ref(), anim_state.value.position())).chain(
                    state_order.into_iter().map(|s| {
                        (
                            interactive.style_for_state(s),
                            anim_state.spring(s).position(),
                        )
                    }),
                );
            let mut adjustments = Adjustments::NONE;
            for (over, t) in overrides {
                if t == 0.0 {
                    continue;
                }
                if let Some(over) = over {
                    style = Some(
                        style
                            .as_ref()
                            .unwrap_or(&view.style)
                            .with_override_values_for(over, t, dir),
                    );
                    adjustments = adjustments.then(over, t);
                }
            }
            if let Some(style) = style.as_mut() {
                adjustments.apply(style);
            }
        }

        // Apply drag_over_style when a valid drag is hovering over this drop target
        if let Some(key) = view.get_key()
            && state.is_drag_over(key)
            && let Some(dc) = view.drag_config()
            && let Some(ref drag_over_style) = dc.drag_over_style
        {
            style = Some(style.as_ref().unwrap_or(&view.style).apply_override_for(
                drag_over_style,
                1.0,
                dir,
            ));
        }

        style
    }
}
