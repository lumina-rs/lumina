//! Overlay management, screen transitions, and shared-element transitions on [`ViewTree`](super::ViewTree).

use super::*;

impl ViewTree {
    // ==========================================================================
    // Overlay Management
    // ==========================================================================

    /// Sets the overlay resolver for automatic overlay discovery.
    ///
    /// Once set, overlays are managed automatically during layout:
    /// - [`compute_layout_with_text`](Self::compute_layout_with_text) calls the resolver
    ///   to discover overlay registrations in the view tree
    /// - The resolver creates [`OverlayLayer`]s for visible overlays
    /// - Overlay layers are stored and rendered above the main tree
    ///
    /// Pass `None` to disable automatic overlay management.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // One-time setup (typically in app initialization)
    /// tree.set_overlay_resolver(Some(Box::new(lumina_ui::StandardResolver)));
    ///
    /// // Now overlays work automatically
    /// tree.set_root(build_ui());  // Contains Modal::new().build()
    /// tree.compute_layout_with_text(w, h, &mut measurer)?;  // Discovers & creates overlays
    /// ```
    pub fn set_overlay_resolver(&mut self, resolver: Option<Box<dyn OverlayResolver>>) {
        self.overlay_resolver = resolver;
    }

    /// Returns a reference to the current overlay resolver, if any.
    pub fn overlay_resolver(&self) -> Option<&dyn OverlayResolver> {
        self.overlay_resolver.as_deref()
    }

