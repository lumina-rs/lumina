//! Internal drag-and-drop state machine.
//!
//! This module contains [`DragInteraction`], the state machine that manages
//! the lifecycle of a drag operation within a [`ViewTree`](super::ViewTree).
//! Framework authors never interact with this directly — it is driven by
//! the ViewTree event dispatch in response to pointer events on views
//! marked with [`View::draggable()`](crate::api::View::draggable).

use crate::api::ViewId;
use crate::api::drag::{DragData, DragState};

// ==========================================================================
// DragInteraction — the state machine
// ==========================================================================

/// Internal state machine for an active drag operation.
///
/// Created when a pointer-down lands on a draggable view. Transitions through:
///
/// ```text
/// Pending ──(move past threshold)──> Active ──(pointer up on target)──> [dropped]
///                                          └──(escape / up off target)──> [cancelled]
/// ```
///
/// The state machine does not call ViewTree methods. Instead, its methods
/// return [`DragAction`] values that the ViewTree event dispatch loop
/// executes. This avoids circular borrows and keeps the logic testable.
pub(crate) struct DragInteraction {
    /// The view that initiated the drag.
    source_id: ViewId,
    /// The drag payload (cloned from the DragSource on the view).
    data: DragData,
    /// Pointer position at the initial press (window coordinates).
    start_x: f32,
    start_y: f32,
    /// Current pointer position (window coordinates), updated on every move.
    current_x: f32,
    current_y: f32,
    /// Distance the pointer must travel before the drag activates.
    threshold: f32,
    /// Current phase: Pending (waiting for threshold) or Active (dragging).
    phase: Phase,
    /// The drop target currently under the cursor (if any, and if it accepts the payload).
    current_target: Option<ViewId>,
    /// Whether arming the drag is what captured the pointer. A source that
    /// captured on its own press keeps that capture if the drag is declined.
    took_capture: bool,
}

/// Internal phase — not exposed publicly. [`DragState`] is the public enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Pointer is down but hasn't moved past the threshold yet.
    Pending,
    /// Drag is active — pointer has moved past the threshold.
    Active,
}

/// An action the ViewTree should perform in response to a state machine transition.
///
/// Returned by [`DragInteraction::handle_move`], [`handle_up`], and [`handle_escape`].
/// The ViewTree is responsible for executing these — the state machine itself
/// has no side effects beyond updating its own fields.
#[derive(Debug)]
pub(crate) enum DragAction {
    /// Drag just activated (threshold exceeded). ViewTree should:
    /// - Ask the source's `on_drag_start` (if any) whether the drag may start,
    ///   before executing the rest of the batch, and drop the drag if not
    /// - Set the cursor to `Grabbing`
    Activated,
    /// Cursor moved during an active drag. ViewTree should update cursor.
    Moved {
        /// Current drop target (None if not over a valid target).
        over_target: Option<ViewId>,
    },
    /// Cursor entered a new valid drop target. ViewTree should:
    /// - Fire the target's `on_drag_enter` callback
    /// - Set `drag_over` in InteractionContext
    /// - Update cursor to `Grabbing` or `Copy`
    EnteredTarget { target_id: ViewId },
    /// Cursor left a drop target. ViewTree should:
    /// - Fire the old target's `on_drag_leave` callback
    /// - Clear `drag_over` in InteractionContext
    /// - Set cursor to `NoDrop` (if not over another valid target)
    LeftTarget { target_id: ViewId },
    /// Drag successfully dropped on a valid target. ViewTree should:
    /// - Fire the target's `on_drop` callback with the DragData
    /// - Release pointer capture
    /// - Clean up drag state
    Dropped {
        target_id: ViewId,
        data: DragData,
        x: f32,
        y: f32,
    },
    /// Drag was cancelled. ViewTree should:
    /// - Release pointer capture
    /// - Clean up drag state
    /// - Restore cursor
    Cancelled,
}

impl DragInteraction {
    /// Creates a new drag interaction in the Pending phase.
    /// Records that arming this drag captured the pointer.
    pub(crate) fn taking_capture(mut self, took: bool) -> Self {
        self.took_capture = took;
        self
    }

    /// Whether arming this drag captured the pointer (see
    /// [`taking_capture`](Self::taking_capture)).
    pub(crate) fn took_capture(&self) -> bool {
        self.took_capture
    }

    pub(crate) fn new(
        source_id: ViewId,
        data: DragData,
        start_x: f32,
        start_y: f32,
        threshold: f32,
    ) -> Self {
        tracing::trace!(
            source_id = ?source_id,
            type_name = data.type_name(),
            threshold,
            "DragInteraction::new — pending"
        );
        Self {
            source_id,
            data,
            start_x,
            start_y,
            current_x: start_x,
            current_y: start_y,
            threshold,
            phase: Phase::Pending,
            current_target: None,
            took_capture: false,
        }
    }

