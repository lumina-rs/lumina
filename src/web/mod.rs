//! Web/WASM-specific module for browser integration.
//!
//! This module provides JavaScript interop via `wasm-bindgen`, including:
//! - [`LuminaApp`] - Main application entry point exposed to JS
//! - [`NumberSignal`], [`StringSignal`], [`BoolSignal`] - Typed reactive signals
//!
//! # Example (JavaScript)
//!
//! ```javascript
//! import init, { LuminaApp, NumberSignal } from 'lumina-wasm';
//!
//! async function main() {
//!     await init();
//!     const app = await LuminaApp.new("my-canvas");
//!
//!     const counter = new NumberSignal(0);
//!     app.registerSignal("counter", counter);
//!
//!     counter.set(42);
//!     console.log(counter.get()); // 42
//! }
//! ```

mod bridge;

pub use bridge::{BoolSignal, LuminaApp, NumberSignal, StringSignal};