    /// Adds or replaces an overlay layer.
    ///
    /// If a layer with the same key already exists, it is replaced.
    /// New layers are added at the end (rendered on top).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let modal_tree = ViewTree::new(dialog_content)?;
    /// tree.set_overlay(OverlayLayer::new("my-modal", modal_tree).as_modal(0.5));
    /// ```
    pub fn set_overlay(&mut self, mut layer: OverlayLayer) {
        // An overlay's text resolves against the tokens of the tree it sits
        // over; resolvers build overlay trees fresh, at the default tokens.
        layer.tree.set_design_tokens(self.design_tokens);
        // A child cannot exist without its parent: a registration that
        // outlived the content it sat in still declares a layer, and that
        // layer must not come back on its own.
        if let Some(p) = layer.parent.as_deref()
            && !self.overlays.iter().any(|o| o.key == p)
        {
            if let Some(pos) = self.overlays.iter().position(|o| o.key == layer.key) {
                let stale = self.overlays.remove(pos);
                self.absorb_dropped_overlay_presence(&stale.tree);
            }
            return;
        }
        // Overlays render into the same framebuffer as this tree, so they
        // share its device pixel grid. Resolvers build overlay trees fresh
        // (scale factor at its 1.0 default), and without the real scale the
        // settled-offset snap in `effective_render_transform` and the
        // per-subtree device-pixel snap would round to the wrong grid.
        layer.tree.set_scale_factor(self.scale_factor);
        // Check if layer with this key exists
        if let Some(pos) = self.overlays.iter().position(|o| o.key == layer.key) {
            // Note: Interaction state is managed externally via InteractionContext,
            // so it persists automatically across overlay tree rebuilds.

            // Preserve overlay animation state
            layer.animation_spring = self.overlays[pos].animation_spring.clone();
            layer.animation_progress = self.overlays[pos].animation_progress;
            layer.is_closing = self.overlays[pos].is_closing;

            // Transfer pointer event state from old tree to new tree via key mapping.
            // Without this, press_owner is lost on rebuild and clicks never fire.
            let old_tree = &self.overlays[pos].tree;
            if let Some(owner) = old_tree.press_owner
                && let Some(key) = Self::find_key_for_id(&old_tree.key_to_id, owner.view)
                && let Some(&view) = layer.tree.key_to_id.get(&key)
            {
                layer.tree.press_owner =
                    Some(crate::layout::view_tree_events::PressOwner { view, ..owner });
            }
            layer.tree.press_feedback = old_tree.press_feedback.clone();
            layer.tree.pending_touch_focus = old_tree.pending_touch_focus.clone();
            layer.tree.scroll_latch = old_tree.scroll_latch.clone();
            if let Some(old_id) = old_tree.captured_view
                && let Some(key) = Self::find_key_for_id(&old_tree.key_to_id, old_id)
                && let Some(&new_id) = layer.tree.key_to_id.get(&key)
            {
                layer.tree.captured_view = Some(new_id);
            }

            // Transfer click counting state
            layer.tree.click_count = old_tree.click_count;
            layer.tree.last_click_time = old_tree.last_click_time;
            layer.tree.last_click_pos = old_tree.last_click_pos;
            layer.tree.last_click_button = old_tree.last_click_button;

            // Transfer the armed/active pan gesture the same way as
            // captured_view. Overlay trees are rebuilt every frame, so
            // without this a swipe on an overlay surface (sheet dismiss) is
            // disarmed one frame after it begins. A pan whose view has no key
            // in the new tree is dropped — its handler is unreachable.
            if let Some(mut pan) = self.overlays[pos].tree.pan_interaction.take() {
                let old_keys = &self.overlays[pos].tree.key_to_id;
                let survived = pan.remap_view_id(|old_id| {
                    let key = Self::find_key_for_id(old_keys, old_id)?;
                    let &new_id = layer.tree.key_to_id.get(&key)?;
                    Some(new_id)
                });
                if survived {
                    layer.tree.pan_interaction = Some(pan);
                }
            }

            // Migrate in-flight presence exit ghosts and size-transition springs
            // so a resolver rebuilding the overlay tree each frame doesn't drop
            // exits or reset layout springs mid-animation, along with any exit
            // records the interaction context hasn't drained yet.
            layer.tree.presence_ghosts =
                std::mem::take(&mut self.overlays[pos].tree.presence_ghosts);
            layer.tree.presence_exited_keys =
                std::mem::take(&mut self.overlays[pos].tree.presence_exited_keys);
            layer.tree.size_springs = std::mem::take(&mut self.overlays[pos].tree.size_springs);
            layer.tree.sizes_in_motion = self.overlays[pos].tree.sizes_in_motion;
            layer.tree.layout_viewport = self.overlays[pos].tree.layout_viewport;
            layer.tree.motion_preference = self.motion_preference;

            // A replacement tree is this overlay's rebuild — the resolver
            // builds fresh content every resolve, so `set_root` (where main
            // trees capture exits) never runs here. Detect presence children
            // that vanish across the swap and freeze their ghosts from the
            // outgoing tree's still-warm scene cache.
            layer
                .tree
                .capture_presence_exits_from(&self.overlays[pos].tree);

            self.overlays[pos] = layer;
        } else {
            layer.tree.motion_preference = self.motion_preference;
            // A child goes directly above its parent's subtree, so it paints
            // over the parent and under anything opened later; a top-level
            // layer sorts by z-index (stable: equal z keeps insertion order).
            let insert_pos = match layer
                .parent
                .as_deref()
                .and_then(|p| self.overlay_subtree_end(p))
            {
                Some(end) => end,
                None => {
                    let z = layer.z_index;
                    self.overlays
                        .iter()
                        .position(|o| o.z_index > z)
                        .unwrap_or(self.overlays.len())
                }
            };
            self.overlays.insert(insert_pos, layer);
        }
        self.overlays_need_text_layout = true;
    }

    /// The index just past `parent_key` and every layer descending from it,
    /// or `None` when no such layer exists.
    fn overlay_subtree_end(&self, parent_key: &str) -> Option<usize> {
        let start = self.overlays.iter().position(|o| o.key == parent_key)?;
        let mut end = start + 1;
        while end < self.overlays.len()
            && self.overlay_descends_from(&self.overlays[end], parent_key)
        {
            end += 1;
        }
        Some(end)
    }

    fn overlay_descends_from(&self, layer: &OverlayLayer, ancestor: &str) -> bool {
        // Any acyclic parent chain has at most `self.overlays.len()` hops;
        // bounding the walk by the active overlay count handles arbitrary
        // nesting depth while still terminating on a parent cycle.
        let mut parent = layer.parent.as_deref();
        for _ in 0..self.overlays.len() {
            match parent {
                Some(p) if p == ancestor => return true,
                Some(p) => {
                    parent = self
                        .overlays
                        .iter()
                        .find(|o| o.key == p)
                        .and_then(|o| o.parent.as_deref());
                }
                None => return false,
            }
        }
        false
    }

