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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
    }

    #[test]
    fn with_cursor_sets_cursor() {
        let output = PlatformOutput::with_cursor(Some(CursorStyle::Pointer));
        assert_eq!(output.cursor, Some(CursorStyle::Pointer));
        assert!(!output.ime_allowed);
    }
}
