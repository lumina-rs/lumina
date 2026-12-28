//! Quad/text generation, hit-testing, bounds queries, and inspector label inference on [`ViewTree`](super::ViewTree).

use super::*;

impl ViewTree {
    // ==========================================================================
    // Quad Generation
    // ==========================================================================

    /// Generates Quads for rendering the view tree.
    ///
    /// Returns a vector of Quads positioned according to the computed layout.
    /// Pass these to `compositor.render()` for rendering.
    ///
    /// Z-indices are cumulative: a child's effective z-index is its own z_index
    /// plus its parent's effective z-index. This ensures that all descendants of
    /// a high-z container render above lower layers without requiring explicit
    /// z_index on each nested element.
    pub fn generate_quads(&self) -> Vec<Quad> {
        self.generate_render_data().0
    }

    /// Generates Quads grouped by clip rect for scissor clipping.
    ///
    /// This method respects the `overflow` property on views. Views with
    /// `Overflow::Hidden` will clip their children to their bounds.
    ///
    /// Z-indices are cumulative (see [`generate_quads`](Self::generate_quads)).
    ///
    /// This is a thin wrapper over the single scene traversal with no interaction
    /// state, discarding the text it also produces — the clipped-quad derivation
    /// lives in exactly one place ([`generate_clipped_scene`](Self::generate_clipped_scene)).
    pub fn generate_clipped_quads(&self) -> Vec<ClippedQuadGroup> {
        self.generate_clipped_scene_uncached(&crate::layout::InteractionContext::new(), 1.0)
            .quad_groups
    }

    // ==========================================================================
    // Text Generation
    // ==========================================================================

    /// Generates positioned text data for all Views with text content.
    ///
    /// When `state` is provided, text color overrides from `hover_style`,
    /// `pressed_style`, etc. are applied via the animation system.
    pub fn generate_positioned_text(
        &self,
        state: Option<&crate::layout::InteractionContext>,
    ) -> Vec<PositionedText> {
        crate::layout::view_tree_scene::generate_flat_scene(self, state, true).text
    }

    /// The quads and text a flat frame draws for this tree: everything in z
    /// order, with nothing clipped — the clipped scene's walk, flattened.
    pub fn generate_render_data(&self) -> (Vec<Quad>, Vec<PositionedText>) {
        let scene = crate::layout::view_tree_scene::generate_flat_scene(self, None, true);
        (scene.quads, scene.text)
    }

    /// Generates render data as [`generate_render_data`](Self::generate_render_data)
    /// does — with the interaction styles and animations of `state`, if given —
    /// ignoring the tree's render transform.
    ///
    /// Used for render-to-texture where the ViewTree is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    /// This avoids font atlas exhaustion during scale animations.
    pub fn generate_render_data_untransformed(
        &self,
        state: Option<&crate::layout::InteractionContext>,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        let scene = crate::layout::view_tree_scene::generate_flat_scene(self, state, false);
        (scene.quads, scene.text)
    }

    /// Generates render data as [`generate_render_data`](Self::generate_render_data)
    /// does, with the hover, press and focus styles, continuous animations and
    /// ripples held in `state`.
    pub fn generate_animated_render_data(
        &self,
        state: &crate::layout::InteractionContext,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        let scene = crate::layout::view_tree_scene::generate_flat_scene(self, Some(state), true);
        (scene.quads, scene.text)
    }