    /// Drops every layer whose parent layer is gone. A child rides its parent
    /// out and must not outlive it.
    pub(super) fn drop_orphaned_overlays(&mut self) {
        loop {
            let keys: HashSet<String> = self.overlays.iter().map(|o| o.key.clone()).collect();
            let Some(index) = self
                .overlays
                .iter()
                .position(|o| o.parent.as_ref().is_some_and(|p| !keys.contains(p)))
            else {
                return;
            };
            let layer = self.overlays.remove(index);
            self.absorb_dropped_overlay_presence(&layer.tree);
        }
    }

    /// Starts the exit animation for an overlay.
    ///
    /// The overlay will animate out according to its exit transition (or entry
    /// transition reversed) and be automatically removed when the animation
    /// completes. Use this for smooth dismissals.
    ///
    /// Returns `true` if the overlay was found and closing started, `false` if
    /// not found or already closing.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Start smooth close animation
    /// tree.close_overlay("my-modal");
    /// // Overlay will be removed automatically after animation completes
    /// ```
    pub fn close_overlay(&mut self, key: &str) -> bool {
        if let Some(overlay) = self.overlays.iter_mut().find(|o| o.key == key)
            && !overlay.is_closing
        {
            overlay.is_closing = true;
            return true;
        }
        false
    }

    /// Removes an overlay immediately by key (no animation).
    ///
    /// Returns the removed layer if found, `None` otherwise.
    /// For animated removal, use [`close_overlay`](Self::close_overlay) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(removed) = tree.remove_overlay("my-modal") {
    ///     println!("Removed overlay: {}", removed.key);
    /// }
    /// ```
    pub fn remove_overlay(&mut self, key: &str) -> Option<OverlayLayer> {
        if let Some(pos) = self.overlays.iter().position(|o| o.key == key) {
            let layer = self.overlays.remove(pos);
            self.absorb_dropped_overlay_presence(&layer.tree);
            self.drop_orphaned_overlays();
            Some(layer)
        } else {
            None
        }
    }

    /// Returns mutable access to an overlay's ViewTree by key.
    ///
    /// This allows updating the overlay's content or transform without
    /// removing and re-adding the layer.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(tree) = tree.overlay_mut("my-modal") {
    ///     tree.set_root(updated_content)?;
    /// }
    /// ```
    pub fn overlay_mut(&mut self, key: &str) -> Option<&mut ViewTree> {
        self.overlays
            .iter_mut()
            .find(|o| o.key == key)
            .map(|o| &mut o.tree)
    }

    /// Returns a reference to an overlay layer by key.
    pub fn overlay(&self, key: &str) -> Option<&OverlayLayer> {
        self.overlays.iter().find(|o| o.key == key)
    }

    /// Returns an iterator over overlay layers in render order (back to front).
    ///
    /// # Example
    ///
    /// ```ignore
    /// for layer in tree.overlays() {
    ///     println!("Overlay: {} (blocks_pointer: {})", layer.key, layer.blocks_pointer);
    /// }
    /// ```
    pub fn overlays(&self) -> impl Iterator<Item = &OverlayLayer> {
        self.overlays.iter()
    }

    /// Mutable iterator over overlay layers in render order.
    ///
    /// The renderer walks this to generate each overlay tree's scene through
    /// the tree's own persistent scene cache (which needs `&mut`).
    pub(crate) fn overlays_mut(&mut self) -> impl Iterator<Item = &mut OverlayLayer> {
        self.overlays.iter_mut()
    }

    /// Returns the number of active overlay layers.
    pub fn overlay_count(&self) -> usize {
        self.overlays.len()
    }

    /// Removes all overlay layers.
    pub fn clear_overlays(&mut self) {
        for layer in std::mem::take(&mut self.overlays) {
            self.absorb_dropped_overlay_presence(&layer.tree);
        }
    }

    // ==========================================================================
    // Screen Transitions
    // ==========================================================================

