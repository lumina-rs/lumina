//! What assistive technology asks a view to do.

use crate::api::ViewId;

/// Action requested by assistive technology, resolved to a view in the
/// current tree or one of its overlay layers. Performed by
/// [`ViewTree::perform_accessibility_action`](crate::layout::ViewTree::perform_accessibility_action).
///
/// The desktop bridge resolves AccessKit's requests to these; the web bridge
/// resolves DOM events on its shadow elements to the same ones, so the frame
/// loop performs both through one path.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AccessibilityAction {
    /// Focus the specified view
    Focus(ViewId),
    /// Click/activate the specified view
    Click(ViewId),
    /// Replace the text of the specified editable view
    SetValue {
        /// Target view
        view: ViewId,
        /// New value
        value: String,
    },
    /// Move the caret or selection of the specified editable view (byte offsets
    /// into its text: `anchor` where the selection starts, `focus` where the
    /// caret stands).
    SetTextSelection {
        /// Target view
        view: ViewId,
        /// Selection start (anchor) byte offset
        anchor: usize,
        /// Caret (focus) byte offset
        focus: usize,
    },
    /// Step the specified numeric control up by one of its own steps
    Increment(ViewId),
    /// Step the specified numeric control down by one of its own steps
    Decrement(ViewId),
    /// Bring the specified view into the visible region of whatever scrolls
    /// around it
    Reveal(ViewId),
    /// Scroll the specified scroll container by a logical-pixel delta.
    ///
    /// Uses [`ScrollEvent`](crate::api::ScrollEvent) sign conventions: positive
    /// `delta_y` moves content down toward the top (revealing earlier items),
    /// negative `delta_y` moves content up toward the bottom (revealing later
    /// items); positive `delta_x` moves content right, negative moves content
    /// left.
    Scroll {
        /// Target scroll container view
        view: ViewId,
        /// Horizontal scroll delta in logical pixels
        delta_x: f32,
        /// Vertical scroll delta in logical pixels
        delta_y: f32,
    },
}

impl AccessibilityAction {
    /// The view the action is for.
    pub fn target(&self) -> ViewId {
        match self {
            Self::Focus(view)
            | Self::Click(view)
            | Self::SetValue { view, .. }
            | Self::SetTextSelection { view, .. }
            | Self::Increment(view)
            | Self::Decrement(view)
            | Self::Reveal(view)
            | Self::Scroll { view, .. } => *view,
        }
    }
}
