//! Event handling methods for ViewTree.
//!
//! This module contains all event handling, focus navigation, and pointer
//! capture methods for ViewTree, extracted from view_tree.rs for maintainability.
//! The methods are implemented as an `impl ViewTree` block.

use web_time::Instant;

use crate::api::events::{
    Event, EventResult, FilterResult, KeyEvent, MagnifyEvent, Modifiers, PointerEvent,
    PointerEventKind, PointerType, ScrollEvent, ScrollPhase,
};
use crate::api::shortcuts::Key;
use crate::api::{InteractionState, View, ViewId};

use super::overlay::OverlayFocus;
use super::types::{FocusDirection, Rect};
use super::view_tree::ViewTree;
use super::view_tree_hit_test::{hit_path, path_to_root};

/// The interaction state one press set, so that ending the press clears
/// exactly that and nothing a later press or a rebuild put there.
///
/// Held by key, not `ViewId`, so it survives the rebuilds a press commonly
/// causes (a pressed style that changes layout, a handler that sets a signal).
#[derive(Debug, Default, Clone)]
pub(super) struct PressFeedback {
    /// Keys marked pressed: the press chain.
    pressed: Vec<std::borrow::Cow<'static, str>>,
    /// Keys a ripple was started on.
    rippled: Vec<std::borrow::Cow<'static, str>>,
}

/// The view that owns a press, and how it came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PressOwner {
    /// Receives the release and the synthesized click.
    pub(super) view: ViewId,
    /// The owner consumed the press in `on_pointer_down`, so the whole
    /// sequence is its own: the click it synthesizes does not bubble. A text
    /// field inside a clickable row places its caret without clicking the row.
    /// An owner that only [claimed](claims_press) the press — it has click
    /// handlers — passes what they propagate to its ancestors.
    pub(super) consumed_press: bool,
}

/// A stop in the Tab order: a focusable view and the key focus knows it by.
type TabStop = (ViewId, String);

/// What a walk of a tree gathers for its Tab order.
struct FocusWalk<'a> {
    views: Vec<super::view_tree::FocusableViewInfo>,
    /// The layers in the Tab order, by index among the overlays, and their
    /// keys.
    layers: Vec<(usize, &'a str)>,
    /// Where the walk met the view that registered a layer: the view's
    /// place in tree order, and the layer's index.
    anchors: Vec<(usize, usize)>,
    /// The place in tree order of the next view the walk visits.
    tree_order: usize,
}

/// Whether a view takes a press it does not consume in `on_pointer_down`:
/// it has something that a release or a drag will deliver to.
///
/// A view without any of these — a label, a tooltip trigger, a hover-styled
/// box, a scroll viewport — is transparent to presses, and the press goes on
/// to its parent.
fn claims_press(view: &View) -> bool {
    let handles_clicks = view.handlers.as_ref().is_some_and(|h| {
        h.on_click.is_some() || h.on_double_click.is_some() || h.on_context_menu.is_some()
    });
    handles_clicks
        || view
            .drag_config()
            .is_some_and(|config| config.source.is_some())
}

/// Whether a scroll event continues a gesture already under way — a finger's
/// moves, its lift or cancel, or the OS momentum after it — rather than
/// starting one. These go to the scroller the gesture latched onto.
fn continues_scroll_gesture(event: &ScrollEvent) -> bool {
    event.momentum
        || matches!(
            event.phase,
            ScrollPhase::Moved | ScrollPhase::Ended | ScrollPhase::Cancelled
        )
}

/// Whether a handler's result ends a bubbling walk.
pub(super) fn handled(result: EventResult) -> bool {
    result != EventResult::Propagate
}

/// What became of a scroll event, for callers that need the two ways of not
/// consuming kept apart.
///
/// The touch layer arbitrates on the difference. A scroll container pinned at
/// the edge a drag pushes toward declines it, but the sequence is still a
/// scroll — the finger can come back — so it keeps drag-scrolling; only a drag
/// with no scroll container under it at all belongs to pointer dispatch. The
/// public `handle_scroll_event` collapses both to "not consumed".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScrollDelivery {
    /// No scroll container under the point.
    NoTarget,
    /// A scroll container saw it and declined — it has no room in this
    /// direction.
    Declined,
    /// A scroll container consumed it.
    Consumed,
}

/// The result of yielding a declined edge pan to the next ancestor, told back
/// to the `Begin` loop in [`ViewTree::drive_pan_move`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum YieldOutcome {
    /// A next pan was armed and its threshold is already met — offer its `Begin`.
    Crossed,
    /// A next pan was armed but sits below its own threshold — wait for travel.
    Pending,
    /// No edge-matching ancestor remained; the pan interaction was cleared.
    Exhausted,
}

/// Whether a candidate pan filters the same screen edge a declining pan already
/// certified the press against — in which case the candidate's own strip width
/// is not re-tested (see [`ViewTree::yield_pan_to_next_ancestor`]).
///
/// `None` on either side is never a match: a pan that arms anywhere claims no
/// side, and neither grants nor inherits an exemption.
fn same_edge(
    candidate: Option<crate::api::PanEdge>,
    declined: Option<crate::api::PanEdge>,
) -> bool {
    matches!((candidate, declined), (Some(a), Some(b)) if a == b)
}

impl ViewTree {
    // ==========================================================================
    // Event Dispatch (Public API)
    // ==========================================================================

    /// Dispatch a click event directly to a specific view.
    ///
    /// This is useful for keyboard activation (Enter/Space on focused buttons).
    /// Returns true if the click handler consumed the event.
    pub fn dispatch_click(&mut self, view_id: ViewId) -> bool {
        crate::api::batch(|| {
            // Get view position for the event coordinates (rendered bounds, so
            // the synthesized window position matches where the view is painted)
            let (x, y) = self
                .get_rendered_bounds(view_id)
                .map(|r| self.tree_to_window(r.x, r.y))
                .unwrap_or((0.0, 0.0));

            let bounds = self.get_rendered_bounds(view_id);
            let parent_bounds = self
                .find_parent(view_id)
                .and_then(|pid| self.get_rendered_bounds(pid));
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

            self.bubble_pointer_handler(
                &path_to_root(self, view_id),
                |h| h.on_click.as_ref(),
                &event,
                PointerEventKind::Click,
            )
            .is_some()
        })
    }

    /// Delivers a key press to one view's own key handler, without the
    /// bubbling a real key press does.
    ///
    /// The caller has a specific view in mind — a screen reader stepping the
    /// control it is on — so an ancestor that happens to answer the same key
    /// must not answer for it. Returns whether the view's handler consumed it.
    pub fn dispatch_key(&mut self, view_id: ViewId, key: crate::api::shortcuts::Key) -> bool {
        crate::api::batch(|| {
            let event = KeyEvent::Down {
                key,
                modifiers: self.modifiers,
            };
            self.call_key_handler(view_id, |h| h.on_key_down.as_ref(), &event)
                .is_some_and(handled)
        })
    }