    /// Installs a screen transition, replacing any in-flight one.
    ///
    /// # Interruption policy
    ///
    /// If a transition is already running (e.g. a pop during a push, or rapid
    /// back-button mashing), the in-flight one is dropped and the new one starts
    /// from rest. The consumer is expected to have already committed the prior
    /// destination (a navigation stack mutates its own route stack before
    /// emitting the next transition), so the dropped transition's incoming
    /// screen is now represented by the new transition's `outgoing`. This
    /// coalesces bursts into clean steps and bounds the number of live offscreen
    /// trees to one transition at a time.
    pub fn begin_screen_transition(&mut self, mut transition: ScreenTransition) {
        // Screen-transition snapshots render into the same framebuffer as this
        // tree, so they must share its device pixel grid to prevent 1-2 px
        // rounding jumps on handoff.
        transition.outgoing.set_scale_factor(self.scale_factor);
        transition.incoming.set_scale_factor(self.scale_factor);
        // Derive trailing_sign from the resolved direction unless the caller
        // explicitly set it (via `.trailing_sign(...)` or direct field mutation).
        if !transition.has_explicit_trailing_sign() && transition.trailing_sign == 1.0 {
            let dir = if transition.incoming.root.style.direction.is_some() {
                transition.incoming.root_direction()
            } else if let Some(region) = transition.region {
                self.direction_for_region(region)
            } else {
                self.root_direction()
            };
            transition.trailing_sign = dir.trailing_sign();
        }
        // Auto-match shared elements between the two screens: tag views with
        // `transition_id` and navigation heroes just work — no second call.
        // The matched morphs ride the screen transition's own progress
        // (`MorphDriver::ScreenSync`), so the hero cannot drift from the push
        // it is riding. No-op under reduced motion or with nothing tagged.
        let transition = self.match_screen_shared_elements(transition);
        if let Some(prev) = self.screen_transition.replace(Box::new(transition)) {
            self.retired_screen_transition_keys
                .extend(prev.outgoing.key_to_id.keys().cloned());
            self.retired_screen_transition_keys
                .extend(prev.incoming.key_to_id.keys().cloned());
        }
    }

    /// Returns the in-flight screen transition, if any.
    ///
    /// Read by the renderer (to composite the two screens) and by a resolver's
    /// [`resolve_screen_transition`](super::OverlayResolver::resolve_screen_transition)
    /// (to detect completion before committing).
    pub fn screen_transition(&self) -> Option<&ScreenTransition> {
        self.screen_transition.as_deref()
    }

    /// Advances the in-flight screen transition's shared spring by `dt`.
    ///
    /// Call once per frame, beside
    /// [`update_overlay_animations`](Self::update_overlay_animations). Sets the
    /// transition's state to [`Completed`](crate::layout::TransitionState::Completed)
    /// — or [`Cancelled`](crate::layout::TransitionState::Cancelled) for an interactive
    /// release that chose cancel — once the spring settles. Returns `true`
    /// while a transition is animating (so the caller keeps redraws flowing),
    /// mirroring `update_overlay_animations`' contract. Returns `false` when
    /// there is no transition, it has already settled, or it is interactively
    /// held (pointer moves drive frames while a finger is down).
    pub fn update_screen_transition(&mut self, dt: f32) -> bool {
        match self.screen_transition.as_mut() {
            Some(transition) => transition.tick(dt),
            None => false,
        }
    }

    /// Drives an interactive screen transition's progress directly from a drag.
    ///
    /// Forwards to [`ScreenTransition::set_progress`]; a no-op when there is no
    /// transition or it is not interactively held. Applied by
    /// [`compute_layout_with_text`](Self::compute_layout_with_text) for
    /// [`ScreenTransitionResolution::Drive`].
    pub fn set_screen_transition_progress(&mut self, progress: f32) {
        if let Some(transition) = self.screen_transition.as_mut() {
            transition.set_progress(progress);
        }
    }

    /// Ends an interactive screen transition's drag with the finger's release
    /// velocity (progress-units/sec), handing progress off to the spring with
    /// [`DEFAULT_RELEASE_THRESHOLD`](crate::layout::DEFAULT_RELEASE_THRESHOLD).
    ///
    /// A no-op when there is no transition or it is not interactively held.
    /// Applied by [`compute_layout_with_text`](Self::compute_layout_with_text)
    /// for [`ScreenTransitionResolution::Release`].
    pub fn release_screen_transition(&mut self, velocity: f32) {
        if let Some(transition) = self.screen_transition.as_mut() {
            transition.release(velocity, DEFAULT_RELEASE_THRESHOLD);
        }
    }