    /// Merges render data from multiple trees into a single batch.
    ///
    /// Quads and text are combined and sorted by z-index. Later trees in the slice
    /// have higher implicit z-order for equal z-indices (stable sort preserves order).
    ///
    /// Use this when you need explicit control over z-ordering or want to pre-merge
    /// trees before rendering. For simple layer stacking, prefer
    /// [`Frame::view_tree`](crate::Renderer::frame) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let (quads, text) = ViewTree::merge_render_data(&[&main_tree, &modal_tree]);
    /// renderer.frame(clear, time)?
    ///     .quads(&quads)
    ///     .present()?;
    /// ```
    pub fn merge_render_data(trees: &[&ViewTree]) -> (Vec<Quad>, Vec<PositionedText>) {
        let mut all_quads = Vec::new();
        let mut all_text = Vec::new();

        for tree in trees {
            let (quads, text) = tree.generate_render_data();
            all_quads.extend(quads);
            all_text.extend(text);
        }

        // Stable sort by z-index preserves tree order for equal z values
        all_quads.sort_by(|a, b| {
            a.position[2]
                .partial_cmp(&b.position[2])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        (all_quads, all_text)
    }

    /// Merges animated render data from multiple trees into a single batch.
    ///
    /// Like [`merge_render_data`](Self::merge_render_data), but applies interactive
    /// style transitions (hover, focus, pressed, etc.) to the quads.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let state = InteractionContext::new();
    /// let (quads, text) = ViewTree::merge_animated_render_data(&[&main_tree, &modal_tree], &state);
    /// compositor.queue_positioned_text(&text);
    /// renderer.frame(clear, time)?
    ///     .quads(&quads)
    ///     .present()?;
    /// ```
    pub fn merge_animated_render_data(
        trees: &[&ViewTree],
        state: &crate::layout::InteractionContext,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        let mut all_quads = Vec::new();
        let mut all_text = Vec::new();

        for tree in trees {
            let (quads, text) = tree.generate_animated_render_data(state);
            all_quads.extend(quads);
            all_text.extend(text);
        }

        // Stable sort by z-index preserves tree order for equal z values
        all_quads.sort_by(|a, b| {
            a.position[2]
                .partial_cmp(&b.position[2])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        (all_quads, all_text)
    }

    /// Generates GPU-ready QuadInstances with materials auto-registered.
    ///
    /// This is the recommended method for the complete ViewTree → GPU flow.
    /// It generates quads and converts them to QuadInstances, automatically
    /// registering any materials (shadows, borders, gradients) with the compositor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut tree = ViewTree::new(root)?;
    /// tree.compute_layout(800.0, 600.0)?;
    ///
    /// // One-liner to get GPU-ready instances
    /// let instances = tree.generate_instances(&mut compositor);
    ///
    /// compositor.render(&device, &queue, RenderRequest {
    ///     quads: &instances,
    ///     ..Default::default()
    /// })?;
    /// ```
    pub fn generate_instances(
        &self,
        compositor: &mut crate::compositor::Compositor,
    ) -> Vec<crate::backend::buffers::QuadInstance> {
        self.generate_quads()
            .iter()
            .map(|q| q.to_instance(compositor))
            .collect()
    }

    /// Generates GPU-ready QuadInstances with animated styles.
    ///
    /// Like [`generate_instances`](Self::generate_instances), but applies
    /// interactive style transitions (hover, focus, pressed, etc.) before
    /// converting to GPU instances.
    ///
    /// Use this when your UI has interactive elements with style overrides.
    pub fn generate_animated_instances(
        &self,
        compositor: &mut crate::compositor::Compositor,
        state: &crate::layout::InteractionContext,
    ) -> Vec<crate::backend::buffers::QuadInstance> {
        self.generate_animated_quads(state)
            .iter()
            .map(|q| q.to_instance(compositor))
            .collect()
    }

    // ==========================================================================
    // Hit Testing & Bounds Queries
    // ==========================================================================

    /// Finds the deepest view at the given point.
    ///
    /// Returns the `ViewId` of the deepest (most nested) view that contains
    /// the point, or `None` if no view is at that location.
    ///
    /// If a render transform is set, the input coordinates are inverse-transformed
    /// before hit testing, so clicks on a scaled/offset tree work correctly.
    pub fn node_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::node_at(self, x, y)
    }

    /// Finds the deepest view at the given point (Vec2 variant).
    pub fn node_at_pos(&self, pos: Vec2) -> Option<ViewId> {
        self.node_at(pos.x, pos.y)
    }

    /// Finds the topmost view at `(x, y)` respecting active overlay layers and
    /// `blocks_pointer`, returning `(overlay_key, view_id)`.
    ///
    /// Walks overlays front-to-back using the same hit-test and blocking rules
    /// as [`handle_pointer_event`](Self::handle_pointer_event):
    ///
    /// - Returns `Some((Some(key), id))` when overlay `key` takes the pointer
    ///   and hits `id`.
    /// - Returns `None` when a blocking overlay intercepts the point on its
    ///   backdrop, or when no view contains `(x, y)`.
    /// - Returns `Some((None, id))` when the point reaches the main tree.
    pub fn hit_test_overlay_aware(&self, x: f32, y: f32) -> Option<(Option<&str>, ViewId)> {
        for i in (0..self.overlays.len()).rev() {
            if self.layer_takes_pointer(i, x, y) {
                return self.overlays[i]
                    .tree
                    .node_at(x, y)
                    .map(|id| (Some(self.overlays[i].key.as_str()), id));
            }
            if self.overlays[i].blocks_pointer {
                return None;
            }
        }
        self.node_at(x, y).map(|id| (None, id))
    }

    /// Checks if a point is over any UI element.
    pub fn is_point_over_ui(&self, pos: Vec2) -> bool {
        self.node_at_pos(pos).is_some()
    }

    /// Looks up a view by its stable key.
    ///
    /// Returns the `ViewId` and computed layout bounds for the view with the
    /// given key, or `None` if no view has that key.
    ///
    /// This is O(1) lookup via internal HashMap, suitable for per-frame queries.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Position a tooltip relative to a trigger
    /// if let Some((view_id, bounds)) = tree.view_by_key("settings-button") {
    ///     tooltip.position_relative_to(bounds);
    /// }
    /// ```
    pub fn view_by_key(&self, key: &str) -> Option<(ViewId, Rect)> {
        let view_id = *self.key_to_id.get(key)?;
        let bounds = self.get_bounds(view_id)?;
        Some((view_id, bounds))
    }

    /// Returns the ViewId for a stable key, if it exists.
    ///
    /// Use this when you only need the ID, not the bounds.
    pub fn id_for_key(&self, key: &str) -> Option<ViewId> {
        self.key_to_id.get(key).copied()
    }

    /// Returns the scroll containers enclosing the view with the given key,
    /// nearest first, as `(container_key, on-screen bounds)`.
    ///
    /// A scroll container is an explicitly keyed ancestor with
    /// [`Overflow::Scroll`](crate::api::Overflow::Scroll). Ancestors carrying
    /// only auto-assigned path keys (`"__…"`) are skipped — callers route
    /// scroll adjustments by key, and a position-derived key can't be
    /// addressed stably. Bounds are absolute logical coordinates with
    /// ancestor scroll offsets applied (each container's current viewport
    /// rectangle on screen).
    ///
    /// This is the ancestor walk of platform reveal behavior: runners use it
    /// with [`reveal_delta`](crate::layout::reveal_delta) to scroll a focused
    /// view clear of the on-screen keyboard, bubbling outward while the view
    /// is still obscured.
    pub fn scroll_ancestors_of_key(&self, key: &str) -> Vec<(String, Rect)> {
        let Some(&target_id) = self.key_to_id.get(key) else {
            return Vec::new();
        };
        let Some(path) = self.view_paths.get(&target_id) else {
            return Vec::new();
        };

        // Walk root → target along the child-index path, collecting keyed
        // scroll containers. The final path step is the target itself —
        // proper ancestors only.
        let mut ancestors = Vec::new();
        let mut view = &self.root;
        let collect = |view: &View, ancestors: &mut Vec<(String, Rect)>| {
            if view.style.overflow == crate::api::Overflow::Scroll
                && let Some(view_key) = view.key.as_ref()
                && !view_key.starts_with("__")
                && let Some(bounds) = self.get_bounds(view.id())
            {
                ancestors.push((view_key.to_string(), bounds));
            }
        };
        collect(view, &mut ancestors);
        for &index in path.iter().take(path.len().saturating_sub(1)) {
            let Some(child) = view.children.get(index) else {
                return Vec::new();
            };
            view = child;
            collect(view, &mut ancestors);
        }

        ancestors.reverse();
        ancestors
    }

    /// Alias for [`id_for_key`](Self::id_for_key).
    ///
    /// Provided for API consistency with [`InteractionContext`](crate::layout::InteractionContext).
    #[inline]
    pub fn find_view_by_key(&self, key: &str) -> Option<ViewId> {
        self.id_for_key(key)
    }

    /// Iterates over all views in the tree, calling the provided function for each.
    ///
    /// Views are visited in depth-first pre-order (parent before children).
    /// This is useful for initializing state or collecting information about
    /// all views in the tree.
    ///
    /// # Example
    ///
    /// ```ignore
    /// tree.for_each_view(|view| {
    ///     if view.has_interactive_styles() {
    ///         println!("Interactive view: {:?}", view.key());
    ///     }
    /// });
    /// ```
    pub fn for_each_view<F>(&self, f: F)
    where
        F: FnMut(&View),
    {
        view_tree_hit_test::for_each_view(&self.root, f);
    }

    /// Iterates over views with user data of type `T`, along with their layout bounds.
    ///
    /// Yields `(ViewId, Option<&str>, &T, Rect)` in depth-first pre-order.
    /// Backed by the tree's pre-indexed `user_data_views` list and `O(depth)`
    /// bounds lookup. When most matches do not need bounds, prefer
    /// [`query_user_data_views`](Self::query_user_data_views) and call
    /// [`get_bounds`](Self::get_bounds) lazily.
    pub fn query_user_data<T: 'static>(&self) -> QueryUserDataIter<'_, T> {
        QueryUserDataIter {
            tree: self,
            ids: self.user_data_views.iter(),
            _phantom: std::marker::PhantomData,
        }
    }

    /// Iterates over views with user data of type `T` without computing layout bounds.
    ///
    /// Yields `(ViewId, Option<&str>, &T)` in depth-first pre-order. Call
    /// [`get_bounds`](Self::get_bounds) lazily only for views that need geometry.
    pub fn query_user_data_views<T: 'static>(&self) -> QueryUserDataViewsIter<'_, T> {
        QueryUserDataViewsIter {
            tree: self,
            ids: self.user_data_views.iter(),
            _phantom: std::marker::PhantomData,
        }
    }

    /// Finds the nearest interactive ancestor of a view (including itself).
    ///
    /// This is the view hover resolves to: a label inside a button hovers the
    /// button. Pointer dispatch does not use it — presses, clicks and moves
    /// walk the whole hit path, so a view that is interactive only for hover
    /// (a tooltip trigger, a hover-styled box) never takes an event from the
    /// ancestor that handles it.
    pub fn find_interactive_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        view_tree_hit_test::find_interactive_ancestor(self, view_id)
    }

    /// Finds the nearest scrollable ancestor of a view (including itself).
    ///
    /// This is useful for scroll event bubbling. When a scroll event lands on
    /// a child view (like a list item), this finds the parent container that
    /// has an `on_scroll` handler.
    ///
    /// Returns the view itself if it has a scroll handler, otherwise walks up
    /// the tree to find the nearest scrollable ancestor.
    pub fn find_scrollable_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        view_tree_hit_test::find_scrollable_ancestor(self, view_id)
    }

    /// Hit tests and returns the nearest scrollable view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view,
    /// this returns the nearest scrollable ancestor, making it suitable for
    /// scroll event dispatch when scrolling over child elements.
    pub fn scrollable_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::scrollable_view_at(self, x, y)
    }