    /// Offers a pointer event to each view of `path` in order, until one
    /// handles it (returns anything but [`EventResult::Propagate`]).
    ///
    /// Returns the view that handled it and its result, or `None` when every
    /// view on the path lacked the handler or propagated. A view's event
    /// filter runs whenever the event reaches that view, as it does for a
    /// directly targeted event.
    pub(super) fn bubble_pointer_handler<'a, F>(
        &'a self,
        path: &[ViewId],
        get_handler: F,
        event: &PointerEvent,
        kind: PointerEventKind,
    ) -> Option<(ViewId, EventResult)>
    where
        F: Fn(
                &'a crate::api::EventHandlers,
            ) -> Option<&'a Box<dyn Fn(&PointerEvent) -> EventResult + 'static>>
            + Copy,
    {
        path.iter().find_map(|&id| {
            self.call_handler(id, get_handler, event, kind)
                .filter(|&result| handled(result))
                .map(|result| (id, result))
        })
    }

    /// Advances the multi-click counter for a press at `(x, y)`.
    ///
    /// Called once per pointer press, from [`handle_pointer_down`](Self::handle_pointer_down):
    /// the press's count is stamped on the down event and reused for the
    /// matching up/click, mirroring how platforms assign clickCount at
    /// mouse-down. Counting it again at release would double-advance —
    /// a quick single click would report a double.
    ///
    /// The count caps at 3 (triple-click).
    pub(super) fn update_click_count(&mut self, button: u8, x: f32, y: f32) -> u8 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time);
        let distance =
            ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

        // A press continues the sequence when it's the same button, quick
        // enough, and close enough to the previous press.
        let is_continuation = button == self.last_click_button
            && elapsed < self.double_click_interval
            && distance < self.double_click_distance;

        self.click_count = if is_continuation {
            (self.click_count + 1).min(3)
        } else {
            1
        };

        self.last_click_time = now;
        self.last_click_pos = (x, y);
        self.last_click_button = button;
        self.click_count
    }

    /// Delivers a scroll event within this tree, overlays aside.
    ///
    /// A gesture **latches** onto the first scroller that consumes it, as
    /// browsers and AppKit do: its later moves, its lift and the OS momentum
    /// after it go to that scroller alone, and a decline there is final for
    /// the gesture. A fling that reaches the end of a list stops at the list
    /// instead of carrying on into the page behind it; the next gesture can
    /// scroll the page.
    ///
    /// Until a gesture latches — its start, or any event with no phase such
    /// as a mouse wheel — the event walks the scrollers on the hit path from
    /// the deepest up, until one consumes. The walk ends early at a view that
    /// [contains scrolls](crate::api::Style::contain_scroll) and at the view of
    /// an armed pan: a drag the scrollers below a sheet's pan declined belongs
    /// to the pan, not to a scroller behind the sheet.
    pub(super) fn deliver_scroll_internal(&mut self, event: ScrollEvent) -> ScrollDelivery {
        if continues_scroll_gesture(&event)
            && let Some(latched) = self
                .scroll_latch
                .as_deref()
                .and_then(|key| self.find_view_by_key(key))
        {
            let delivery = match self.call_scroll_handler(latched, &event) {
                Some(result) if handled(result) => ScrollDelivery::Consumed,
                Some(_) => ScrollDelivery::Declined,
                None => ScrollDelivery::NoTarget,
            };
            if event.phase == ScrollPhase::Cancelled
                || (event.momentum && event.phase == ScrollPhase::Ended)
            {
                self.scroll_latch = None;
            }
            return delivery;
        }

        // Only a finger's own events latch; a wheel has no gesture to hold.
        let latches =
            !event.momentum && matches!(event.phase, ScrollPhase::Started | ScrollPhase::Moved);
        let pan_view = self.pan_interaction.as_ref().map(|pan| pan.pan_view());

        let mut delivery = ScrollDelivery::NoTarget;
        for id in hit_path(self, event.x, event.y) {
            let Some(view) = self.view_at(id) else {
                continue;
            };
            let contains = view.style.contain_scroll;
            if view.has_scroll_handler() {
                match self.call_scroll_handler(id, &event) {
                    Some(result) if handled(result) => {
                        if latches {
                            self.scroll_latch = self
                                .view_at(id)
                                .and_then(|v| v.get_key())
                                .map(|key| std::borrow::Cow::Owned(key.to_owned()));
                        }
                        return ScrollDelivery::Consumed;
                    }
                    Some(_) => delivery = ScrollDelivery::Declined,
                    None => {}
                }
            }
            if contains || pan_view == Some(id) {
                break;
            }
        }
        delivery
    }

    /// Drops the scroll latch of this tree and every overlay within it.
    fn release_scroll_latches(&mut self) {
        self.scroll_latch = None;
        for overlay in &mut self.overlays {
            overlay.tree.release_scroll_latches();
        }
    }

    /// Whether this tree or an overlay within it holds a scroll gesture's latch.
    fn holds_scroll_latch(&self) -> bool {
        self.scroll_latch.is_some() || self.overlays.iter().any(|o| o.tree.holds_scroll_latch())
    }

    /// Internal magnify event handling for the main tree.
    ///
    /// Uses `magnifiable_view_at` to bubble magnify events up to the nearest
    /// ancestor with a magnify handler. This allows pinch-to-zoom over child
    /// elements to zoom the parent container.
    pub(super) fn handle_magnify_event_internal(&mut self, event: MagnifyEvent) -> bool {
        let Some(view_id) = self.magnifiable_view_at(event.x, event.y) else {
            return false;
        };

        if let Some(result) = self.call_magnify_handler(view_id, &event) {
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
        kind: PointerEventKind,
    ) -> Option<EventResult>
    where
        F: Fn(
            &'a crate::api::EventHandlers,
        ) -> Option<&'a Box<dyn Fn(&PointerEvent) -> EventResult + 'static>>,
    {
        let view = self.view_at(view_id)?;
        let handlers = view.handlers.as_ref()?;

        // Compute local coordinates, view dimensions, and parent dimensions.
        // Rendered bounds, not layout bounds: the box the point is made local
        // to must be the painted one — a view on a `subtree_scale`d canvas or
        // mid NodeTransform slide reports local coordinates that line up with
        // the cursor. Those bounds are tree-local while event.x/y are
        // window-space, so the point first sheds the tree transform — the
        // offset an overlay layer (a popover) paints at — or every control
        // inside that layer would read the press as far outside itself.
        let event = if let Some(bounds) = self.get_rendered_bounds(view_id) {
            let (tree_x, tree_y) = self
                .window_to_tree(event.x, event.y)
                .unwrap_or((event.x, event.y));
            let (pw, ph) = self
                .find_parent(view_id)
                .and_then(|pid| self.get_rendered_bounds(pid))
                .map(|pb| (pb.width, pb.height))
                .unwrap_or((0.0, 0.0));
            PointerEvent {
                local_x: tree_x - bounds.x,
                local_y: tree_y - bounds.y,
                view_width: bounds.width,
                view_height: bounds.height,
                parent_width: pw,
                parent_height: ph,
                ..*event
            }
        } else {
            *event
        };

        // Check event filter before handler
        if let Some(ref filter) = handlers.event_filter
            && filter(&Event::Pointer(&event, kind)) == FilterResult::Consume
        {
            return Some(EventResult::Consume);
        }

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
        ) -> Option<&'a Box<dyn Fn(&KeyEvent) -> EventResult + 'static>>,
    {
        let view = self.view_at(view_id)?;
        let handlers = view.handlers.as_ref()?;

        if let Some(ref filter) = handlers.event_filter
            && filter(&Event::Key(event)) == FilterResult::Consume
        {
            return Some(EventResult::Consume);
        }

        let handler = get_handler(handlers)?;
        Some(handler(event))
    }

    pub(super) fn call_scroll_handler(
        &self,
        view_id: ViewId,
        event: &ScrollEvent,
    ) -> Option<EventResult> {
        let view = self.view_at(view_id)?;
        let handlers = view.handlers.as_ref()?;

        if let Some(ref filter) = handlers.event_filter
            && filter(&Event::Scroll(event)) == FilterResult::Consume
        {
            return Some(EventResult::Consume);
        }

        let handler = handlers.on_scroll.as_ref()?;
        Some(handler(event))
    }

    pub(super) fn call_magnify_handler(
        &self,
        view_id: ViewId,
        event: &MagnifyEvent,
    ) -> Option<EventResult> {
        let view = self.view_at(view_id)?;
        let handlers = view.handlers.as_ref()?;

        if let Some(ref filter) = handlers.event_filter
            && filter(&Event::Magnify(event)) == FilterResult::Consume
        {
            return Some(EventResult::Consume);
        }

        let handler = handlers.on_magnify.as_ref()?;
        Some(handler(event))
    }

    fn call_focus_handler<'a, F>(&'a self, view_id: ViewId, get_handler: F) -> Option<EventResult>
    where
        F: Fn(&'a crate::api::EventHandlers) -> Option<&'a Box<dyn Fn() -> EventResult + 'static>>,
    {
        let view = self.view_at(view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler())
    }

    /// Update focus, firing `on_blur` on the old view and `on_focus` on the new.
    pub(super) fn change_focus(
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

        // Either view may be in a layer in this tree's Tab order.
        if let Some(old) = &old_key
            && let Some(tree) = self.tree_holding(old)
            && let Some(old_id) = tree.find_view_by_key(old)
        {
            let _ = tree.call_focus_handler(old_id, |h| h.on_blur.as_ref());
        }
        if let Some(new) = new_key_str
            && let Some(tree) = self.tree_holding(new)
            && let Some(new_id) = tree.find_view_by_key(new)
        {
            let _ = tree.call_focus_handler(new_id, |h| h.on_focus.as_ref());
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
        crate::api::batch(|| self.handle_pointer_event_batched(state, event, kind))
    }

    fn handle_pointer_event_batched(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        // Cancel targets whoever holds gesture state, not whatever is under
        // the pointer — the finger may be nowhere near the pressed view by the
        // time the system (or a scroll steal) aborts the sequence. Positional
        // routing would misdeliver it, so every tree gets the cancel; trees
        // with no press in flight treat it as a no-op.
        if kind == PointerEventKind::Cancel {
            let mut handled = false;
            for i in (0..self.overlays.len()).rev() {
                handled |= self.overlays[i].tree.handle_pointer_cancel(state, &event);
            }
            handled |= self.handle_pointer_cancel(state, &event);
            return handled;
        }

        // If any overlay tree has captured the pointer (e.g. during a drag resize),
        // route directly to it regardless of hit testing. Without this, moving the
        // pointer outside the overlay bounds during a drag would lose the capture.
        for i in (0..self.overlays.len()).rev() {
            if self.overlays[i].tree.captured().is_some() {
                self.overlays[i]
                    .tree
                    .handle_pointer_event(state, event, kind);
                return true;
            }
        }

        // The main tree holding capture owns the sequence for exactly the same
        // reason, so it skips overlay routing too. Otherwise an overlay that
        // appears *during* the gesture swallows the very moves driving it — a
        // drawer being dragged open by a main-tree edge pan presents at Begin,
        // and from the next move on its own layer would intercept the drag
        // (by bounds, or by blocking) and the surface would freeze under the
        // finger. Capture outranks whatever has since been laid on top.
        if self.captured_view.is_some() {
            return self.handle_pointer_event_internal(state, event, kind);
        }

        // A move can carry the pointer out of the tree that holds the hover
        // and into another one, which cannot fire the leave itself.
        if kind == PointerEventKind::Move {
            self.release_hover_across_trees(state, &event);
        }

        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            let blocks_pointer = self.overlays[i].blocks_pointer;

            if self.layer_takes_pointer(i, event.x, event.y) {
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
                        // Close-animate rather than removing instantly, so the
                        // exit transition plays (a sheet slides back down, a
                        // drawer slides out). `update_overlay_animations` drops it
                        // once the spring settles.
                        self.close_overlay(&key);
                    }
                }
            }

            if blocks_pointer {
                // Nothing under a blocking layer stays hovered. A move has
                // already released it above; a press or release that arrives
                // without one (a touch tap) releases it here.
                let path = state.hover_path().to_vec();
                self.leave_hover_path(state, &path, &event);
                state.set_hovered(None::<&str>);
                return true;
            }
        }

        // Route to main tree
        self.handle_pointer_event_internal(state, event, kind)
    }

    /// Whether overlay layer `i` takes a pointer at these screen coordinates.
    ///
    /// The single definition of "which layer the pointer is over": routing and
    /// hover release must agree, or a move can be dispatched to one tree while
    /// another is told it kept the hover.
    fn layer_takes_pointer(&self, i: usize, x: f32, y: f32) -> bool {
        let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();

        let within = if let Some(transform) = self.overlays[i].tree.transform() {
            let (screen_x, screen_y) =
                transform.apply_scale(local_bounds.x, local_bounds.y, &local_bounds);
            let screen_bounds = Rect::new(
                screen_x,
                screen_y,
                local_bounds.width * transform.scale,
                local_bounds.height * transform.scale,
            );
            screen_bounds.contains(x, y)
        } else {
            local_bounds.contains(x, y)
        };

        // A content-hit-tested layer (e.g. a corner toast stack laid out
        // at the full viewport) consumes events only where one of its
        // views actually is; its empty regions pass through to the layers
        // and main tree below. `node_at` applies the tree's inverse
        // transform itself, so it takes screen coordinates.
        within
            && (!self.overlays[i].hit_test_content || self.overlays[i].tree.node_at(x, y).is_some())
    }

    /// Fires `on_mouse_leave` along the hover path when a move lands in a
    /// different tree than the one holding it.
    ///
    /// The hover path lives on the shared [`InteractionContext`], but
    /// [`update_hover`](Self::update_hover) resolves keys only within the tree
    /// handling the event. A pointer crossing from a row into an overlay above
    /// it — a menu item into its own submenu — would otherwise leave the row
    /// and its menu hovered forever: the overlay cannot find them to fire their
    /// leaves, and their tree never sees the move. Whichever tree owns the path
    /// fires them here, deepest first, and the hover is cleared so the
    /// receiving tree enters cleanly.
    fn release_hover_across_trees(
        &mut self,
        state: &mut super::InteractionContext,
        event: &PointerEvent,
    ) {
        let Some(old_key) = state.hovered().map(|s| s.to_owned()) else {
            return;
        };

        // The tree this move routes to resolves its own transitions, leave
        // included, so hand it over untouched.
        enum Keeper {
            Layer(usize),
            Main,
            /// Swallowed by a blocking layer: no tree keeps the hover.
            Blocked,
        }
        let keeper = (0..self.overlays.len())
            .rev()
            .find_map(|i| {
                if self.layer_takes_pointer(i, event.x, event.y) {
                    Some(Keeper::Layer(i))
                } else if self.overlays[i].blocks_pointer {
                    Some(Keeper::Blocked)
                } else {
                    None
                }
            })
            .unwrap_or(Keeper::Main);
        let keeper_owns = match keeper {
            Keeper::Layer(i) => self.overlays[i].tree.find_view_by_key(&old_key).is_some(),
            Keeper::Main => self.find_view_by_key(&old_key).is_some(),
            Keeper::Blocked => false,
        };
        if keeper_owns {
            return;
        }

        let path = state.hover_path().to_vec();
        self.leave_hover_path(state, &path, event);
        state.set_hovered(None::<&str>);
    }

    /// Fires the leaves of a hover path in whichever tree — this one or an
    /// overlay at any depth — owns its deepest key. Returns whether one did.
    fn leave_hover_path(
        &mut self,
        state: &mut super::InteractionContext,
        path: &[std::borrow::Cow<'static, str>],
        event: &PointerEvent,
    ) -> bool {
        let Some(deepest) = path.first() else {
            return false;
        };
        if self.find_view_by_key(deepest).is_some() {
            for key in path {
                self.leave_keyed_view(state, key, event);
            }
            return true;
        }
        self.overlays
            .iter_mut()
            .any(|overlay| overlay.tree.leave_hover_path(state, path, event))
    }

    /// Fires `on_mouse_leave` for a keyed view in this tree and stands its
    /// reveal highlight down, as a hover transition within the tree does.
    fn leave_keyed_view(
        &mut self,
        state: &mut super::InteractionContext,
        key: &str,
        event: &PointerEvent,
    ) {
        if let Some(id) = self.find_view_by_key(key) {
            let _ = self.call_handler(
                id,
                |h| h.on_mouse_leave.as_ref(),
                event,
                PointerEventKind::Leave,
            );
        }
        if let Some(reveal) = state.get_reveal_mut(key) {
            reveal.active = false;
        }
    }

    fn handle_pointer_event_internal(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        match kind {
            PointerEventKind::Down => self.handle_pointer_down(state, event),
            PointerEventKind::Up => self.handle_pointer_up(state, event),
            PointerEventKind::Move => self.handle_pointer_move(state, event),
            // These variants are only used for event filter identification,
            // not for dispatch routing.
            _ => false,
        }
    }

    /// Resolves a press: focus, the press owner, drag and pan arming, and
    /// pressed feedback.
    ///
    /// The press walks the hit path from the deepest view up. A view whose
    /// `on_pointer_down` handles it becomes the **press owner**; so does a
    /// view that [claims presses](claims_press) without consuming them. The
    /// owner receives the release and the synthesized click, as the widget
    /// that accepts a press does in Qt and AppKit. A press no view claims has
    /// no owner, and still focuses and arms a pan.
    fn handle_pointer_down(
        &mut self,
        state: &mut super::InteractionContext,
        mut event: PointerEvent,
    ) -> bool {
        // Capture is exclusive: a press arriving mid-capture (a second
        // button) goes to the holder alone.
        let (path, exclusive) = match self.captured_view {
            Some(captured) => (path_to_root(self, captured), true),
            None => (hit_path(self, event.x, event.y), false),
        };
        let Some(&deepest) = path.first() else {
            return false;
        };

        // One press = one count: the down stamps the sequence's click count;
        // the matching up/click reuses it.
        event.click_count = self.update_click_count(event.button, event.x, event.y);
        self.clear_press_feedback(state);

        // Focus goes to the nearest focusable view on the path, independent
        // of which view owns the press: pressing a tile focuses the pane it
        // sits in. With nothing focusable on the path, focus is cleared, as
        // a click on a page's background blurs its field. Before the press
        // handlers, which may read what focus changed.
        let focused_view = path
            .iter()
            .filter_map(|&id| self.view_at(id))
            .find(|view| self.is_view_focusable(view));
        let focus_key = focused_view
            .and_then(|view| view.get_key())
            .map(|key| std::borrow::Cow::Owned(key.to_owned()));
        // A press on the field that already has focus asks for the soft
        // keyboard again: it can have been dismissed without the field
        // losing focus.
        if let Some(view) = focused_view
            && state
                .focused()
                .is_some_and(|focused| Some(focused) == view.get_key())
            && self.focused_view_wants_ime(state)
        {
            state.request_ime_summon();
        }
        self.change_focus(state, focus_key);
        state.set_focus_visible(false);

        let walk = if exclusive { &path[..1] } else { &path[..] };
        let mut owner = None;
        let mut consumed = false;
        for &id in walk {
            if let Some(result) = self.call_handler(
                id,
                |h| h.on_pointer_down.as_ref(),
                &event,
                PointerEventKind::Down,
            ) && handled(result)
            {
                consumed = self.handle_result(result, id);
                owner = Some(PressOwner {
                    view: id,
                    consumed_press: true,
                });
                break;
            }
            if self.view_at(id).is_some_and(claims_press) {
                owner = Some(PressOwner {
                    view: id,
                    consumed_press: false,
                });
                break;
            }
        }
        if exclusive {
            owner = Some(PressOwner {
                view: deepest,
                consumed_press: consumed,
            });
        }
        let owner_view = owner.map(|owner| owner.view);

        // A drag arms only on the press owner, so a button inside a draggable
        // row clicks rather than drags, while the row's label drags the row.
        // The drag stays pending until the pointer moves past the threshold.
        if event.button == 0
            && let Some(owner) = owner_view
            && let Some(source) = self
                .view_at(owner)
                .and_then(|v| v.drag_config())
                .and_then(|dc| dc.source.as_ref())
        {
            let data = source.data.clone();
            let threshold = source.threshold;

            let took_capture = self.captured_view != Some(owner);
            self.drag_interaction = Some(
                super::drag::DragInteraction::new(owner, data, event.x, event.y, threshold)
                    .taking_capture(took_capture),
            );
            self.captured_view = Some(owner);
        }

        // Arm a pending pan on the nearest ancestor (or self) registering a
        // matching pan config. The press owner's press proceeds untouched
        // unless the pan later crosses its threshold and steals the sequence.
        if event.button == 0 {
            self.arm_pan(deepest, &event);
        }

        // Pressed state runs from the deepest view up to and including the
        // owner, as `:active` does along the chain: a checkbox's box and the
        // row that toggles it both depress. Nothing above the owner does.
        let chain_len = owner_view
            .and_then(|owner| path.iter().position(|&id| id == owner))
            .map_or(path.len(), |i| i + 1);
        let chain = if exclusive {
            &path[..1]
        } else {
            &path[..chain_len]
        };
        self.press_feedback = self.apply_press_feedback(state, chain, &event);
        self.press_owner = owner;

        consumed || self.drag_interaction.is_some() || self.pan_interaction.is_some()
    }

    /// Marks each keyed view of `chain` pressed, with any ripple it paints,
    /// and returns what it set.
    fn apply_press_feedback(
        &self,
        state: &mut super::InteractionContext,
        chain: &[ViewId],
        event: &PointerEvent,
    ) -> PressFeedback {
        let mut feedback = PressFeedback::default();
        for &id in chain {
            let Some(view) = self.view_at(id) else {
                continue;
            };
            let Some(key) = view.get_key() else {
                continue;
            };
            state.set_pressed(key.to_owned(), true);
            feedback.pressed.push(key.to_owned().into());

            if let Some(ripple_color) = view.style.ripple_color
                && let Some(bounds) = super::view_tree_hit_test::get_bounds(self, id)
            {
                let origin = [
                    ((event.x - bounds.x) / bounds.width).clamp(0.0, 1.0),
                    ((event.y - bounds.y) / bounds.height).clamp(0.0, 1.0),
                ];
                state.add_ripple(key.to_owned(), origin, ripple_color);
                feedback.rippled.push(key.to_owned().into());
            }
        }
        feedback
    }

    /// Ends a press: the release goes to the capture holder, else the press
    /// owner and its ancestors, and a click is synthesized on the owner when
    /// the release lands inside it.
    fn handle_pointer_up(
        &mut self,
        state: &mut super::InteractionContext,
        mut event: PointerEvent,
    ) -> bool {
        // An active pan owns the lift: End fires with the release velocity,
        // capture releases, and no click synthesizes (press_owner was
        // cleared at the steal). A still-pending pan disarms quietly and the
        // press resolves normally below.
        if self.pan_interaction.is_some()
            && let Some(handled) = self.finish_pan_up(&event)
        {
            return handled;
        }

        // If a drag interaction is active, handle the drop/cancel
        if self.drag_interaction.is_some() {
            return self.handle_drag_up(state, event.x, event.y);
        }

        let was_captured = self.captured_view.is_some();
        self.clear_press_feedback(state);
        let owner = self.press_owner.take();
        let release_path = hit_path(self, event.x, event.y);

        // on_pointer_up fires first — it's a hardware-level event ("button
        // released") and captured views depend on it for cleanup (gesture
        // state reset, resource release). Click synthesis below is the
        // higher-level event that follows the physical release, as mouseup
        // precedes click in the DOM. Capture is exclusive, so a captured
        // view's release does not bubble; an owner's does.
        let up_path = match (self.captured_view, owner) {
            (Some(captured), _) => vec![captured],
            (None, Some(owner)) => path_to_root(self, owner.view),
            (None, None) => release_path.clone(),
        };
        let pointer_up = self.bubble_pointer_handler(
            &up_path,
            |h| h.on_pointer_up.as_ref(),
            &event,
            PointerEventKind::Up,
        );
        if was_captured {
            self.captured_view = None;
        }
        if let Some((id, result)) = pointer_up {
            // Release is already applied above; ConsumeAndCapture re-captures
            // (unusual on a release, but valid).
            self.handle_result(result, id);
        }
        let pointer_up_handled = pointer_up.is_some();

        // Press-drag-cancel: a release outside the owner clicks nothing.
        let Some(owner) = owner.filter(|owner| release_path.contains(&owner.view)) else {
            return pointer_up_handled;
        };

        // Reuse the count stamped by this press's down event.
        event.click_count = self.click_count;
        let click_path = if owner.consumed_press {
            vec![owner.view]
        } else {
            path_to_root(self, owner.view)
        };

        let is_context_menu = event.button == 1
            || (cfg!(target_os = "macos") && event.button == 0 && event.modifiers.ctrl);

        if is_context_menu
            && self
                .bubble_pointer_handler(
                    &click_path,
                    |h| h.on_context_menu.as_ref(),
                    &event,
                    PointerEventKind::ContextMenu,
                )
                .is_some()
        {
            return true;
        }

        if event.click_count >= 2
            && self
                .bubble_pointer_handler(
                    &click_path,
                    |h| h.on_double_click.as_ref(),
                    &event,
                    PointerEventKind::DoubleClick,
                )
                .is_some()
        {
            return true;
        }

        // Click is the primary button's alone, as in the DOM. A right-click
        // no context menu handled must not climb through every clickable row.
        if event.button == 0
            && !is_context_menu
            && self
                .bubble_pointer_handler(
                    &click_path,
                    |h| h.on_click.as_ref(),
                    &event,
                    PointerEventKind::Click,
                )
                .is_some()
        {
            return true;
        }

        pointer_up_handled
    }

    /// Clears the pressed visual state (and ripples) the current
    /// press set. Shared by release, cancel and a new press — each ends the
    /// press; only release may go on to synthesize a click.
    fn clear_press_feedback(&mut self, state: &mut super::InteractionContext) {
        let feedback = std::mem::take(&mut self.press_feedback);
        for key in feedback.pressed {
            state.set_pressed(key, false);
        }
        for key in &feedback.rippled {
            state.release_ripples(key);
        }
    }

    /// Aborts the in-flight pointer sequence without a release.
    ///
    /// This is the cancel primitive touch input needs: the system taking the
    /// touch (incoming call, app switch) or a scroll container stealing the
    /// gesture must end the press so that no click is synthesized on a later
    /// release. It clears pressed visuals, capture, and any drag interaction,
    /// and delivers the view's `on_pointer_up` handler with
    /// [`PointerEventKind::Cancel`] so gesture-owning widgets (scrollbar
    /// thumbs, sliders) reset their drag state. Click, double-click, and
    /// context-menu synthesis never run.
    ///
    /// The cancel goes to the gesture's owner — the captured view, else the
    /// view the pointer went down on — never to whatever is under the pointer.
    pub(super) fn handle_pointer_cancel(
        &mut self,
        state: &mut super::InteractionContext,
        event: &PointerEvent,
    ) -> bool {
        // An active pan aborts as a release-to-cancel: Cancel fires so the
        // handler can spring back. A pending pan just disarms and the normal
        // cancel path below cleans up the press.
        if self.cancel_pan(state) {
            return true;
        }

        // An in-flight drag-and-drop cancels exactly like Escape: no drop.
        if self.drag_interaction.is_some() {
            return self.handle_drag_escape(state);
        }

        self.cancel_press(state, event)
    }

    /// Cancels the in-flight press without ending gesture arbitration.
    ///
    /// A scroll container stealing a touch sequence means the pressed child's
    /// press was a misread of a drag — no click may fire — but it does not
    /// mean the sequence is over. A pan recognizer deferring to that scroller
    /// is still waiting for its content edge, and the full cancel path above
    /// would disarm it.
    pub(super) fn cancel_press(
        &mut self,
        state: &mut super::InteractionContext,
        event: &PointerEvent,
    ) -> bool {
        let target = self
            .captured_view
            .or(self.press_owner.map(|owner| owner.view));
        self.clear_press_feedback(state);

        let result = target.and_then(|id| {
            self.call_handler(
                id,
                |h| h.on_pointer_up.as_ref(),
                event,
                PointerEventKind::Cancel,
            )
        });

        let had_gesture = target.is_some();
        self.captured_view = None;
        self.press_owner = None;

        match result {
            Some(result) => !matches!(result, EventResult::Propagate),
            None => had_gesture,
        }
    }

    /// Cancels the in-flight press in every tree, main and overlay.
    ///
    /// Mirrors the cancel routing in
    /// [`handle_pointer_event`](Self::handle_pointer_event): the press may
    /// belong to any tree and the finger is not necessarily over it any more,
    /// so position-based routing would misdeliver.
    pub(super) fn cancel_press_everywhere(
        &mut self,
        state: &mut super::InteractionContext,
        event: &PointerEvent,
    ) -> bool {
        let mut handled = false;
        for i in (0..self.overlays.len()).rev() {
            handled |= self.overlays[i].tree.cancel_press(state, event);
        }
        handled | self.cancel_press(state, event)
    }

    fn handle_pointer_move(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
    ) -> bool {
        // An armed pan gets first look: at its threshold it may steal the
        // sequence. Pending-below-threshold, rejected, and declined pans fall
        // through to normal dispatch.
        if self.pan_interaction.is_some()
            && let Some(handled) = self.drive_pan_move(state, &event)
        {
            return handled;
        }

        // A drag in flight drives its state machine instead of normal move
        // handling; one its source declined falls through to it.
        if self.drag_interaction.is_some()
            && let Some(handled) = self.handle_drag_move(state, event.x, event.y)
        {
            return handled;
        }

        let hit = hit_path(self, event.x, event.y);
        self.update_hover(state, &hit, &event);

        // Capture is exclusive: the holder's moves never bubble, whatever it
        // returns, or a drag would drive whatever sits behind it.
        let path = match self.captured_view {
            Some(captured) => vec![captured],
            None => hit,
        };

        // Every hovered view on the path with a reveal highlight tracks the
        // pointer, as its hover style does.
        for view in path.iter().filter_map(|&id| self.view_at(id)) {
            if view.is_interactive()
                && let Some(reveal_color) = view.style.reveal_color
                && let Some(key) = view.get_key()
                && let Some(bounds) = super::view_tree_hit_test::get_bounds(self, view.id())
            {
                let reveal = state.get_or_create_reveal(key.to_owned(), reveal_color);
                reveal.position = [
                    ((event.x - bounds.x) / bounds.width).clamp(0.0, 1.0),
                    ((event.y - bounds.y) / bounds.height).clamp(0.0, 1.0),
                ];
                reveal.active = true;
            }
        }

        match self.bubble_pointer_handler(
            &path,
            |h| h.on_pointer_move.as_ref(),
            &event,
            PointerEventKind::Move,
        ) {
            Some((id, result)) => self.handle_result(result, id),
            None => false,
        }
    }

    /// Moves hover to the interactive views on `hit`, the hit path under the
    /// pointer.
    ///
    /// A view's `on_mouse_enter` fires when the pointer crosses into its
    /// subtree and `on_mouse_leave` when it crosses out, as DOM `mouseenter`
    /// does: moving from a container onto its child enters the child and
    /// leaves nothing. Leaves fire before enters, deepest first; enters fire
    /// outermost first. A handler that keys a timer off both (a submenu's
    /// hold) sees a crossing between two views as a release then a hold.
    fn update_hover(
        &mut self,
        state: &mut super::InteractionContext,
        hit: &[ViewId],
        event: &PointerEvent,
    ) {
        let new_path: Vec<std::borrow::Cow<'static, str>> = hit
            .iter()
            .filter_map(|&id| self.view_at(id))
            .filter(|view| view.is_interactive())
            .filter_map(|view| view.get_key())
            .map(|key| std::borrow::Cow::Owned(key.to_owned()))
            .collect();
        let old_path = state.hover_path().to_vec();
        if new_path == old_path {
            return;
        }

        for key in old_path.iter().filter(|key| !new_path.contains(key)) {
            self.leave_keyed_view(state, key, event);
        }
        for key in new_path.iter().rev().filter(|key| !old_path.contains(key)) {
            if let Some(id) = self.find_view_by_key(key) {
                let _ = self.call_handler(
                    id,
                    |h| h.on_mouse_enter.as_ref(),
                    event,
                    PointerEventKind::Enter,
                );
            }
        }
        state.set_hover_path(new_path);
    }

    /// Handle a scroll event using external interaction state.
    ///
    /// This is the external-state variant of [`handle_scroll_event`](Self::handle_scroll_event).
    /// Scroll events update scroll offsets (structural) rather than interaction state,
    /// so the state parameter is unused but kept for API consistency.
    pub fn handle_scroll_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: ScrollEvent,
    ) -> bool {
        crate::api::batch(|| self.deliver_scroll(state, event) == ScrollDelivery::Consumed)
    }

    /// [`handle_scroll_event`](Self::handle_scroll_event) with the two ways of
    /// not consuming kept apart. See [`ScrollDelivery`].
    #[allow(clippy::only_used_in_recursion)]
    pub(super) fn deliver_scroll(
        &mut self,
        state: &mut super::InteractionContext,
        event: ScrollEvent,
    ) -> ScrollDelivery {
        // A lift with no momentum after it leaves its latch behind, so a new
        // gesture forgets every tree's before routing, or its moves would go
        // to wherever the last gesture ended.
        if event.phase == ScrollPhase::Started && !event.momentum {
            self.release_scroll_latches();
        }

        // A gesture in flight belongs to the tree its scroller lives in,
        // wherever the pointer has since wandered — over a popover, or off a
        // sheet's edge mid-fling.
        if continues_scroll_gesture(&event) {
            if let Some(i) = (0..self.overlays.len())
                .rev()
                .find(|&i| self.overlays[i].tree.holds_scroll_latch())
            {
                return self.overlays[i].tree.deliver_scroll(state, event);
            }
            if self.scroll_latch.is_some() {
                return self.deliver_scroll_internal(event);
            }
        }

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

            // Content-hit-tested layers consume only where a view actually is
            // (see the pointer routing above).
            let hit = hit
                && (!self.overlays[i].hit_test_content
                    || self.overlays[i].tree.node_at(event.x, event.y).is_some());

            if hit {
                // Pass screen coordinates directly — the overlay tree's
                // internal hit testing already applies inverse_transform.
                return self.overlays[i].tree.deliver_scroll(state, event);
            }

            // Blocked, but there is nothing here to scroll. Routing stops
            // either way; reporting it as consumed is what let a bare modal
            // swallow every touch drag over it, including the ones a pan
            // recognizer was waiting to claim.
            if blocks_pointer {
                return ScrollDelivery::NoTarget;
            }
        }

        // Route to main tree
        self.deliver_scroll_internal(event)
    }

    /// Handle a magnify (pinch-to-zoom) event using external interaction state.
    ///
    /// Routes the event through overlays first (front-to-back), then to the main tree.
    /// Like scroll events, magnify events bubble up to the nearest ancestor with a
    /// magnify handler.
    pub fn handle_magnify_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: MagnifyEvent,
    ) -> bool {
        crate::api::batch(|| self.handle_magnify_event_batched(state, event))
    }

    #[allow(clippy::only_used_in_recursion)]
    fn handle_magnify_event_batched(
        &mut self,
        state: &mut super::InteractionContext,
        event: MagnifyEvent,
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

            // Content-hit-tested layers consume only where a view actually is
            // (see the pointer routing above).
            let hit = hit
                && (!self.overlays[i].hit_test_content
                    || self.overlays[i].tree.node_at(event.x, event.y).is_some());

            if hit {
                self.overlays[i].tree.handle_magnify_event(state, event);
                return true;
            }

            if blocks_pointer {
                return true;
            }
        }

        // Route to main tree
        self.handle_magnify_event_internal(event)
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
        crate::api::batch(|| self.handle_key_event_batched(state, event))
    }

    fn handle_key_event_batched(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        let is_escape_down = matches!(
            event,
            KeyEvent::Down {
                key: Key::Escape,
                ..
            }
        );

        // The topmost focus-trapping overlay's own ViewTree — the focused view
        // and any overlay nested within it — gets first crack at the event;
        // only if that declines does Escape fall back to dismissing the
        // overlay itself.
        if let Some(i) = self.focus_trap_layer() {
            // Overlays share the external InteractionContext
            if self.overlays[i].tree.handle_key_event(state, event) {
                return true;
            }
            // The trapped overlay's subtree didn't consume the event. Escape
            // dismisses this tree's topmost dismissible overlay; any other key
            // is swallowed, because focus is trapped and must not leak to the
            // main tree below.
            return is_escape_down && self.dismiss_topmost_overlay();
        }

        if self.handle_key_event_internal(state, event) {
            return true;
        }

        // No focus-trapping overlay consumed the event. Escape can still dismiss a
        // non-trapping blocker (e.g. a context menu) once the focused view has had
        // its chance and declined.
        is_escape_down && self.dismiss_topmost_overlay()
    }

    /// The index of the topmost overlay that traps focus. Every key goes to
    /// that layer alone, so nothing beneath it — lower layers, the main tree —
    /// can be reached from the keyboard.
    pub(super) fn focus_trap_layer(&self) -> Option<usize> {
        self.overlays
            .iter()
            .rposition(|layer| layer.focus == OverlayFocus::Trapped)
    }

    fn handle_key_event_internal(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        // Escape during a pan cancels the gesture (a pending pan just disarms
        // and Escape falls through to its other meanings).
        if let KeyEvent::Down {
            key: Key::Escape, ..
        } = &event
            && self.pan_interaction.is_some()
            && self.cancel_pan(state)
        {
            return true;
        }

        // Escape during drag cancels the drag
        if let KeyEvent::Down {
            key: Key::Escape, ..
        } = &event
            && self.drag_interaction.is_some()
        {
            return self.handle_drag_escape(state);
        }

        // Tab navigation
        if let KeyEvent::Down {
            key: Key::Tab,
            modifiers,
            ..
        } = &event
        {
            state.set_focus_visible(true);
            if let Some((_, key)) = self.next_tab_stop(state, modifiers.shift) {
                self.change_focus(state, Some(key.into()));
                return true;
            }
        }

        self.deliver_key_to_focus(state, event)
    }

    /// Gives a key to the focused view: arrows move focus within its focus
    /// group, its key handlers get the key, and Space or Enter nobody took
    /// activates it. The view is in this tree or in a layer in its Tab
    /// order.
    fn deliver_key_to_focus(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        let Some(focused_key) = state.focused() else {
            return false;
        };
        let Some(focused_id) = self.find_view_by_key(focused_key) else {
            let holder = self
                .layers_in_tab_order()
                .map(|(index, _)| index)
                .find(|&index| {
                    self.overlays[index]
                        .tree
                        .tree_holding(focused_key)
                        .is_some()
                });
            return holder
                .is_some_and(|index| self.overlays[index].tree.deliver_key_to_focus(state, event));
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
                if let Some(view) = self.view_at(next_id)
                    && let Some(key) = view.get_key()
                {
                    self.change_focus(state, Some(key.to_owned().into()));
                }
                return true;
            }
        }

        // The key goes to the focused view, then bubbles through its
        // ancestors until one consumes it, as DOM `keydown` does. A
        // character arrives on `on_key_down` like the key that typed it.
        let path = path_to_root(self, focused_id);
        let consumed = path.iter().any(|&id| {
            let result = match &event {
                KeyEvent::Down { .. } | KeyEvent::Char { .. } => {
                    self.call_key_handler(id, |h| h.on_key_down.as_ref(), &event)
                }
                KeyEvent::Up { .. } => self.call_key_handler(id, |h| h.on_key_up.as_ref(), &event),
            };
            result.is_some_and(handled)
        });
        if consumed {
            return true;
        }

        // Space/Enter nobody consumed activates the focused view: a click
        // that bubbles from it, as a pointer click from its owner does.
        // Activation follows the key handlers, as a DOM element's activation
        // behaviour follows `keydown`, so a pane that gives Enter a meaning
        // (open the selected photo) is not pre-empted by the focused tile's
        // own click.
        if let KeyEvent::Down {
            key: Key::Space | Key::Enter,
            modifiers,
        } = &event
            && let Some(bounds) = self.get_rendered_bounds(focused_id)
        {
            let parent_bounds = self
                .find_parent(focused_id)
                .and_then(|pid| self.get_rendered_bounds(pid));
            let (x, y) = self.tree_to_window(
                bounds.x + bounds.width / 2.0,
                bounds.y + bounds.height / 2.0,
            );
            let pointer_event = PointerEvent {
                x,
                y,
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
            return self
                .bubble_pointer_handler(
                    &path,
                    |h| h.on_click.as_ref(),
                    &pointer_event,
                    PointerEventKind::Click,
                )
                .is_some();
        }
        false
    }

    /// Dismisses the topmost dismissible overlay in response to a dismissal
    /// request — the Escape key (routed here by
    /// [`handle_key_event`](Self::handle_key_event)) or a system back signal
    /// (mouse back button, hardware back), which an embedder delivers by
    /// calling this directly.
    ///
    /// "Dismissible" means an overlay that blocks pointer events or traps focus
    /// and is not already animating closed. `self.overlays` is kept sorted
    /// ascending by `(z_index, insertion order)`, so reverse iteration finds the
    /// topmost — the same front-to-back convention used by pointer and key
    /// routing.
    ///
    /// Returns `true` if the request was consumed: either the overlay's resolver
    /// dismissed it (mirroring [`handle_backdrop_click`](super::overlay::OverlayResolver::handle_backdrop_click),
    /// the overlay begins its close animation), or the overlay blocks pointer and
    /// declined — a blocking layer swallows the request so it cannot reach a
    /// lower overlay or an app-level fallback. When no dismissible overlay is
    /// open, or a non-blocking overlay declines, returns `false`, letting the
    /// request propagate.
    pub fn dismiss_topmost_overlay(&mut self) -> bool {
        crate::api::batch(|| self.dismiss_topmost_overlay_batched())
    }

    fn dismiss_topmost_overlay_batched(&mut self) -> bool {
        let Some(idx) = (0..self.overlays.len()).rev().find(|&i| {
            let overlay = &self.overlays[i];
            (overlay.blocks_pointer || overlay.focus == OverlayFocus::Trapped)
                && !overlay.is_closing
        }) else {
            return false;
        };

        let key = self.overlays[idx].key.clone();
        let blocks_pointer = self.overlays[idx].blocks_pointer;

        // Take the resolver out so it can be handed a shared borrow of the tree,
        // then put it back — the same borrow dance as the backdrop-click path.
        let Some(resolver) = self.overlay_resolver.take() else {
            return false;
        };
        let dismissed = resolver.handle_escape(self, &key);
        self.overlay_resolver = Some(resolver);

        if dismissed {
            // Close-animate (not instant removal) so the exit transition plays;
            // settled overlays are dropped by `update_overlay_animations`.
            self.close_overlay(&key);
            true
        } else {
            blocks_pointer
        }
    }

    /// Tab navigation using external focus state.
    ///
    /// Returns the ViewId of the next/previous focusable view based on
    /// the currently focused view in `state`. Does not modify `state` -
    /// caller should use the returned ViewId to update focus if desired.
    ///
    /// The order is the web's for `tabindex`: views with a positive
    /// [tab index](crate::api::View::tab_index) come first, lowest first,
    /// then every view with an index of zero or none, in tree order. A view
    /// with a negative index is skipped. The views of a layer
    /// [in the Tab order](OverlayFocus::InTabOrder) are stops too, where the
    /// view that registered the layer sits, so the returned view may be in
    /// that layer's tree.
    pub fn focus_next(&self, state: &super::InteractionContext, reverse: bool) -> Option<ViewId> {
        self.next_tab_stop(state, reverse).map(|(id, _)| id)
    }

    /// The stop Tab moves to from the focused view, or Shift+Tab for
    /// `reverse`: its view and the key focus knows it by.
    fn next_tab_stop(&self, state: &super::InteractionContext, reverse: bool) -> Option<TabStop> {
        let mut ring = self.tab_ring();
        if ring.is_empty() {
            return None;
        }
        let current = state
            .focused()
            .and_then(|focused| ring.iter().position(|(_, key)| key == focused));
        let next = match (current, reverse) {
            (None, false) => 0,
            (None, true) => ring.len() - 1,
            (Some(at), false) => (at + 1) % ring.len(),
            (Some(at), true) => (at + ring.len() - 1) % ring.len(),
        };
        Some(ring.swap_remove(next))
    }

    /// Every stop Tab visits from this tree, in order: its own focusable
    /// views, and those of each layer in the Tab order where the view that
    /// registered the layer sits.
    fn tab_ring(&self) -> Vec<TabStop> {
        enum Entry {
            View(ViewId),
            Layer(usize),
        }

        // Only a positive index moves a view: zero asks for the place the
        // view already has in the tree.
        let rank =
            |tab_index: Option<i32>| tab_index.filter(|&index| index > 0).unwrap_or(i32::MAX);

        let walk = self.walk_for_focus();
        let views = walk
            .views
            .iter()
            .filter(|(_, tab_index, ..)| tab_index.is_none_or(|index| index >= 0))
            .map(|(id, tab_index, tree_order, ..)| {
                ((rank(*tab_index), *tree_order, 0), Entry::View(*id))
            });
        // A layer follows the view that registered it, and one no view
        // registered follows everything, lowest layer first.
        let layers = walk.layers.iter().map(|&(index, _)| {
            let registered_at = walk
                .anchors
                .iter()
                .find(|(_, layer)| *layer == index)
                .map_or(usize::MAX, |(tree_order, _)| *tree_order);
            ((i32::MAX, registered_at, 1 + index), Entry::Layer(index))
        });
        let mut entries: Vec<_> = views.chain(layers).collect();
        entries.sort_by_key(|(place, _)| *place);

        let mut ring = Vec::new();
        for (_, entry) in entries {
            match entry {
                Entry::View(id) => {
                    // Focus is held by key, so a view without one is no stop.
                    if let Some(key) = self.view_at(id).and_then(|view| view.get_key()) {
                        ring.push((id, key.to_owned()));
                    }
                }
                Entry::Layer(index) => ring.extend(self.overlays[index].tree.tab_ring()),
            }
        }
        ring
    }

    /// This tree, or the tree of a layer in its Tab order, whichever holds
    /// the view keyed `key`.
    fn tree_holding(&self, key: &str) -> Option<&ViewTree> {
        if self.find_view_by_key(key).is_some() {
            return Some(self);
        }
        self.layers_in_tab_order()
            .find_map(|(index, _)| self.overlays[index].tree.tree_holding(key))
    }

    /// Spatial navigation that doesn't mutate internal focus state.
    ///
    /// Returns the ViewId of the nearest focusable view in the given direction.
    fn navigate_in_group_from(&self, from_id: ViewId, direction: FocusDirection) -> Option<ViewId> {
        let group = self.view_at(from_id).and_then(|v| v.focus_group.clone())?;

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
        self.walk_for_focus().views
    }

    /// Walks the tree for its focusable views and for the views that
    /// registered a layer in the Tab order.
    fn walk_for_focus(&self) -> FocusWalk<'_> {
        let mut walk = FocusWalk {
            views: Vec::new(),
            anchors: Vec::new(),
            tree_order: 0,
            layers: self.layers_in_tab_order().collect(),
        };
        self.collect_focusable_recursive(&self.root, 0.0, 0.0, &mut walk);
        walk
    }

    /// The open layers whose views are stops in this tree's Tab order, with
    /// their index among the overlays. A layer on its way out is not one.
    fn layers_in_tab_order(&self) -> impl Iterator<Item = (usize, &str)> {
        self.overlays
            .iter()
            .enumerate()
            .filter(|(_, layer)| layer.focus == OverlayFocus::InTabOrder && !layer.is_closing)
            .map(|(index, layer)| (index, layer.key.as_str()))
    }

    fn collect_focusable_recursive<'a>(
        &'a self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        walk: &mut FocusWalk<'a>,
    ) {
        // Inert subtrees are entirely non-interactive — skip focus traversal
        if view.style.inert {
            return;
        }

        let tree_order = walk.tree_order;
        walk.tree_order += 1;

        if let Some(key) = view.get_key() {
            let registered = walk.layers.iter().filter(|(_, layer)| *layer == key);
            walk.anchors
                .extend(registered.map(|&(index, _)| (tree_order, index)));
        }

        let layout = self
            .view_to_node
            .get(&view.id())
            .and_then(|&node| self.layout.get_layout(node).ok());
        let (x, y) = match layout {
            Some(layout) => {
                let x = parent_x + layout.location.x;
                let y = parent_y + layout.location.y;
                if self.is_view_focusable(view) {
                    walk.views.push((
                        view.id(),
                        view.tab_index,
                        tree_order,
                        view.focus_group.clone(),
                        Rect::new(x, y, layout.size.width, layout.size.height),
                    ));
                }
                (x, y)
            }
            // A view with no layout is no stop itself; its children are
            // placed from where its parent is.
            None => (parent_x, parent_y),
        };

        for child in &view.children {
            self.collect_focusable_recursive(child, x, y, walk);
        }
    }

    /// Checks if a view is focusable.
    ///
    /// A view is focusable if:
    /// 1. `focusable` is not explicitly `Some(false)`, AND
    /// 2. Has `on_click`, `on_focus`, `on_key_down`, or an interactive Role
    pub(crate) fn is_view_focusable(&self, view: &View) -> bool {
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
        {
            use crate::a11y::Role;
            if matches!(
                view.a11y().role,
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

    /// Returns the cursor style set on the specified view itself.
    ///
    /// Returns the default cursor style if the view doesn't exist. The cursor
    /// the pointer shows is [`hovered_cursor`](Self::hovered_cursor), which
    /// inherits from ancestors.
    pub fn cursor_for_view(&self, view_id: ViewId) -> crate::api::CursorStyle {
        self.view_at(view_id)
            .map(|view| view.style.cursor)
            .unwrap_or_default()
    }

    /// The cursor the pointer shows over this tree's hovered views: the
    /// deepest cursor set on the path from the deepest hovered view to the
    /// root, as CSS `cursor` inherits. A label inside a row with a pointer
    /// cursor shows the pointer.
    ///
    /// Returns the default cursor when no view in this tree is hovered.
    ///
    /// ```ignore
    /// let cursor = state
    ///     .cursor_override()
    ///     .unwrap_or_else(|| tree.hovered_cursor(&state));
    /// window.set_cursor(cursor.to_winit());
    /// ```
    pub fn hovered_cursor(&self, state: &super::InteractionContext) -> crate::api::CursorStyle {
        let Some(hovered) = state.hovered().and_then(|key| self.find_view_by_key(key)) else {
            return crate::api::CursorStyle::default();
        };
        path_to_root(self, hovered)
            .into_iter()
            .filter_map(|id| self.view_at(id))
            .map(|view| Self::cursor_in_state(view, state))
            .find(|&cursor| cursor != crate::api::CursorStyle::Default)
            .unwrap_or_default()
    }

    /// The cursor a view shows in the state it is in: a state's own override
    /// if it sets one, else the view's style.
    ///
    /// Disabled outranks the rest — a control that cannot be used says so
    /// however the pointer behaves — then being held, then hover, which is
    /// the order the states themselves take over a view's appearance.
    fn cursor_in_state(view: &View, state: &super::InteractionContext) -> crate::api::CursorStyle {
        let interactive = view.interactive.as_deref();
        let in_state = |key: &str| {
            let slots = interactive?;
            let overrides = [
                (InteractionState::Disabled, slots.disabled.as_ref()),
                (InteractionState::Pressed, slots.pressed.as_ref()),
                (InteractionState::Hover, slots.hover.as_ref()),
            ];
            overrides
                .into_iter()
                .filter(|(which, _)| state.in_state(key, *which))
                .find_map(|(_, slot)| slot.and_then(|o| o.cursor))
        };
        view.get_key()
            .and_then(in_state)
            .unwrap_or(view.style.cursor)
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

    /// Returns whether the specified view is considered focusable.
    ///
    /// Exposed for testing.
    #[cfg(test)]
    pub(super) fn is_focusable(&self, view_id: ViewId) -> bool {
        self.view_at(view_id)
            .map(|v| self.is_view_focusable(v))
            .unwrap_or(false)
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

    /// Returns the current pointer position during an active drag, or `None`
    /// if no drag is in progress.
    ///
    /// Coordinates are in window-level logical pixels.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some([x, y]) = tree.drag_position() {
    ///     // Position a preview overlay at the cursor
    /// }
    /// ```
    pub fn drag_position(&self) -> Option<[f32; 2]> {
        let di = self.drag_interaction.as_ref()?;
        if di.phase() == crate::api::drag::DragState::Active {
            Some(di.position())
        } else {
            None
        }
    }

    // ==========================================================================
    // Drag and Drop (Internal Handlers)
    // ==========================================================================

    /// Finds the valid drop target under the cursor, if any: the nearest view
    /// on the hit path with a `DropTarget` that accepts the payload, outside
    /// the drag source's own subtree. A drop on a label inside a drop zone
    /// reaches the zone.
    fn find_drop_target_at(&self, x: f32, y: f32) -> Option<ViewId> {
        let drag = self.drag_interaction.as_ref()?;
        let data = drag.data();

        let path = hit_path(self, x, y);
        let outside_source = path
            .iter()
            .position(|&id| id == drag.source_id())
            .map_or(0, |i| i + 1);
        path[outside_source..].iter().copied().find(|&id| {
            self.view_at(id)
                .and_then(|view| view.drag_config())
                .and_then(|config| config.target.as_ref())
                .is_some_and(|target| (target.accepts)(data))
        })
    }

    /// Handle pointer move during a drag operation.
    ///
    /// Returns `None` when the move crossed the threshold and the source's
    /// `on_drag_start` declined: there is no drag, the press goes on as an
    /// ordinary press (as a cancelled DOM `dragstart` does), and the move is
    /// the caller's to dispatch normally.
    fn handle_drag_move(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
    ) -> Option<bool> {
        let target = self.find_drop_target_at(x, y);

        // Drive the state machine (take and put back to satisfy borrow checker)
        let mut drag = self.drag_interaction.take()?;
        let actions = drag.handle_move(x, y, target);

        // The start is decided before any of this move's actions run, so a
        // declined drag never enters a target or changes the cursor.
        if matches!(actions.first(), Some(super::drag::DragAction::Activated))
            && !self
                .view_at(drag.source_id())
                .and_then(|v| v.drag_config())
                .is_none_or(|dc| dc.fire_on_drag_start())
        {
            if drag.took_capture() {
                self.captured_view = None;
            }
            return None;
        }

        self.drag_interaction = Some(drag);
        self.execute_drag_actions(state, actions);
        Some(true)
    }

    /// Handle pointer up during a drag operation.
    fn handle_drag_up(&mut self, state: &mut super::InteractionContext, x: f32, y: f32) -> bool {
        let Some(drag) = self.drag_interaction.take() else {
            return false;
        };
        let was_pending = drag.phase() == crate::api::drag::DragState::Pending;
        let actions = drag.handle_up(x, y);
        self.execute_drag_actions(state, actions);

        // Clean up drag state
        self.drag_interaction = None;
        self.captured_view = None;

        // If the drag was still pending (threshold not crossed), this was just
        // a click. Dispatch a normal pointer_up so on_click fires on the source.
        if was_pending {
            let event = PointerEvent {
                x,
                y,
                local_x: 0.0,
                local_y: 0.0,
                button: 0,
                click_count: 0,
                pointer_type: PointerType::Mouse,
                modifiers: Modifiers::default(),
                buttons_down: 0,
                view_width: 0.0,
                view_height: 0.0,
                parent_width: 0.0,
                parent_height: 0.0,
            };
            return self.handle_pointer_up(state, event);
        }

        // Active drag that completed or cancelled — full cleanup
        self.press_owner = None;
        self.press_feedback = PressFeedback::default();
        state.clear_pressed();
        true
    }

    /// Handle Escape key — or a pointer cancel — during a drag operation.
    /// Both abort the drag with no drop.
    fn handle_drag_escape(&mut self, state: &mut super::InteractionContext) -> bool {
        let Some(drag) = self.drag_interaction.take() else {
            return false;
        };
        let actions = drag.handle_escape();
        self.execute_drag_actions(state, actions);

        // Clean up
        self.drag_interaction = None;
        self.captured_view = None;
        self.press_owner = None;
        self.press_feedback = PressFeedback::default();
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
                DragAction::Activated => {
                    // `on_drag_start` already ran and accepted, in
                    // `handle_drag_move`, before any action executed.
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
                    // Look up once, use for both drag_over state and handler dispatch.
                    if let Some(view) = self.view_at(target_id) {
                        if let Some(key) = view.get_key() {
                            state.set_drag_over(Some(key.to_owned()));
                        }
                        if let Some(dc) = view.drag_config()
                            && let Some(drag) = &self.drag_interaction
                        {
                            dc.fire_on_drag_enter(drag.data());
                        }
                    }
                }

                DragAction::LeftTarget { target_id } => {
                    state.set_drag_over(None::<&str>);
                    if let Some(view) = self.view_at(target_id)
                        && let Some(dc) = view.drag_config()
                    {
                        dc.fire_on_drag_leave();
                    }
                }

                DragAction::Dropped {
                    target_id,
                    data,
                    x,
                    y,
                } => {
                    state.set_drag_over(None::<&str>);
                    if let Some(view) = self.view_at(target_id)
                        && let Some(dc) = view.drag_config()
                    {
                        dc.fire_on_drop(data, x, y);
                    }
                    state.clear_cursor_override();
                }

                DragAction::Cancelled => {
                    state.set_drag_over(None::<&str>);
                    state.clear_cursor_override();
                }
            }
        }
    }

    // ==========================================================================
    // Pan Gesture Dispatch
    // ==========================================================================

    /// Arms a pending pan on the nearest ancestor (or self) of the pressed
    /// view that registers a pan config whose edge filter matches the press.
    ///
    /// The nearest pan config decides: if its filter rejects the press, no
    /// farther ancestor competes (a sheet's body pan shadows a navigation
    /// stack's edge pan behind it, exactly as its backdrop shadows clicks).
    fn arm_pan(&mut self, view_id: ViewId, event: &PointerEvent) {
        if self.pan_interaction.is_some() {
            return;
        }
        let mut cursor = Some(view_id);
        while let Some(id) = cursor {
            let gesture = self
                .view_at(id)
                .and_then(|v| v.pan_config())
                .map(|c| c.gesture);
            if let Some(gesture) = gesture {
                if self.pan_press_within_edge(id, gesture, event.x, event.y) {
                    let mut pan = super::pan::PanInteraction::new(
                        id,
                        gesture,
                        event.x,
                        event.y,
                        Instant::now(),
                    );
                    // A touch drag is arbitrated at the slop, between this pan
                    // and any scroller under the finger. Claiming before that
                    // runs would settle the contest by having a lower number.
                    if event.pointer_type == crate::api::events::PointerType::Touch {
                        pan = pan.with_threshold_floor(super::view_tree_winit::TOUCH_SLOP);
                    }
                    self.pan_interaction = Some(pan);
                }
                return;
            }
            cursor = self.find_parent(id);
        }
    }

    /// Whether a press at `(x, y)` satisfies the gesture's edge filter against
    /// the pan view's rendered bounds. Logical edges resolve LTR (`Leading` =
    /// left) until the engine exposes a resolved layout direction.
    fn pan_press_within_edge(
        &self,
        view_id: ViewId,
        gesture: crate::api::PanGesture,
        x: f32,
        y: f32,
    ) -> bool {
        use crate::api::PanEdge;
        let Some(edge) = gesture.edge else {
            return true;
        };
        let Some(bounds) = self.get_rendered_bounds(view_id) else {
            return false;
        };
        let w = gesture.edge_width;
        match edge {
            PanEdge::Leading => x <= bounds.x + w,
            PanEdge::Trailing => x >= bounds.x + bounds.width - w,
            PanEdge::Top => y <= bounds.y + w,
            PanEdge::Bottom => y >= bounds.y + bounds.height - w,
        }
    }

    /// Fires the pan handler on the pan view. `None` if the view or its config
    /// vanished mid-gesture.
    fn fire_pan_handler(
        &self,
        view_id: ViewId,
        phase: crate::api::PanPhase,
    ) -> Option<EventResult> {
        let config = self.view_at(view_id)?.pan_config()?;
        Some((config.handler)(phase))
    }

    /// Drives an armed pan with a pointer move. `Some(handled)` when the pan
    /// consumed the move (active, or just stole the sequence); `None` when
    /// dispatch should proceed normally (still pending, axis rejected, or
    /// `Begin` declined).
    fn drive_pan_move(
        &mut self,
        state: &mut super::InteractionContext,
        event: &PointerEvent,
    ) -> Option<bool> {
        use super::pan::PanAction;
        use crate::api::PanPhase;

        let action = self
            .pan_interaction
            .as_mut()?
            .handle_move(event.x, event.y, Instant::now());
        match action {
            PanAction::None => None,
            PanAction::Rejected => {
                self.pan_interaction = None;
                None
            }
            PanAction::ThresholdCrossed => {
                // An already-active drag-and-drop keeps the sequence — the pan
                // lost the race. (A still-pending drag has fired no callbacks
                // and is dropped at the steal below.)
                if let Some(drag) = &self.drag_interaction
                    && drag.phase() == crate::api::drag::DragState::Active
                {
                    self.pan_interaction = None;
                    return None;
                }

                // Offer `Begin` to the armed pan. A decline (`Propagate`) does
                // not end the sequence: it yields the same edge drag to the
                // next edge-matching ancestor behind it, and so on. This is the
                // pan mirror of scroll chaining — a screen's back-swipe that
                // refuses at its navigation root hands the leading-edge drag to
                // a drawer's open-pan on an ancestor, so one gesture means back
                // where a pop exists and open-drawer where it doesn't.
                loop {
                    let pan = self.pan_interaction.as_ref()?;
                    let pan_view = pan.pan_view();
                    let (x, y) = pan.start();
                    let declined_edge = pan.edge();
                    let accepted = !matches!(
                        self.fire_pan_handler(pan_view, PanPhase::Begin { x, y }),
                        None | Some(EventResult::Propagate)
                    );
                    if accepted {
                        // Steal the sequence: capture moves to the pan view and
                        // the child's in-flight press is cancelled so no click
                        // fires on lift.
                        self.drag_interaction = None;
                        self.clear_press_feedback(state);
                        self.press_owner = None;
                        self.captured_view = Some(pan_view);
                        if let Some(pan) = self.pan_interaction.as_mut() {
                            pan.activate();
                        }
                        return Some(true);
                    }
                    match self.yield_pan_to_next_ancestor(pan_view, declined_edge, x, y, event) {
                        // The re-armed pan's threshold is already met — loop to
                        // offer its `Begin` this same frame.
                        YieldOutcome::Crossed => continue,
                        // Armed below its own (larger) threshold; later moves
                        // drive it. Nothing to steal yet.
                        YieldOutcome::Pending => return None,
                        // No edge-matching ancestor behind it — the interaction
                        // is already cleared; the child press resolves normally.
                        YieldOutcome::Exhausted => return None,
                    }
                }
            }
            PanAction::Update {
                translation_x,
                translation_y,
            } => {
                let pan_view = self.pan_interaction.as_ref()?.pan_view();
                self.fire_pan_handler(
                    pan_view,
                    PanPhase::Update {
                        translation_x,
                        translation_y,
                    },
                );
                Some(true)
            }
            // End and Disarm are produced only by handle_up.
            PanAction::End { .. } | PanAction::Disarm => None,
        }
    }

    /// After a pan declines its `Begin`, arms the next edge-matching ancestor
    /// (climbing from the declined view) with the *same* press origin and
    /// replays the current pointer position against it.
    ///
    /// The original press point is reused so the re-armed pan measures
    /// translation from the edge, not from wherever the finger has reached, and
    /// the touch floor is re-applied so a touch drag still arbitrates at the
    /// slop. Replaces [`pan_interaction`](Self::pan_interaction) with the
    /// re-armed pan, or clears it when no ancestor matches. The outcome tells
    /// the caller whether that pan's threshold is already crossed.
    ///
    /// A pan filtering the **same side** as the declining one (`declined_edge`)
    /// is eligible however narrow its own strip. Strip width answers "is this an
    /// edge drag?", and arming already answered it — for this side, with the
    /// widest number in play. Re-asking here with a different recognizer's
    /// number would re-litigate a settled fact and open a dead band between the
    /// two: a press inside a screen's wide back-swipe strip but outside a
    /// drawer's narrow one would arm the back-swipe, be declined, and then reach
    /// nothing at all. Width is a property of the edge on this platform, not of
    /// each recognizer on it. A pan on a *different* side still has to pass its
    /// own filter, and a declining pan that arms anywhere (`None`) certifies no
    /// side, so everything behind it is filtered normally.
    fn yield_pan_to_next_ancestor(
        &mut self,
        declined: ViewId,
        declined_edge: Option<crate::api::PanEdge>,
        start_x: f32,
        start_y: f32,
        event: &PointerEvent,
    ) -> YieldOutcome {
        use super::pan::{PanAction, PanInteraction};

        let touch = event.pointer_type == crate::api::events::PointerType::Touch;
        let mut cursor = self.find_parent(declined);
        while let Some(id) = cursor {
            if let Some(gesture) = self
                .view_at(id)
                .and_then(|v| v.pan_config())
                .map(|c| c.gesture)
                && (same_edge(gesture.edge, declined_edge)
                    || self.pan_press_within_edge(id, gesture, start_x, start_y))
            {
                let mut pan = PanInteraction::new(id, gesture, start_x, start_y, Instant::now());
                if touch {
                    pan = pan.with_threshold_floor(super::view_tree_winit::TOUCH_SLOP);
                }
                match pan.handle_move(event.x, event.y, Instant::now()) {
                    PanAction::ThresholdCrossed => {
                        self.pan_interaction = Some(pan);
                        return YieldOutcome::Crossed;
                    }
                    PanAction::None => {
                        self.pan_interaction = Some(pan);
                        return YieldOutcome::Pending;
                    }
                    // Rejected means the drag is on this ancestor's cross axis —
                    // not its gesture. Keep climbing to one that tracks it.
                    // (Update/End/Disarm cannot arise from a first move.)
                    _ => {}
                }
            }
            cursor = self.find_parent(id);
        }
        self.pan_interaction = None;
        YieldOutcome::Exhausted
    }

    /// Completes an armed pan on pointer lift. `Some(true)` when an active pan
    /// consumed the lift; `None` when the pan was still pending (it disarms,
    /// and the press resolves normally — tap and click fire).
    fn finish_pan_up(&mut self, event: &PointerEvent) -> Option<bool> {
        use super::pan::PanAction;
        use crate::api::PanPhase;

        let pan = self.pan_interaction.take()?;
        let pan_view = pan.pan_view();
        match pan.handle_up(event.x, event.y, Instant::now()) {
            PanAction::End {
                translation_x,
                translation_y,
                velocity_x,
                velocity_y,
            } => {
                self.fire_pan_handler(
                    pan_view,
                    PanPhase::End {
                        translation_x,
                        translation_y,
                        velocity_x,
                        velocity_y,
                    },
                );
                self.captured_view = None;
                Some(true)
            }
            _ => None,
        }
    }

    /// Cancels an armed pan (capture lost or Escape). Returns `true` when an
    /// active pan consumed the abort — `Cancel` fires so the handler can
    /// spring back, and the steal's capture releases. A pending pan is
    /// dropped quietly and the caller's own cleanup proceeds.
    /// The axis of the armed pan, in this tree or any overlay. `None` when no
    /// pan is armed.
    pub(super) fn armed_pan_axis(&self) -> Option<crate::api::PanAxis> {
        self.pan_interaction
            .as_ref()
            .or_else(|| {
                self.overlays
                    .iter()
                    .find_map(|o| o.tree.pan_interaction.as_ref())
            })
            .map(|pan| pan.axis())
    }

    /// Whether the armed pan, in this tree or an overlay, filters on a screen
    /// edge — in which case it outranks a scroller at the touch slop.
    pub(super) fn armed_pan_is_edge_filtered(&self) -> bool {
        self.pan_interaction
            .as_ref()
            .or_else(|| {
                self.overlays
                    .iter()
                    .find_map(|o| o.tree.pan_interaction.as_ref())
            })
            .and_then(|pan| pan.edge())
            .is_some()
    }

    /// Moves the armed pan's origin to `(x, y)` while something else owns the
    /// drag, so the distance that other thing consumed never counts toward the
    /// pan's threshold.
    pub(super) fn rebase_armed_pan(&mut self, x: f32, y: f32) {
        let now = Instant::now();
        if let Some(pan) = self.pan_interaction.as_mut() {
            pan.rebase(x, y, now);
        }
        for overlay in &mut self.overlays {
            if let Some(pan) = overlay.tree.pan_interaction.as_mut() {
                pan.rebase(x, y, now);
            }
        }
    }

    /// Feeds a pointer position to whichever tree holds the armed pan.
    ///
    /// Deliberately not a pointer dispatch: the pan already won arbitration
    /// against everything under the finger, so hit testing, hover, and press
    /// feedback have nothing to add — and running them mid-drag-scroll would
    /// light up whatever the finger happens to be over. Returns whether the
    /// pan stole the sequence.
    pub(super) fn drive_armed_pan(
        &mut self,
        state: &mut super::InteractionContext,
        event: &PointerEvent,
    ) -> bool {
        if self.pan_interaction.is_some() {
            return self.drive_pan_move(state, event) == Some(true);
        }
        for i in 0..self.overlays.len() {
            if self.overlays[i].tree.pan_interaction.is_some() {
                return self.overlays[i].tree.drive_pan_move(state, event) == Some(true);
            }
        }
        false
    }

    /// Drops a pan that never crossed its threshold, in this tree or any
    /// overlay. An active pan is left alone — it owns the sequence and ends
    /// through the normal lift path.
    pub(super) fn disarm_pending_pan(&mut self) {
        let drop_pending = |slot: &mut Option<super::pan::PanInteraction>| {
            if slot.as_ref().is_some_and(|pan| !pan.is_active()) {
                *slot = None;
            }
        };
        drop_pending(&mut self.pan_interaction);
        for overlay in &mut self.overlays {
            drop_pending(&mut overlay.tree.pan_interaction);
        }
    }

    fn cancel_pan(&mut self, state: &mut super::InteractionContext) -> bool {
        let Some(pan) = self.pan_interaction.take() else {
            return false;
        };
        if !pan.is_active() {
            return false;
        }
        self.fire_pan_handler(pan.pan_view(), crate::api::PanPhase::Cancel);
        self.captured_view = None;
        self.press_feedback = PressFeedback::default();
        state.clear_pressed();
        true
    }
}

#[cfg(test)]
#[path = "pointer_bubbling_tests.rs"]
mod pointer_bubbling_tests;

#[cfg(test)]
#[path = "hover_path_tests.rs"]
mod hover_path_tests;

#[cfg(test)]
#[path = "key_bubbling_tests.rs"]
mod key_bubbling_tests;

#[cfg(test)]
#[path = "scroll_chaining_tests.rs"]
mod scroll_chaining_tests;

#[cfg(test)]
#[path = "event_batch_tests.rs"]
mod event_batch_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::Space;
    use crate::api::events::{
        EventResult, KeyEvent, MagnifyEvent, Modifiers, PointerEvent, PointerEventKind,
        PointerType, ScrollEvent, ScrollPhase,
    };
    use crate::api::shortcuts::Key;
    use crate::api::{Style, View};
    use crate::layout::{InteractionContext, RenderTransform};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Duration;

    /// Helper to create a PointerEvent at (x, y) with button 0.
    fn pointer_event(x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            x,
            y,
            local_x: 0.0,
            local_y: 0.0,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Mouse,
            modifiers: Modifiers::default(),
            buttons_down: 0,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
        }
    }

    /// Helper to create a PointerEvent with a specific button.
    fn pointer_event_button(x: f32, y: f32, button: u8) -> PointerEvent {
        PointerEvent {
            button,
            ..pointer_event(x, y)
        }
    }

    /// Build a simple tree with a single interactive child centered at known coords.
    fn tree_with_button(key: &'static str) -> (super::ViewTree, crate::api::ViewId) {
        let btn = View::new()
            .key(key)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn_id = btn.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        (tree, btn_id)
    }

    // ======================================================================
    // dispatch_click
    // ======================================================================

    #[test]
    fn dispatch_click_calls_on_click_handler() {
        let clicked = Arc::new(AtomicBool::new(false));
        let clicked_clone = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                clicked_clone.store(true, Ordering::SeqCst);
            });
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let consumed = tree.dispatch_click(btn_id);
        assert!(consumed);
        assert!(clicked.load(Ordering::SeqCst));
    }

    #[test]
    fn dispatch_click_returns_false_without_handler() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0));
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let consumed = tree.dispatch_click(btn_id);
        assert!(!consumed);
    }

    #[test]
    fn dispatch_click_uses_keyboard_pointer_type() {
        let was_keyboard = Arc::new(AtomicBool::new(false));
        let was_keyboard_clone = was_keyboard.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click_event(move |e| {
                was_keyboard_clone.store(
                    matches!(e.pointer_type, PointerType::Keyboard),
                    Ordering::SeqCst,
                );
                EventResult::Consume
            });
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        tree.dispatch_click(btn_id);
        assert!(was_keyboard.load(Ordering::SeqCst));
    }

    // ======================================================================
    // update_click_count
    // ======================================================================

    #[test]
    fn update_click_count_single_click() {
        let (mut tree, _) = tree_with_button("btn");
        let count = tree.update_click_count(0, 50.0, 25.0);
        assert_eq!(count, 1);
    }

    #[test]
    fn update_click_count_double_click() {
        let (mut tree, _) = tree_with_button("btn");
        tree.set_double_click_interval(Duration::from_secs(1));
        tree.set_double_click_distance(10.0);

        let _first = tree.update_click_count(0, 50.0, 25.0);
        let second = tree.update_click_count(0, 50.0, 25.0);
        assert_eq!(second, 2);
    }

    #[test]
    fn update_click_count_triple_click() {
        let (mut tree, _) = tree_with_button("btn");
        tree.set_double_click_interval(Duration::from_secs(1));
        tree.set_double_click_distance(10.0);

        tree.update_click_count(0, 50.0, 25.0);
        tree.update_click_count(0, 50.0, 25.0);
        let third = tree.update_click_count(0, 50.0, 25.0);
        assert_eq!(third, 3);
    }

    #[test]
    fn update_click_count_caps_at_three() {
        let (mut tree, _) = tree_with_button("btn");
        tree.set_double_click_interval(Duration::from_secs(1));
        tree.set_double_click_distance(10.0);

        tree.update_click_count(0, 50.0, 25.0);
        tree.update_click_count(0, 50.0, 25.0);
        tree.update_click_count(0, 50.0, 25.0);
        let fourth = tree.update_click_count(0, 50.0, 25.0);
        assert_eq!(fourth, 3); // capped at 3
    }

    #[test]
    fn update_click_count_resets_on_distance() {
        let (mut tree, _) = tree_with_button("btn");
        tree.set_double_click_interval(Duration::from_secs(1));
        tree.set_double_click_distance(4.0);

        tree.update_click_count(0, 50.0, 25.0);
        // Far away — should reset
        let second = tree.update_click_count(0, 100.0, 100.0);
        assert_eq!(second, 1);
    }

    // ======================================================================
    // handle_result
    // ======================================================================

    #[test]
    fn handle_result_propagate_returns_false() {
        let (mut tree, btn_id) = tree_with_button("btn");
        let result = tree.handle_result(EventResult::Propagate, btn_id);
        assert!(!result);
        assert!(tree.captured().is_none());
    }

    #[test]
    fn handle_result_consume_returns_true() {
        let (mut tree, btn_id) = tree_with_button("btn");
        let result = tree.handle_result(EventResult::Consume, btn_id);
        assert!(result);
        assert!(tree.captured().is_none());
    }

    #[test]
    fn handle_result_consume_and_capture_captures_view() {
        let (mut tree, btn_id) = tree_with_button("btn");
        let result = tree.handle_result(EventResult::ConsumeAndCapture, btn_id);
        assert!(result);
        assert_eq!(tree.captured(), Some(btn_id));
    }

    #[test]
    fn handle_result_release_clears_capture() {
        let (mut tree, btn_id) = tree_with_button("btn");
        tree.capture_pointer(btn_id);
        assert_eq!(tree.captured(), Some(btn_id));

        let result = tree.handle_result(EventResult::Release, btn_id);
        assert!(result);
        assert!(tree.captured().is_none());
    }

    // ======================================================================
    // handle_pointer_event — pointer routing
    // ======================================================================

    #[test]
    fn pointer_down_sets_pressed_state() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(state.is_pressed("btn"));
    }

    #[test]
    fn pointer_up_clears_pressed_state() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(state.is_pressed("btn"));

        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(!state.is_pressed("btn"));
    }

    #[test]
    fn pointer_down_sets_focus() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        assert!(state.focused().is_none());
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert_eq!(state.focused(), Some("btn"));
    }

    #[test]
    fn pointer_down_clears_focus_visible() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();
        state.set_focus_visible(true);

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(!state.is_focus_visible());
    }

    #[test]
    fn pointer_event_routes_to_captured_view() {
        let captured_flag = Arc::new(AtomicBool::new(false));
        let flag = captured_flag.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_move(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Capture to btn, then move outside its bounds
        tree.capture_pointer(btn_id);
        let mut state = InteractionContext::new();
        tree.handle_pointer_event(
            &mut state,
            pointer_event(350.0, 250.0),
            PointerEventKind::Move,
        );

        assert!(captured_flag.load(Ordering::SeqCst));
    }

    #[test]
    fn pointer_miss_returns_false() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        // Click far outside any view
        let handled = tree.handle_pointer_event(
            &mut state,
            pointer_event(399.0, 299.0),
            PointerEventKind::Down,
        );
        // The root is 400x300, so (399, 299) hits root but root has no handler
        // so we get false
        assert!(!handled);
    }

    // ======================================================================
    // hover / mouse enter / mouse leave
    // ======================================================================

    #[test]
    fn pointer_move_sets_hover() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        assert!(state.hovered().is_none());
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(state.hovered(), Some("btn"));
    }

    #[test]
    fn pointer_move_clears_hover_on_leave() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        // Move over the button
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(state.hovered(), Some("btn"));

        // Move away from the button (but still within root)
        tree.handle_pointer_event(
            &mut state,
            pointer_event(350.0, 250.0),
            PointerEventKind::Move,
        );
        assert!(state.hovered().is_none());
    }

    #[test]
    fn mouse_enter_handler_fires_on_hover() {
        let entered = Arc::new(AtomicBool::new(false));
        let entered_clone = entered.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_mouse_enter(move |_| {
                entered_clone.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Move,
        );
        assert!(entered.load(Ordering::SeqCst));
    }

    /// Hover is one key on the shared `InteractionContext`, but each tree
    /// resolves keys only within itself. A pointer crossing into an overlay
    /// above the hovered view used to strand it hovered: the overlay could not
    /// find it to fire the leave, and its own tree never saw the move. That is
    /// how a menu row whose submenu the pointer entered kept its highlight and
    /// never scheduled its close.
    #[test]
    fn mouse_leave_fires_when_the_pointer_crosses_into_an_overlay() {
        let left = Arc::new(AtomicBool::new(false));
        let left_clone = left.clone();

        let row = View::new()
            .key("row")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_mouse_leave(move |_| {
                left_clone.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(row);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // A layer of the same size as the row, offset clear of it.
        let panel = View::new()
            .key("panel")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let mut overlay_tree = super::ViewTree::new(panel).expect("overlay tree");
        overlay_tree.compute_layout(400.0, 300.0).unwrap();
        overlay_tree.set_transform(crate::layout::RenderTransform::with_offset(200.0, 0.0));
        tree.set_overlay(
            crate::layout::OverlayLayer::new("panel", overlay_tree).blocks_pointer(false),
        );

        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(state.hovered(), Some("row"));
        assert!(!left.load(Ordering::SeqCst));

        // Into the overlay, which owns neither the row nor its handler.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(250.0, 25.0),
            PointerEventKind::Move,
        );

        assert!(
            left.load(Ordering::SeqCst),
            "the row's tree must fire its leave when an overlay takes the pointer"
        );
        assert_eq!(state.hovered(), Some("panel"));
    }

    #[test]
    fn mouse_leave_handler_fires_on_unhover() {
        let left = Arc::new(AtomicBool::new(false));
        let left_clone = left.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_mouse_leave(move |_| {
                left_clone.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Hover the button
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Move,
        );
        assert!(!left.load(Ordering::SeqCst));

        // Leave the button
        tree.handle_pointer_event(
            &mut state,
            pointer_event(350.0, 250.0),
            PointerEventKind::Move,
        );
        assert!(left.load(Ordering::SeqCst));
    }

    // ======================================================================
    // on_click with pointer up after pointer down
    // ======================================================================

    #[test]
    fn click_fires_on_pointer_up_at_same_view() {
        let clicked = Arc::new(AtomicBool::new(false));
        let flag = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(clicked.load(Ordering::SeqCst));
    }

    #[test]
    fn click_does_not_fire_if_pointer_up_on_different_view() {
        let clicked = Arc::new(AtomicBool::new(false));
        let flag = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Down on button
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        // Up on root (outside button)
        tree.handle_pointer_event(
            &mut state,
            pointer_event(350.0, 250.0),
            PointerEventKind::Up,
        );
        assert!(!clicked.load(Ordering::SeqCst));
    }

    // ======================================================================
    // on_double_click
    // ======================================================================

    #[test]
    fn double_click_handler_fires_on_double_click() {
        let double_clicked = Arc::new(AtomicBool::new(false));
        let flag = double_clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_double_click(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        tree.set_double_click_interval(Duration::from_secs(1));
        let mut state = InteractionContext::new();

        // First click
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);

        // Second click (double)
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);

        assert!(double_clicked.load(Ordering::SeqCst));
    }

    // ======================================================================
    // on_context_menu
    // ======================================================================

    #[test]
    fn context_menu_fires_on_right_click() {
        let ctx_fired = Arc::new(AtomicBool::new(false));
        let flag = ctx_fired.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_context_menu(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Right-click: down and up with button 1
        tree.handle_pointer_event(
            &mut state,
            pointer_event_button(50.0, 25.0, 1),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event_button(50.0, 25.0, 1),
            PointerEventKind::Up,
        );

        assert!(ctx_fired.load(Ordering::SeqCst));
    }

    // ======================================================================
    // on_pointer_down / on_pointer_up
    // ======================================================================

    #[test]
    fn pointer_down_handler_called() {
        let down_fired = Arc::new(AtomicBool::new(false));
        let flag = down_fired.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(down_fired.load(Ordering::SeqCst));
    }

    #[test]
    fn pointer_up_handler_called() {
        let up_fired = Arc::new(AtomicBool::new(false));
        let flag = up_fired.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_up(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(up_fired.load(Ordering::SeqCst));
    }

    // ======================================================================
    // Draggable views: click-through when threshold not crossed
    // ======================================================================

    #[test]
    fn draggable_view_fires_on_pointer_down() {
        use crate::api::drag::DragData;

        let down_fired = Arc::new(AtomicBool::new(false));
        let flag = down_fired.clone();

        let btn = View::new()
            .key("drag-btn")
            .style(Style::new().width(100.0).height(50.0))
            .draggable(DragData::new("payload"))
            .on_pointer_down(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(
            down_fired.load(Ordering::SeqCst),
            "on_pointer_down should fire even on draggable views"
        );
    }

    #[test]
    fn draggable_view_fires_on_click_when_threshold_not_crossed() {
        use crate::api::drag::DragData;

        let click_fired = Arc::new(AtomicBool::new(false));
        let flag = click_fired.clone();

        let btn = View::new()
            .key("drag-btn")
            .style(Style::new().width(100.0).height(50.0))
            .draggable(DragData::new("payload"))
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Click: down then up at same position (no drag threshold crossed)
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(
            click_fired.load(Ordering::SeqCst),
            "on_click should fire on draggable views when drag threshold is not crossed"
        );
    }

    #[test]
    fn draggable_view_does_not_fire_click_when_drag_activates() {
        use crate::api::drag::DragData;

        let click_fired = Arc::new(AtomicBool::new(false));
        let flag = click_fired.clone();

        let btn = View::new()
            .key("drag-btn")
            .style(Style::new().width(100.0).height(50.0))
            .draggable(DragData::new("payload"))
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Down, then move far past threshold (default 5px), then up
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(70.0, 25.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(&mut state, pointer_event(70.0, 25.0), PointerEventKind::Up);
        assert!(
            !click_fired.load(Ordering::SeqCst),
            "on_click should NOT fire when drag threshold was crossed"
        );
    }

    // ======================================================================
    // change_focus / on_focus / on_blur callbacks
    // ======================================================================

    #[test]
    fn focus_change_fires_on_focus_callback() {
        let focused = Arc::new(AtomicBool::new(false));
        let flag = focused.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_focus(move || {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Click to focus
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(focused.load(Ordering::SeqCst));
    }

    #[test]
    fn focus_change_fires_on_blur_callback() {
        let blurred = Arc::new(AtomicBool::new(false));
        let blur_flag = blurred.clone();

        let btn1 = View::new()
            .key("btn1")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_blur(move || {
                blur_flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let btn2 = View::new()
            .key("btn2")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, btn2]);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Focus btn1 (at x=0..100)
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(!blurred.load(Ordering::SeqCst));

        // Focus btn2 (at x=100..200) — should blur btn1
        tree.handle_pointer_event(
            &mut state,
            pointer_event(150.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(blurred.load(Ordering::SeqCst));
    }

    // ======================================================================
    // handle_scroll_event
    // ======================================================================

    #[test]
    fn scroll_event_dispatched_to_handler() {
        let scrolled = Arc::new(AtomicBool::new(false));
        let flag = scrolled.clone();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        let scroll = ScrollEvent {
            x: 100.0,
            y: 100.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };

        let handled = tree.handle_scroll_event(&mut state, scroll);
        assert!(handled);
        assert!(scrolled.load(Ordering::SeqCst));
    }

    #[test]
    fn scroll_event_bubbles_to_scrollable_parent() {
        let scrolled = Arc::new(AtomicBool::new(false));
        let flag = scrolled.clone();

        let child = View::new()
            .key("child")
            .style(Style::new().width(100.0).height(100.0))
            .on_click(|| {});

        let parent = View::new()
            .key("parent")
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            })
            .child(child);

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(parent);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Scroll over child — should bubble to parent
        let scroll = ScrollEvent {
            x: 50.0,
            y: 50.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };
        let handled = tree.handle_scroll_event(&mut state, scroll);
        assert!(handled);
        assert!(scrolled.load(Ordering::SeqCst));
    }

    // ======================================================================
    // handle_magnify_event
    // ======================================================================

    #[test]
    fn magnify_event_dispatched_to_handler() {
        use crate::api::events::GesturePhase;

        let magnified = Arc::new(AtomicBool::new(false));
        let flag = magnified.clone();
        let received_delta = Arc::new(std::sync::Mutex::new(0.0_f32));
        let delta_out = received_delta.clone();

        let zoom_view = View::new()
            .key("zoomable")
            .style(Style::new().width(200.0).height(200.0))
            .on_magnify(move |e| {
                flag.store(true, Ordering::SeqCst);
                *delta_out.lock().unwrap() = e.delta;
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(zoom_view);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        let magnify = MagnifyEvent {
            x: 100.0,
            y: 100.0,
            delta: 0.05,
            phase: GesturePhase::Changed,
            modifiers: Modifiers::default(),
        };

        let handled = tree.handle_magnify_event(&mut state, magnify);
        assert!(handled);
        assert!(magnified.load(Ordering::SeqCst));
        assert!(((*received_delta.lock().unwrap()) - 0.05).abs() < f32::EPSILON);
    }

    #[test]
    fn magnify_event_bubbles_to_magnifiable_parent() {
        use crate::api::events::GesturePhase;

        let magnified = Arc::new(AtomicBool::new(false));
        let flag = magnified.clone();

        let child = View::new()
            .key("child")
            .style(Style::new().width(100.0).height(100.0))
            .on_click(|| {});

        let parent = View::new()
            .key("parent")
            .style(Style::new().width(200.0).height(200.0))
            .on_magnify(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            })
            .child(child);

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(parent);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Magnify over child — should bubble to parent
        let magnify = MagnifyEvent {
            x: 50.0,
            y: 50.0,
            delta: -0.1,
            phase: GesturePhase::Changed,
            modifiers: Modifiers::default(),
        };
        let handled = tree.handle_magnify_event(&mut state, magnify);
        assert!(handled);
        assert!(magnified.load(Ordering::SeqCst));
    }

    #[test]
    fn magnify_event_not_handled_without_handler() {
        use crate::api::events::GesturePhase;

        let child = View::new()
            .key("child")
            .style(Style::new().width(100.0).height(100.0));

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        let magnify = MagnifyEvent {
            x: 50.0,
            y: 50.0,
            delta: 0.1,
            phase: GesturePhase::Started,
            modifiers: Modifiers::default(),
        };
        let handled = tree.handle_magnify_event(&mut state, magnify);
        assert!(!handled);
    }

    // ======================================================================
    // handle_key_event — Tab navigation
    // ======================================================================

    #[test]
    fn tab_key_moves_focus_forward() {
        let btn1 = View::new()
            .key("btn1")
            .tab_index(1)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn2 = View::new()
            .key("btn2")
            .tab_index(2)
            .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, btn2]);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab should focus btn1
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn1"));

        // Tab again should focus btn2
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn2"));
    }

    #[test]
    fn shift_tab_moves_focus_backward() {
        let btn1 = View::new()
            .key("btn1")
            .tab_index(1)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn2 = View::new()
            .key("btn2")
            .tab_index(2)
            .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, btn2]);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to btn1
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn1"));

        // Tab to btn2
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn2"));

        // Shift+Tab back to btn1
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, shift));
        assert_eq!(state.focused(), Some("btn1"));
    }

    #[test]
    fn tab_sets_focus_visible() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        assert!(!state.is_focus_visible());
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert!(state.is_focus_visible());
    }

    // ======================================================================
    // handle_key_event — Space/Enter activation
    // ======================================================================

    #[test]
    fn space_on_focused_triggers_click() {
        let clicked = Arc::new(AtomicBool::new(false));
        let flag = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus btn
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn"));

        // Space activates
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Space, Modifiers::default()));
        assert!(clicked.load(Ordering::SeqCst));
    }

    #[test]
    fn enter_on_focused_triggers_click() {
        let clicked = Arc::new(AtomicBool::new(false));
        let flag = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus btn
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));

        // Enter activates
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Enter, Modifiers::default()));
        assert!(clicked.load(Ordering::SeqCst));
    }

    // ======================================================================
    // handle_key_event — key_down / key_up dispatch
    // ======================================================================

    #[test]
    fn key_down_dispatched_to_focused_view() {
        let key_count = Arc::new(AtomicU32::new(0));
        let counter = key_count.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_key_down(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus, then press a key
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));

        assert_eq!(key_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn key_up_dispatched_to_focused_view() {
        let key_up_fired = Arc::new(AtomicBool::new(false));
        let flag = key_up_fired.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .on_key_up(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus, then key up
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        tree.handle_key_event(&mut state, KeyEvent::up(Key::A, Modifiers::default()));

        assert!(key_up_fired.load(Ordering::SeqCst));
    }

    #[test]
    fn key_event_not_handled_without_focus() {
        let (mut tree, _) = tree_with_button("btn");
        let mut state = InteractionContext::new();

        // No focus — key event should not be handled
        let handled =
            tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));
        assert!(!handled);
    }

    // ======================================================================
    // handle_key_event — Arrow key navigation in focus groups
    // ======================================================================

    #[test]
    fn arrow_keys_navigate_within_focus_group() {
        let btn1 = View::new()
            .key("btn1")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .focus_group("nav");
        let btn2 = View::new()
            .key("btn2")
            .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
            .on_click(|| {})
            .focus_group("nav");

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, btn2]);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus btn1
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn1"));

        // Right arrow should move to btn2 (btn2 is to the right)
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Right, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn2"));

        // Left arrow should move back to btn1
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Left, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn1"));
    }

    #[test]
    fn arrow_keys_do_nothing_without_focus_group() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus btn
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert_eq!(state.focused(), Some("btn"));

        // Arrow key shouldn't change focus (no focus group)
        let handled =
            tree.handle_key_event(&mut state, KeyEvent::down(Key::Right, Modifiers::default()));
        assert!(!handled);
        assert_eq!(state.focused(), Some("btn"));
    }

    // ======================================================================
    // is_view_focusable
    // ======================================================================

    #[test]
    fn view_with_on_click_is_focusable() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        assert!(tree.is_focusable(btn_id));
    }

    #[test]
    fn view_with_on_focus_is_focusable() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_focus(|| EventResult::Consume);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        assert!(tree.is_focusable(btn_id));
    }

    #[test]
    fn view_with_on_key_down_is_focusable() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_key_down(|_| EventResult::Consume);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        assert!(tree.is_focusable(btn_id));
    }

    #[test]
    fn plain_view_is_not_focusable() {
        let plain = View::new().style(Style::new().width(100.0).height(50.0));
        let plain_id = plain.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(plain);
        let tree = super::ViewTree::new(root).expect("tree");

        assert!(!tree.is_focusable(plain_id));
    }

    #[test]
    fn focusable_false_overrides_handlers() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .focusable(false);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        assert!(!tree.is_focusable(btn_id));
    }

    #[test]
    fn focusable_true_overrides_no_handlers() {
        let btn = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .focusable(true);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        assert!(tree.is_focusable(btn_id));
    }

    // ======================================================================
    // cursor_for_view
    // ======================================================================

    #[test]
    fn cursor_for_view_returns_default() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0));
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        let cursor = tree.cursor_for_view(btn_id);
        assert_eq!(cursor, crate::api::CursorStyle::Default);
    }

    #[test]
    fn cursor_for_view_returns_custom() {
        let btn = View::new().key("btn").style(
            Style::new()
                .width(100.0)
                .height(50.0)
                .cursor(crate::api::CursorStyle::Pointer),
        );
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let tree = super::ViewTree::new(root).expect("tree");

        let cursor = tree.cursor_for_view(btn_id);
        assert_eq!(cursor, crate::api::CursorStyle::Pointer);
    }

    #[test]
    fn cursor_for_unknown_view_returns_default() {
        let root = View::new().style(Style::new().width(400.0).height(300.0));
        let tree = super::ViewTree::new(root).expect("tree");

        let cursor = tree.cursor_for_view(ViewId(999999));
        assert_eq!(cursor, crate::api::CursorStyle::Default);
    }

    // ======================================================================
    // capture / release pointer
    // ======================================================================

    #[test]
    fn capture_and_release_pointer() {
        let (mut tree, btn_id) = tree_with_button("btn");

        assert!(tree.captured().is_none());

        tree.capture_pointer(btn_id);
        assert_eq!(tree.captured(), Some(btn_id));

        tree.release_pointer();
        assert!(tree.captured().is_none());
    }

    // ======================================================================
    // set_double_click_interval / set_double_click_distance
    // ======================================================================

    #[test]
    fn set_double_click_interval_changes_detection() {
        let (mut tree, _) = tree_with_button("btn");
        tree.set_double_click_interval(Duration::from_millis(50));

        tree.update_click_count(0, 50.0, 25.0);
        std::thread::sleep(Duration::from_millis(60));
        // Should reset because interval expired
        let count = tree.update_click_count(0, 50.0, 25.0);
        assert_eq!(count, 1);
    }

    #[test]
    fn set_double_click_distance_changes_detection() {
        let (mut tree, _) = tree_with_button("btn");
        tree.set_double_click_interval(Duration::from_secs(1));
        tree.set_double_click_distance(2.0); // Very tight

        tree.update_click_count(0, 50.0, 25.0);
        // 3px away — should reset with distance=2.0
        let count = tree.update_click_count(0, 53.0, 25.0);
        assert_eq!(count, 1);
    }

    // ======================================================================
    // focus_next wrapping
    // ======================================================================

    #[test]
    fn focus_next_wraps_around() {
        let btn1 = View::new()
            .key("btn1")
            .tab_index(1)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn2 = View::new()
            .key("btn2")
            .tab_index(2)
            .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, btn2]);

        let tree = super::ViewTree::new(root).expect("tree");
        let mut state = InteractionContext::new();

        // Focus btn2
        state.set_focused(Some("btn2"));

        // Next should wrap to btn1
        let next = tree.focus_next(&state, false);
        assert!(next.is_some());

        // Verify it wrapped — get the view and check its key
        let next_id = next.unwrap();
        let next_view = tree.view_at(next_id);
        assert!(next_view.is_some());
        assert_eq!(next_view.unwrap().get_key(), Some("btn1"));
    }

    #[test]
    fn focus_next_reverse_wraps_around() {
        let btn1 = View::new()
            .key("btn1")
            .tab_index(1)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn2 = View::new()
            .key("btn2")
            .tab_index(2)
            .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, btn2]);

        let tree = super::ViewTree::new(root).expect("tree");
        let mut state = InteractionContext::new();

        // Focus btn1, then reverse — should wrap to btn2
        state.set_focused(Some("btn1"));
        let prev = tree.focus_next(&state, true);
        assert!(prev.is_some());
        let prev_id = prev.unwrap();
        let prev_view = tree.view_at(prev_id);
        assert!(prev_view.is_some());
        assert_eq!(prev_view.unwrap().get_key(), Some("btn2"));
    }

    // ======================================================================
    // inert skips focus traversal
    // ======================================================================

    #[test]
    fn inert_subtree_excluded_from_focus_traversal() {
        let btn1 = View::new()
            .key("btn1")
            .tab_index(1)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        // btn2 is inside an inert container — should not be focusable
        let btn2 = View::new()
            .key("btn2")
            .tab_index(2)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let inert_container = View::new()
            .style(Style::new().width(200.0).height(100.0).inert())
            .child(btn2);

        let btn3 = View::new()
            .key("btn3")
            .tab_index(3)
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .children(vec![btn1, inert_container, btn3]);

        let tree = super::ViewTree::new(root).expect("tree");
        let mut state = InteractionContext::new();

        // Focus btn1, then tab forward — should skip btn2 and land on btn3
        state.set_focused(Some("btn1"));
        let next = tree.focus_next(&state, false);
        assert!(next.is_some());
        let next_view = tree.view_at(next.unwrap());
        assert_eq!(next_view.unwrap().get_key(), Some("btn3"));
    }

    // ======================================================================
    // local coordinates in handler
    // ======================================================================

    #[test]
    fn handler_receives_correct_local_coordinates() {
        let local = Arc::new(std::sync::Mutex::new((0.0f32, 0.0f32)));
        let local_clone = local.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click_event(move |e| {
                *local_clone.lock().unwrap() = (e.local_x, e.local_y);
                EventResult::Consume
            });

        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .padding(Space::Px(20.0)),
            )
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Button is at (20, 20) due to padding. Click at (50, 35).
        // local_x should be 50-20=30, local_y should be 35-20=15
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 35.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 35.0), PointerEventKind::Up);

        let (lx, ly) = *local.lock().unwrap();
        assert!((lx - 30.0).abs() < 0.1, "local_x should be ~30.0, got {lx}");
        assert!((ly - 15.0).abs() < 0.1, "local_y should be ~15.0, got {ly}");
    }

    #[test]
    fn handler_local_coordinates_undo_tree_render_transform() {
        let seen = Arc::new(std::sync::Mutex::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)));
        let seen_clone = seen.clone();

        // An overlay layer (a popover) is a tree painted at an offset. Its
        // handlers receive window-space pointer positions but tree-local
        // bounds; local coordinates must reconcile the two, or a control
        // inside the popover reads every press as far outside itself.
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(move |e: &PointerEvent| {
                *seen_clone.lock().unwrap() = (e.x, e.y, e.local_x, e.local_y);
                EventResult::Consume
            });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .padding(Space::Px(20.0)),
            )
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).unwrap();
        tree.set_transform(RenderTransform::with_offset(300.0, 200.0));
        let mut state = InteractionContext::new();

        // The button paints at (320, 220); press 30×15 inside it.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(350.0, 235.0),
            PointerEventKind::Down,
        );

        let (x, y, lx, ly) = *seen.lock().unwrap();
        assert_eq!((x, y), (350.0, 235.0), "x/y stay window-space");
        assert!((lx - 30.0).abs() < 0.1, "local_x should be 30, got {lx}");
        assert!((ly - 15.0).abs() < 0.1, "local_y should be 15, got {ly}");
    }

    #[test]
    fn handler_local_coordinates_fold_subtree_scale() {
        let seen = Arc::new(std::sync::Mutex::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)));
        let seen_clone = seen.clone();

        // 100×50 button on a 2× canvas: painted (and hit-tested) as 200×100
        // at (40, 40). Local coordinates must be made local to that rendered
        // box — a gesture that computes angles or fractions from
        // local/view_width would otherwise mix screen-space pointer positions
        // with layout-space bounds.
        let btn = View::new()
            .key("btn")
            .style(
                Style::new()
                    .absolute()
                    .left(20.0)
                    .top(20.0)
                    .width(100.0)
                    .height(50.0),
            )
            .on_click_event(move |e| {
                *seen_clone.lock().unwrap() = (e.local_x, e.local_y, e.view_width, e.view_height);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Click at the rendered center (140, 90) = (40 + 200/2, 40 + 100/2).
        tree.handle_pointer_event(
            &mut state,
            pointer_event(140.0, 90.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(140.0, 90.0), PointerEventKind::Up);

        let (lx, ly, vw, vh) = *seen.lock().unwrap();
        assert!(
            (vw - 200.0).abs() < 0.1,
            "view_width should be rendered 200, got {vw}"
        );
        assert!(
            (vh - 100.0).abs() < 0.1,
            "view_height should be rendered 100, got {vh}"
        );
        assert!(
            (lx - 100.0).abs() < 0.1,
            "local_x should be rendered-center 100, got {lx}"
        );
        assert!(
            (ly - 50.0).abs() < 0.1,
            "local_y should be rendered-center 50, got {ly}"
        );
    }

    // ======================================================================
    // ConsumeAndCapture from handler
    // ======================================================================

    #[test]
    fn pointer_down_with_consume_and_capture_sets_capture() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert_eq!(tree.captured(), Some(btn_id));
    }

    #[test]
    fn pointer_up_release_clears_capture() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(|_| EventResult::Release);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert_eq!(tree.captured(), Some(btn_id));

        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(tree.captured().is_none());
    }

    /// Regression: a view that returns ConsumeAndCapture from pointer_down
    /// and also has on_pointer_up + on_click handlers must (a) release
    /// capture and (b) fire on_pointer_up for cleanup, even when on_click
    /// consumes. Before the fix, on_click short-circuited
    /// handle_pointer_up before on_pointer_up ran, so capture leaked and
    /// gesture state was never reset.
    #[test]
    fn pointer_up_fires_and_clears_capture_when_on_click_consumes() {
        let up_fired = Arc::new(AtomicBool::new(false));
        let up_flag = up_fired.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(move |_| {
                up_flag.store(true, Ordering::SeqCst);
                EventResult::Release
            })
            .on_click(|| {});
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        assert_eq!(tree.captured(), Some(btn_id));

        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(
            tree.captured().is_none(),
            "capture must clear on pointer_up even when on_click consumes"
        );
        assert!(
            up_fired.load(Ordering::SeqCst),
            "on_pointer_up must fire for cleanup even when on_click consumes"
        );
    }

    /// A view with only on_pointer_up (no on_click) must have its result
    /// determine the return value of handle_pointer_up.
    #[test]
    fn pointer_up_only_return_value_is_preserved() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(|_| EventResult::Release);

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        let handled =
            tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
        assert!(
            handled,
            "Release from on_pointer_up should be treated as handled"
        );
        assert!(tree.captured().is_none());
    }

    /// Both on_click and on_pointer_up fire on the same pointer_up event.
    /// on_pointer_up fires first (cleanup), on_click fires second (action).
    #[test]
    fn both_pointer_up_and_click_fire() {
        let up_order = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
        let click_order = up_order.clone();
        let up_log = up_order.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_up(move |_| {
                up_log.lock().unwrap().push("pointer_up");
                EventResult::Propagate
            })
            .on_click(move || {
                click_order.lock().unwrap().push("click");
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);

        let order = up_order.lock().unwrap();
        assert_eq!(
            *order,
            vec!["pointer_up", "click"],
            "pointer_up must fire before click"
        );
    }

    // ======================================================================
    // Char events dispatched as key_down
    // ======================================================================

    #[test]
    fn char_event_dispatched_to_focused_view() {
        let char_received = Arc::new(AtomicBool::new(false));
        let flag = char_received.clone();

        let input = View::new()
            .key("input")
            .style(Style::new().width(200.0).height(30.0))
            .on_click(|| {})
            .on_key_down(move |e| {
                if matches!(e, KeyEvent::Char { .. }) {
                    flag.store(true, Ordering::SeqCst);
                }
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(input);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Tab to focus
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));

        // Type a character
        tree.handle_key_event(&mut state, KeyEvent::char('x', Modifiers::default()));
        assert!(char_received.load(Ordering::SeqCst));
    }

    #[test]
    fn line_delta_multiplier_default_is_platform_specific() {
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let tree = super::ViewTree::new(root).expect("tree");
        let m = tree.line_delta_multiplier();
        // Should be a positive, reasonable value on any platform
        assert!(
            m > 0.0,
            "Default line_delta_multiplier should be positive: {}",
            m
        );
        assert!(
            m <= 200.0,
            "Default line_delta_multiplier should be reasonable: {}",
            m
        );
    }

    #[test]
    fn line_delta_multiplier_can_be_overridden() {
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.set_line_delta_multiplier(75.0);
        assert!(
            (tree.line_delta_multiplier() - 75.0).abs() < 0.001,
            "Should be overridden to 75.0, got {}",
            tree.line_delta_multiplier()
        );
    }

    // ======================================================================
    // Event filter
    // ======================================================================

    #[test]
    fn event_filter_blocks_click_handler() {
        let clicked = Arc::new(AtomicBool::new(false));
        let flag = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .event_filter(|event| {
                if let Event::Pointer(_, PointerEventKind::Click) = event {
                    FilterResult::Consume
                } else {
                    FilterResult::Pass
                }
            })
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let consumed = tree.dispatch_click(btn_id);
        // Filter consumed the event, so dispatch_click returns true...
        assert!(consumed);
        // ...but the on_click handler never fired
        assert!(!clicked.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_pass_allows_click_handler() {
        let clicked = Arc::new(AtomicBool::new(false));
        let flag = clicked.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .event_filter(|_| FilterResult::Pass)
            .on_click(move || {
                flag.store(true, Ordering::SeqCst);
            });
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let consumed = tree.dispatch_click(btn_id);
        assert!(consumed);
        assert!(clicked.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_blocks_scroll_handler() {
        let scrolled = Arc::new(AtomicBool::new(false));
        let flag = scrolled.clone();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0))
            .event_filter(|event| {
                if let Event::Scroll(_) = event {
                    FilterResult::Consume
                } else {
                    FilterResult::Pass
                }
            })
            .on_scroll(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        let scroll = ScrollEvent {
            x: 100.0,
            y: 100.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };

        let handled = tree.handle_scroll_event(&mut state, scroll);
        // Filter consumed, so event is treated as handled
        assert!(handled);
        // But the on_scroll handler never fired
        assert!(!scrolled.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_passes_scroll_to_handler() {
        let scrolled = Arc::new(AtomicBool::new(false));
        let flag = scrolled.clone();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0))
            .event_filter(|_| FilterResult::Pass)
            .on_scroll(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        let scroll = ScrollEvent {
            x: 100.0,
            y: 100.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };

        let handled = tree.handle_scroll_event(&mut state, scroll);
        assert!(handled);
        assert!(scrolled.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_blocks_magnify_handler() {
        use crate::api::events::GesturePhase;

        let magnified = Arc::new(AtomicBool::new(false));
        let flag = magnified.clone();

        let view = View::new()
            .key("zoomable")
            .style(Style::new().width(200.0).height(200.0))
            .event_filter(|event| {
                if let Event::Magnify(_) = event {
                    FilterResult::Consume
                } else {
                    FilterResult::Pass
                }
            })
            .on_magnify(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(view);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        let magnify = MagnifyEvent {
            x: 100.0,
            y: 100.0,
            delta: 0.05,
            phase: GesturePhase::Changed,
            modifiers: Modifiers::default(),
        };

        let handled = tree.handle_magnify_event(&mut state, magnify);
        assert!(handled);
        assert!(!magnified.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_blocks_key_handler() {
        let key_pressed = Arc::new(AtomicBool::new(false));
        let flag = key_pressed.clone();

        let view = View::new()
            .key("input")
            .tab_index(1)
            .style(Style::new().width(200.0).height(50.0))
            .event_filter(|event| {
                if let Event::Key(_) = event {
                    FilterResult::Consume
                } else {
                    FilterResult::Pass
                }
            })
            .on_key_down(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(view);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Focus the view so key events are dispatched to it
        state.set_focused(Some("input"));

        let key_event = KeyEvent::Down {
            key: Key::A,
            modifiers: Modifiers::default(),
        };

        let handled = tree.handle_key_event(&mut state, key_event);
        // Filter consumed, so event loop sees it as handled
        assert!(handled);
        // But the on_key_down handler never fired
        assert!(!key_pressed.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_selective_by_event_kind() {
        // Filter that only blocks scroll, passes everything else
        let clicked = Arc::new(AtomicBool::new(false));
        let scrolled = Arc::new(AtomicBool::new(false));
        let click_flag = clicked.clone();
        let scroll_flag = scrolled.clone();

        let view = View::new()
            .key("view")
            .style(Style::new().width(200.0).height(200.0))
            .event_filter(|event| match event {
                Event::Scroll(_) => FilterResult::Consume,
                _ => FilterResult::Pass,
            })
            .on_click(move || {
                click_flag.store(true, Ordering::SeqCst);
            })
            .on_scroll(move |_| {
                scroll_flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let view_id = view.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(view);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Click should pass through the filter
        tree.dispatch_click(view_id);
        assert!(clicked.load(Ordering::SeqCst));

        // Scroll should be blocked by the filter
        let scroll = ScrollEvent {
            x: 100.0,
            y: 100.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };
        tree.handle_scroll_event(&mut state, scroll);
        assert!(!scrolled.load(Ordering::SeqCst));
    }

    #[test]
    fn event_filter_receives_correct_pointer_event_kind() {
        let received_kind = Arc::new(std::sync::Mutex::new(Vec::<PointerEventKind>::new()));
        let kinds = received_kind.clone();

        let view = View::new()
            .key("view")
            .style(Style::new().width(200.0).height(200.0))
            .event_filter(move |event| {
                if let Event::Pointer(_, kind) = event {
                    kinds.lock().unwrap().push(*kind);
                }
                FilterResult::Pass
            })
            .on_pointer_down(|_| EventResult::Consume)
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(view);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Pointer down → filter sees Down
        tree.handle_pointer_event(
            &mut state,
            pointer_event(100.0, 25.0),
            PointerEventKind::Down,
        );
        // Pointer up on same view → triggers Click dispatch via on_click
        tree.handle_pointer_event(&mut state, pointer_event(100.0, 25.0), PointerEventKind::Up);

        let kinds = received_kind.lock().unwrap();
        assert!(
            kinds.contains(&PointerEventKind::Down),
            "Expected Down, got {:?}",
            *kinds
        );
        // Click is dispatched when pointer_up lands on the same view as pointer_down
        assert!(
            kinds.contains(&PointerEventKind::Click),
            "Expected Click, got {:?}",
            *kinds
        );
    }

    #[test]
    fn event_filter_modifier_scroll_intercept() {
        // Real-world use case: Cmd+scroll → zoom, plain scroll → pass through
        let zoomed = Arc::new(AtomicBool::new(false));
        let scrolled = Arc::new(AtomicBool::new(false));
        let zoom_flag = zoomed.clone();
        let scroll_flag = scrolled.clone();

        let view = View::new()
            .key("canvas")
            .style(Style::new().width(400.0).height(300.0))
            .event_filter(move |event| {
                if let Event::Scroll(e) = event
                    && e.modifiers.meta
                {
                    zoom_flag.store(true, Ordering::SeqCst);
                    return FilterResult::Consume;
                }
                FilterResult::Pass
            })
            .on_scroll(move |_| {
                scroll_flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(view);

        let mut tree = super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        // Cmd+scroll → filter intercepts, handler does NOT fire
        let cmd_scroll = ScrollEvent {
            x: 200.0,
            y: 150.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers {
                meta: true,
                ..Default::default()
            },
        };
        tree.handle_scroll_event(&mut state, cmd_scroll);
        assert!(zoomed.load(Ordering::SeqCst));
        assert!(!scrolled.load(Ordering::SeqCst));

        // Plain scroll → filter passes, handler fires
        let plain_scroll = ScrollEvent {
            x: 200.0,
            y: 150.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };
        tree.handle_scroll_event(&mut state, plain_scroll);
        assert!(scrolled.load(Ordering::SeqCst));
    }

    // ======================================================================
    // Escape-to-dismiss overlay dispatch (dismiss_topmost_overlay)
    // ======================================================================
    mod escape_dismiss {
        use super::*;
        use crate::layout::{OverlayLayer, OverlayResolver, TextMeasurer};
        use std::collections::HashSet;
        use std::sync::Mutex;

        /// Test resolver that records every `handle_escape` call (in order) and
        /// dismisses only the overlay keys it was configured with.
        struct StubResolver {
            dismissible: HashSet<String>,
            calls: Arc<Mutex<Vec<String>>>,
        }

        impl StubResolver {
            fn new(dismissible: &[&str], calls: Arc<Mutex<Vec<String>>>) -> Self {
                Self {
                    dismissible: dismissible.iter().map(|s| (*s).to_string()).collect(),
                    calls,
                }
            }
        }

        impl OverlayResolver for StubResolver {
            fn resolve(
                &self,
                _tree: &ViewTree,
                _measurer: &mut dyn TextMeasurer,
                _viewport: (f32, f32),
            ) -> Vec<OverlayLayer> {
                Vec::new()
            }

            fn handle_escape(&self, _tree: &ViewTree, overlay_key: &str) -> bool {
                self.calls.lock().unwrap().push(overlay_key.to_string());
                self.dismissible.contains(overlay_key)
            }

            fn handle_backdrop_click(&self, _tree: &ViewTree, overlay_key: &str) -> bool {
                self.calls.lock().unwrap().push(overlay_key.to_string());
                self.dismissible.contains(overlay_key)
            }
        }

        fn main_tree() -> ViewTree {
            let root = View::new().style(Style::new().width(400.0).height(300.0));
            let mut tree = ViewTree::new(root).expect("main tree");
            tree.compute_layout(400.0, 300.0).expect("main layout");
            tree
        }

        /// A bare overlay layer with the given blocking/focus-trap behavior.
        fn overlay(key: &str, blocks_pointer: bool, traps_focus: bool) -> OverlayLayer {
            let content = View::new().style(Style::new().width(80.0).height(80.0));
            let mut tree = ViewTree::new(content).expect("overlay tree");
            tree.compute_layout(80.0, 80.0).expect("overlay layout");
            OverlayLayer::new(key, tree)
                .blocks_pointer(blocks_pointer)
                .focus(if traps_focus {
                    OverlayFocus::Trapped
                } else {
                    OverlayFocus::Unreachable
                })
        }

        fn calls() -> Arc<Mutex<Vec<String>>> {
            Arc::new(Mutex::new(Vec::new()))
        }

        fn escape() -> KeyEvent {
            KeyEvent::down(Key::Escape, Modifiers::default())
        }

        #[test]
        fn escape_dismisses_blocking_overlay() {
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("modal", true, true));
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
            let mut state = InteractionContext::new();

            let consumed = tree.handle_key_event(&mut state, escape());

            assert!(consumed, "Escape on a dismissible overlay is consumed");
            assert_eq!(*calls.lock().unwrap(), vec!["modal".to_string()]);
            assert!(
                tree.overlay("modal").is_some_and(|o| o.is_closing),
                "the overlay begins its close animation (removed once it settles)"
            );
        }

        #[test]
        fn backdrop_click_begins_close_animation() {
            // The reported bug: clicking the scrim removed the overlay instantly,
            // skipping its exit transition. It must begin a close animation
            // instead — `update_overlay_animations` drops it once the spring
            // settles, the same as every other dismissal.
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("modal", true, true)); // 80x80 content at the origin
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
            let mut state = InteractionContext::new();

            // Click well outside the 80x80 content → on the backdrop.
            let consumed = tree.handle_pointer_event(
                &mut state,
                PointerEvent::new(200.0, 150.0),
                PointerEventKind::Up,
            );

            assert!(consumed, "a blocking overlay consumes the backdrop click");
            assert_eq!(*calls.lock().unwrap(), vec!["modal".to_string()]);
            assert!(
                tree.overlay("modal").is_some_and(|o| o.is_closing),
                "backdrop click begins the close animation, not an instant removal"
            );
        }

        #[test]
        fn escape_without_overlay_falls_through_to_focused_view() {
            let fired = Arc::new(AtomicBool::new(false));
            let flag = fired.clone();
            let btn = View::new()
                .key("btn")
                .style(Style::new().width(100.0).height(50.0))
                .on_key_down(move |_| {
                    flag.store(true, Ordering::SeqCst);
                    EventResult::Propagate
                });
            let root = View::new()
                .style(Style::new().width(400.0).height(300.0))
                .child(btn);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 300.0).unwrap();
            let mut state = InteractionContext::new();
            state.set_focused(Some("btn"));

            let consumed = tree.handle_key_event(&mut state, escape());

            assert!(
                fired.load(Ordering::SeqCst),
                "the focused view receives Escape"
            );
            assert!(
                !consumed,
                "with no overlay and a Propagate handler, Escape is not consumed"
            );
        }

        #[test]
        fn focused_view_consuming_escape_preempts_overlay() {
            // The focused view lives inside the overlay's own subtree. When it
            // consumes Escape, the overlay must NOT be dismissed.
            let fired = Arc::new(AtomicBool::new(false));
            let flag = fired.clone();
            let inner = View::new()
                .key("inner")
                .style(Style::new().width(40.0).height(20.0))
                .on_key_down(move |_| {
                    flag.store(true, Ordering::SeqCst);
                    EventResult::Consume
                });
            let content = View::new()
                .style(Style::new().width(80.0).height(80.0))
                .child(inner);
            let mut overlay_tree = ViewTree::new(content).expect("overlay tree");
            overlay_tree.compute_layout(80.0, 80.0).unwrap();
            let layer = OverlayLayer::new("modal", overlay_tree)
                .blocks_pointer(true)
                .focus(OverlayFocus::Trapped);

            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(layer);
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
            let mut state = InteractionContext::new();
            state.set_focused(Some("inner"));

            let consumed = tree.handle_key_event(&mut state, escape());

            assert!(
                fired.load(Ordering::SeqCst),
                "the inner view receives Escape first"
            );
            assert!(consumed, "the inner view consumed it");
            assert!(
                calls.lock().unwrap().is_empty(),
                "handle_escape is never reached"
            );
            assert_eq!(tree.overlay_count(), 1, "the overlay survives");
        }

        #[test]
        fn closing_overlay_is_skipped() {
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("modal", true, true));
            tree.close_overlay("modal"); // marks is_closing
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
            let mut state = InteractionContext::new();

            let consumed = tree.handle_key_event(&mut state, escape());

            assert!(
                calls.lock().unwrap().is_empty(),
                "a closing overlay is not a candidate"
            );
            assert!(!consumed, "nothing to dismiss → Escape falls through");
            assert_eq!(tree.overlay_count(), 1, "the closing overlay is untouched");
        }

        #[test]
        fn stacked_overlays_dismiss_one_level_per_press() {
            // The engine-level form of "a dropdown inside a modal closes on the
            // first Escape, the modal on the second": each press peels exactly the
            // topmost overlay, in order.
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("low", true, true));
            tree.set_overlay(overlay("high", true, true)); // inserted later → topmost
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(
                &["low", "high"],
                calls.clone(),
            ))));
            let mut state = InteractionContext::new();

            let first = tree.handle_key_event(&mut state, escape());
            assert!(first);
            assert_eq!(
                *calls.lock().unwrap(),
                vec!["high".to_string()],
                "first press dismisses only the topmost overlay"
            );
            assert!(
                tree.overlay("high").is_some_and(|o| o.is_closing),
                "first press begins closing the topmost overlay"
            );
            assert!(
                tree.overlay("low").is_some_and(|o| !o.is_closing),
                "lower overlay is untouched by the first press"
            );

            let second = tree.handle_key_event(&mut state, escape());
            assert!(second);
            assert_eq!(
                *calls.lock().unwrap(),
                vec!["high".to_string(), "low".to_string()],
                "second press dismisses the next overlay down"
            );
            assert!(
                tree.overlay("low").is_some_and(|o| o.is_closing),
                "second press begins closing the next overlay down (both now closing)"
            );
        }

        #[test]
        fn blocking_overlay_declining_swallows_escape() {
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("cover", true, true));
            // Resolver declines (empty dismissible set).
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&[], calls.clone()))));
            let mut state = InteractionContext::new();

            let consumed = tree.handle_key_event(&mut state, escape());

            assert_eq!(*calls.lock().unwrap(), vec!["cover".to_string()]);
            assert!(
                consumed,
                "a blocking overlay swallows Escape even when it declines"
            );
            assert_eq!(tree.overlay_count(), 1, "but it is not removed");
        }

        #[test]
        fn non_blocking_overlay_declining_falls_through() {
            let calls = calls();
            let mut tree = main_tree();
            // Traps focus (so it is a candidate and the router delegates to it) but
            // does not block pointer.
            tree.set_overlay(overlay("popover", false, true));
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&[], calls.clone()))));
            let mut state = InteractionContext::new();

            let consumed = tree.handle_key_event(&mut state, escape());

            assert_eq!(*calls.lock().unwrap(), vec!["popover".to_string()]);
            assert!(
                !consumed,
                "a non-blocking overlay that declines lets Escape propagate"
            );
            assert_eq!(tree.overlay_count(), 1);
        }

        #[test]
        fn non_focus_trapping_blocker_is_dismissed() {
            // A context-menu-style overlay: blocks pointer but does not trap focus.
            // Reached via the no-focus-trap fall-through path, not delegation.
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("ctxmenu", true, false));
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(
                &["ctxmenu"],
                calls.clone(),
            ))));
            let mut state = InteractionContext::new();

            let consumed = tree.handle_key_event(&mut state, escape());

            assert!(consumed);
            assert_eq!(*calls.lock().unwrap(), vec!["ctxmenu".to_string()]);
            assert!(
                tree.overlay("ctxmenu").is_some_and(|o| o.is_closing),
                "the context menu begins its close animation"
            );
        }

        #[test]
        fn non_escape_key_never_triggers_dismiss() {
            let calls = calls();
            let mut tree = main_tree();
            tree.set_overlay(overlay("modal", true, true));
            tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
            let mut state = InteractionContext::new();

            let consumed =
                tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));

            assert!(
                calls.lock().unwrap().is_empty(),
                "only Escape triggers dismissal"
            );
            assert!(!consumed);
            assert_eq!(tree.overlay_count(), 1);
        }

        #[test]
        fn escape_without_resolver_is_not_consumed() {
            // No resolver wired ⇒ the feature is inert, even with a blocking overlay.
            let mut tree = main_tree();
            tree.set_overlay(overlay("modal", true, true));
            let mut state = InteractionContext::new();

            let consumed = tree.handle_key_event(&mut state, escape());

            assert!(!consumed, "without a resolver Escape behaves as before");
            assert_eq!(tree.overlay_count(), 1);
        }
    }

    // ======================================================================
    // Content-hit-tested overlays (hit_test_content)
    // ======================================================================
    mod content_hit_test {
        use super::*;
        use crate::layout::OverlayLayer;

        /// Main tree: a 400×300 root with a full-size click target so any
        /// event that falls through the overlay is observable.
        fn main_tree_with_click(fired: &Arc<AtomicBool>) -> ViewTree {
            let flag = fired.clone();
            let root = View::new()
                .key("main-target")
                .style(Style::new().width(400.0).height(300.0))
                .on_click_event(move |_| {
                    flag.store(true, Ordering::SeqCst);
                    EventResult::Consume
                });
            let mut tree = ViewTree::new(root).expect("main tree");
            tree.compute_layout(400.0, 300.0).expect("main layout");
            tree
        }

        /// A full-viewport overlay tree whose root passes pointer events and
        /// whose only real content is an 80×80 card at the top-left corner.
        fn sparse_overlay(card_fired: &Arc<AtomicBool>) -> OverlayLayer {
            let flag = card_fired.clone();
            let card = View::new()
                .key("card")
                .style(Style::new().width(80.0).height(80.0))
                .on_click_event(move |_| {
                    flag.store(true, Ordering::SeqCst);
                    EventResult::Consume
                });
            let root = View::new()
                .style(
                    Style::new()
                        .width(400.0)
                        .height(300.0)
                        .pointer_events(false),
                )
                .child(card);
            let mut tree = ViewTree::new(root).expect("overlay tree");
            tree.compute_layout(400.0, 300.0).expect("overlay layout");
            OverlayLayer::new("toasts", tree)
                .blocks_pointer(false)
                .hit_test_content(true)
        }

        fn click(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) {
            tree.handle_pointer_event(state, PointerEvent::new(x, y), PointerEventKind::Down);
            tree.handle_pointer_event(state, PointerEvent::new(x, y), PointerEventKind::Up);
        }

        #[test]
        fn empty_regions_pass_through_to_the_main_tree() {
            let main_fired = Arc::new(AtomicBool::new(false));
            let card_fired = Arc::new(AtomicBool::new(false));
            let mut tree = main_tree_with_click(&main_fired);
            tree.set_overlay(sparse_overlay(&card_fired));
            let mut state = InteractionContext::new();

            // Click well outside the 80×80 card but inside the overlay's
            // full-viewport bounds.
            click(&mut tree, &mut state, 300.0, 200.0);

            assert!(
                main_fired.load(Ordering::SeqCst),
                "a click over the overlay's empty region reaches the main tree"
            );
            assert!(!card_fired.load(Ordering::SeqCst));
        }

        #[test]
        fn events_over_content_are_consumed_by_the_overlay() {
            let main_fired = Arc::new(AtomicBool::new(false));
            let card_fired = Arc::new(AtomicBool::new(false));
            let mut tree = main_tree_with_click(&main_fired);
            tree.set_overlay(sparse_overlay(&card_fired));
            let mut state = InteractionContext::new();

            click(&mut tree, &mut state, 40.0, 40.0);

            assert!(
                card_fired.load(Ordering::SeqCst),
                "a click over the card lands on the card"
            );
            assert!(
                !main_fired.load(Ordering::SeqCst),
                "the card click does not leak to the main tree"
            );
        }

        #[test]
        fn without_the_flag_the_bounding_box_still_consumes() {
            // The default (bounds-based) routing is unchanged: a full-viewport
            // non-blocking overlay swallows events over its empty regions.
            let main_fired = Arc::new(AtomicBool::new(false));
            let card_fired = Arc::new(AtomicBool::new(false));
            let mut tree = main_tree_with_click(&main_fired);
            let mut layer = sparse_overlay(&card_fired);
            layer.hit_test_content = false;
            tree.set_overlay(layer);
            let mut state = InteractionContext::new();

            click(&mut tree, &mut state, 300.0, 200.0);

            assert!(
                !main_fired.load(Ordering::SeqCst),
                "bounds-based routing consumes events inside the overlay box"
            );
        }

        #[test]
        fn scroll_over_empty_regions_passes_through() {
            let scrolled = Arc::new(AtomicBool::new(false));
            let flag = scrolled.clone();
            let root = View::new()
                .style(Style::new().width(400.0).height(300.0))
                .on_scroll(move |_| {
                    flag.store(true, Ordering::SeqCst);
                    EventResult::Consume
                });
            let mut tree = ViewTree::new(root).expect("main tree");
            tree.compute_layout(400.0, 300.0).expect("main layout");
            let card_fired = Arc::new(AtomicBool::new(false));
            tree.set_overlay(sparse_overlay(&card_fired));
            let mut state = InteractionContext::new();

            let event = ScrollEvent {
                x: 300.0,
                y: 200.0,
                delta_x: 0.0,
                delta_y: 10.0,
                precise: false,
                phase: ScrollPhase::Unknown,
                momentum: false,
                modifiers: Modifiers::default(),
            };
            tree.handle_scroll_event(&mut state, event);

            assert!(
                scrolled.load(Ordering::SeqCst),
                "a scroll over the overlay's empty region reaches the main tree"
            );
        }
    }

    // ======================================================================
    // Pan gesture recognizer
    // ======================================================================

    mod pan_gesture {
        use super::*;
        use crate::OverlayLayer;
        use crate::api::{PanAxis, PanEdge, PanGesture, PanPhase};
        use std::cell::RefCell;
        use std::rc::Rc;

        /// A recording handler: appends every phase, accepts Begin, releases on
        /// End/Cancel.
        fn recording_handler(
            phases: Rc<RefCell<Vec<PanPhase>>>,
        ) -> impl Fn(PanPhase) -> EventResult + 'static {
            move |phase| {
                phases.borrow_mut().push(phase);
                match phase {
                    PanPhase::End { .. } | PanPhase::Cancel => EventResult::Release,
                    _ => EventResult::Consume,
                }
            }
        }

        /// A 400×300 screen container with a leading-edge horizontal pan and a
        /// clickable 100×50 button at the top-left corner — the button overlaps
        /// the edge strip, exactly the arbitration case.
        fn edge_pan_tree(
            handler: impl Fn(PanPhase) -> EventResult + 'static,
        ) -> (super::super::ViewTree, Arc<AtomicU32>) {
            let clicks = Arc::new(AtomicU32::new(0));
            let clicks_in = clicks.clone();
            let btn = View::new()
                .key("btn")
                .style(Style::new().width(100.0).height(50.0))
                .on_click(move || {
                    clicks_in.fetch_add(1, Ordering::SeqCst);
                });
            let root = View::new()
                .key("screen")
                .style(Style::new().width(400.0).height(300.0))
                .on_pan(
                    PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading),
                    handler,
                )
                .child(btn);
            let mut tree = super::super::ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 300.0).unwrap();
            (tree, clicks)
        }

        /// A 400×300 outer container (`outer`) wrapping a screen-filling middle
        /// container (`middle`) that holds a clickable 100×50 button — each
        /// container carries its own pan. Models the collision the drawer
        /// open-pan resolves: the middle is the nearer pan (a navigation
        /// back-swipe on the screen), the outer is the farther one (a drawer's
        /// edge-open behind the whole stack).
        fn nested_pan_tree(
            outer_gesture: PanGesture,
            outer: impl Fn(PanPhase) -> EventResult + 'static,
            middle_gesture: PanGesture,
            middle: impl Fn(PanPhase) -> EventResult + 'static,
        ) -> (super::super::ViewTree, Arc<AtomicU32>) {
            let clicks = Arc::new(AtomicU32::new(0));
            let clicks_in = clicks.clone();
            let btn = View::new()
                .key("btn")
                .style(Style::new().width(100.0).height(50.0))
                .on_click(move || {
                    clicks_in.fetch_add(1, Ordering::SeqCst);
                });
            let middle_view = View::new()
                .key("middle")
                .style(Style::new().width_percent(100.0).height_percent(100.0))
                .on_pan(middle_gesture, middle)
                .child(btn);
            let root = View::new()
                .key("outer")
                .style(Style::new().width(400.0).height(300.0))
                .on_pan(outer_gesture, outer)
                .child(middle_view);
            let mut tree = super::super::ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 300.0).unwrap();
            (tree, clicks)
        }

        /// A leading-edge horizontal pan — the gesture both the navigation
        /// back-swipe and the leading drawer register.
        fn leading_pan() -> PanGesture {
            PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading)
        }

        /// A handler that counts `Begin` offers and returns `result` for them,
        /// recording every phase, releasing on End/Cancel.
        fn counting_handler(
            begins: Rc<RefCell<u32>>,
            phases: Rc<RefCell<Vec<PanPhase>>>,
            result: EventResult,
        ) -> impl Fn(PanPhase) -> EventResult + 'static {
            move |phase| {
                phases.borrow_mut().push(phase);
                match phase {
                    PanPhase::Begin { .. } => {
                        *begins.borrow_mut() += 1;
                        result
                    }
                    PanPhase::End { .. } | PanPhase::Cancel => EventResult::Release,
                    PanPhase::Update { .. } => EventResult::Consume,
                }
            }
        }

        #[test]
        fn decline_yields_edge_drag_to_ancestor_pan() {
            let outer_begins = Rc::new(RefCell::new(0));
            let middle_begins = Rc::new(RefCell::new(0));
            let outer_phases = Rc::new(RefCell::new(Vec::new()));
            let middle_phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = nested_pan_tree(
                leading_pan(),
                counting_handler(
                    outer_begins.clone(),
                    outer_phases.clone(),
                    EventResult::Consume,
                ),
                leading_pan(),
                // The nearer back-swipe refuses (it is at its navigation root).
                counting_handler(
                    middle_begins.clone(),
                    middle_phases.clone(),
                    EventResult::Propagate,
                ),
            );
            let mut state = InteractionContext::new();
            let outer_id = tree.find_view_by_key("outer").unwrap();

            // Press on the button, inside the leading edge strip.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            assert!(
                tree.pan_interaction.is_some(),
                "the nearer (middle) pan arms"
            );

            // Crossing the threshold offers Begin to the middle, which declines;
            // the same drag then falls through to the outer, which takes it.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(30.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(*middle_begins.borrow(), 1, "middle offered Begin once");
            assert_eq!(
                *outer_begins.borrow(),
                1,
                "outer offered Begin after the middle declined"
            );
            assert_eq!(
                tree.captured_view,
                Some(outer_id),
                "the outer pan owns the sequence"
            );
            assert!(
                !state.is_pressed("btn"),
                "the steal cancels the child press"
            );

            // Updates measure translation from the ORIGINAL press point (x=10),
            // not from where the fall-through happened (x=30).
            tree.handle_pointer_event(
                &mut state,
                pointer_event(60.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(
                outer_phases.borrow().last(),
                Some(&PanPhase::Update {
                    translation_x: 50.0,
                    translation_y: 0.0
                }),
                "the re-armed ancestor measures from the edge press"
            );

            tree.handle_pointer_event(&mut state, pointer_event(80.0, 25.0), PointerEventKind::Up);
            assert_eq!(
                clicks.load(Ordering::SeqCst),
                0,
                "no click after a stolen press"
            );
        }

        #[test]
        fn edge_drag_declined_all_the_way_up_leaves_the_press() {
            let outer_begins = Rc::new(RefCell::new(0));
            let middle_begins = Rc::new(RefCell::new(0));
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = nested_pan_tree(
                leading_pan(),
                counting_handler(outer_begins.clone(), phases.clone(), EventResult::Propagate),
                leading_pan(),
                counting_handler(
                    middle_begins.clone(),
                    phases.clone(),
                    EventResult::Propagate,
                ),
            );
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(40.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(*middle_begins.borrow(), 1);
            assert_eq!(
                *outer_begins.borrow(),
                1,
                "the outer was offered the drag after the middle declined"
            );
            assert!(
                tree.pan_interaction.is_none(),
                "both declined — the pan chain is exhausted"
            );
            assert!(
                state.is_pressed("btn"),
                "the child press survives a fully-declined edge drag"
            );

            tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
            assert_eq!(clicks.load(Ordering::SeqCst), 1, "the click survives");
        }

        #[test]
        fn capture_outranks_an_overlay_that_appears_mid_gesture() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(30.0, 25.0),
                PointerEventKind::Move,
            );
            assert!(
                matches!(phases.borrow().first(), Some(PanPhase::Begin { .. })),
                "the pan owns the sequence"
            );

            // The gesture presented an overlay — a drawer being dragged open —
            // which now covers the finger and blocks the pointer. The frame
            // loop's resolve produces exactly this between two moves.
            let overlay_tree = {
                let root = View::new().style(Style::new().width(280.0).height(300.0));
                let mut t = super::super::ViewTree::new(root).expect("overlay tree");
                t.compute_layout(280.0, 300.0).unwrap();
                t
            };
            tree.set_overlay(OverlayLayer::new("drawer", overlay_tree).blocks_pointer(true));

            tree.handle_pointer_event(
                &mut state,
                pointer_event(60.0, 28.0),
                PointerEventKind::Move,
            );
            assert_eq!(
                phases.borrow().last(),
                Some(&PanPhase::Update {
                    translation_x: 50.0,
                    translation_y: 3.0
                }),
                "an overlay the gesture itself presented must not swallow the drag driving it"
            );
        }

        #[test]
        fn yield_to_the_same_edge_ignores_a_narrower_ancestor_strip() {
            let outer_begins = Rc::new(RefCell::new(0));
            let middle_begins = Rc::new(RefCell::new(0));
            let outer_phases = Rc::new(RefCell::new(Vec::new()));
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, _clicks) = nested_pan_tree(
                // The drawer's strip is the platform default …
                leading_pan().edge_width(20.0),
                counting_handler(
                    outer_begins.clone(),
                    outer_phases.clone(),
                    EventResult::Consume,
                ),
                // … while the screen widened its back-swipe strip, as an app
                // does where the browser owns the outermost pixels.
                leading_pan().edge_width(80.0),
                counting_handler(
                    middle_begins.clone(),
                    phases.clone(),
                    EventResult::Propagate,
                ),
            );
            let mut state = InteractionContext::new();
            let outer_id = tree.find_view_by_key("outer").unwrap();

            // Press in the band between the two widths: inside the wide strip,
            // outside the narrow one.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(50.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(80.0, 25.0),
                PointerEventKind::Move,
            );

            assert_eq!(
                *middle_begins.borrow(),
                1,
                "the wide strip armed and declined"
            );
            assert_eq!(
                *outer_begins.borrow(),
                1,
                "the same edge takes the drag however narrow its own strip — \
                 re-testing width here would strand the press in a dead band"
            );
            assert_eq!(
                tree.captured_view,
                Some(outer_id),
                "the ancestor owns the sequence"
            );
        }

        #[test]
        fn an_edgeless_decline_grants_no_edge_exemption() {
            let outer_begins = Rc::new(RefCell::new(0));
            let middle_begins = Rc::new(RefCell::new(0));
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = nested_pan_tree(
                leading_pan().edge_width(20.0),
                counting_handler(outer_begins.clone(), phases.clone(), EventResult::Consume),
                // Arms anywhere, so it certifies no side when it declines.
                PanGesture::new(PanAxis::Horizontal),
                counting_handler(
                    middle_begins.clone(),
                    phases.clone(),
                    EventResult::Propagate,
                ),
            );
            let mut state = InteractionContext::new();

            // Mid-screen: nowhere near the outer pan's leading strip.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(200.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(240.0, 25.0),
                PointerEventKind::Move,
            );

            assert_eq!(
                *middle_begins.borrow(),
                1,
                "the edgeless pan was offered it"
            );
            assert_eq!(
                *outer_begins.borrow(),
                0,
                "an edge pan still filters a drag that started nowhere near its edge"
            );
            assert!(tree.pan_interaction.is_none());

            tree.handle_pointer_event(&mut state, pointer_event(240.0, 25.0), PointerEventKind::Up);
            assert_eq!(
                clicks.load(Ordering::SeqCst),
                0,
                "press began off the button"
            );
        }

        #[test]
        fn fall_through_re_checks_the_ancestor_edge_filter() {
            let outer_begins = Rc::new(RefCell::new(0));
            let middle_begins = Rc::new(RefCell::new(0));
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = nested_pan_tree(
                // The outer tracks the TRAILING edge, so a leading-edge drag
                // must not fall through to it.
                PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Trailing),
                counting_handler(outer_begins.clone(), phases.clone(), EventResult::Consume),
                leading_pan(),
                counting_handler(
                    middle_begins.clone(),
                    phases.clone(),
                    EventResult::Propagate,
                ),
            );
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(40.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(*middle_begins.borrow(), 1, "the leading pan is offered");
            assert_eq!(
                *outer_begins.borrow(),
                0,
                "the trailing-edge outer never sees a leading-edge drag"
            );
            assert!(
                tree.pan_interaction.is_none(),
                "no ancestor matched the edge"
            );
            assert!(state.is_pressed("btn"), "the press survives");

            tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
            assert_eq!(clicks.load(Ordering::SeqCst), 1, "the click survives");
        }

        #[test]
        fn edge_swipe_steals_from_child_press_and_suppresses_click() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();
            let screen_id = tree.find_view_by_key("screen").unwrap();

            // Press on the button, inside the 20px edge strip.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            assert!(tree.pan_interaction.is_some(), "pan armed on the ancestor");
            assert!(
                state.is_pressed("btn"),
                "child press proceeds while pending"
            );
            assert!(phases.borrow().is_empty(), "no Begin before the threshold");

            // Crossing the threshold fires Begin and steals the sequence.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(30.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(
                phases.borrow().as_slice(),
                &[PanPhase::Begin { x: 10.0, y: 25.0 }]
            );
            assert_eq!(
                tree.captured_view,
                Some(screen_id),
                "capture moves to the pan view"
            );
            assert!(
                !state.is_pressed("btn"),
                "the steal cancels the child press"
            );

            // Subsequent moves update with translation from the press point.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(60.0, 28.0),
                PointerEventKind::Move,
            );
            assert_eq!(
                phases.borrow().last(),
                Some(&PanPhase::Update {
                    translation_x: 50.0,
                    translation_y: 3.0
                })
            );

            // Lift ends the pan; the button never clicks.
            tree.handle_pointer_event(&mut state, pointer_event(80.0, 25.0), PointerEventKind::Up);
            assert!(matches!(
                phases.borrow().last(),
                Some(&PanPhase::End {
                    translation_x: 70.0,
                    ..
                })
            ));
            assert_eq!(tree.captured_view, None, "capture released on End");
            assert!(tree.pan_interaction.is_none());
            assert_eq!(
                clicks.load(Ordering::SeqCst),
                0,
                "no click after a stolen press"
            );
        }

        #[test]
        fn sub_threshold_tap_clicks_normally() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(12.0, 25.0),
                PointerEventKind::Move,
            );
            tree.handle_pointer_event(&mut state, pointer_event(12.0, 25.0), PointerEventKind::Up);

            assert_eq!(clicks.load(Ordering::SeqCst), 1, "a tap stays a tap");
            assert!(phases.borrow().is_empty(), "no phase ever fired");
            assert!(
                tree.pan_interaction.is_none(),
                "pending pan disarmed on lift"
            );
        }

        #[test]
        fn begin_propagate_declines_and_child_keeps_the_sequence() {
            let begins = Rc::new(RefCell::new(0u32));
            let begins_in = begins.clone();
            let (mut tree, clicks) = edge_pan_tree(move |phase| {
                if matches!(phase, PanPhase::Begin { .. }) {
                    *begins_in.borrow_mut() += 1;
                }
                EventResult::Propagate
            });
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(40.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(*begins.borrow(), 1, "Begin offered exactly once");
            assert!(tree.pan_interaction.is_none(), "declined pan disarms");
            assert!(
                state.is_pressed("btn"),
                "child press undisturbed by a declined pan"
            );

            tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
            assert_eq!(clicks.load(Ordering::SeqCst), 1, "the click survives");
        }

        #[test]
        fn press_outside_the_edge_strip_never_arms() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            // Press mid-screen, far from the leading edge.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(200.0, 150.0),
                PointerEventKind::Down,
            );
            assert!(
                tree.pan_interaction.is_none(),
                "edge filter rejects the press"
            );

            tree.handle_pointer_event(
                &mut state,
                pointer_event(260.0, 150.0),
                PointerEventKind::Move,
            );
            assert!(phases.borrow().is_empty());
        }

        #[test]
        fn cross_axis_movement_rejects_the_pan() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            // Mostly-vertical movement past the threshold: a scroll, not a swipe.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(12.0, 45.0),
                PointerEventKind::Move,
            );
            assert!(tree.pan_interaction.is_none(), "cross axis won the race");
            assert!(phases.borrow().is_empty(), "no Begin for a rejected pan");
        }

        #[test]
        fn escape_cancels_an_active_pan() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(40.0, 25.0),
                PointerEventKind::Move,
            );
            assert!(tree.pan_interaction.as_ref().is_some_and(|p| p.is_active()));

            let consumed = tree.handle_key_event(
                &mut state,
                KeyEvent::Down {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
            );
            assert!(consumed, "Escape is consumed by the active pan");
            assert_eq!(phases.borrow().last(), Some(&PanPhase::Cancel));
            assert_eq!(tree.captured_view, None, "the steal's capture releases");
            assert!(tree.pan_interaction.is_none());

            // The lift after a cancelled pan is inert — no click, no End.
            tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
            assert_eq!(clicks.load(Ordering::SeqCst), 0);
            assert_eq!(phases.borrow().last(), Some(&PanPhase::Cancel));
        }

        #[test]
        fn pointer_cancel_aborts_an_active_pan() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(40.0, 25.0),
                PointerEventKind::Move,
            );

            tree.handle_pointer_event(
                &mut state,
                pointer_event(40.0, 25.0),
                PointerEventKind::Cancel,
            );
            assert_eq!(phases.borrow().last(), Some(&PanPhase::Cancel));
            assert_eq!(tree.captured_view, None);
            assert!(tree.pan_interaction.is_none());
        }

        #[test]
        fn edgeless_pan_arms_anywhere() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let handler = recording_handler(phases.clone());
            let root = View::new()
                .key("sheet")
                .style(Style::new().width(400.0).height(300.0))
                .on_pan(PanGesture::new(PanAxis::Vertical), handler);
            let mut tree = super::super::ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 300.0).unwrap();
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(200.0, 150.0),
                PointerEventKind::Down,
            );
            assert!(
                tree.pan_interaction.is_some(),
                "no edge filter — arms anywhere"
            );

            tree.handle_pointer_event(
                &mut state,
                pointer_event(200.0, 180.0),
                PointerEventKind::Move,
            );
            assert_eq!(
                phases.borrow().first(),
                Some(&PanPhase::Begin { x: 200.0, y: 150.0 })
            );
        }

        #[test]
        fn pan_survives_a_keyed_rebuild() {
            let phases = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
            let mut state = InteractionContext::new();

            tree.handle_pointer_event(
                &mut state,
                pointer_event(10.0, 25.0),
                PointerEventKind::Down,
            );
            tree.handle_pointer_event(
                &mut state,
                pointer_event(30.0, 25.0),
                PointerEventKind::Move,
            );
            assert!(tree.pan_interaction.as_ref().is_some_and(|p| p.is_active()));

            // Per-frame rebuild with the same keys, as a live app does.
            let phases_in = phases.clone();
            let root = View::new()
                .key("screen")
                .style(Style::new().width(400.0).height(300.0))
                .on_pan(
                    PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading),
                    recording_handler(phases_in),
                )
                .child(
                    View::new()
                        .key("btn")
                        .style(Style::new().width(100.0).height(50.0))
                        .on_click(|| {}),
                );
            tree.set_root(root).unwrap();
            tree.compute_layout(400.0, 300.0).unwrap();

            assert!(
                tree.pan_interaction.as_ref().is_some_and(|p| p.is_active()),
                "the pan interaction survives the rebuild by key"
            );

            // And keeps delivering updates against the rebuilt view.
            tree.handle_pointer_event(
                &mut state,
                pointer_event(60.0, 25.0),
                PointerEventKind::Move,
            );
            assert_eq!(
                phases.borrow().last(),
                Some(&PanPhase::Update {
                    translation_x: 50.0,
                    translation_y: 0.0
                })
            );
        }
    }
}
