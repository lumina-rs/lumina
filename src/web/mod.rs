//! Web/WASM-specific module for browser integration.
//!
//! This module provides JavaScript interop via `wasm-bindgen`, including:
//! - [`LuminaApp`] - Main application entry point exposed to JS
//! - [`NumberSignal`], [`StringSignal`], [`BoolSignal`] - Typed reactive signals
//! - [`WebAccessibilityBridge`] - ARIA-based accessibility for screen readers
//! - [`WebIme`] - IME (Input Method Editor) support for international text input
//!
//! # Example (JavaScript)
//!
//! ```javascript
//! import init, { LuminaApp, NumberSignal } from 'lumina-wasm';
//!
//! async function main() {
//!     await init();
//!     const app = await LuminaApp.create("my-canvas");
//!
//!     const counter = new NumberSignal(0);
//!     app.register_number_signal("counter", counter);
//!
//!     counter.set(42);
//!     console.log(counter.get()); // 42
//! }
//! ```
//!
//! # Accessibility
//!
//! For screen reader support, use the [`WebAccessibilityBridge`]:
//!
//! ```ignore
//! use lumina::web::WebAccessibilityBridge;
//! use lumina::a11y::{AccessibilityAttrs, Role};
//!
//! let mut bridge = WebAccessibilityBridge::create_with_container("a11y")?;
//! bridge.sync(&[
//!     AccessibilityAttrs::new().role(Role::Button).label("Click me"),
//! ])?;
//! ```
//!
//! # Text Input
//!
//! Text input (plain typing on mobile, IME composition everywhere) flows
//! through [`WebIme`], a driver owned by the
//! [`Renderer`](crate::backend::Renderer) — see the [`ime`] module docs.
//! Applications don't interact with it directly; widgets receive
//! [`ImeEvent`](crate::api::ime::ImeEvent)s through the normal dispatch path.

mod bridge;
mod clipboard;
pub mod cursor;
#[cfg(feature = "text")]
mod font_loader;
pub mod ime;
mod preferences;
pub mod viewport;

pub use bridge::{
    BoolSignal, LuminaApp, NumberSignal, StringSignal, cancel_animation_frame, now,
    request_animation_frame,
};
pub use clipboard::{WebClipboard, WebClipboardError, WebClipboardResult, is_clipboard_available};
#[cfg(feature = "text")]
pub use font_loader::WebFontFallback;
pub use ime::{WebIme, WebImeError, WebImeResult, WebInputMode};
pub use preferences::{
    ColorScheme as WebColorScheme, MotionPreference as WebMotionPreference, WebPreferences,
};
pub use viewport::VisualViewportWatcher;

// Re-export accessibility bridge for convenience (when a11y feature is enabled)
#[cfg(feature = "a11y")]
pub use crate::a11y::{
    WebA11yError, WebA11yResult, WebAccessibilityBridge, live_to_aria_string, role_to_aria_string,
};
