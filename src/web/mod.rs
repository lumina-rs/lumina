//! Web/WASM-specific module for browser integration.
//!
//! This module provides JavaScript interop via `wasm-bindgen`, including:
//! - [`LuminaApp`] - Main application entry point exposed to JS
//! - [`NumberSignal`], [`StringSignal`], [`BoolSignal`] - Typed reactive signals
//! - [`WebAccessibilityBridge`] - ARIA-based accessibility for screen readers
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

mod bridge;

pub use bridge::{
    cancel_animation_frame, now, request_animation_frame, BoolSignal, LuminaApp, NumberSignal,
    StringSignal,
};

// Re-export accessibility bridge for convenience
pub use crate::a11y::{
    live_to_aria_string, role_to_aria_string, WebA11yError, WebA11yResult, WebAccessibilityBridge,
};
