//! Winit integration for Lumina.
//!
//! This module provides helpers for integrating Lumina with winit-based applications.
//! It applies platform-specific side effects (cursor changes, etc.) from [`PlatformOutput`](crate::api::PlatformOutput).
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
//!
//! # Window Identity
//!
//! On X11 and Wayland a window has to declare who it is *before* it is
//! mapped, or the desktop cannot focus it or match it to a `.desktop` entry.
//! [`apply_desktop_identity`] attaches both hints to the attributes:
//!
//! ```ignore
//! let attrs = WindowAttributes::default().with_title("Demo");
//! let attrs = lumina_winit::apply_desktop_identity(attrs, event_loop, Some("demo"));
//! let window = event_loop.create_window(attrs)?;
//! ```

use winit::event_loop::ActiveEventLoop;
use winit::window::{CursorIcon, Window, WindowAttributes};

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
    // On Android and iOS, Lumina's dedicated soft-keyboard drivers
    // (`AndroidIme` / `IosIme`) own the hidden input view and OS IME lifecycle;
    // calling winit's `set_ime_allowed` would fight them.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        window.set_ime_allowed(output.ime_allowed);
        if let Some(rect) = output.ime_cursor_rect {
            apply_ime_cursor_rect(window, &rect);
        }
    }
}

/// Anchors the IME candidate window at the given caret rectangle.
///
/// The rect is logical; winit converts to physical at the platform boundary.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[inline]
fn apply_ime_cursor_rect(window: &Window, rect: &crate::layout::Rect) {
    window.set_ime_cursor_area(
        winit::dpi::LogicalPosition::new(rect.x, rect.y),
        winit::dpi::LogicalSize::new(rect.width, rect.height),
    );
}

/// Attaches the identity a desktop environment reads when the window is first
/// mapped: the startup activation token, and the application id.
///
/// Without the token the compositor cannot tell that this window is the result
/// of the user's own launch, so focus-stealing prevention falls back to a
/// timing heuristic — the window opens unfocused or behind the active one, and
/// the longer GPU initialisation keeps the surface unmapped, the likelier
/// focus is denied. Without an application id nothing matches the window to a
/// `.desktop` entry, which costs it a real icon and taskbar grouping.
///
/// Apply this to the attributes before creating the window; neither hint can
/// be set afterwards. An `app_id` of `None` leaves any name already set on
/// `attrs` untouched.
///
/// The token is consumed — read from the environment, then removed — so a
/// child process cannot reuse a token minted for this window.
///
/// Launchers export the token for `.desktop`, `kstart`, and similar
/// activations. A shell generally does not pass it on to the commands it runs,
/// so a window launched from a terminal still faces the heuristic; there the
/// only lever is the desktop's own focus-stealing-prevention setting.
///
/// X11 and Wayland are the only platforms that carry either hint in window
/// attributes. Everywhere else this returns `attrs` unchanged: macOS and
/// Windows take application identity from the bundle and the
/// `AppUserModelID`, neither of which is a window attribute.
#[must_use]
pub fn apply_desktop_identity(
    attrs: WindowAttributes,
    event_loop: &ActiveEventLoop,
    app_id: Option<&str>,
) -> WindowAttributes {
    let attrs = identity::apply_activation_token(attrs, event_loop);
    match app_id {
        Some(id) => identity::apply_app_id(attrs, id),
        None => attrs,
    }
}

/// The freedesktop half of [`apply_desktop_identity`]. Mirrors winit's own
/// `free_unix` cfg, which gates the `startup_notify`, `wayland`, and `x11`
/// platform modules this uses; it also assumes winit's default `wayland` and
/// `x11` features, which Lumina does not turn off.
#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        target_os = "emscripten",
        target_os = "redox"
    ))
))]
mod identity {
    use winit::event_loop::ActiveEventLoop;
    use winit::window::WindowAttributes;

    pub fn apply_activation_token(
        attrs: WindowAttributes,
        event_loop: &ActiveEventLoop,
    ) -> WindowAttributes {
        use winit::platform::startup_notify::{
            EventLoopExtStartupNotify, WindowAttributesExtStartupNotify, reset_activation_token_env,
        };

        let token = event_loop.read_token_from_env();
        // Clears both `DESKTOP_STARTUP_ID` and `XDG_ACTIVATION_TOKEN`, so a
        // token minted for the other display server cannot leak to a child
        // either — and runs even when neither was set, which costs nothing.
        reset_activation_token_env();
        match token {
            Some(token) => attrs.with_activation_token(token),
            None => attrs,
        }
    }

    pub fn apply_app_id(attrs: WindowAttributes, app_id: &str) -> WindowAttributes {
        // `WindowAttributesExtWayland` and `WindowAttributesExtX11` both write
        // the same `platform_specific.name`, so one import serves either
        // display server — and importing both would make the call ambiguous.
        // Wayland sends the `general` half as the app id; X11 writes WM_CLASS
        // as `(instance, general)`, whose class half is what `StartupWMClass`
        // matches. The same string belongs in both halves.
        use winit::platform::wayland::WindowAttributesExtWayland;

        attrs.with_name(app_id, app_id)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn app_id_lands_in_window_attributes() {
            let attrs = apply_app_id(WindowAttributes::default(), "org.lumina.Demo");
            // `platform_specific` is private to winit, so its `Debug` output is
            // the only place the name is observable from outside the crate.
            let rendered = format!("{attrs:?}");
            assert!(
                rendered.contains("org.lumina.Demo"),
                "app id missing from {rendered}"
            );
        }

        #[test]
        fn app_id_preserves_other_attributes() {
            let attrs = WindowAttributes::default().with_title("Kept");
            let attrs = apply_app_id(attrs, "demo");
            assert_eq!(attrs.title, "Kept");
        }
    }
}

/// The no-op half of [`apply_desktop_identity`] for platforms that take
/// application identity from somewhere other than window attributes.
#[cfg(not(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        target_os = "emscripten",
        target_os = "redox"
    ))
)))]
mod identity {
    use winit::event_loop::ActiveEventLoop;
    use winit::window::WindowAttributes;

    pub fn apply_activation_token(
        attrs: WindowAttributes,
        _event_loop: &ActiveEventLoop,
    ) -> WindowAttributes {
        attrs
    }

    pub fn apply_app_id(attrs: WindowAttributes, _app_id: &str) -> WindowAttributes {
        attrs
    }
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
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    last_ime_allowed: bool,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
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
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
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
