//! Developer tooling for rapid iteration.
//!
//! This module provides hot-reload styles, visual inspector, and physics recorder
//! for development workflows. All tools in this module are feature-gated behind
//! the `devtools` feature flag and are not included in production builds.
//!
//! # Features
//!
//! - **Hot-reload styles**: TOML-based theme files that reload at runtime without recompilation
//! - **Visual inspector**: F12-toggle overlay showing element bounds, padding, and margin
//! - **Physics recorder**: Timeline recording/playback for spring animation debugging
//!
//! # Usage
//!
//! Enable the `devtools` feature in your `Cargo.toml`:
//!
//! ```toml
//! [dependencies]
//! lumina-engine = { version = "0.1", features = ["devtools"] }
//! ```
//!
//! ## Hot-Reload Styles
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
//!
//! ## Visual Inspector
//!
//! ```ignore
//! use lumina::tools::Inspector;
//! use lumina::Key;
//!
//! let mut inspector = Inspector::new();
//!
//! // In your event loop:
//! // Handle F12 to toggle
//! if inspector.handle_key(Key::F12) {
//!     // Key was consumed
//! }
//!
//! // Update hover on mouse move
//! inspector.update_hover(mouse_x, mouse_y, &view_tree);
//!
//! // Handle click to select
//! if mouse_clicked {
//!     inspector.handle_click(&view_tree);
//! }
//!
//! // Render overlay quads
//! let overlay = inspector.render(&view_tree);
//! ```
//!
//! ## Physics Recorder
//!
//! ```ignore
//! use lumina::tools::{PhysicsRecorder, SpringSnapshot, TimelineOverlay};
//! use lumina::math::Spring1D;
//!
//! let mut recorder = PhysicsRecorder::new();
//! let mut overlay = TimelineOverlay::new();
//! let mut button_scale = Spring1D::new(1.0);
//!
//! // Register springs to track
//! let scale_id = recorder.register_1d("button_scale", button_scale.transition);
//!
//! // Start recording
//! recorder.toggle();
//!
//! // In your update loop:
//! if let Some(frame) = recorder.advance_playback(dt) {
//!     if let Some(snap) = frame.spring(scale_id) {
//!         button_scale.current = snap.position_1d();
//!         button_scale.velocity = snap.velocity_1d();
//!         button_scale.target = snap.target_1d();
//!     }
//! } else {
//!     button_scale.update(dt);
//!     recorder.record(alpha, |idx| match idx {
//!         0 => SpringSnapshot::from_1d(
//!             button_scale.position(),
//!             button_scale.velocity,
//!             button_scale.target,
//!             button_scale.is_animating(),
//!         ),
//!         _ => SpringSnapshot::default(),
//!     });
//! }
//!
//! // Render timeline overlay
//! overlay.update_layout(screen_width, screen_height);
//! let quads = overlay.render(&recorder);
//! ```

mod hot_reload;
mod inspector;
mod inspector_protocol;
mod physics_recorder;
mod style_cache;
mod style_format;
mod timeline_overlay;

pub use crate::continuity::{
    Change, ContinuityAllowance, ContinuityPolicy, ContinuityRecorder, ContinuityReport,
    ContinuityViolation, Discontinuity, JUMP_RATIO, MAX_FRAMES, MotionStall, UnsettledRegion,
};
pub use hot_reload::{HotReloadError, HotReloader};
pub use inspector::{
    A11yInspectorData, Inspector, InspectorConfig, InspectorData, InspectorOverlay,
    TextInspectorData,
};
pub use inspector_protocol::{
    InspectorCommand, KeyStability, LiveProperty, LivePropertyField, LiveStyleSnapshot,
    WidgetSnapshot,
};
pub use physics_recorder::{
    MAX_SPRINGS, PhysicsFrame, PhysicsRecorder, RecorderConfig, RecordingExport, SpringInfo,
    SpringSnapshot,
};
pub use style_cache::StyleCache;
pub use style_format::{ColorPalette, ScaleValue, StyleDef, ThemeFile};
pub use timeline_overlay::{TimelineConfig, TimelineHit, TimelineOverlay};
