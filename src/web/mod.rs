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
//! # IME Support
//!
//! For international text input (Japanese, Chinese, Korean, etc.):
//!
//! ```javascript
//! const ime = new WebIme("my-canvas");
//! ime.set_callback((event) => {
//!     if (event.type === "commit") {
//!         insertText(event.text);
//!     }
//! });
//! ime.enable();
//! ```

mod bridge;
mod clipboard;
pub mod cursor;
mod ime;
mod preferences;

pub use bridge::{
    cancel_animation_frame, now, request_animation_frame, BoolSignal, LuminaApp, NumberSignal,
    StringSignal,
};
pub use clipboard::{is_clipboard_available, WebClipboard, WebClipboardError, WebClipboardResult};
pub use ime::{WebIme, WebImeError, WebImeResult};
pub use preferences::{
    ColorScheme as WebColorScheme, MotionPreference as WebMotionPreference, WebPreferences,
};

// Re-export accessibility bridge for convenience (when a11y feature is enabled)
#[cfg(feature = "a11y")]
pub use crate::a11y::{
    live_to_aria_string, role_to_aria_string, WebA11yError, WebA11yResult, WebAccessibilityBridge,
};
