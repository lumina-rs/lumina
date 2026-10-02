//! Focus state management for UI elements.
//!
//! This module provides standalone focus tracking for scenarios where you need
//! focus management separate from the full ViewTree event handling system.

use crate::api::ViewId;

/// Focus state for overlay UI.
///
/// Tracks which element has keyboard focus. This is a standalone struct
/// designed for game engine integration scenarios where you need focus
/// tracking separate from the full ViewTree event handling system.
///
/// For most applications, focus lives in the
/// [`InteractionContext`](super::InteractionContext), keyed by stable view key:
/// use [`set_focused`](super::InteractionContext::set_focused) and
/// [`focused`](super::InteractionContext::focused), with Tab order from
/// [`ViewTree::focus_next`](super::ViewTree::focus_next). This struct is provided for
/// cases where you're managing input routing yourself (e.g., in a game engine integration).
///
/// # Example
///
/// ```rust
/// use lumina::layout::FocusState;
/// use lumina::View;
///
/// let mut focus = FocusState::new();
///
/// // No element focused initially
/// assert!(focus.focused().is_none());
///
/// // Focus an element (ViewId comes from a View)
/// let button = View::new();
/// let button_id = button.id();
/// focus.set_focus(Some(button_id));
/// assert!(focus.has_focus(button_id));
/// ```
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FocusState {
    focused: Option<ViewId>,
}

impl FocusState {
    /// Creates a new focus state with no element focused.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the focused element.
    ///
    /// Pass `None` to clear focus.
    pub fn set_focus(&mut self, node: Option<ViewId>) {
        self.focused = node;
    }

    /// Returns the currently focused element, if any.
    pub fn focused(&self) -> Option<ViewId> {
        self.focused
    }

    /// Returns `true` if the specified node has focus.
    pub fn has_focus(&self, node: ViewId) -> bool {
        self.focused == Some(node)
    }

    /// Clears focus (sets focused element to `None`).
    pub fn clear(&mut self) {
        self.focused = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_state_default_is_none() {
        let focus = FocusState::default();
        assert!(focus.focused().is_none());
    }

    #[test]
    fn focus_state_new_is_none() {
        let focus = FocusState::new();
        assert!(focus.focused().is_none());
    }

    #[test]
    fn focus_state_set_and_get() {
        let mut focus = FocusState::new();
        let view_id = ViewId(1);

        focus.set_focus(Some(view_id));
        assert_eq!(focus.focused(), Some(view_id));

        focus.set_focus(None);
        assert!(focus.focused().is_none());
    }

    #[test]
    fn focus_state_has_focus() {
        let mut focus = FocusState::new();
        let view_id = ViewId(1);
        let other_id = ViewId(2);

        assert!(!focus.has_focus(view_id));

        focus.set_focus(Some(view_id));
        assert!(focus.has_focus(view_id));
        assert!(!focus.has_focus(other_id));
    }

    #[test]
    fn focus_state_clear() {
        let mut focus = FocusState::new();
        let view_id = ViewId(1);

        focus.set_focus(Some(view_id));
        assert!(focus.focused().is_some());

        focus.clear();
        assert!(focus.focused().is_none());
    }
}
