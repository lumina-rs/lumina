//! Developer tooling for rapid iteration.
//!
//! This module provides hot-reload styles, visual inspector, and physics recorder
//! for development workflows. All tools in this module are feature-gated behind
//! the `dev-tools` feature flag and are not included in production builds.
//!
//! # Features
//!
//! - **Hot-reload styles**: TOML-based theme files that reload at runtime without recompilation
//! - **Visual inspector** (Phase 11.4-11.6): F12-toggle overlay showing element bounds
//! - **Physics recorder** (Phase 11.7-11.9): Timeline recording/playback for animation debugging
//!
//! # Usage
//!
//! Enable the `dev-tools` feature in your `Cargo.toml`:
//!
//! ```toml
//! [dependencies]
//! lumina = { version = "0.1", features = ["dev-tools"] }
//! ```
//!
//! Then use the hot-reload system:
//!
//! ```ignore
//! use lumina::tools::{HotReloader, StyleCache};
//!
//! // Watch a directory of theme files
//! let mut reloader = HotReloader::new("assets/themes")?;
//! let mut cache = StyleCache::new();
//!
//! // In your render loop:
//! if let Some(themes) = reloader.poll() {
//!     cache.invalidate();
//!     println!("Themes reloaded!");
//! }
//!
//! // Get styles by name
//! if let Some(card_style) = cache.get("card", reloader.themes()) {
//!     // Apply style to your UI
//! }
//! ```

mod hot_reload;
mod style_cache;
mod style_format;

pub use hot_reload::{HotReloadError, HotReloader};
pub use style_cache::StyleCache;
pub use style_format::{ColorPalette, StyleDef, ThemeFile};