    /// Removes and returns the screen transition slot.
    ///
    /// The consumer calls this after observing
    /// [`TransitionState::Completed`](crate::layout::TransitionState::Completed) and
    /// committing the destination as live main-tree content.
    pub fn clear_screen_transition(&mut self) -> Option<ScreenTransition> {
        // A screen-synced shared-element transition lives and dies with the
        // screen transition (its suppressed trees are inside the slot being
        // dropped), so it is cleared here too.
        if self
            .shared_element_transition
            .as_deref()
            .is_some_and(SharedElementTransition::is_screen_synced)
        {
            self.clear_shared_transition();
        }
        if let Some(prev) = self.screen_transition.take() {
            self.retired_screen_transition_keys
                .extend(prev.outgoing.key_to_id.keys().cloned());
            self.retired_screen_transition_keys
                .extend(prev.incoming.key_to_id.keys().cloned());
            Some(*prev)
        } else {
            None
        }
    }

    // ==========================================================================
    // Shared Element Transitions
    // ==========================================================================

    /// Arms shared-element matching for the **next** [`set_root`](Self::set_root).
    ///
    /// During that rebuild, every view tagged with
    /// [`transition_id`](crate::View::transition_id) has its geometry, quad
    /// style, and frozen content snapshotted; ids also present in the new tree
    /// resolve into morphs at the following layout, and the transition begins
    /// [`Running`](crate::layout::TransitionState::Running) with its own spring
    /// configured from `transition`. While a morph is in flight its live
    /// destination is hidden (an opacity-0 node transform, restored at
    /// [`clear_shared_transition`](Self::clear_shared_transition)).
    ///
    /// Nothing matched — or reduced motion — produces an immediately-
    /// [`Completed`](crate::layout::TransitionState::Completed) transition, so the
    /// consumer's completion observation is uniform.
    ///
    /// # Interruption policy
    ///
    /// Arming while a transition is `Running` snap-commits it first: the
    /// destination un-hides at its resting geometry and the snapshots drop —
    /// the screen-transition coalescing policy. The snap-commit must precede
    /// the arm so the rebuild's old-side capture sees a *live* destination
    /// (a capture during suppression would inherit opacity `0` through the
    /// ghost rule). On top of it rides reversal continuity: the interrupted
    /// spring's state is carried to the next `set_root`, and when that
    /// rebuild's morphs are the interrupted ones with endpoints swapped — a
    /// reverse navigation — the new spring is seeded at `1 − progress` with
    /// negated velocity, so the hero turns around in the air instead of
    /// teleporting to rest and flying fresh. Any other rebuild drops the
    /// carry and starts from rest.
    pub fn begin_shared_transition(&mut self, transition: crate::api::Transition) {
        self.arm_shared(transition, false);
    }

    /// Arms shared-element matching for the next [`set_root`](Self::set_root)
    /// with the resolved transition **gesture-held** at progress `0` instead
    /// of flying on its own spring — the shared-element mirror of
    /// [`ScreenTransition::new_interactive`](super::ScreenTransition::new_interactive).
    ///
    /// Drive it each pointer move with
    /// [`set_shared_transition_progress`](Self::set_shared_transition_progress)
    /// and end the drag with
    /// [`release_shared_transition`](Self::release_shared_transition), which
    /// settles it [`Completed`](crate::layout::TransitionState::Completed) (commit)
    /// or [`Cancelled`](crate::layout::TransitionState::Cancelled) (the consumer
    /// navigates back — see `release_shared_transition` for the contract).
    ///
    /// Everything else matches [`begin_shared_transition`](Self::begin_shared_transition):
    /// same capture window, same interruption policy, same suppression.
    /// Under reduced motion this too degrades to an instant swap — an app
    /// offering a drag-preview gesture should gate it on the motion
    /// preference, since there is no flight to preview.
    pub fn begin_shared_transition_interactive(&mut self, transition: crate::api::Transition) {
        self.arm_shared(transition, true);
    }