    /// Returns the current phase as a public [`DragState`].
    pub(crate) fn phase(&self) -> DragState {
        match self.phase {
            Phase::Pending => DragState::Pending,
            Phase::Active => DragState::Active,
        }
    }

    /// Returns the source view ID.
    pub(crate) fn source_id(&self) -> ViewId {
        self.source_id
    }

    /// Returns a reference to the drag payload.
    pub(crate) fn data(&self) -> &DragData {
        &self.data
    }

    /// Returns the current drop target, if any.
    #[cfg(test)]
    fn current_target(&self) -> Option<ViewId> {
        self.current_target
    }

    /// Returns the current pointer position in window coordinates.
    pub(crate) fn position(&self) -> [f32; 2] {
        [self.current_x, self.current_y]
    }

    /// Remaps ViewIds after a tree rebuild.
    ///
    /// Called by `ViewTree::set_root()` to keep the drag interaction valid
    /// when the view tree is rebuilt. `remap` returns the new ViewId for a
    /// given old ViewId, or `None` if the view no longer exists.
    pub(crate) fn remap_view_ids(&mut self, mut remap: impl FnMut(ViewId) -> Option<ViewId>) {
        if let Some(new_id) = remap(self.source_id) {
            self.source_id = new_id;
        }
        // If source disappeared, the drag is orphaned but still functional
        // (it holds its own DragData clone). We keep it alive.

        if let Some(target_id) = self.current_target {
            self.current_target = remap(target_id);
            // If target disappeared mid-hover, clear it — the next pointer
            // move will re-discover targets via hit testing.
        }
    }

    /// Handle a pointer move event.
    ///
    /// `target_under_cursor` is the result of calling `interactive_view_at(x, y)`
    /// on the ViewTree, filtered to only views with a `DropTarget` that accepts
    /// the current payload. Pass `None` if no valid target is under the cursor.
    ///
    /// Returns one or more [`DragAction`]s. The first may be `Activated` (if the
    /// threshold was just crossed) or `Moved`. Additionally, `EnteredTarget` or
    /// `LeftTarget` may be returned if the target changed.
    pub(crate) fn handle_move(
        &mut self,
        x: f32,
        y: f32,
        target_under_cursor: Option<ViewId>,
    ) -> Vec<DragAction> {
        self.current_x = x;
        self.current_y = y;
        let mut actions = Vec::new();

        match self.phase {
            Phase::Pending => {
                let dx = x - self.start_x;
                let dy = y - self.start_y;
                let distance = (dx * dx + dy * dy).sqrt();

                if distance >= self.threshold {
                    tracing::trace!(
                        distance,
                        threshold = self.threshold,
                        "DragInteraction — threshold exceeded, activating"
                    );
                    self.phase = Phase::Active;
                    actions.push(DragAction::Activated);
                    // Fall through to target tracking below
                } else {
                    return actions;
                }
            }
            Phase::Active => {}
        }

        // Target tracking (only when active)
        let old_target = self.current_target;
        let new_target = target_under_cursor;

        if old_target != new_target {
            // Left old target
            if let Some(old_id) = old_target {
                tracing::trace!(target_id = ?old_id, "DragInteraction — left target");
                actions.push(DragAction::LeftTarget { target_id: old_id });
            }
            // Entered new target
            if let Some(new_id) = new_target {
                tracing::trace!(target_id = ?new_id, "DragInteraction — entered target");
                actions.push(DragAction::EnteredTarget { target_id: new_id });
            }
            self.current_target = new_target;
        }

        actions.push(DragAction::Moved {
            over_target: self.current_target,
        });

        actions
    }

    /// Handle a pointer up event.
    ///
    /// If the drag is active and over a valid target, returns `Dropped`.
    /// Otherwise returns `Cancelled`. If the drag was still `Pending`
    /// (threshold never exceeded), returns `Cancelled` as well.
    pub(crate) fn handle_up(self, x: f32, y: f32) -> Vec<DragAction> {
        let mut actions = Vec::new();

        match self.phase {
            Phase::Pending => {
                tracing::trace!("DragInteraction — up during pending, cancelling");
                actions.push(DragAction::Cancelled);
            }
            Phase::Active => {
                if let Some(target_id) = self.current_target {
                    tracing::trace!(
                        target_id = ?target_id,
                        "DragInteraction — dropped on target"
                    );
                    actions.push(DragAction::Dropped {
                        target_id,
                        data: self.data,
                        x,
                        y,
                    });
                } else {
                    tracing::trace!("DragInteraction — dropped on empty area, cancelling");
                    // Leave old target if there was one
                    if let Some(old_id) = self.current_target {
                        actions.push(DragAction::LeftTarget { target_id: old_id });
                    }
                    actions.push(DragAction::Cancelled);
                }
            }
        }

        actions
    }