    /// Finds the nearest magnifiable ancestor of a view (including itself).
    ///
    /// This is used for magnify (pinch-to-zoom) event bubbling. When a pinch
    /// gesture lands on a child view, this finds the parent that has an
    /// `on_magnify` handler.
    pub fn find_magnifiable_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        view_tree_hit_test::find_magnifiable_ancestor(self, view_id)
    }

    /// Hit tests and returns the nearest magnifiable view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view,
    /// this returns the nearest ancestor with an `on_magnify` handler, suitable
    /// for pinch-to-zoom event dispatch.
    pub fn magnifiable_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::magnifiable_view_at(self, x, y)
    }

    /// Hit tests and returns the nearest interactive view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view, this
    /// returns the view hover resolves to (see
    /// [`find_interactive_ancestor`](Self::find_interactive_ancestor)). It is
    /// not where a click goes: that is decided by walking the hit path.
    pub fn interactive_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::interactive_view_at(self, x, y)
    }

    /// Hit tests and returns the stable key of the nearest interactive view.
    ///
    /// This is designed for use with [`InteractionContext`](crate::layout::InteractionContext).
    /// Returns the stable key of the interactive view at the given position,
    /// or `None` if no interactive view was hit or it has no key.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Update external interaction state on pointer move
    /// let key = tree.interactive_key_at(event.x, event.y);
    /// state.set_hovered(key);
    /// ```
    pub fn interactive_key_at(&self, x: f32, y: f32) -> Option<&str> {
        view_tree_hit_test::interactive_key_at(self, x, y)
    }

    /// Gets the bounds of a view by its ID.
    pub fn get_bounds(&self, view_id: ViewId) -> Option<Rect> {
        view_tree_hit_test::get_bounds(self, view_id)
    }

    /// Gets the screen-space bounds of a view: layout folded through
    /// `subtree_scale`s, per-node transforms, and scaled scroll offsets —
    /// where the view is actually painted and hit-tested. Pointer-event
    /// local coordinates are derived from these bounds; see
    /// [`Self::get_bounds`] for the layout-space variant FLIP-style
    /// measurement diffs against.
    pub fn get_rendered_bounds(&self, view_id: ViewId) -> Option<Rect> {
        view_tree_hit_test::get_rendered_bounds(self, view_id)
    }

    /// Gets the tree-local uniform painted scale factor of `view_id`, folding
    /// ancestor [`Style::content_fit`](crate::api::Style::content_fit),
    /// [`Style::subtree_scale`](crate::api::Style::subtree_scale), and
    /// per-node [`NodeTransform`](super::NodeTransform) scales.
    ///
    /// Returns `1.0` for an unscaled view, or `None` if the view has no layout
    /// node yet.
    pub fn get_rendered_scale(&self, view_id: ViewId) -> Option<f32> {
        view_tree_hit_test::get_rendered_bounds_and_scale(self, view_id).map(|(_, scale)| scale)
    }

    /// Internal combined helper returning `(rendered_bounds, window_scale)`
    /// for pointer-event dispatch (`window_scale` also folds the tree's
    /// [`RenderTransform`](super::RenderTransform) scale so window-space
    /// deltas divide cleanly into the view's layout units).
    pub(in crate::layout) fn get_rendered_bounds_and_window_scale(
        &self,
        view_id: ViewId,
    ) -> Option<(Rect, f32)> {
        let (bounds, tree_scale) =
            view_tree_hit_test::get_rendered_bounds_and_scale(self, view_id)?;
        let render_scale = self.effective_render_transform().map_or(1.0, |rt| rt.scale);
        Some((bounds, tree_scale * render_scale))
    }

    /// Returns the innermost rounded clip `(padding_box, corner_radii)` in
    /// logical coordinates imposed on `view_id` by its clipping ancestors (or
    /// `view_id` itself), if any have non-zero inner corner radii.
    ///
    /// Uses the same CSS padding-box inset (border widths) and normalized
    /// corner-radius math as the scene walk, so a pane-scoped
    /// [`ScreenTransition`](super::ScreenTransition) composited over the main
    /// tree preserves rounded ancestor frames (such as preview cards or modals)
    /// without sharp corners bleeding across the frame border.
    pub fn rounded_clip_for_view(&self, view_id: ViewId) -> Option<(Rect, [f32; 4])> {
        let indices = self.view_paths.get(&view_id)?;
        let mut current = &self.root;
        let mut best: Option<(Rect, [f32; 4])> = None;

        let check = |view: &View, best: &mut Option<(Rect, [f32; 4])>| {
            if matches!(view.style.overflow, crate::api::Overflow::Visible) {
                return;
            }
            let Some(rect) = self.get_bounds(view.id()) else {
                return;
            };
            let dir = self.resolved_direction(view.id());
            let radii = crate::math::normalize_corner_radii(
                view.style.corner_radii_px_for(dir),
                rect.width,
                rect.height,
            );
            let [bt, br, bb, bl] = view.style.border_widths_for(dir);
            let inner_radii = [
                (radii[0] - bl.max(bt)).max(0.0),
                (radii[1] - br.max(bt)).max(0.0),
                (radii[2] - br.max(bb)).max(0.0),
                (radii[3] - bl.max(bb)).max(0.0),
            ];
            if inner_radii.iter().any(|&r| r > 0.0) {
                let padding_box = Rect::new(
                    rect.x + bl,
                    rect.y + bt,
                    (rect.width - bl - br).max(0.0),
                    (rect.height - bt - bb).max(0.0),
                );
                *best = Some((padding_box, inner_radii));
            }
        };

        check(current, &mut best);
        for &idx in indices {
            current = current.children.get(idx)?;
            check(current, &mut best);
        }
        best
    }

    /// Returns a view's unrotated painted bounds in tree-local logical space
    /// at scroll interpolation `alpha` — folding ancestor `subtree_scale`s,
    /// ancestor and own [`NodeTransform`]s, and ancestor scroll offsets —
    /// matching `ScrollContainerInfo::bounds` recorded by scene generation.
    pub(crate) fn rendered_unrotated_bounds(&self, view_id: ViewId, alpha: f32) -> Option<Rect> {
        view_tree_hit_test::unrotated_rendered_bounds(self, view_id, alpha)
    }

    /// Returns `true` if `view_id` or any ancestor along its path had an
    /// `offset`-only [`NodeTransform`] change this frame.
    pub(crate) fn has_active_offset_transform_for(&self, view_id: ViewId) -> bool {
        if self.offset_only_transform_keys.is_empty() {
            return false;
        }
        let Some(path) = self.view_paths.get(&view_id) else {
            return false;
        };
        let mut cursor = self.root();
        if cursor
            .get_key()
            .is_some_and(|k| self.offset_only_transform_keys.contains(k))
        {
            return true;
        }
        for &idx in path {
            let Some(child) = cursor.children.get(idx) else {
                return false;
            };
            cursor = child;
            if cursor
                .get_key()
                .is_some_and(|k| self.offset_only_transform_keys.contains(k))
            {
                return true;
            }
        }
        false
    }

    /// Returns `true` if all strict ancestors of `view_id` have their scroll
    /// offsets at rest (`prev == current`).
    pub(crate) fn ancestors_scroll_at_rest(&self, view_id: ViewId) -> bool {
        let Some(path) = self.view_paths.get(&view_id) else {
            return true;
        };
        let mut cursor = self.root();
        for &idx in path {
            if !self.scroll_offset_at_rest(cursor.id()) {
                return false;
            }
            let Some(child) = cursor.children.get(idx) else {
                return true;
            };
            cursor = child;
        }
        true
    }

    /// Returns `true` when `view_id`'s cached scroll container should skip
    /// `3×` overscan expansion on this frame because either the window
    /// viewport is actively resizing or an ancestor (or the container itself)
    /// changed [`NodeTransform::scale`] this frame.
    pub(crate) fn suppress_scroll_overscan_for(&self, view_id: ViewId) -> bool {
        if self.viewport_resized {
            return true;
        }
        if self.scale_changed_keys.is_empty() {
            return false;
        }
        let Some(path) = self.view_paths.get(&view_id) else {
            return false;
        };
        let mut cursor = self.root();
        if cursor
            .get_key()
            .is_some_and(|k| self.scale_changed_keys.contains(k))
        {
            return true;
        }
        for &idx in path {
            let Some(child) = cursor.children.get(idx) else {
                return false;
            };
            cursor = child;
            if cursor
                .get_key()
                .is_some_and(|k| self.scale_changed_keys.contains(k))
            {
                return true;
            }
        }
        false
    }

    /// Maps a window-space point into this tree's layout space (see
    /// [`view_tree_hit_test::window_to_tree`]).
    pub(crate) fn window_to_tree(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        view_tree_hit_test::window_to_tree(self, x, y)
    }

    /// Where a tree-local point is painted, in window space (see
    /// [`view_tree_hit_test::tree_to_window`]).
    pub(crate) fn tree_to_window(&self, x: f32, y: f32) -> (f32, f32) {
        view_tree_hit_test::tree_to_window(self, x, y)
    }

    /// Returns the resolved inline direction (`Ltr` or `Rtl`) for `view_id`,
    /// after cascading inheritance and [`Direction::Auto`](crate::api::Direction::Auto)
    /// detection. Defaults to [`ResolvedDirection::Ltr`] if the view is not in
    /// the tree.
    #[inline]
    pub fn resolved_direction(&self, view_id: ViewId) -> ResolvedDirection {
        self.resolved_directions
            .get(&view_id)
            .copied()
            .unwrap_or(ResolvedDirection::Ltr)
    }

    /// Returns the resolved inline direction of the tree's root view.
    #[inline]
    pub fn root_direction(&self) -> ResolvedDirection {
        self.resolved_direction(self.root.id())
    }

    /// Resolves the inline direction governing `region` by locating the deepest
    /// view whose laid-out bounds enclose `region`, falling back to
    /// [`root_direction`](Self::root_direction).
    pub(super) fn direction_for_region(&self, region: Rect) -> ResolvedDirection {
        const EPS: f32 = 1.0;
        let encloses = |outer: Rect, inner: Rect| -> bool {
            outer.x <= inner.x + EPS
                && outer.y <= inner.y + EPS
                && outer.x + outer.width + EPS >= inner.x + inner.width
                && outer.y + outer.height + EPS >= inner.y + inner.height
        };
        let mut best: Option<(usize, ResolvedDirection)> = None;
        let mut stack: Vec<(&View, usize)> = vec![(&self.root, 0)];
        while let Some((view, depth)) = stack.pop() {
            if let Some(bounds) = self.get_bounds(view.id())
                && encloses(bounds, region)
            {
                if best.is_none_or(|(best_depth, _)| depth >= best_depth) {
                    best = Some((depth, self.resolved_direction(view.id())));
                }
                for child in view.children.iter().rev() {
                    stack.push((child, depth + 1));
                }
            }
        }
        best.map_or_else(|| self.root_direction(), |(_, dir)| dir)
    }

    /// Gets the resolved physical padding `[top, right, bottom, left]` for a
    /// view by its ID.
    pub fn get_padding(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let dir = self.resolved_direction(view_id);
        self.get_style(view_id)
            .map(|style| style.padding_px_for(dir))
    }

    /// Gets the resolved physical margin `[top, right, bottom, left]` for a
    /// view by its ID.
    pub fn get_margin(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let dir = self.resolved_direction(view_id);
        self.get_style(view_id)
            .map(|style| style.margin_px_for(dir))
    }

    /// Gets the computed padding from Taffy's layout for a view.
    pub fn get_computed_padding(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let node_id = self.view_to_node.get(&view_id)?;
        let layout = self.layout.get_layout(*node_id).ok()?;
        Some([
            layout.padding.top,
            layout.padding.right,
            layout.padding.bottom,
            layout.padding.left,
        ])
    }

    /// Gets the computed border widths `[top, right, bottom, left]` from
    /// Taffy's layout for a view.
    pub fn get_computed_border(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let node_id = self.view_to_node.get(&view_id)?;
        let layout = self.layout.get_layout(*node_id).ok()?;
        Some([
            layout.border.top,
            layout.border.right,
            layout.border.bottom,
            layout.border.left,
        ])
    }

    /// Gets the computed margin from Taffy's layout for a view.
    pub fn get_computed_margin(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let node_id = self.view_to_node.get(&view_id)?;
        let layout = self.layout.get_layout(*node_id).ok()?;
        Some([
            layout.margin.top,
            layout.margin.right,
            layout.margin.bottom,
            layout.margin.left,
        ])
    }

    /// Returns the style for a view by its ID.
    pub fn get_style(&self, view_id: ViewId) -> Option<&crate::api::Style> {
        self.view_at(view_id).map(|v| &v.style)
    }

    /// Finds the parent view of a given view ID.
    ///
    /// Returns the parent's ViewId, or `None` if the view is the root or not found.
    ///
    /// O(depth) via the `view_paths` index: drops the last child index from
    /// the target's path and descends to read the parent's id.
    pub fn find_parent(&self, target_id: ViewId) -> Option<ViewId> {
        let path = self.view_paths.get(&target_id)?;
        if path.is_empty() {
            // target is the root — no parent
            return None;
        }
        let mut node = &self.root;
        for &i in &path[..path.len() - 1] {
            node = node.children.get(i)?;
        }
        Some(node.id())
    }

    /// Returns the view with the given id in O(depth) using the `view_paths`
    /// index.
    ///
    /// Returns `None` if the id is not present in the tree.
    pub fn view_at(&self, id: ViewId) -> Option<&View> {
        view_at_in(&self.root, &self.view_paths, id)
    }

    /// Mutable counterpart of [`view_at`](Self::view_at). O(depth).
    pub fn view_at_mut(&mut self, id: ViewId) -> Option<&mut View> {
        // Clone the path locally so we can release the `view_paths` borrow
        // before taking a mutable borrow on `self.root`.
        let path = self.view_paths.get(&id)?.clone();
        let mut node = &mut self.root;
        for &i in &path {
            node = node.children.get_mut(i)?;
        }
        Some(node)
    }

    /// Gets the opaque layout node identifier for a [`ViewId`].
    pub fn view_to_node_id(&self, view_id: ViewId) -> Option<LayoutNodeId> {
        self.view_to_node
            .get(&view_id)
            .copied()
            .map(LayoutNodeId::from_taffy)
    }

    /// Returns an iterator over all `(ViewId, LayoutNodeId)` pairs in the tree.
    pub fn view_node_pairs(&self) -> impl Iterator<Item = (&ViewId, LayoutNodeId)> {
        self.view_to_node
            .iter()
            .map(|(view_id, &node)| (view_id, LayoutNodeId::from_taffy(node)))
    }

    // ==========================================================================
    // Type Name and Label Inference for Inspector
    // ==========================================================================

    /// Gets the structural widget type name for a view.
    ///
    /// Returns the type derived from the accessibility role (e.g., "Button",
    /// "TextField") regardless of any user-provided labels. Falls back to
    /// "View" for generic containers or when accessibility is disabled.
    pub fn get_type_name(&self, view_id: ViewId) -> String {
        self.view_at(view_id)
            .map_or_else(|| "View".to_string(), Self::type_name_of)
    }

    /// [`get_type_name`](Self::get_type_name) for a view already in hand.
    pub(crate) fn type_name_of(view: &View) -> String {
        match view.a11y().role {
            crate::a11y::Role::Heading { level } => format!("Heading(h{level})"),
            role => role.name().unwrap_or("View").to_string(),
        }
    }

    /// Gets the display label for a view.
    pub fn get_display_label(&self, view_id: ViewId) -> Option<String> {
        let view = self.view_at(view_id)?;
        Some(self.display_label_of(view, || self.get_view_path(view_id)))
    }

    /// The label a tool shows for `view`: its accessibility label, else its
    /// role, else `path` (where it sits, as [`get_view_path`](Self::get_view_path)
    /// spells it), else a summary of its style.
    ///
    /// `path` is only called for a view with no label and no role. A walk
    /// that tracks the path as it descends passes it in; a single lookup
    /// searches for it.
    pub(crate) fn display_label_of(
        &self,
        view: &View,
        path: impl FnOnce() -> Option<String>,
    ) -> String {
        let a11y = view.a11y();
        if let Some(label) = &a11y.label {
            return label.clone();
        }
        if let crate::a11y::Role::Heading { level } = a11y.role {
            return format!("Heading (h{level})");
        }
        if let Some(role) = a11y.role.name() {
            return role.to_string();
        }
        match path() {
            Some(path) if !path.is_empty() => path,
            _ => self.get_style_summary(view.id()),
        }
    }

    /// Gets the hierarchical path to a view.
    pub fn get_view_path(&self, view_id: ViewId) -> Option<String> {
        self.get_view_path_recursive(&self.root, view_id, &mut Vec::new())
    }

    #[allow(clippy::only_used_in_recursion)]
    fn get_view_path_recursive(
        &self,
        view: &View,
        target_id: ViewId,
        path_parts: &mut Vec<String>,
    ) -> Option<String> {
        if view.id() == target_id {
            if path_parts.is_empty() {
                return Some(String::new());
            }
            return Some(path_parts.join(" > "));
        }

        let label = view
            .a11y()
            .label
            .clone()
            .unwrap_or_else(|| format!("View({})", view.id().0));
        path_parts.push(label);

        for (index, child) in view.children.iter().enumerate() {
            let child_label = child
                .a11y()
                .label
                .clone()
                .unwrap_or_else(|| format!("child[{}]", index));

            let prev_len = path_parts.len();
            path_parts.push(child_label);

            if let Some(result) = self.get_view_path_recursive(child, target_id, path_parts) {
                return Some(result);
            }

            path_parts.truncate(prev_len);
        }

        path_parts.pop();
        None
    }

    /// Gets a summary of a view's style for display.
    pub fn get_style_summary(&self, view_id: ViewId) -> String {
        let Some(view) = self.view_at(view_id) else {
            return format!("View({})", view_id.0);
        };

        let bounds = self.get_bounds(view_id);
        let style = &view.style;

        let mut parts = Vec::new();

        if let Some(bounds) = bounds {
            parts.push(format!("{}×{}", bounds.width as i32, bounds.height as i32));
        }

        if style.background.alpha() > 0.01 {
            let [r, g, b, a] = style.background.to_linear_rgba();
            let r = (r * 255.0) as u8;
            let g = (g * 255.0) as u8;
            let b = (b * 255.0) as u8;
            let a = (a * 255.0) as u8;
            if a == 255 {
                parts.push(format!("#{:02x}{:02x}{:02x}", r, g, b));
            } else {
                parts.push(format!("#{:02x}{:02x}{:02x}{:02x}", r, g, b, a));
            }
        }

        if parts.is_empty() {
            format!("View({})", view_id.0)
        } else {
            parts.join(" ")
        }
    }

    /// Gets the accessibility attributes for a view (requires `a11y` feature).
    pub fn get_a11y(&self, view_id: ViewId) -> Option<&crate::a11y::AccessibilityAttrs> {
        self.view_at(view_id).map(View::a11y)
    }
}
