//! Winit integration for Lumina.
//!
//! This module provides helpers for integrating Lumina with winit-based applications.
//! It applies platform-specific side effects (cursor changes, etc.) from [`PlatformOutput`].
//!
//! # Example
//!
//! ```ignore
//! use lumina::platform::winit as lumina_winit;
//!
//! // In your render loop:
//! let output = renderer.frame(clear, time)?
//!     .animated_view_tree(&tree)
//!     .present()?;
//!
//! // Apply platform effects (cursor)
//! lumina_winit::apply_cursor(&window, output.cursor);
//! ```
//!
//! # Cursor Handling
//!
//! When using a ViewTree with interactive elements (buttons, text inputs, etc.),
//! the cursor should change based on what's being hovered. This module handles
//! that automatically:
//!
//! ```ignore
//! // Views with cursor styles
//! View::new()
//!     .style(Style::new().cursor(CursorStyle::Pointer))  // Hand cursor
//!     .on_click(|| { /* ... */ });
//!
//! // After rendering, apply cursor
//! let output = frame.present()?;
//! lumina_winit::apply_cursor(&window, output.cursor);
//! ```

use winit::window::{CursorIcon, Window};

use crate::api::CursorStyle;

/// Applies the cursor from platform output to a winit window.
///
/// This should be called after each frame to update the window cursor based on
/// what the user is hovering. If `cursor` is `None`, the default cursor is used.
///
/// # Example
///
/// ```ignore
/// let output = renderer.frame(clear, time)?
///     .animated_view_tree(&tree)
///     .present()?;
///
/// lumina::platform::winit::apply_cursor(&window, output.cursor);
/// ```
#[inline]
pub fn apply_cursor(window: &Window, cursor: Option<CursorStyle>) {
    let icon = cursor.map(|c| c.to_winit()).unwrap_or(CursorIcon::Default);
    window.set_cursor(icon);
}

/// Applies all platform output effects to a winit window.
///
/// This applies cursor changes and IME (Input Method Editor) state:
/// IME is enabled when the focused view has an IME handler, and the IME
/// candidate window is anchored at the focused text's caret rectangle.
///
/// # Example
///
/// ```ignore
/// let output = renderer.frame(clear, time)?
///     .animated_view_tree(&tree)
///     .present()?;
///
/// lumina::platform::winit::apply(&window, &output);
/// ```
#[inline]
pub fn apply(window: &Window, output: &crate::api::PlatformOutput) {
    apply_cursor(window, output.cursor);
    window.set_ime_allowed(output.ime_allowed);
    if let Some(rect) = output.ime_cursor_rect {
        apply_ime_cursor_rect(window, &rect);
    }
}

/// Anchors the IME candidate window at the given caret rectangle.
///
/// The rect is logical; winit converts to physical at the platform boundary.
#[inline]
fn apply_ime_cursor_rect(window: &Window, rect: &crate::layout::Rect) {
    window.set_ime_cursor_area(
        winit::dpi::LogicalPosition::new(rect.x, rect.y),
        winit::dpi::LogicalSize::new(rect.width, rect.height),
    );
}

/// Integration helper that tracks cursor state to avoid redundant window updates.
///
/// For most applications, calling [`apply_cursor`] every frame is fine. This helper
/// is provided for applications that want to minimize window system calls.
///
/// # Example
///
/// ```ignore
/// let mut winit_state = lumina::platform::winit::WinitState::new();
///
/// // In render loop:
/// let output = frame.present()?;
/// winit_state.apply(&window, &output);  // Only updates if cursor changed
/// ```
#[derive(Debug, Clone, Default)]
pub struct WinitState {
    last_cursor: Option<CursorStyle>,
    last_ime_allowed: bool,
    last_ime_cursor_rect: Option<crate::layout::Rect>,
}

impl WinitState {
    /// Creates a new winit integration state.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies platform output, only updating the window if something changed.
    pub fn apply(&mut self, window: &Window, output: &crate::api::PlatformOutput) {
        if output.cursor != self.last_cursor {
            apply_cursor(window, output.cursor);
            self.last_cursor = output.cursor;
        }
        if output.ime_allowed != self.last_ime_allowed {
            window.set_ime_allowed(output.ime_allowed);
            self.last_ime_allowed = output.ime_allowed;
        }
        if output.ime_cursor_rect != self.last_ime_cursor_rect {
            if let Some(rect) = output.ime_cursor_rect {
                apply_ime_cursor_rect(window, &rect);
            }
            // A caret that disappeared needs no window call: the candidate
            // window only shows while IME is allowed, which the edge above
            // already retracts.
            self.last_ime_cursor_rect = output.ime_cursor_rect;
        }
    }

    /// Applies cursor if it changed from the last applied value.
    pub fn apply_cursor(&mut self, window: &Window, cursor: Option<CursorStyle>) {
        if cursor != self.last_cursor {
            apply_cursor(window, cursor);
            self.last_cursor = cursor;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winit_state_default() {
        let state = WinitState::new();
        assert_eq!(state.last_cursor, None);
    }
}
