//! Event handling methods for ViewTree.
//!
//! This module contains all event handling, focus navigation, and pointer
//! capture methods for ViewTree, extracted from view_tree.rs for maintainability.
//! The methods are implemented as an `impl ViewTree` block.

use web_time::Instant;

use crate::api::events::{
    EventResult, KeyEvent, PointerEvent, PointerEventKind, PointerType, ScrollEvent,
};
use crate::api::shortcuts::Key;
use crate::api::{View, ViewId};

use super::types::{FocusDirection, Rect};
use super::view_tree::ViewTree;

impl ViewTree {
    // ==========================================================================
    // Event Dispatch (Public API)
    // ==========================================================================

    /// Dispatch a click event directly to a specific view.
    ///
    /// This is useful for keyboard activation (Enter/Space on focused buttons).
    /// Returns true if the click handler consumed the event.
    pub fn dispatch_click(&mut self, view_id: ViewId) -> bool {
        // Get view position for the event coordinates
        let (x, y) = self
            .get_bounds(view_id)
            .map(|r| (r.x, r.y))
            .unwrap_or((0.0, 0.0));

        let bounds = self.get_bounds(view_id);
        let parent_bounds = self
            .find_parent(view_id)
            .and_then(|pid| self.get_bounds(pid));
        let event = PointerEvent {
            x,
            y,
            local_x: 0.0, // Keyboard activation, no specific local position
            local_y: 0.0,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Keyboard,
            modifiers: self.modifiers,
            buttons_down: 0,
            view_width: bounds.map(|b| b.width).unwrap_or(0.0),
            view_height: bounds.map(|b| b.height).unwrap_or(0.0),
            parent_width: parent_bounds.map(|b| b.width).unwrap_or(0.0),
            parent_height: parent_bounds.map(|b| b.height).unwrap_or(0.0),
        };

        if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event) {
            return matches!(
                result,
                EventResult::Consume | EventResult::ConsumeAndCapture
            );
        }
        false
    }

    pub(super) fn compute_click_count(&mut self, x: f32, y: f32) -> u8 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time);
        let distance =
            ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

        if elapsed < self.double_click_interval && distance < self.double_click_distance {
            self.click_count = (self.click_count + 1).min(3);
        } else {
            self.click_count = 1;
        }

        self.last_click_time = now;
        self.last_click_pos = (x, y);
        self.click_count
    }

    /// Internal scroll event handling for the main tree.
    ///
    /// Uses `scrollable_view_at` to bubble scroll events up to the nearest
    /// ancestor with a scroll handler. This allows scrolling over child
    /// elements (like list items) to scroll the parent container.
    pub(super) fn handle_scroll_event_internal(&mut self, event: ScrollEvent) -> bool {
        let Some(view_id) = self.scrollable_view_at(event.x, event.y) else {
            return false;
        };

        if let Some(result) = self.call_scroll_handler(view_id, &event) {
            return matches!(
                result,
                EventResult::Consume | EventResult::ConsumeAndCapture
            );
        }
        false
    }

    pub(super) fn handle_result(&mut self, result: EventResult, view_id: ViewId) -> bool {
        match result {
            EventResult::Propagate => false,
            EventResult::Consume => true,
            EventResult::ConsumeAndCapture => {
                self.captured_view = Some(view_id);
                true
            }
            EventResult::Release => {
                self.captured_view = None;
                true
            }
        }
    }

    pub(super) fn call_handler<'a, F>(
        &'a self,
        view_id: ViewId,
        get_handler: F,
        event: &PointerEvent,
    ) -> Option<EventResult>
    where
        F: Fn(
            &'a crate::api::EventHandlers,
        )
            -> Option<&'a Box<dyn Fn(&PointerEvent) -> EventResult + 'static>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;

        // Compute local coordinates, view dimensions, and parent dimensions
        let event = if let Some(bounds) = self.get_bounds(view_id) {
            let (pw, ph) = self
                .find_parent(view_id)
                .and_then(|pid| self.get_bounds(pid))
                .map(|pb| (pb.width, pb.height))
                .unwrap_or((0.0, 0.0));
            PointerEvent {
                local_x: event.x - bounds.x,
                local_y: event.y - bounds.y,
                view_width: bounds.width,
                view_height: bounds.height,
                parent_width: pw,
                parent_height: ph,
                ..*event
            }
        } else {
            *event
        };

        let handler = get_handler(handlers)?;
        Some(handler(&event))
    }

    pub(super) fn call_key_handler<'a, F>(
        &'a self,
        view_id: ViewId,
        get_handler: F,
        event: &KeyEvent,
    ) -> Option<EventResult>
    where
        F: Fn(
            &'a crate::api::EventHandlers,
        )
            -> Option<&'a Box<dyn Fn(&KeyEvent) -> EventResult + 'static>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler(event))
    }

    pub(super) fn call_scroll_handler(&self, view_id: ViewId, event: &ScrollEvent) -> Option<EventResult> {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = handlers.on_scroll.as_ref()?;
        Some(handler(event))
    }

    fn call_focus_handler<'a, F>(
        &'a self,
        view_id: ViewId,
        get_handler: F,
    ) -> Option<EventResult>
    where
        F: Fn(
            &'a crate::api::EventHandlers,
        ) -> Option<&'a Box<dyn Fn() -> EventResult + 'static>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler())
    }

    /// Update focus, firing `on_blur` on the old view and `on_focus` on the new.
    fn change_focus(
        &self,
        state: &mut super::InteractionContext,
        new_key: Option<std::borrow::Cow<'static, str>>,
    ) {
        let old_key = state.focused().map(|k| k.to_owned());
        let new_key_str = new_key.as_deref();

        // Skip if focus didn't actually change
        if old_key.as_deref() == new_key_str {
            return;
        }

        // Fire on_blur for the previously focused view
        if let Some(ref old) = old_key
            && let Some(old_id) = self.find_view_by_key(old)
        {
            let _ = self.call_focus_handler(old_id, |h| h.on_blur.as_ref());
        }

        // Fire on_focus for the newly focused view
        if let Some(ref new) = new_key_str
            && let Some(new_id) = self.find_view_by_key(new)
        {
            let _ = self.call_focus_handler(new_id, |h| h.on_focus.as_ref());
        }

        state.set_focused(new_key);
    }

    // ==========================================================================
    // Event Handling
    // ==========================================================================
    //
    // All event handlers take an external `InteractionContext` for interaction
    // state (hover, focus, pressed). This enables state to persist across
    // ViewTree rebuilds when using a declarative/reactive UI pattern.
    //
    // See `docs/INTERACTION_STATE_SEPARATION.md` for design details.

    /// Handle a pointer event.
    ///
    /// Updates the provided [`InteractionContext`](super::InteractionContext)
    /// with hover, focus, and pressed state changes.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::layout::{InteractionContext, ViewTree};
    ///
    /// let mut tree = ViewTree::new(build_ui()).unwrap();
    /// let mut state = InteractionContext::new();
    ///
    /// // On pointer move, update external state
    /// tree.handle_pointer_event(&mut state, event, PointerEventKind::Move);
    /// ```
    pub fn handle_pointer_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();
            let blocks_pointer = self.overlays[i].blocks_pointer;

            let hit = if let Some(transform) = self.overlays[i].tree.transform() {
                let (screen_x, screen_y) =
                    transform.apply_scale(local_bounds.x, local_bounds.y, &local_bounds);
                let screen_bounds = Rect::new(
                    screen_x,
                    screen_y,
                    local_bounds.width * transform.scale,
                    local_bounds.height * transform.scale,
                );
                screen_bounds.contains(event.x, event.y)
            } else {
                local_bounds.contains(event.x, event.y)
            };

            if hit {
                // Pass screen coordinates directly to the overlay tree.
                // The overlay tree's node_at() already applies inverse_transform
                // using the tree's RenderTransform, so we must NOT transform here
                // to avoid double-inverse-transformation.
                self.overlays[i]
                    .tree
                    .handle_pointer_event(state, event, kind);
                return true;
            }

            // Handle dismiss on outside click for ALL overlays (blocking or not).
            // This allows non-blocking overlays (e.g., menu bar dropdowns) to
            // dismiss on outside click while still letting events reach the main tree.
            if kind == PointerEventKind::Up {
                let key = self.overlays[i].key.clone();
                if let Some(resolver) = self.overlay_resolver.take() {
                    let should_dismiss = resolver.handle_backdrop_click(self, &key);
                    self.overlay_resolver = Some(resolver);
                    if should_dismiss {
                        self.remove_overlay(&key);
                    }
                }
            }

            if blocks_pointer {
                // Clear hover in external state
                state.set_hovered(None::<&str>);
                return true;
            }
        }

        // Route to main tree
        self.handle_pointer_event_internal(state, event, kind)
    }

    fn handle_pointer_event_internal(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        let view_id = if let Some(captured) = self.captured_view {
            captured
        } else {
            match self.interactive_view_at(event.x, event.y) {
                Some(id) => id,
                None => match self.node_at(event.x, event.y) {
                    Some(id) => id,
                    None => return false,
                },
            }
        };

        match kind {
            PointerEventKind::Down => {
                self.handle_pointer_down(state, view_id, event)
            }
            PointerEventKind::Up => self.handle_pointer_up(state, view_id, event),
            PointerEventKind::Move => self.handle_pointer_move(state, view_id, event),
        }
    }

    fn handle_pointer_down(
        &mut self,
        state: &mut super::InteractionContext,
        view_id: ViewId,
        event: PointerEvent,
    ) -> bool {
        self.pointer_down_view = Some(view_id);
        self.pointer_down_time = Instant::now();

        // Set pressed state by key in external state
        if let Some(view) = self.find_view_recursive(&self.root, view_id)
            && let Some(key) = view.get_key()
        {
            state.set_pressed(key.to_owned(), true);

            // Create ripple if the view has ripple enabled
            if let Some(ripple_color) = view.style.ripple_color {
                if let Some(bounds) = super::view_tree_hit_test::get_bounds(self, view_id) {
                    let origin = [
                        ((event.x - bounds.x) / bounds.width).clamp(0.0, 1.0),
                        ((event.y - bounds.y) / bounds.height).clamp(0.0, 1.0),
                    ];
                    state.add_ripple(key.to_owned(), origin, ripple_color);
                }
            }

            // Propagate pressed to delegate keys (for compound widgets like sliders)
            if let Some(interactive) = &view.interactive {
                for delegate_key in &interactive.pressed_delegates {
                    state.set_pressed(delegate_key.clone(), true);
                }
            }
        }

        // Set focus by key (fires on_blur/on_focus callbacks)
        if let Some(view) = self.find_view_recursive(&self.root, view_id)
            && let Some(key) = view.get_key()
        {
            self.change_focus(state, Some(key.to_owned().into()));
        }
        state.set_focus_visible(false);

        // Check for drag source — start a pending drag interaction
        if event.button == 0 {
            let has_drag_source = self
                .find_view_recursive(&self.root, view_id)
                .and_then(|v| v.drag_config())
                .and_then(|dc| dc.source.as_ref())
                .is_some();

            if has_drag_source {
                // Extract drag data and threshold from the view
                let view = self.find_view_recursive(&self.root, view_id).unwrap();
                let drag_config = view.drag_config().unwrap();
                let source = drag_config.source.as_ref().unwrap();
                let data = source.data.clone();
                let threshold = source.threshold;

                self.drag_interaction = Some(super::drag::DragInteraction::new(
                    view_id, data, event.x, event.y, threshold,
                ));
                self.captured_view = Some(view_id);
                return true;
            }
        }

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_down.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    fn handle_pointer_up(
        &mut self,
        state: &mut super::InteractionContext,
        view_id: ViewId,
        mut event: PointerEvent,
    ) -> bool {
        // If a drag interaction is active, handle the drop/cancel
        if self.drag_interaction.is_some() {
            return self.handle_drag_up(state, event.x, event.y);
        }

        let was_captured = self.captured_view.is_some();

        // Clear pressed state for the view that was pressed
        if let Some(down_view) = self.pointer_down_view
            && let Some(view) = self.find_view_recursive(&self.root, down_view)
            && let Some(key) = view.get_key()
        {
            state.set_pressed(key.to_owned(), false);

            // Release ripples (triggers fade phase)
            if view.style.ripple_color.is_some() {
                state.release_ripples(key);
            }

            // Clear delegate keys too
            if let Some(interactive) = &view.interactive {
                for delegate_key in &interactive.pressed_delegates {
                    state.set_pressed(delegate_key.clone(), false);
                }
            }
        }

        if self.pointer_down_view == Some(view_id) {
            event.click_count = self.compute_click_count(event.x, event.y);

            let is_context_menu = event.button == 1
                || (cfg!(target_os = "macos") && event.button == 0 && event.modifiers.ctrl);

            if is_context_menu
                && let Some(result) =
                    self.call_handler(view_id, |h| h.on_context_menu.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                self.pointer_down_view = None;
                return true;
            }

            if event.click_count >= 2
                && let Some(result) =
                    self.call_handler(view_id, |h| h.on_double_click.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                self.pointer_down_view = None;
                return true;
            }

            if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                self.pointer_down_view = None;
                return true;
            }
        }

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_up.as_ref(), &event) {
            if matches!(result, EventResult::Release) || was_captured {
                self.captured_view = None;
            }
            self.pointer_down_view = None;
            return self.handle_result(result, view_id);
        }

        self.pointer_down_view = None;
        false
    }

    fn handle_pointer_move(
        &mut self,
        state: &mut super::InteractionContext,
        view_id: ViewId,
        event: PointerEvent,
    ) -> bool {
        // If a drag interaction is active, drive the state machine instead of normal move handling
        if self.drag_interaction.is_some() {
            return self.handle_drag_move(state, event.x, event.y);
        }

        self.update_hover(state, event.x, event.y, &event);

        // Update reveal highlight for views with reveal enabled
        if let Some(view) = self.find_view_recursive(&self.root, view_id)
            && let Some(reveal_color) = view.style.reveal_color
            && let Some(key) = view.get_key()
        {
            if let Some(bounds) = super::view_tree_hit_test::get_bounds(self, view_id) {
                let reveal = state.get_or_create_reveal(key.to_owned(), reveal_color);
                reveal.position = [
                    ((event.x - bounds.x) / bounds.width).clamp(0.0, 1.0),
                    ((event.y - bounds.y) / bounds.height).clamp(0.0, 1.0),
                ];
                reveal.active = true;
            }
        }

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_move.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    fn update_hover(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
        event: &PointerEvent,
    ) {
        let new_key = self.interactive_key_at(x, y);

        // Check if hover changed by comparing keys
        let old_key = state.hovered().map(|s| s.to_owned());
        if new_key.map(|s| s as &str) != old_key.as_deref() {
            // Call on_mouse_leave for old view
            if let Some(ref old_key_str) = old_key
                && let Some(old_id) = self.find_view_by_key(old_key_str)
            {
                let _ = self.call_handler(old_id, |h| h.on_mouse_leave.as_ref(), event);

                // Deactivate reveal highlight on hover leave
                if let Some(reveal) = state.get_reveal_mut(old_key_str) {
                    reveal.active = false;
                }
            }

            // Call on_mouse_enter for new view
            if let Some(new_key_str) = new_key {
                if let Some(new_id) = self.find_view_by_key(new_key_str) {
                    let _ = self.call_handler(new_id, |h| h.on_mouse_enter.as_ref(), event);
                }
                state.set_hovered(Some(new_key_str.to_owned()));
            } else {
                state.set_hovered(None::<&str>);
            }
        }
    }

    /// Handle a scroll event using external interaction state.
    ///
    /// This is the external-state variant of [`handle_scroll_event`](Self::handle_scroll_event).
    /// Scroll events update scroll offsets (structural) rather than interaction state,
    /// so the state parameter is unused but kept for API consistency.
    #[allow(clippy::only_used_in_recursion)]
    pub fn handle_scroll_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: ScrollEvent,
    ) -> bool {
        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();
            let blocks_pointer = self.overlays[i].blocks_pointer;

            let hit = if let Some(transform) = self.overlays[i].tree.transform() {
                let (screen_x, screen_y) =
                    transform.apply_scale(local_bounds.x, local_bounds.y, &local_bounds);
                let screen_bounds = Rect::new(
                    screen_x,
                    screen_y,
                    local_bounds.width * transform.scale,
                    local_bounds.height * transform.scale,
                );
                screen_bounds.contains(event.x, event.y)
            } else {
                local_bounds.contains(event.x, event.y)
            };

            if hit {
                // Pass screen coordinates directly — the overlay tree's
                // internal hit testing already applies inverse_transform.
                self.overlays[i]
                    .tree
                    .handle_scroll_event(state, event);
                return true;
            }

            if blocks_pointer {
                return true;
            }
        }

        // Route to main tree
        self.handle_scroll_event_internal(event)
    }

    /// Handle a keyboard event using external interaction state.
    ///
    /// This is the external-state variant of [`handle_key_event`](Self::handle_key_event).
    /// Tab/Shift+Tab navigation and Space/Enter activation update the provided
    /// [`InteractionContext`](super::InteractionContext).
    pub fn handle_key_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        // Route to overlay with focus trap (front to back)
        for i in (0..self.overlays.len()).rev() {
            if self.overlays[i].traps_focus {
                // Overlays share the external InteractionContext
                return self.overlays[i]
                    .tree
                    .handle_key_event(state, event);
            }
        }

        self.handle_key_event_internal(state, event)
    }

    fn handle_key_event_internal(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        // Escape during drag cancels the drag
        if let KeyEvent::Down { key: Key::Escape, .. } = &event {
            if self.drag_interaction.is_some() {
                return self.handle_drag_escape(state);
            }
        }

        // Tab navigation
        if let KeyEvent::Down {
            key: Key::Tab,
            modifiers,
            ..
        } = &event
        {
            state.set_focus_visible(true);
            if let Some(next_id) = self.focus_next(state, modifiers.shift) {
                // Update external state with new focus (fires on_blur/on_focus)
                if let Some(view) = self.find_view_recursive(&self.root, next_id)
                    && let Some(key) = view.get_key()
                {
                    self.change_focus(state, Some(key.to_owned().into()));
                }
                return true;
            }
        }

        // Get focused view from external state
        let Some(focused_key) = state.focused() else {
            return false;
        };
        let Some(focused_id) = self.find_view_by_key(focused_key) else {
            return false;
        };

        // Arrow key navigation within focus groups
        if let KeyEvent::Down { key, .. } = &event {
            let direction = match key {
                Key::Left => Some(FocusDirection::Left),
                Key::Right => Some(FocusDirection::Right),
                Key::Up => Some(FocusDirection::Up),
                Key::Down => Some(FocusDirection::Down),
                _ => None,
            };

            if let Some(dir) = direction
                && let Some(next_id) = self.navigate_in_group_from(focused_id, dir)
            {
                state.set_focus_visible(true);
                // Update focus (fires on_blur/on_focus callbacks)
                if let Some(view) = self.find_view_recursive(&self.root, next_id)
                    && let Some(key) = view.get_key()
                {
                    self.change_focus(state, Some(key.to_owned().into()));
                }
                return true;
            }
        }

        // Space/Enter on focused element triggers click
        if let KeyEvent::Down {
            key: Key::Space | Key::Enter,
            modifiers,
        } = &event
            && let Some(bounds) = self.get_bounds(focused_id)
        {
            let parent_bounds = self
                .find_parent(focused_id)
                .and_then(|pid| self.get_bounds(pid));
            let pointer_event = PointerEvent {
                x: bounds.x + bounds.width / 2.0,
                y: bounds.y + bounds.height / 2.0,
                local_x: bounds.width / 2.0,
                local_y: bounds.height / 2.0,
                button: 0,
                click_count: 1,
                pointer_type: PointerType::Mouse,
                modifiers: *modifiers,
                buttons_down: 0,
                view_width: bounds.width,
                view_height: bounds.height,
                parent_width: parent_bounds.map(|b| b.width).unwrap_or(0.0),
                parent_height: parent_bounds.map(|b| b.height).unwrap_or(0.0),
            };
            if let Some(result) =
                self.call_handler(focused_id, |h| h.on_click.as_ref(), &pointer_event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                return true;
            }
        }

        match &event {
            KeyEvent::Down { .. } => {
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_down.as_ref(), &event)
                {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
            KeyEvent::Up { .. } => {
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_up.as_ref(), &event)
                {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
            KeyEvent::Char { .. } => {
                // Deliver character events to the focused view's key_down handler
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_down.as_ref(), &event)
                {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
        }
        false
    }

    /// Tab navigation using external focus state.
    ///
    /// Returns the ViewId of the next/previous focusable view based on
    /// the currently focused view in `state`. Does not modify `state` -
    /// caller should use the returned ViewId to update focus if desired.
    ///
    /// Views are ordered by (tab_index, tree_order). Views with
    /// `tab_index(-1)` are skipped.
    pub fn focus_next(
        &self,
        state: &super::InteractionContext,
        reverse: bool,
    ) -> Option<ViewId> {
        let mut focusable = self.collect_focusable_views();
        focusable.retain(|(_, tab_index, _, _, _)| *tab_index != Some(-1));

        if focusable.is_empty() {
            return None;
        }

        focusable.sort_by(|a, b| {
            let a_idx = a.1.unwrap_or(i32::MAX);
            let b_idx = b.1.unwrap_or(i32::MAX);
            a_idx.cmp(&b_idx).then(a.2.cmp(&b.2))
        });

        // Find current position using external state
        let current_pos = state.focused().and_then(|key| {
            let view_id = self.find_view_by_key(key)?;
            focusable.iter().position(|(vid, _, _, _, _)| *vid == view_id)
        });

        let next_pos = match (current_pos, reverse) {
            (None, false) => 0,
            (None, true) => focusable.len() - 1,
            (Some(pos), false) => (pos + 1) % focusable.len(),
            (Some(pos), true) => (pos + focusable.len() - 1) % focusable.len(),
        };

        Some(focusable[next_pos].0)
    }

    /// Spatial navigation that doesn't mutate internal focus state.
    ///
    /// Returns the ViewId of the nearest focusable view in the given direction.
    fn navigate_in_group_from(
        &self,
        from_id: ViewId,
        direction: FocusDirection,
    ) -> Option<ViewId> {
        let group = self
            .find_view_recursive(&self.root, from_id)
            .and_then(|v| v.focus_group.clone())?;

        let focusable = self.collect_focusable_views();
        let group_members: Vec<_> = focusable
            .iter()
            .filter(|(_, _, _, fg, _)| {
                fg.as_ref()
                    .is_some_and(|g| g == &group || g.starts_with(&format!("{}/", group)))
            })
            .collect();

        if group_members.len() <= 1 {
            return None;
        }

        let current = group_members
            .iter()
            .find(|(vid, _, _, _, _)| *vid == from_id)?;
        let current_bounds = current.4;

        self.find_nearest_in_direction(current_bounds, &group_members, from_id, direction)
    }

    // ==========================================================================
    // Tab Navigation (internal helpers)
    // ==========================================================================

    /// Collects all focusable views with their metadata for tab ordering.
    ///
    /// Returns: Vec<(ViewId, tab_index, tree_order, focus_group, bounds)>
    fn collect_focusable_views(&self) -> Vec<super::view_tree::FocusableViewInfo> {
        let mut result = Vec::new();
        let mut tree_order = 0;
        self.collect_focusable_recursive(&self.root, 0.0, 0.0, &mut tree_order, &mut result);
        result
    }

    fn collect_focusable_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        tree_order: &mut usize,
        result: &mut Vec<super::view_tree::FocusableViewInfo>,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            *tree_order += 1;
            for child in &view.children {
                self.collect_focusable_recursive(child, parent_x, parent_y, tree_order, result);
            }
            return;
        };
        let Ok(layout) = self.layout.get_layout(node) else {
            *tree_order += 1;
            for child in &view.children {
                self.collect_focusable_recursive(child, parent_x, parent_y, tree_order, result);
            }
            return;
        };

        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let bounds = Rect::new(x, y, layout.size.width, layout.size.height);

        if self.is_view_focusable(view) {
            result.push((
                view.id(),
                view.tab_index,
                *tree_order,
                view.focus_group.clone(),
                bounds,
            ));
        }

        *tree_order += 1;

        for child in &view.children {
            self.collect_focusable_recursive(child, x, y, tree_order, result);
        }
    }

    /// Checks if a view is focusable.
    ///
    /// A view is focusable if:
    /// 1. `focusable` is not explicitly `Some(false)`, AND
    /// 2. Has `on_click`, `on_focus`, `on_key_down`, or an interactive Role
    fn is_view_focusable(&self, view: &View) -> bool {
        // Explicit override takes precedence
        if let Some(focusable) = view.focusable {
            return focusable;
        }

        // Check for interactive handlers
        if let Some(handlers) = &view.handlers
            && (handlers.on_click.is_some()
                || handlers.on_focus.is_some()
                || handlers.on_key_down.is_some())
        {
            return true;
        }

        // Check for interactive role (requires a11y feature)
        #[cfg(feature = "a11y")]
        {
            use crate::a11y::Role;
            if matches!(
                view.a11y.role,
                Role::Button
                    | Role::Checkbox
                    | Role::RadioButton
                    | Role::TextField
                    | Role::Link
                    | Role::Slider
                    | Role::Tab
                    | Role::MenuItem
            ) {
                return true;
            }
        }

        false
    }

    // ==========================================================================
    // Spatial Navigation (Focus Groups)
    // ==========================================================================

    /// Navigates focus within the current focus group using arrow keys.
    ///
    /// Arrow keys move focus based on visual position within the group.
    /// Returns true if focus moved, false if at boundary or not in a group.
    ///
    fn find_nearest_in_direction(
        &self,
        from: Rect,
        candidates: &[&super::view_tree::FocusableViewInfo],
        exclude: ViewId,
        direction: FocusDirection,
    ) -> Option<ViewId> {
        let from_center_x = from.x + from.width / 2.0;
        let from_center_y = from.y + from.height / 2.0;

        candidates
            .iter()
            .filter(|(vid, _, _, _, _)| *vid != exclude)
            .filter(|(_, _, _, _, bounds)| {
                let c_center_x = bounds.x + bounds.width / 2.0;
                let c_center_y = bounds.y + bounds.height / 2.0;

                match direction {
                    FocusDirection::Right => c_center_x > from_center_x,
                    FocusDirection::Left => c_center_x < from_center_x,
                    FocusDirection::Down => c_center_y > from_center_y,
                    FocusDirection::Up => c_center_y < from_center_y,
                }
            })
            .min_by(|a, b| {
                let dist_a = self.directional_distance(from, a.4, direction);
                let dist_b = self.directional_distance(from, b.4, direction);
                dist_a
                    .partial_cmp(&dist_b)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(vid, _, _, _, _)| *vid)
    }

    fn directional_distance(&self, from: Rect, to: Rect, direction: FocusDirection) -> f32 {
        let from_cx = from.x + from.width / 2.0;
        let from_cy = from.y + from.height / 2.0;
        let to_cx = to.x + to.width / 2.0;
        let to_cy = to.y + to.height / 2.0;

        let dx = to_cx - from_cx;
        let dy = to_cy - from_cy;

        // Weight perpendicular distance more heavily to prefer aligned elements
        match direction {
            FocusDirection::Left | FocusDirection::Right => dx.abs() + dy.abs() * 2.0,
            FocusDirection::Up | FocusDirection::Down => dy.abs() + dx.abs() * 2.0,
        }
    }

    /// Returns the cursor style for the specified view.
    ///
    /// Returns the default cursor style if the view doesn't exist.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Get cursor for hovered view
    /// if let Some(hovered_key) = state.hovered() {
    ///     if let Some(view_id) = tree.find_view_by_key(hovered_key) {
    ///         let cursor = tree.cursor_for_view(view_id);
    ///         window.set_cursor(cursor.to_winit());
    ///     }
    /// }
    /// ```
    pub fn cursor_for_view(&self, view_id: ViewId) -> crate::api::CursorStyle {
        self.find_view_recursive(&self.root, view_id)
            .map(|view| view.style.cursor)
            .unwrap_or_default()
    }

    /// Captures pointer events to a specific view (for drag operations).
    pub fn capture_pointer(&mut self, view_id: ViewId) {
        self.captured_view = Some(view_id);
    }

    /// Releases pointer capture.
    pub fn release_pointer(&mut self) {
        self.captured_view = None;
    }

    /// Returns the view that has captured pointer events, if any.
    pub fn captured(&self) -> Option<ViewId> {
        self.captured_view
    }

    /// Sets the double-click interval.
    pub fn set_double_click_interval(&mut self, interval: std::time::Duration) {
        self.double_click_interval = interval;
    }

    /// Sets the maximum distance for multi-click detection.
    pub fn set_double_click_distance(&mut self, distance: f32) {
        self.double_click_distance = distance;
    }

    // ==========================================================================
    // Drag and Drop (Public API)
    // ==========================================================================

    /// Returns the current phase of the drag-and-drop system.
    ///
    /// Framework authors can use this to query whether a drag is in progress
    /// and show appropriate UI (e.g., a drag preview overlay).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::DragState;
    ///
    /// if tree.drag_phase() == DragState::Active {
    ///     // Show drag preview overlay
    /// }
    /// ```
    pub fn drag_phase(&self) -> crate::api::drag::DragState {
        self.drag_interaction
            .as_ref()
            .map(|di| di.phase())
            .unwrap_or_default()
    }

    // ==========================================================================
    // Drag and Drop (Internal Handlers)
    // ==========================================================================

    /// Finds the valid drop target under the cursor, if any.
    ///
    /// Performs hit testing, then walks up to the nearest interactive ancestor,
    /// and checks if it has a `DropTarget` that accepts the current drag payload.
    fn find_drop_target_at(&self, x: f32, y: f32) -> Option<ViewId> {
        let drag = self.drag_interaction.as_ref()?;
        let data = drag.data();

        // Hit test to find the view under the cursor
        let hit_id = self.interactive_view_at(x, y)?;

        // Don't allow dropping on the drag source itself
        if hit_id == drag.source_id() {
            return None;
        }

        // Check if this view has a DropTarget that accepts the payload
        let view = self.find_view_recursive(&self.root, hit_id)?;
        let drag_config = view.drag_config()?;
        let target = drag_config.target.as_ref()?;
        if (target.accepts)(data) {
            Some(hit_id)
        } else {
            None
        }
    }

    /// Handle pointer move during a drag operation.
    fn handle_drag_move(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
    ) -> bool {
        // Find valid drop target under cursor
        let target = self.find_drop_target_at(x, y);

        // Drive the state machine (take and put back to satisfy borrow checker)
        let mut drag = self.drag_interaction.take().unwrap();
        let actions = drag.handle_move(x, y, target);
        self.drag_interaction = Some(drag);

        // Execute actions
        self.execute_drag_actions(state, actions);
        true
    }

    /// Handle pointer up during a drag operation.
    fn handle_drag_up(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
    ) -> bool {
        let drag = self.drag_interaction.take().unwrap();
        let actions = drag.handle_up(x, y);
        self.execute_drag_actions(state, actions);

        // Clean up
        self.drag_interaction = None;
        self.captured_view = None;
        self.pointer_down_view = None;

        // Clear pressed state on the source
        // (pressed was set in handle_pointer_down before the drag was created)
        state.clear_pressed();
        true
    }

    /// Handle Escape key during a drag operation.
    fn handle_drag_escape(
        &mut self,
        state: &mut super::InteractionContext,
    ) -> bool {
        let drag = self.drag_interaction.take().unwrap();
        let actions = drag.handle_escape();
        self.execute_drag_actions(state, actions);

        // Clean up
        self.drag_interaction = None;
        self.captured_view = None;
        self.pointer_down_view = None;
        state.clear_pressed();
        true
    }

    /// Execute a batch of DragActions produced by the state machine.
    fn execute_drag_actions(
        &self,
        state: &mut super::InteractionContext,
        actions: Vec<super::drag::DragAction>,
    ) {
        use super::drag::DragAction;

        for action in actions {
            match action {

                DragAction::Activated { source_id, .. } => {
                    // Fire on_drag_start callback on the source view
                    if let Some(view) = self.find_view_recursive(&self.root, source_id) {
                        if let Some(dc) = view.drag_config() {
                            if let Some(ref handler) = dc.on_drag_start {
                                if let Some(source) = &dc.source {
                                    let _ = handler(&source.data);
                                }
                            }
                        }
                    }
                    // Cursor change to Grabbing is handled by the cursor system
                    // via the interaction state — the source view's cursor will
                    // remain as set, but the framework can override via CursorStyle.
                    state.set_cursor(crate::api::CursorStyle::Grabbing);
                }

                DragAction::Moved { over_target, .. } => {
                    // Update cursor based on whether we're over a valid target
                    if over_target.is_some() {
                        state.set_cursor(crate::api::CursorStyle::Grabbing);
                    } else {
                        state.set_cursor(crate::api::CursorStyle::NoDrop);
                    }
                }

                DragAction::EnteredTarget { target_id } => {
                    // Set drag_over state
                    if let Some(view) = self.find_view_recursive(&self.root, target_id) {
                        if let Some(key) = view.get_key() {
                            state.set_drag_over(Some(key.to_owned()));
                        }

                        // Fire on_drag_enter callback
                        if let Some(dc) = view.drag_config() {
                            if let Some(ref handler) = dc.on_drag_enter {
                                if let Some(drag) = &self.drag_interaction {
                                    let _ = handler(drag.data());
                                }
                            }
                        }
                    }
                }

                DragAction::LeftTarget { target_id } => {
                    // Clear drag_over state
                    state.set_drag_over(None::<&str>);

                    // Fire on_drag_leave callback
                    if let Some(view) = self.find_view_recursive(&self.root, target_id) {
                        if let Some(dc) = view.drag_config() {
                            if let Some(ref handler) = dc.on_drag_leave {
                                let _ = handler();
                            }
                        }
                    }
                }

                DragAction::Dropped { target_id, data, x, y } => {
                    // Clear drag_over state
                    state.set_drag_over(None::<&str>);

                    // Fire on_drop callback on the target
                    if let Some(view) = self.find_view_recursive(&self.root, target_id) {
                        if let Some(dc) = view.drag_config() {
                            if let Some(ref handler) = dc.on_drop {
                                let _ = handler(data, x, y);
                            }
                        }
                    }

                    // Restore cursor
                    state.clear_cursor_override();
                }

                DragAction::Cancelled => {
                    // Clear drag_over state and restore cursor
                    state.set_drag_over(None::<&str>);
                    state.clear_cursor_override();
                }
            }
        }
    }
}
