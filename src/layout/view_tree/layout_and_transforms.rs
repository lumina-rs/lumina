//! Layout computation, render transforms, scroll offsets, and per-node transforms on [`ViewTree`](super::ViewTree).

use super::*;
use crate::layout::ResolvedOverlay;

impl ViewTree {
    // ==========================================================================
    // Layout Computation
    // ==========================================================================

    /// Computes the layout for the given available space without measuring text.
    ///
    /// Views containing text with `Dimension::Auto` width or height will lay
    /// out to `0 px` on that axis unless given explicit dimensions (debug
    /// builds emit a layout lint warning). Use
    /// [`compute_layout_with_text`](Self::compute_layout_with_text) whenever
    /// the tree contains text.
    ///
    /// Taffy always places the `ViewTree` root at `(0, 0)` and ignores insets
    /// or margins set on the root view itself (debug builds warn once if set).
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if layout computation fails.
    pub fn compute_layout(&mut self, width: f32, height: f32) -> Result<(), LayoutError> {
        let _span = tracing::trace_span!("ViewTree::compute_layout", width, height).entered();
        let prev_viewport = self.layout_viewport.replace((width, height));
        self.viewport_changed = prev_viewport != Some((width, height));
        self.viewport_resized |= prev_viewport.is_some_and(|prev| prev != (width, height));
        // Auto-invalidate scene cache when viewport dimensions change (resize).
        // Cached fragments have baked-in clip rects from the old viewport.
        self.scene_cache
            .invalidate_if_viewport_changed(width, height);
        if self.layout_styles_stale {
            self.snapshot_keyed_nodes_from_current();
            self.rebuild_layout_tree_in_place()?;
        }
        if let Some(root) = self.root_node {
            self.layout.compute(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
            )?;
        }
        self.layout_computed_at = None;
        self.update_cached_bounds();
        self.layout_mask_trees(None)?;
        self.compute_content_fits();
        #[cfg(debug_assertions)]
        self.lint_layout_without_text_measurer();

        // An armed rebuild's shared-element matches resolve here — the first
        // point the new tree's bounds exist (text-free layout path).
        self.resolve_shared_pending();
        Ok(())
    }

