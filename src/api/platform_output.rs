//! Platform output for cross-platform cursor and system integration.
//!
//! After rendering a frame, applications need to apply platform-specific side effects
//! like cursor changes. `PlatformOutput` captures these effects in a platform-agnostic
//! way, and platform-specific modules apply them.
//!
//! # Pattern
//!
//! ```ignore
//! // Render frame and get platform output
//! let output = renderer.frame(clear, time)?
//!     .view_tree(&tree)
//!     .present()?;
//!
//! // Apply platform-specific effects (one line)
//! lumina::platform::winit::apply_cursor(&window, output.cursor);
//! // Or on web:
//! // lumina::web::apply_cursor(output.cursor);
//! ```
//!
//! This pattern keeps Lumina's core platform-agnostic while providing convenient
//! integrations for common platforms.

use super::CursorStyle;

/// Platform output from a rendered frame.
///
/// Contains platform-specific side effects that should be applied after rendering.
/// This struct is returned by [`Frame::present()`](crate::backend::Frame::present)
/// and should be passed to the appropriate platform integration.
///
/// # Example
///
/// ```ignore
/// let output = frame.present()?;
///
/// // Desktop (winit)
/// if let Some(cursor) = output.cursor {
///     window.set_cursor(cursor.to_winit());
/// }
///
/// // Or use the integration helper:
/// lumina::platform::winit::apply_cursor(&window, output.cursor);
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PlatformOutput {
    /// Cursor to display, if changed from the current frame's hover state.
    ///
    /// `None` means no view is hovered (use default cursor).
    /// `Some(CursorStyle::Default)` means a view is hovered but wants the default cursor.
    ///
    /// Applications should apply this cursor to their window after each frame
    /// where `cursor` differs from the previous frame.
    pub cursor: Option<CursorStyle>,

    /// Whether IME (Input Method Editor) should be enabled for the window.
    ///
    /// This is `true` when the focused view has an IME handler, enabling
    /// international text input. When `false`, the OS IME is disabled.
    ///
    /// Applications should call `window.set_ime_allowed(output.ime_allowed)`
    /// after each event, or use [`platform::winit::apply()`](crate::platform::winit::apply).
    pub ime_allowed: bool,

    /// Caret rectangle of the focused editable text, in logical coordinates.
    ///
    /// This anchors the IME candidate window at the text caret — desktop via
    /// `Window::set_ime_cursor_area`, web via the hidden-input driver. Scale
    /// is applied once at the platform boundary; everything here is logical.
    ///
    /// [`ViewTree::platform_output`](crate::layout::ViewTree::platform_output)
    /// leaves this `None` (the tree doesn't shape text); the
    /// [`Renderer`](crate::backend::Renderer) fills it from the compositor's
    /// rendered caret ([`Compositor::ime_caret_rect`](crate::compositor::Compositor::ime_caret_rect)).
    /// Embedders composing these layers manually do the same join.
    pub ime_cursor_rect: Option<crate::layout::Rect>,

    /// Start and end edge rectangles of the active text selection, in logical
    /// window coordinates (`(start_rect, end_rect)` in logical text order).
    ///
    /// Anchors touch selection handles and floating edit menus beside the
    /// rendered selection; `None` when the focused field has no non-empty
    /// selection. Populated by [`Renderer`](crate::backend::Renderer) from
    /// [`Compositor::ime_selection_rects`](crate::compositor::Compositor::ime_selection_rects).
    pub ime_selection_rects: Option<(crate::layout::Rect, crate::layout::Rect)>,

    /// Content type declared by the focused editable view
    /// ([`View::ime_content`](crate::api::View::ime_content)).
    ///
    /// Platform drivers map this to keyboard layout, assistive-typing
    /// attributes, the enter key's label, and password isolation. `None`
    /// when the focused view declares nothing (drivers treat it as
    /// free-form text).
    pub ime_content_type: Option<super::ime::ImeContentType>,

    /// Window of the focused field's text around the caret, for platform
    /// text services (autocorrect context, surrounding-text queries).
    ///
    /// `None` when no editable view is focused, while the field declares
    /// itself a password (its text never leaves the widget), or when the
    /// field renders no caret/selection to anchor the window.
    pub ime_surrounding_text: Option<super::ime::ImeSurroundingText>,

    /// The focused editable view was pressed again, so a soft keyboard that
    /// was dismissed without the field losing focus is to be shown again.
    /// Meaningful only with `ime_allowed`; a platform whose keyboard cannot
    /// be dismissed independently of focus ignores it.
    pub ime_summon: bool,

    /// Accessibility identity (name, placeholder, description, role, states)
    /// of the focused editable view, for platform text-input controls that
    /// hold DOM focus during editing.
    ///
    /// `None` when no editable view with an IME handler is focused.
    pub ime_field_identity: Option<super::ime::ImeFieldIdentity>,
}

impl PlatformOutput {
    /// Creates a new empty platform output.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates platform output with the specified cursor.
    #[inline]
    pub fn with_cursor(cursor: Option<CursorStyle>) -> Self {
        Self {
            cursor,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_empty() {
        let output = PlatformOutput::default();
        assert_eq!(output.cursor, None);
        assert!(!output.ime_allowed);
        assert_eq!(output.ime_cursor_rect, None);
    }

    #[test]
    fn with_cursor_sets_cursor() {
        let output = PlatformOutput::with_cursor(Some(CursorStyle::Pointer));
        assert_eq!(output.cursor, Some(CursorStyle::Pointer));
        assert!(!output.ime_allowed);
    }
}