    fn arm_shared(&mut self, transition: crate::api::Transition, interactive: bool) {
        let cleared = self.clear_shared_transition();
        self.shared_carry = cleared.and_then(SharedElementTransition::into_reversal_carry);
        self.shared_pending = None;
        if self.motion_preference.prefers_reduced() {
            // Instant swap, both directions: no snapshots, no suppression.
            self.shared_element_transition = Some(Box::new(SharedElementTransition::completed()));
            self.shared_armed = None;
            self.shared_carry = None;
            return;
        }
        self.shared_armed = Some(crate::layout::shared_element::SharedArm {
            transition,
            interactive,
        });
    }

    /// Returns the in-flight shared-element transition, if any.
    ///
    /// Read by the renderer (to composite the morphs) and by the consumer
    /// (to detect completion before clearing).
    pub fn shared_transition(&self) -> Option<&SharedElementTransition> {
        self.shared_element_transition.as_deref()
    }

    /// Advances the in-flight shared-element transition by `dt`.
    ///
    /// Call once per frame beside
    /// [`update_screen_transition`](Self::update_screen_transition). Also
    /// binds — and re-binds — new-endpoint content from the warm scene
    /// cache, gated by fragment generation: only fragments stamped after
    /// resolution may bind (pre-rebuild content under a colliding
    /// installed-id key is structurally unbindable), and a fragment stamped
    /// after the currently bound one re-clones, so an animating destination
    /// flies live instead of freezing at first bind. The initial bind lands
    /// one frame after the destination first renders — invisible in
    /// practice, since the new content's cross-fade alpha is still near zero
    /// then — and each re-bind likewise trails its generation by at most one
    /// tick: one frame of animation lag, never a pop. Returns `true` while a
    /// spring-driven transition is animating; a screen-synced one mirrors
    /// the screen transition's progress instead and never owes frames
    /// itself.
    pub fn update_shared_transition(&mut self, dt: f32) -> bool {
        let Some(mut transition) = self.shared_element_transition.take() else {
            return false;
        };
        // Screen-synced morphs bind from their screen trees' own caches (see
        // the screen-synced arm below) — generations are per-cache and never
        // comparable across trees, so the main cache must not touch them.
        if !transition.is_screen_synced() {
            for morph in &mut transition.morphs {
                // A relaid destination owns its fragment through the per-frame
                // reflow at the layout tail; the cross-fade rebind must not
                // overwrite it with the frozen destination.
                if morph.to_content == crate::api::TransitionContent::Relayout {
                    continue;
                }
                if let Some(fragment) = self.scene_cache.get(&morph.to_key)
                    && fragment.generation > morph.to_min_generation
                    && morph
                        .to_bound_generation
                        .is_none_or(|bound| fragment.generation > bound)
                {
                    morph.to.fragment =
                        crate::layout::shared_element::FrozenFragment::from_cached(fragment);
                    morph.to_content_bound = true;
                    morph.to_bound_generation = Some(fragment.generation);
                }
            }
        }
        let animating = if transition.is_screen_synced() {
            // Keep animated endpoint fragments live in both screen trees.
            // This runs until clear, not until completion: a settled morph
            // still renders while awaiting the consumer's clear, and its
            // content must keep matching the (still animating) live copy the
            // clear will un-hide.
            transition.flight_time += dt;
            if let Some(screens) = self.screen_transition.as_deref_mut() {
                crate::layout::shared_element::refresh_screen_morph_fragments(
                    &mut transition,
                    screens,
                );
            }
            // One timeline: mirror the screen transition. A cleared or
            // interrupted screen slot snaps the morphs complete with it.
            match self.screen_transition.as_deref() {
                Some(st) => {
                    transition.progress = st.progress;
                    if st.is_completed() {
                        transition.state = crate::layout::TransitionState::Completed;
                    }
                }
                None => {
                    transition.progress = 1.0;
                    transition.state = crate::layout::TransitionState::Completed;
                }
            }
            false
        } else {
            transition.tick(dt)
        };
        self.shared_element_transition = Some(transition);
        animating
    }

    /// The scene fragment cache, for tests that need to observe what a pass
    /// invalidated.
    #[cfg(test)]
    pub(crate) fn scene_cache_mut(&mut self) -> &mut crate::layout::scene_cache::SceneCache {
        &mut self.scene_cache
    }