    /// Computes layout with text measurement support.
    ///
    /// This method extends [`compute_layout`](Self::compute_layout) by measuring
    /// text content to determine intrinsic sizes for Views with text.
    ///
    /// # Arguments
    ///
    /// * `width` - Available width in logical pixels
    /// * `height` - Available height in logical pixels
    /// * `text_measurer` - Implementation of [`TextMeasurer`] for measuring text
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if layout computation fails.
    pub fn compute_layout_with_text<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        self.compute_layout_with_dyn_text(width, height, text_measurer)
    }

    pub(crate) fn compute_layout_with_dyn_text(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        let _span =
            tracing::trace_span!("ViewTree::compute_layout_with_text", width, height).entered();
        self.compute_layout_with_text_internal(width, height, text_measurer)?;
        self.layout_overlays_with_text(width, height, text_measurer)
    }

    /// Resolves the overlay layers against the main tree's current bounds and
    /// reconciles the open and closing set without laying out the overlay trees.
    pub(in crate::layout) fn resolve_overlays_with_text(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) {
        // Re-sync hover against the freshly laid-out main tree before invoking
        // the resolver so a stationary cursor over a rebuilt subtree resolves
        // to the live ViewId rather than a retired pre-rebuild ID.
        if self.has_cursor_position {
            self.sync_resolver_hover_at(self.cursor_position.0, self.cursor_position.1);
        }
        if let Some(resolver) = self.overlay_resolver.take() {
            // Call resolver with shared reference to self
            let entries = resolver.resolve_entries(self, text_measurer, (width, height));

            // Discover/advance a screen transition through the same shared
            // reference, before any slot mutation so it sees the live state.
            let screen_resolution =
                resolver.resolve_screen_transition(self, text_measurer, (width, height));

            // Put resolver back
            self.overlay_resolver = Some(resolver);

            // Apply the screen-transition resolution.
            match screen_resolution {
                ScreenTransitionResolution::Begin(transition) => {
                    self.begin_screen_transition(*transition);
                }
                ScreenTransitionResolution::Drive(progress) => {
                    self.set_screen_transition_progress(progress);
                }
                ScreenTransitionResolution::Release(velocity) => {
                    self.release_screen_transition(velocity);
                }
                ScreenTransitionResolution::Keep => {}
                ScreenTransitionResolution::Clear => {
                    self.screen_transition = None;
                }
            }

            // Track which overlays the resolver still declares this frame.
            let active_keys: HashSet<String> = entries
                .iter()
                .map(|entry| match entry {
                    ResolvedOverlay::Replace(l) => l.key.clone(),
                    ResolvedOverlay::Keep(k) => k.clone(),
                })
                .collect();

            // Reconcile the closing set. A resolver-owned overlay that just went
            // undeclared begins its exit animation — kept, with its last-built
            // tree frozen (its content closure can't re-run once undeclared) —
            // instead of being dropped the same frame. One that re-appears
            // mid-exit cancels its close and springs back open from its current
            // progress. Disjoint field borrows: `was_resolver` borrows
            // `resolver_overlay_keys`, the loop borrows `overlays`.
            let was_resolver = &self.resolver_overlay_keys;
            for o in self.overlays.iter_mut() {
                let declared = active_keys.contains(&o.key);
                if was_resolver.contains(&o.key) && !declared && !o.is_closing {
                    o.is_closing = true; // undeclared → exit-animate
                } else if o.is_closing && declared {
                    o.is_closing = false; // re-shown mid-exit → reverse to open
                }
            }

            // A child closes with its parent even while the resolver still
            // declares it.
            let closing: HashSet<String> = self
                .overlays
                .iter()
                .filter(|o| o.is_closing)
                .map(|o| o.key.clone())
                .collect();
            for o in self.overlays.iter_mut() {
                if !o.is_closing && o.parent.as_ref().is_some_and(|p| closing.contains(p)) {
                    o.is_closing = true;
                }
            }

            // Keep declared overlays, in-flight exits, and manually-managed
            // overlays. Settled exits are removed by `update_overlay_animations`
            // once `is_closing && animation_progress < 0.001`.
            self.overlays.retain(|o| {
                active_keys.contains(&o.key) || o.is_closing || !was_resolver.contains(&o.key)
            });
            self.drop_orphaned_overlays();

            // Update the set of resolver-managed keys.
            self.resolver_overlay_keys = active_keys;

            // Add/update replaced overlays (set_overlay migrates spring /
            // progress / is_closing across the rebuild); kept overlays stay in
            // place with their cached layout and scene fragments intact.
            for entry in entries {
                match entry {
                    ResolvedOverlay::Replace(layer) => self.set_overlay(*layer),
                    ResolvedOverlay::Keep(key) => {
                        let tokens = self.design_tokens;
                        let scale = self.scale_factor;
                        if let Some(existing) = self.overlays.iter_mut().find(|o| o.key == key) {
                            existing.tree.set_design_tokens(tokens);
                            existing.tree.set_scale_factor(scale);
                        }
                    }
                }
            }
        }
    }

    /// Resolves the overlay layers against the main tree's current bounds,
    /// reconciles the open and closing set, and lays every overlay tree out.
    pub(in crate::layout) fn layout_overlays_with_text(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        let had_overlays = !self.overlays.is_empty();
        self.resolve_overlays_with_text(width, height, text_measurer);

        // Manually-set overlays are laid out here too, so they get text
        // measurement. Each lays out at its own box — an edge-anchored drawer is
        // `size`-wide, a sheet is `detent`-tall — so width/height-percent content
        // fills that box rather than stretching to the whole window. Manual
        // overlays without a declared box default to the viewport.
        for overlay in &mut self.overlays {
            let (ow, oh) = overlay.layout_size.unwrap_or((width, height));
            overlay
                .tree
                .compute_layout_with_text_internal(ow, oh, text_measurer)?;
        }
        self.overlays_need_text_layout = false;

        // Re-sync once overlays have laid out so newly opened, closed, or
        // resized layers update hover immediately under a stationary cursor.
        if self.has_cursor_position && (had_overlays || !self.overlays.is_empty()) {
            self.sync_resolver_hover_at(self.cursor_position.0, self.cursor_position.1);
        }

        Ok(())
    }

    /// Re-runs text-measured layout on overlays if [`set_overlay`](Self::set_overlay)
    /// installed or replaced an overlay after the main layout pass.
    ///
    /// Returns `Ok(true)` when overlay layout ran and `Ok(false)` on the fast
    /// path when overlays are already up to date.
    pub fn layout_pending_overlays_with_text<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<bool, LayoutError> {
        self.layout_pending_overlays_with_dyn_text(width, height, text_measurer)
    }

    fn layout_pending_overlays_with_dyn_text(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<bool, LayoutError> {
        if !self.overlays_need_text_layout {
            return Ok(false);
        }
        for overlay in &mut self.overlays {
            let (ow, oh) = overlay.layout_size.unwrap_or((width, height));
            overlay
                .tree
                .compute_layout_with_text_internal(ow, oh, text_measurer)?;
        }
        self.overlays_need_text_layout = false;
        if self.has_cursor_position {
            self.sync_resolver_hover_at(self.cursor_position.0, self.cursor_position.1);
        }
        Ok(true)
    }

    /// Internal layout computation without overlay resolution.
    ///
    /// This is called by `compute_layout_with_text` and can be used directly
    /// when you don't want automatic overlay discovery.
    fn compute_layout_with_text_internal(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        self.layout_main_with_text(width, height, text_measurer)?;
        self.finish_layout_with_text(text_measurer);
        Ok(())
    }

    /// Lays this tree out as written, rebuilding the layout tree first if the
    /// views changed since it was last synced.
    pub(in crate::layout) fn layout_main_with_text(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        let prev_viewport = self.layout_viewport.replace((width, height));
        self.viewport_changed = prev_viewport != Some((width, height));
        self.viewport_resized |= prev_viewport.is_some_and(|prev| prev != (width, height));
        // Auto-invalidate scene cache when viewport dimensions change (resize).
        self.scene_cache
            .invalidate_if_viewport_changed(width, height);
        // New fonts (a fallback font arriving) reshape text the tree has not
        // changed: every cached size, the sizes baked into taffy, and the
        // positions fragments baked from them are the old fonts'.
        let fonts = text_measurer.font_generation();
        if self
            .measured_with_fonts
            .replace(fonts)
            .is_some_and(|measured| measured != fonts)
        {
            self.text_measurement_cache.clear();
            self.scene_cache.clear_fragments();
            self.layout_synced_at = None;
            self.layout_computed_at = None;
        }
        let target = (
            self.rebuild_counter,
            width.to_bits(),
            height.to_bits(),
            self.scale_factor.to_bits(),
        );
        // When the tree, viewport, fonts, and DPI scale are unchanged since the
        // last natural text layout, Taffy bounds and wrapped text measurements
        // are already exact (idle redraws and scroll-only frames hit this path).
        if self.layout_synced_at == Some(self.rebuild_counter)
            && self.layout_computed_at == Some(target)
        {
            tracing::trace!(
                rebuild = self.rebuild_counter,
                "layout unchanged; skipping taffy relayout"
            );
            return Ok(());
        }
        // A tree unchanged since the last text layout already has every
        // intrinsic size baked into its taffy styles: this frame is a
        // relayout (resize, animation), not a rebuild.
        if self.layout_synced_at == Some(self.rebuild_counter) {
            tracing::trace!(
                rebuild = self.rebuild_counter,
                "layout tree unchanged; relayout only"
            );
        } else {
            // `build_layout_tree` records visual hashes itself; the text
            // rebuild does not, so a token change re-records them here.
            let tokens_changed = self.layout_styles_stale;
            self.measure_text_runs(text_measurer);
            self.rebuild_layout_tree_with_text()?;
            self.layout_synced_at = Some(self.rebuild_counter);
            if tokens_changed {
                self.rerecord_visual_hashes();
            }
        }

        self.run_layout_with_text(width, height, text_measurer)?;
        self.layout_computed_at = Some(target);
        #[cfg(debug_assertions)]
        self.lint_layout();
        Ok(())
    }

    /// Runs the layout algorithm over the synced layout tree, measuring
    /// wrapping text, and refreshes everything read from its result.
    pub(in crate::layout) fn run_layout_with_text(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        if let Some(root) = self.root_node {
            self.layout.compute_with_dyn_text_measurer(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
                text_measurer,
            )?;
        }
        self.refresh_wrapped_text_measurements(text_measurer);
        self.update_cached_bounds();
        self.layout_mask_trees(Some(text_measurer))?;
        Ok(())
    }

    /// Lays out every companion [`View::mask`](crate::View::mask) tree into its
    /// host view's computed local `[0..width, 0..height]` box.
    pub(in crate::layout) fn layout_mask_trees(
        &mut self,
        mut text_measurer: Option<&mut dyn TextMeasurer>,
    ) -> Result<(), LayoutError> {
        if self.mask_trees.is_empty() {
            return Ok(());
        }
        let sizes: Vec<(ViewId, f32, f32)> = self
            .mask_trees
            .keys()
            .filter_map(|&id| {
                let node = self.view_to_node.get(&id).copied()?;
                let layout = self.layout.get_layout(node).ok()?;
                Some((id, layout.size.width.max(0.0), layout.size.height.max(0.0)))
            })
            .collect();
        for (id, w, h) in sizes {
            if let Some(mask_tree) = self.mask_trees.get_mut(&id) {
                match text_measurer.as_deref_mut() {
                    Some(measurer) => {
                        mask_tree.compute_layout_with_dyn_text(w, h, measurer)?;
                    }
                    None => {
                        mask_tree.compute_layout(w, h)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The tail of a main-tree layout that reads its final bounds.
    pub(in crate::layout) fn finish_layout_with_text(
        &mut self,
        text_measurer: &mut dyn TextMeasurer,
    ) {
        self.compute_content_fits();
        // An armed rebuild's shared-element matches resolve here — the first
        // point the new tree's bounds exist.
        self.resolve_shared_pending();
        // Opted heroes reflow their scratch subtrees at this frame's
        // interpolated box, now that a text measurer is in hand (the text-free
        // `compute_layout` tail cannot, and leaves them on the cross-fade
        // substrate).
        self.reflow_shared_morphs(text_measurer);
    }

    /// Computes post-layout fit transforms for direct children of every
    /// [`Style::content_fit`](crate::api::Style::content_fit) container.
    ///
    /// Runs in the same layout step that sizes each container (after any size
    /// transitions, before shared-element resolution and overlays), so fitted
    /// children never trail a pane resize by a frame. Any transform that
    /// changed without a rebuild marks its key dirty for scene-cache and
    /// scroll-cache invalidation.
    pub(in crate::layout) fn compute_content_fits(&mut self) {
        if self.content_fit_views.is_empty() && self.content_fit_transforms.is_empty() {
            return;
        }

        let mut next: HashMap<ViewId, NodeTransform> = HashMap::new();
        for &container_id in &self.content_fit_views {
            let Some(container) = view_at_in(&self.root, &self.view_paths, container_id) else {
                continue;
            };
            let Some(fit) = container.style.content_fit_val() else {
                continue;
            };
            let Some(&container_node) = self.view_to_node.get(&container_id) else {
                continue;
            };
            let Ok(cl) = self.layout.get_layout(container_node) else {
                continue;
            };

            let content_x = cl.border.left + cl.padding.left;
            let content_y = cl.border.top + cl.padding.top;
            let content_w = (cl.size.width
                - cl.border.left
                - cl.border.right
                - cl.padding.left
                - cl.padding.right)
                .max(0.0);
            let content_h = (cl.size.height
                - cl.border.top
                - cl.border.bottom
                - cl.padding.top
                - cl.padding.bottom)
                .max(0.0);
            let bounds = container.style.content_fit_scale_bounds_val();

            for child in &container.children {
                let Some(&child_node) = self.view_to_node.get(&child.id()) else {
                    continue;
                };
                let Ok(child_layout) = self.layout.get_layout(child_node) else {
                    continue;
                };
                let cw = child_layout.size.width;
                let ch = child_layout.size.height;

                let raw_scale = match fit {
                    crate::api::ContentFit::Contain => {
                        if cw > 0.0 && ch > 0.0 {
                            (content_w / cw).min(content_h / ch)
                        } else {
                            1.0
                        }
                    }
                    crate::api::ContentFit::Cover => {
                        if cw > 0.0 && ch > 0.0 {
                            (content_w / cw).max(content_h / ch)
                        } else {
                            1.0
                        }
                    }
                    crate::api::ContentFit::ScaleDown => {
                        if cw > 0.0 && ch > 0.0 {
                            (content_w / cw).min(content_h / ch).min(1.0)
                        } else {
                            1.0
                        }
                    }
                    crate::api::ContentFit::Scale(z) => {
                        if z.is_finite() {
                            z.max(0.0)
                        } else {
                            1.0
                        }
                    }
                };
                let scale = match bounds {
                    Some((min_s, max_s)) => {
                        let upper = if matches!(fit, crate::api::ContentFit::ScaleDown) {
                            max_s.min(1.0)
                        } else {
                            max_s
                        };
                        raw_scale.clamp(min_s.min(upper), upper)
                    }
                    None => raw_scale,
                };

                let target_x = content_x + (content_w - cw * scale) * 0.5;
                let target_y = content_y + (content_h - ch * scale) * 0.5;
                let offset = (
                    target_x - child_layout.location.x,
                    target_y - child_layout.location.y,
                );
                next.insert(
                    child.id(),
                    NodeTransform {
                        offset,
                        scale,
                        opacity: 1.0,
                    },
                );
            }
        }

        if next == self.content_fit_transforms {
            return;
        }

        // Collect every ViewId whose fit transform was added, removed, or changed
        // so scene/scroll caches invalidate when a container resizes without a rebuild.
        let mut changed: Vec<(String, bool)> = Vec::new();
        for (&id, &new_nt) in &next {
            let prev = self.content_fit_transforms.get(&id).copied();
            if prev != Some(new_nt)
                && let Some(key) = self.key_for_view_id(id)
            {
                let prev_scale = prev.map_or(1.0, |nt| nt.scale);
                let scale_changed = (prev_scale - new_nt.scale).abs() > f32::EPSILON;
                changed.push((key.to_owned(), scale_changed));
            }
        }
        for (&id, &old_nt) in &self.content_fit_transforms {
            if !next.contains_key(&id)
                && let Some(key) = self.key_for_view_id(id)
            {
                let scale_changed = (old_nt.scale - 1.0).abs() > f32::EPSILON;
                changed.push((key.to_owned(), scale_changed));
            }
        }

        self.content_fit_transforms = next;

        for (key, scale_changed) in changed {
            let had_non_offset_dirty = self.content_changed_keys.contains(&key)
                && !self.offset_only_transform_keys.contains(&key);
            if scale_changed {
                self.scale_changed_keys.insert(key.clone());
            }
            self.record_content_change_after_rebuild([key.as_str()]);
            if !scale_changed && !had_non_offset_dirty {
                self.offset_only_transform_keys.insert(key);
            }
        }
    }

    /// Re-lays every [`Relayout`](crate::api::TransitionContent::Relayout)
    /// endpoint of the in-flight shared-element transition out at this frame's
    /// interpolated box, regenerating its frozen fragment so text reflows and
    /// children track the box.
    ///
    /// Runs only where a text measurer exists — the text-layout tail — because
    /// reflow *is* text shaping. Each opted endpoint owns a standalone scratch
    /// [`ViewTree`](Self) (see
    /// [`MorphScratch`](crate::layout::shared_element::MorphScratch)); this drives it
    /// through one layout + scene generation at neutral interaction state (the
    /// screen-freeze rule) and installs the result as the endpoint's fragment.
    /// The morph then composites it with an identity-scale rect-map (no
    /// anisotropic stretch), cross-fading against the other endpoint exactly as
    /// a frozen fragment would.
    fn reflow_shared_morphs(&mut self, text_measurer: &mut dyn TextMeasurer) {
        let Some(transition) = self.shared_element_transition.as_deref_mut() else {
            return;
        };
        if transition.relayout.is_empty() {
            return;
        }
        let progress = transition.progress;
        let neutral = crate::layout::InteractionContext::new();
        for (morph, scratch) in transition
            .morphs
            .iter_mut()
            .zip(transition.relayout.iter_mut())
        {
            if !scratch.is_active() {
                continue;
            }
            let rect = morph.sample(progress).rect;
            if let Some(tree) = scratch.to.as_deref_mut()
                && let Some(fragment) = tree.reflow_endpoint_fragment(rect, &neutral, text_measurer)
            {
                morph.to.fragment = fragment;
                morph.to_content_bound = true;
            }
            if let Some(tree) = scratch.from.as_deref_mut()
                && let Some(fragment) = tree.reflow_endpoint_fragment(rect, &neutral, text_measurer)
            {
                morph.from.fragment = fragment;
            }
        }
    }

    /// Lays this (scratch) tree's hero root out at `rect`'s size and freezes
    /// its scene into a [`FrozenFragment`](crate::layout::shared_element::FrozenFragment).
    ///
    /// The hero's own declared width/height are overridden to the interpolated
    /// box so its *children* reflow within it; the tree lays out at the origin,
    /// so the fragment is in `(0, 0, w, h)` space and the morph places it with a
    /// unit-scale rect-map. Returns `None` if layout fails (the endpoint keeps
    /// its previous fragment for the frame).
    fn reflow_endpoint_fragment(
        &mut self,
        rect: Rect,
        state: &crate::layout::InteractionContext,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Option<crate::layout::shared_element::FrozenFragment> {
        let w = rect.width.max(0.0);
        let h = rect.height.max(0.0);
        self.root.style.width = crate::api::Dimension::Px(w);
        self.root.style.height = crate::api::Dimension::Px(h);
        // The root's layout style just changed under the built taffy tree.
        self.layout_synced_at = None;
        self.layout_computed_at = None;
        self.compute_layout_with_text_internal(w, h, text_measurer)
            .ok()?;
        // Uncached: the scratch tree's layout positions change every frame as
        // the box interpolates, so a fragment-cache replay would bake stale
        // positions. The subtree is one hero — regenerating it whole is cheap.
        let scene = self.generate_clipped_scene_uncached(state, 1.0);
        Some(crate::layout::shared_element::FrozenFragment::from_scene(
            scene,
            Rect::new(0.0, 0.0, w, h),
        ))
    }

    /// The sizing pre-pass: measures every non-empty text run unbounded — the
    /// intrinsic size flex sizing wants — and records it by view. Runs whose
    /// text and font are unchanged reuse their keyed cache entry; inactive
    /// entries from recently unmounted subtrees are retained up to
    /// [`TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES`] (oldest evicted first)
    /// so workspace switches reuse warm measurements.
    fn measure_text_runs(&mut self, text_measurer: &mut dyn TextMeasurer) {
        self.text_measurements.clear();
        let mut stale = std::mem::take(&mut self.text_measurement_cache);
        let mut live = HashMap::with_capacity(stale.len());
        measure_text_runs(
            &self.root,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
            text_measurer,
            self.rebuild_counter,
            &mut stale,
            &mut live,
            &mut self.text_measurements,
        );
        let retained_limit = super::TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES;
        if stale.len() <= retained_limit {
            live.extend(stale);
        } else {
            let mut inactive: Vec<_> = stale.into_iter().collect();
            inactive.select_nth_unstable_by(retained_limit, |a, b| {
                b.1.last_used_rebuild.cmp(&a.1.last_used_rebuild)
            });
            live.extend(inactive.into_iter().take(retained_limit));
        }
        self.text_measurement_cache = live;
    }

    /// Re-measures wrapping text at its final laid-out content width.
    ///
    /// The pre-pass measures every text run unbounded and stores that in
    /// `text_measurements`. Taffy then wraps the run inside its resolved box
    /// via the measure closure, so the *box* is right, but the intrinsic
    /// measurement still describes a single line. The renderer aligns
    /// against the stored value ([`TextAlign`] / [`TextValign`]), so a
    /// message that wraps to two lines would be centered as if it were one —
    /// drawn half a line too low. Measuring at the final width into
    /// `wrapped_text_measurements` keeps alignment true. Runs that fit their
    /// box get no entry (no extra measure calls) and read as intrinsic.
    ///
    /// [`TextAlign`]: crate::api::text_content::TextAlign
    /// [`TextValign`]: crate::api::text_content::TextValign
    fn refresh_wrapped_text_measurements(&mut self, text_measurer: &mut dyn TextMeasurer) {
        self.wrapped_text_measurements.clear();
        measure_wrapped_runs(
            &self.root,
            None,
            crate::api::TextMetricOverrides::default(),
            None,
            text_measurer,
            &self.layout,
            &self.view_to_node,
            &self.view_to_text_node,
            &self.text_measurements,
            &mut self.wrapped_text_measurements,
        );
    }

    /// Rebuilds the layout tree, applying text measurements as intrinsic sizes.
    ///
    /// Uses keyed subtree reuse when user-provided keys are present.
    fn rebuild_layout_tree_with_text(&mut self) -> Result<(), LayoutError> {
        let _span = tracing::debug_span!("view_tree_diff_with_text").entered();
        self.layout_styles_stale = false;

        // Phase 1: Snapshot old state for reuse + capture all old NodeIds for cleanup
        self.snapshot_keyed_nodes_from_current();
        let old_all_nodes = self.take_layout_nodes();
        self.key_to_id.clear();
        self.resolved_directions.clear();

        // Phase 2: Build with reuse + text measurements + incremental layout
        let old_persistent = std::mem::take(&mut self.persistent_nodes);
        let mut new_persistent = HashMap::with_capacity(old_persistent.len());
        let mut stats = DiffStats::default();
        let root_node = build_node_with_text_recursive_with_reuse(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
            &mut self.view_to_text_node,
            &mut self.resolved_directions,
            &self.text_measurements,
            &mut self.old_key_to_node,
            &old_persistent,
            &mut new_persistent,
            &mut stats,
            Overflow::Visible,
            ResolvedDirection::Ltr,
            false,
        )?;
        self.root_node = Some(root_node);
        self.persistent_nodes = new_persistent;
        self.old_key_to_node.clear();

        tracing::debug!(
            created = stats.nodes_created,
            style_updated = stats.styles_changed,
            children_updated = stats.children_changed,
            fully_reused = stats.fully_reused,
            "layout diff with text complete"
        );
        self.last_diff_stats = stats;

        // Phase 3: Remove orphaned taffy nodes.
        self.remove_orphaned_nodes(old_all_nodes);

        // Phase 4: Populate key_to_id mapping
        let keys = Self::collect_keys_from_view(&self.root);
        for (key, id) in keys {
            self.key_to_id.insert(key, id);
        }
        self.reindex_scroll_timelines();

        Ok(())
    }

    // ==========================================================================
    // Render Transform
    // ==========================================================================

    /// Sets a transform to apply when generating render data.
    ///
    /// The transform affects all output from [`generate_quads`](Self::generate_quads), [`generate_positioned_text`](Self::generate_positioned_text),
    /// [`generate_clipped_quads`](Self::generate_clipped_quads), and their animated variants. It also affects hit testing
    /// via [`node_at`](Self::node_at) (pointer coordinates are inverse-transformed).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Animate a modal opening
    /// let progress = animation.value(); // 0.0 → 1.0
    ///
    /// modal_tree.set_transform(RenderTransform {
    ///     offset: (center_x, center_y),
    ///     scale: 0.95 + 0.05 * progress,
    ///     opacity: progress,
    ///     pivot: None, // Scale from center
    /// });
    ///
    /// renderer.frame(clear, time)?
    ///     .view_tree(&mut main_tree)
    ///     .view_tree(&mut modal_tree) // Transform applied automatically
    ///     .present()?;
    /// ```
    pub fn set_transform(&mut self, transform: RenderTransform) {
        // Set force_rtt based on whether THIS transform needs RTT.
        // RTT is needed when scale != 1.0 or opacity < 1.0.
        //
        // When an animation completes (scale=1.0, opacity=1.0), force_rtt
        // becomes false, allowing direct rendering for sharp text.
        let mut transform = transform;
        if !transform.force_rtt {
            transform.force_rtt =
                (transform.scale - 1.0).abs() > 0.001 || transform.opacity < 0.999;
        }
        self.render_transform = Some(transform);
    }

    /// Clears any render transform, returning to identity.
    pub fn clear_transform(&mut self) {
        self.render_transform = None;
    }

    /// Returns the current render transform, if any.
    pub fn transform(&self) -> Option<&RenderTransform> {
        self.render_transform.as_ref()
    }

    /// The render transform as rendering should apply it: a pure translation
    /// (see [`RenderTransform::is_pure_translation`]) has its offset snapped
    /// to the device-pixel grid.
    ///
    /// A resting offset is positioning, not motion — an overlay centered at
    /// `(vw - w) / 2` lands on a fractional device pixel whenever that
    /// division doesn't come out even, which pushes every edge in the
    /// subtree off the grid and washes out 1px borders. Snapping here keeps
    /// the whole subtree on the grid it was laid out for. Animating
    /// transforms (non-unit scale, partial opacity, `force_rtt`) pass
    /// through untouched so motion stays sub-pixel; overlay enter/exit
    /// springs ride a separate per-quad `LayerTransform` downstream and
    /// never see this snap.
    pub(crate) fn effective_render_transform(&self) -> Option<RenderTransform> {
        let t = self.render_transform?;
        if t.is_pure_translation() && self.scale_factor > 0.0 {
            let s = self.scale_factor;
            return Some(RenderTransform {
                offset: ((t.offset.0 * s).round() / s, (t.offset.1 * s).round() / s),
                ..t
            });
        }
        Some(t)
    }

    /// Returns the cached bounds of the root view.
    ///
    /// This is computed during layout and used as the default pivot point
    /// for scaling transforms. Returns `None` if layout hasn't been computed.
    pub fn cached_bounds(&self) -> Option<Rect> {
        self.cached_root_bounds
    }

    /// Returns true if the scene cache has no cached fragments.
    ///
    /// Used in tests to verify that resize properly invalidates stale
    /// fragments with baked-in clip rects from the old viewport.
    pub fn scene_cache_is_empty(&self) -> bool {
        self.scene_cache.fragments.is_empty()
    }

    /// Returns a read-only snapshot of scene-fragment cache counters from the
    /// most recent rebuild and cached scene generation pass.
    pub fn scene_cache_stats(&self) -> crate::layout::SceneCacheStats {
        self.scene_cache.stats()
    }

    /// Returns a reference to the scene cache for test inspection.
    #[cfg(test)]
    pub fn scene_cache(&self) -> &crate::layout::scene_cache::SceneCache {
        &self.scene_cache
    }

    /// The cached scene fragment for a keyed subtree, if one was generated.
    /// Exit-ghost capture freezes an exiting view's last frame from this.
    pub(in crate::layout) fn scene_cache_fragment(
        &self,
        key: &str,
    ) -> Option<&crate::layout::scene_cache::CachedSceneFragment> {
        self.scene_cache.get(key)
    }

    /// The scene cache's current write counter — the shared-element
    /// resolution records it as the destination bind gate.
    pub(in crate::layout) fn scene_cache_generation(&self) -> u64 {
        self.scene_cache.current_generation()
    }

    /// Clears all cached scene fragments.
    ///
    /// Call after window resize: layout positions change but visual hashes
    /// stay the same, so the scene cache would replay stale fragments with
    /// baked-in clip rects from the old layout.
    ///
    /// Note: `compute_layout` auto-invalidates when the viewport dimensions
    /// change, so manual clearing is only needed when bypassing `compute_layout`.
    pub fn clear_scene_cache(&mut self) {
        self.scene_cache.clear_fragments();
    }

    // ==========================================================================
    // Scroll Offsets
    // ==========================================================================

    /// Updates the scroll offset without invalidating the scene cache.
    ///
    /// Returns `true` if this specific offset actually changed. Also sets the
    /// global `scroll_offsets_changed` flag for content layer cache bypass.
    fn set_scroll_offset_raw(&mut self, view_id: ViewId, x: f32, y: f32) -> bool {
        if let Some(offset) = self.scroll_offsets.get_mut(&view_id) {
            // (0,0) is an offset like any other: the entry advances normally
            // so the final step of a scroll-to-top interpolates instead of
            // snapping. Entries resting at the origin are garbage-collected
            // by `tick_scroll_offsets`.
            let (prev_x, prev_y) = offset.current;
            if prev_x != x || prev_y != y {
                offset.advance(x, y);
                self.scroll_offsets_changed = true;
                return true;
            }
        } else if x != 0.0 || y != 0.0 {
            self.scroll_offsets
                .insert(view_id, InterpolatedOffset::new(x, y));
            self.scroll_offsets_changed = true;
            return true;
        }
        // No entry and offset (0,0): the view already renders at the origin —
        // don't grow the map for never-scrolled views.
        false
    }

    /// Updates the current scroll offset without invalidating the scene cache.
    ///
    /// Returns `true` if this specific offset actually changed.
    fn set_scroll_offset_current_raw(&mut self, view_id: ViewId, x: f32, y: f32) -> bool {
        if let Some(offset) = self.scroll_offsets.get_mut(&view_id) {
            // Same zero-offset rule as `set_scroll_offset_raw`: keep the
            // entry so `prev` survives and the step to (0,0) interpolates.
            if offset.current.0 != x || offset.current.1 != y {
                offset.current = (x, y);
                self.scroll_offsets_changed = true;
                return true;
            }
        } else if x != 0.0 || y != 0.0 {
            self.scroll_offsets
                .insert(view_id, InterpolatedOffset::new(x, y));
            self.scroll_offsets_changed = true;
            return true;
        }
        false
    }

    /// Invalidates the scene cache for the view with the given id.
    ///
    /// Performs a reverse lookup from ViewId → key. O(n) in the number of
    /// keyed views, but called at most once per scroll offset update per frame.
    pub(super) fn invalidate_scene_cache_for_view(&mut self, view_id: ViewId) {
        // Find the key for this ViewId (reverse lookup)
        let key = self
            .key_to_id
            .iter()
            .find(|&(_, &id)| id == view_id)
            .map(|(k, _)| k.clone());
        if let Some(key) = key {
            self.scene_cache.invalidate_key(&key);
        }
    }

    /// Sets a scroll offset for a view that will be applied to its children at render time.
    ///
    /// This allows scroll containers to update their visual scroll position without
    /// rebuilding the entire ViewTree. The offset is applied during quad and text
    /// generation, shifting all children of the specified view.
    ///
    /// # Arguments
    ///
    /// * `view_id` - The ViewId of the scroll container (typically the content wrapper)
    /// * `x` - Horizontal scroll offset (positive = content shifts right)
    /// * `y` - Vertical scroll offset (negative = content shifts up for scroll down)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Scroll content up by 100 pixels
    /// tree.set_scroll_offset(content_view_id, 0.0, -100.0);
    /// ```
    pub fn set_scroll_offset(&mut self, view_id: ViewId, x: f32, y: f32) {
        if self.set_scroll_offset_raw(view_id, x, y) {
            self.invalidate_scene_cache_for_view(view_id);
        }
    }

    /// Sets a scroll offset by the view's stable key.
    ///
    /// This is the preferred method for scroll containers that assign stable keys
    /// to their content views (e.g., "scroll-content").
    ///
    /// # Arguments
    ///
    /// * `key` - The stable key of the scroll container
    /// * `x` - Horizontal scroll offset
    /// * `y` - Vertical scroll offset
    ///
    /// # Returns
    ///
    /// `true` if the key was found and offset was set, `false` otherwise.
    pub fn set_scroll_offset_by_key(&mut self, key: &str, x: f32, y: f32) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            if self.set_scroll_offset_raw(id, x, y) {
                self.scene_cache.invalidate_key(key);
            }
            true
        } else {
            false
        }
    }

    /// Updates only the `current` scroll offset without advancing `prev`.
    ///
    /// Use this during physics ticks after calling [`tick_scroll_offsets`](Self::tick_scroll_offsets) once
    /// at frame start. This ensures correct interpolation:
    /// - `prev` stays at frame-start position (set by `tick_scroll_offsets`)
    /// - `current` updates with each physics tick
    /// - Rendering interpolates between them based on alpha
    ///
    /// # Example
    ///
    /// ```ignore
    /// engine.update_timing();
    ///
    /// // Advance prev=current ONCE at frame start
    /// tree.tick_scroll_offsets();
    ///
    /// // Run physics, only updating current
    /// while engine.consume_tick() {
    ///     tick_physics();
    ///     tree.set_scroll_offset_current(content_id, 0.0, -offset);
    /// }
    ///
    /// // Render with interpolation
    /// let alpha = engine.interpolation_alpha();
    /// // alpha≈0 renders near prev, alpha≈1 renders near current
    /// ```
    pub fn set_scroll_offset_current(&mut self, view_id: ViewId, x: f32, y: f32) {
        if self.set_scroll_offset_current_raw(view_id, x, y) {
            self.invalidate_scene_cache_for_view(view_id);
        }
    }

    /// Updates only the `current` scroll offset by stable key.
    ///
    /// See [`set_scroll_offset_current`](Self::set_scroll_offset_current) for usage details.
    pub fn set_scroll_offset_current_by_key(&mut self, key: &str, x: f32, y: f32) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            if self.set_scroll_offset_current_raw(id, x, y) {
                self.scene_cache.invalidate_key(key);
            }
            true
        } else {
            false
        }
    }

    /// Clears the scroll offset for a view.
    pub fn clear_scroll_offset(&mut self, view_id: ViewId) {
        self.scroll_offsets.remove(&view_id);
    }

    /// Clears all scroll offsets.
    pub fn clear_all_scroll_offsets(&mut self) {
        self.scroll_offsets.clear();
    }

    // ======================================================================
    // Post-Rebuild Content Changes
    // ======================================================================

    /// Records a change to rendered content made *after* the rebuild that
    /// produced this tree: drops the cached scene fragments `dirtied_keys`
    /// would otherwise replay, and marks the frame as one no content layer
    /// may be served on.
    ///
    /// Every such change goes through here, because dropping the fragments
    /// alone is not enough and the shortfall is invisible. A scroll
    /// container that caches its content renders it once into a texture and
    /// blits that texture every frame after, never walking its subtree — so
    /// a fragment invalidation *inside* a served container reaches nothing,
    /// and the container goes on painting content from before the change for
    /// the life of the window. That cache epochs on the rebuild counter, on
    /// the premise that all content changes flow through a Signal-driven
    /// rebuild; these are the exceptions, so they have to say so themselves.
    ///
    /// Scroll offsets are deliberately *not* routed here: content layer
    /// validity is per container at the current offset
    /// (`ContentLayerCache::valid_keys_for_frame`), so scrolling one
    /// container must not cost every other container its texture.
    pub(in crate::layout) fn record_content_change_after_rebuild<'a>(
        &mut self,
        dirtied_keys: impl IntoIterator<Item = &'a str>,
    ) {
        let mut any = false;
        for key in dirtied_keys {
            self.scene_cache.invalidate_key(key);
            self.offset_only_transform_keys.remove(key);
            self.content_changed_keys.insert(key.to_owned());
            any = true;
        }
        if !any {
            self.content_changed_global = true;
        }
        self.content_changed_after_rebuild = true;
    }

    // ======================================================================
    // Node Transforms
    // ======================================================================

    /// Sets a per-node render transform (offset + scale + opacity) on a keyed
    /// node. No rebuild required — the transform is applied during the next
    /// scene generation and cascades to the node's descendants.
    ///
    /// Returns `true` if the key resolved to a live node, `false` otherwise.
    pub fn set_node_transform_by_key(&mut self, key: &str, transform: NodeTransform) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            let prev = self.node_transforms.get(&id).copied();
            if prev == Some(transform) {
                return true;
            }
            let had_non_offset_dirty = self.content_changed_keys.contains(key)
                && !self.offset_only_transform_keys.contains(key);
            let prev_scale = prev.map_or(1.0, |nt| nt.scale);
            let prev_opacity = prev.map_or(1.0, |nt| nt.opacity);
            let scale_changed = (prev_scale - transform.scale).abs() > f32::EPSILON;
            let opacity_changed = (prev_opacity - transform.opacity).abs() > f32::EPSILON;
            if scale_changed {
                self.scale_changed_keys.insert(key.to_owned());
            }
            self.node_transforms.insert(id, transform);
            // The transform changes the subtree's rendered position/scale/opacity,
            // none of which are part of the scene-cache validity key beyond
            // position.
            self.record_content_change_after_rebuild([key]);
            if !scale_changed && !opacity_changed && !had_non_offset_dirty {
                self.offset_only_transform_keys.insert(key.to_owned());
            }
            true
        } else {
            false
        }
    }

    /// Clears the render transform on a keyed node.
    ///
    /// Returns `true` if the key resolved to a live node, `false` otherwise.
    pub fn clear_node_transform_by_key(&mut self, key: &str) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            let had_non_offset_dirty = self.content_changed_keys.contains(key)
                && !self.offset_only_transform_keys.contains(key);
            if let Some(removed) = self.node_transforms.remove(&id) {
                let scale_changed = (removed.scale - 1.0).abs() > f32::EPSILON;
                let opacity_changed = (removed.opacity - 1.0).abs() > f32::EPSILON;
                if scale_changed {
                    self.scale_changed_keys.insert(key.to_owned());
                }
                self.record_content_change_after_rebuild([key]);
                if !scale_changed && !opacity_changed && !had_non_offset_dirty {
                    self.offset_only_transform_keys.insert(key.to_owned());
                }
            }
            true
        } else {
            false
        }
    }

    /// Gets the current render transform for a node, if one is set.
    pub fn get_node_transform(&self, id: ViewId) -> Option<&NodeTransform> {
        self.node_transforms.get(&id)
    }

    /// The transform a walk renders `view` with: any parent
    /// [`Style::content_fit`](crate::api::Style::content_fit) fit transform
    /// composed outside `view`'s own [`NodeTransform`] (`fit.offset + own.offset * fit.scale`,
    /// `fit.scale * own.scale`), at opacity 0 while an in-flight shared-element
    /// morph hides the view's live copy. The app's transform is never
    /// replaced by the fit or hide, so a pan driver that rewrites it every frame
    /// composes cleanly and cannot un-hide the destination.
    pub fn render_node_transform(&self, view: &View) -> Option<NodeTransform> {
        let fit = self.content_fit_transforms.get(&view.id()).copied();
        let own = self.node_transforms.get(&view.id()).copied();
        let composed = match (fit, own) {
            (Some(f), Some(o)) => Some(NodeTransform {
                offset: (
                    f.offset.0 + o.offset.0 * f.scale,
                    f.offset.1 + o.offset.1 * f.scale,
                ),
                scale: f.scale * o.scale,
                opacity: f.opacity * o.opacity,
            }),
            (Some(f), None) => Some(f),
            (None, Some(o)) => Some(o),
            (None, None) => None,
        };
        if view
            .get_key()
            .is_some_and(|key| self.morph_hidden.contains(key))
        {
            return Some(NodeTransform {
                opacity: 0.0,
                ..composed.unwrap_or_default()
            });
        }
        composed
    }

    /// Hides `key`'s live copy for the duration of a shared-element morph.
    pub(in crate::layout) fn hide_for_morph(&mut self, key: &str) {
        if self.morph_hidden.insert(Cow::Owned(key.to_owned())) {
            self.record_content_change_after_rebuild([key]);
        }
    }

    /// Shows `key`'s live copy again once its morph has landed.
    pub(in crate::layout) fn reveal_after_morph(&mut self, key: &str) {
        if self.morph_hidden.remove(key) {
            self.record_content_change_after_rebuild([key]);
        }
    }

    /// Clears all node transforms.
    pub fn clear_all_node_transforms(&mut self) {
        self.node_transforms.clear();
        self.scale_changed_keys.clear();
        self.offset_only_transform_keys.clear();
    }

    /// Returns the current scroll offset for a view, if any.
    ///
    /// Returns the `current` value (not interpolated). For interpolated values,
    /// the quads from [`generate_clipped_scene`](Self::generate_clipped_scene)
    /// bake in the alpha-interpolated offset.
    pub fn scroll_offset(&self, view_id: ViewId) -> Option<(f32, f32)> {
        self.scroll_offsets.get(&view_id).map(|o| o.current)
    }

    /// Advances all scroll offsets: `prev = current` for each.
    ///
    /// Call this **once at frame start**, before the physics loop. This captures
    /// the starting position for interpolation. Then use [`set_scroll_offset_current`](Self::set_scroll_offset_current)
    /// during physics ticks to update only `current`.
    ///
    /// # Correct Pattern
    ///
    /// ```ignore
    /// engine.update_timing();
    ///
    /// // ONCE at frame start: save prev state
    /// tree.tick_scroll_offsets();
    ///
    /// // Physics loop: only update current
    /// while engine.consume_tick() {
    ///     tick_physics();
    ///     tree.set_scroll_offset_current_by_key("content", 0.0, -offset);
    /// }
    ///
    /// // Render with interpolation
    /// let alpha = engine.interpolation_alpha();
    /// renderer.frame(...)
    ///     .interpolation_alpha(alpha)
    ///     .animated_view_tree(&mut tree)
    ///     .present()?;
    /// ```
    ///
    /// # Why This Pattern?
    ///
    /// After draining the accumulator, `alpha ≈ 0`. With correct timing:
    /// - `prev` = position at frame start
    /// - `current` = position after all physics ticks
    /// - `lerp(prev, current, 0)` = prev = frame start position (correct!)
    ///
    /// As time passes and alpha increases toward 1.0, we smoothly interpolate
    /// toward the next physics state.
    pub fn tick_scroll_offsets(&mut self) {
        // Garbage-collect entries fully at rest on the origin. `prev ==
        // current == (0,0)` means the interpolated offset is exactly (0,0)
        // with nothing left to animate — indistinguishable from having no
        // entry — so the map doesn't accumulate one entry per view that ever
        // scrolled back to the top. Entries still approaching (0,0)
        // (`prev != current`) survive to finish interpolating.
        self.scroll_offsets
            .retain(|_, offset| offset.prev != (0.0, 0.0) || offset.current != (0.0, 0.0));
        for offset in self.scroll_offsets.values_mut() {
            // Advance with current value (prev = current, current = current)
            let (x, y) = offset.current;
            offset.advance(x, y);
        }
    }

    /// Returns true if this ViewTree should use render-to-texture.
    ///
    /// RTT is needed when the transform would cause font atlas exhaustion
    /// (scale animations) or opacity changes. We skip RTT for transforms
    /// very close to identity to avoid overhead for negligible differences.
    ///
    /// # Thresholds
    ///
    /// - Scale: RTT if `|scale - 1.0| > 0.001`
    /// - Opacity: RTT if `opacity < 0.999`
    /// - Force: RTT if `force_rtt` is set (locked at animation start)
    ///
    /// The `force_rtt` flag is set automatically when `set_transform()` is
    /// called with a transform that needs RTT. This locks the rendering mode
    /// for the entire animation, matching standard compositor/browser behavior.
    pub fn needs_rtt(&self) -> bool {
        self.render_transform
            .as_ref()
            .map(|t| t.force_rtt || (t.scale - 1.0).abs() > 0.001 || t.opacity < 0.999)
            .unwrap_or(false)
    }

    /// Updates the cached root bounds from the current layout.
    pub(in crate::layout) fn update_cached_bounds(&mut self) {
        if let Some(root_node) = self.root_node
            && let Ok(layout) = self.layout.get_layout(root_node)
        {
            self.cached_root_bounds = Some(Rect::new(
                layout.location.x,
                layout.location.y,
                layout.size.width,
                layout.size.height,
            ));
        }
    }
}