    /// Handle an Escape key press — always cancels the drag.
    pub(crate) fn handle_escape(self) -> Vec<DragAction> {
        let mut actions = Vec::new();

        tracing::trace!("DragInteraction — escape pressed, cancelling");

        if let Some(old_id) = self.current_target {
            actions.push(DragAction::LeftTarget { target_id: old_id });
        }
        actions.push(DragAction::Cancelled);

        actions
    }
}

// ==========================================================================
// Tests
// ==========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::drag::DragData;

    fn make_interaction() -> DragInteraction {
        DragInteraction::new(ViewId(1), DragData::new(42u32), 100.0, 100.0, 5.0)
    }

    #[test]
    fn new_starts_pending() {
        let di = make_interaction();
        assert_eq!(di.phase(), DragState::Pending);
        assert_eq!(di.source_id(), ViewId(1));
        assert!(di.current_target().is_none());
    }

    #[test]
    fn move_below_threshold_stays_pending() {
        let mut di = make_interaction();
        let actions = di.handle_move(102.0, 102.0, None);
        assert!(actions.is_empty());
        assert_eq!(di.phase(), DragState::Pending);
    }

    #[test]
    fn move_past_threshold_activates() {
        let mut di = make_interaction();
        // Move 6px diagonally (> 5px threshold)
        let actions = di.handle_move(104.25, 104.25, None);
        assert_eq!(di.phase(), DragState::Active);

        // Should have Activated + Moved
        assert!(actions.len() >= 2);
        assert!(matches!(actions[0], DragAction::Activated));
        assert!(matches!(actions.last().unwrap(), DragAction::Moved { .. }));
    }

    #[test]
    fn move_exactly_at_threshold() {
        let mut di = make_interaction();
        // Move exactly 5px right
        let actions = di.handle_move(105.0, 100.0, None);
        assert_eq!(di.phase(), DragState::Active);
        assert!(!actions.is_empty());
    }

    #[test]
    fn move_over_target_enters() {
        let mut di = make_interaction();
        // Activate
        di.handle_move(106.0, 100.0, None);
        assert_eq!(di.phase(), DragState::Active);

        // Move over a target
        let actions = di.handle_move(110.0, 100.0, Some(ViewId(2)));

        let has_entered = actions.iter().any(
            |a| matches!(a, DragAction::EnteredTarget { target_id } if *target_id == ViewId(2)),
        );
        assert!(has_entered);
        assert_eq!(di.current_target(), Some(ViewId(2)));
    }

    #[test]
    fn move_off_target_leaves() {
        let mut di = make_interaction();
        // Activate and enter target
        di.handle_move(106.0, 100.0, None);
        di.handle_move(110.0, 100.0, Some(ViewId(2)));
        assert_eq!(di.current_target(), Some(ViewId(2)));

        // Move off target
        let actions = di.handle_move(120.0, 100.0, None);
        let has_left = actions
            .iter()
            .any(|a| matches!(a, DragAction::LeftTarget { target_id } if *target_id == ViewId(2)));
        assert!(has_left);
        assert_eq!(di.current_target(), None);
    }

    #[test]
    fn move_between_targets() {
        let mut di = make_interaction();
        // Activate
        di.handle_move(106.0, 100.0, None);

        // Enter target A
        di.handle_move(110.0, 100.0, Some(ViewId(2)));
        assert_eq!(di.current_target(), Some(ViewId(2)));

        // Switch to target B
        let actions = di.handle_move(120.0, 100.0, Some(ViewId(3)));

        let has_left_a = actions
            .iter()
            .any(|a| matches!(a, DragAction::LeftTarget { target_id } if *target_id == ViewId(2)));
        let has_entered_b = actions.iter().any(
            |a| matches!(a, DragAction::EnteredTarget { target_id } if *target_id == ViewId(3)),
        );
        assert!(has_left_a);
        assert!(has_entered_b);
        assert_eq!(di.current_target(), Some(ViewId(3)));
    }

    #[test]
    fn move_same_target_no_enter_leave() {
        let mut di = make_interaction();
        // Activate and enter target
        di.handle_move(106.0, 100.0, None);
        di.handle_move(110.0, 100.0, Some(ViewId(2)));

        // Move within same target
        let actions = di.handle_move(112.0, 100.0, Some(ViewId(2)));
        let has_enter_or_leave = actions.iter().any(|a| {
            matches!(
                a,
                DragAction::EnteredTarget { .. } | DragAction::LeftTarget { .. }
            )
        });
        assert!(!has_enter_or_leave);
        assert_eq!(di.current_target(), Some(ViewId(2)));
    }

    #[test]
    fn up_during_pending_cancels() {
        let di = make_interaction();
        let actions = di.handle_up(102.0, 102.0);
        assert!(actions.iter().any(|a| matches!(a, DragAction::Cancelled)));
    }

    #[test]
    fn up_on_target_drops() {
        let mut di = make_interaction();
        // Activate and enter target
        di.handle_move(106.0, 100.0, None);
        di.handle_move(110.0, 100.0, Some(ViewId(2)));

        let actions = di.handle_up(110.0, 100.0);
        let dropped = actions
            .iter()
            .find(|a| matches!(a, DragAction::Dropped { .. }));
        assert!(dropped.is_some());
        if let Some(DragAction::Dropped {
            target_id, x, y, ..
        }) = dropped
        {
            assert_eq!(*target_id, ViewId(2));
            assert_eq!(*x, 110.0);
            assert_eq!(*y, 100.0);
        }
    }

    #[test]
    fn up_off_target_cancels() {
        let mut di = make_interaction();
        // Activate without entering a target
        di.handle_move(106.0, 100.0, None);
        assert_eq!(di.phase(), DragState::Active);
        assert!(di.current_target().is_none());

        let actions = di.handle_up(110.0, 100.0);
        assert!(actions.iter().any(|a| matches!(a, DragAction::Cancelled)));
    }

    #[test]
    fn escape_cancels() {
        let mut di = make_interaction();
        // Activate
        di.handle_move(106.0, 100.0, None);
        assert_eq!(di.phase(), DragState::Active);

        let actions = di.handle_escape();
        assert!(actions.iter().any(|a| matches!(a, DragAction::Cancelled)));
    }

    #[test]
    fn escape_leaves_target_first() {
        let mut di = make_interaction();
        // Activate and enter target
        di.handle_move(106.0, 100.0, None);
        di.handle_move(110.0, 100.0, Some(ViewId(2)));

        let actions = di.handle_escape();
        let has_left = actions
            .iter()
            .any(|a| matches!(a, DragAction::LeftTarget { target_id } if *target_id == ViewId(2)));
        assert!(has_left);
        assert!(actions.iter().any(|a| matches!(a, DragAction::Cancelled)));
    }

    #[test]
    fn data_accessible() {
        let di = make_interaction();
        assert_eq!(di.data().get::<u32>(), Some(&42));
        assert_eq!(di.data().type_name(), "u32");
    }

    #[test]
    fn custom_threshold() {
        let mut di = DragInteraction::new(
            ViewId(1),
            DragData::new("hello"),
            50.0,
            50.0,
            20.0, // 20px threshold
        );

        // Move 15px — below threshold
        let actions = di.handle_move(65.0, 50.0, None);
        assert!(actions.is_empty());
        assert_eq!(di.phase(), DragState::Pending);

        // Move 21px — above threshold
        let actions = di.handle_move(71.0, 50.0, None);
        assert_eq!(di.phase(), DragState::Active);
        assert!(!actions.is_empty());
    }

    #[test]
    fn threshold_uses_euclidean_distance() {
        let mut di = make_interaction();
        // Move 3px right and 4px down = 5px euclidean = threshold
        let actions = di.handle_move(103.0, 104.0, None);
        assert_eq!(di.phase(), DragState::Active);
        assert!(!actions.is_empty());
    }

    #[test]
    fn activation_on_threshold_fires_entered_if_over_target() {
        let mut di = make_interaction();
        // Move past threshold while already over a target
        let actions = di.handle_move(106.0, 100.0, Some(ViewId(5)));
        assert_eq!(di.phase(), DragState::Active);

        let has_activated = actions.iter().any(|a| matches!(a, DragAction::Activated));
        let has_entered = actions.iter().any(
            |a| matches!(a, DragAction::EnteredTarget { target_id } if *target_id == ViewId(5)),
        );
        assert!(has_activated);
        assert!(has_entered);
    }

    #[test]
    fn dropped_data_carries_payload() {
        let mut di = DragInteraction::new(
            ViewId(1),
            DragData::new(String::from("payload")),
            0.0,
            0.0,
            5.0,
        );
        di.handle_move(10.0, 0.0, None);
        di.handle_move(10.0, 0.0, Some(ViewId(2)));

        let actions = di.handle_up(10.0, 0.0);
        if let Some(DragAction::Dropped { data, .. }) = actions
            .into_iter()
            .find(|a| matches!(a, DragAction::Dropped { .. }))
        {
            assert_eq!(data.get::<String>(), Some(&String::from("payload")));
        } else {
            panic!("Expected Dropped action");
        }
    }
}