    /// Re-freezes screen-synced morph endpoints from the live screen trees,
    /// regenerating their fragments first.
    ///
    /// Called by [`apply_image_textures`](Self::apply_image_textures) when the
    /// resolve pass wrote a texture into a screen tree: those trees are frozen
    /// into morph endpoints during the layout pass, one step before anything
    /// could be rasterized. A no-op without a screen-synced morph in flight.
    pub(in crate::layout) fn rebind_screen_morph_fragments(&mut self) {
        let Some(mut transition) = self.shared_element_transition.take() else {
            return;
        };
        if transition.is_screen_synced()
            && let Some(screens) = self.screen_transition.as_deref_mut()
        {
            crate::layout::shared_element::rebind_screen_morph_fragments(&mut transition, screens);
        }
        self.shared_element_transition = Some(transition);
    }

    /// Drives a gesture-held shared-element transition's progress directly
    /// from a drag, clamped to `[0, 1]`. A no-op when there is no transition
    /// or it is not held — the mirror of
    /// [`set_screen_transition_progress`](Self::set_screen_transition_progress).
    pub fn set_shared_transition_progress(&mut self, progress: f32) {
        if let Some(transition) = self.shared_element_transition.as_deref_mut() {
            transition.set_progress(progress);
        }
    }

    /// Ends a gesture-held shared-element transition's drag with the finger's
    /// release velocity (progress-units/sec), handing progress off to the
    /// spring with [`DEFAULT_RELEASE_THRESHOLD`](crate::layout::DEFAULT_RELEASE_THRESHOLD)
    /// and the shared fling semantics ([`ScreenTransition::release`](super::ScreenTransition::release)).
    /// A no-op when there is no transition or it is not held.
    ///
    /// # The cancel contract
    ///
    /// A released-backward morph settles
    /// [`Cancelled`](crate::layout::TransitionState::Cancelled) at progress `0` —
    /// rendering the *origin* element's frozen geometry. The engine cannot
    /// restore that origin as live content: the rebuild model committed the
    /// new route at `set_root`, and the origin element exists only in the
    /// old tree, which is gone. (This is why the screen slot — which owns
    /// both whole trees — is the primitive for fully gesture-cancellable
    /// route changes.) On observing `Cancelled` the consumer must navigate
    /// back — re-arm and `set_root` the origin route — rather than clear in
    /// place; clearing a cancelled morph without rebuilding un-hides the new
    /// route's destination, a visual teleport. The reversal carry makes the
    /// navigate-back seamless: a cancelled flight rests at `0`, so the
    /// reverse arm seeds at `1` and commits pixel-exactly on its first tick,
    /// with no second flight.
    pub fn release_shared_transition(&mut self, velocity: f32) {
        if let Some(transition) = self.shared_element_transition.as_deref_mut() {
            transition.release(velocity, DEFAULT_RELEASE_THRESHOLD);
        }
    }

    /// Removes and returns the shared-element transition slot, restoring the
    /// node transforms its suppression replaced (the destination re-appears
    /// at its resting geometry — pixel-identical to the settled morph).
    ///
    /// The consumer calls this after observing
    /// [`Completed`](crate::layout::TransitionState::Completed) — or, for a held
    /// morph that settled [`Cancelled`](crate::layout::TransitionState::Cancelled),
    /// after navigating back (see
    /// [`release_shared_transition`](Self::release_shared_transition));
    /// the navigate-back's re-arm clears the cancelled slot itself.
    pub fn clear_shared_transition(&mut self) -> Option<SharedElementTransition> {
        let transition = self.shared_element_transition.take().map(|boxed| *boxed)?;
        for key in &transition.suppressed {
            self.reveal_after_morph(key);
        }
        Some(transition)
    }

    /// Whether an in-flight shared-element morph hides `key`'s live copy.
    /// Presence skips these keys: the morph owns the key's visibility for
    /// its duration, and a presence fade written meanwhile would be wasted.
    pub(in crate::layout) fn shared_element_owns_key(&self, key: &str) -> bool {
        self.morph_hidden.contains(key)
    }
}
