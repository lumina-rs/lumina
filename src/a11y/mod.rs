//! Accessibility support via AccessKit and browser ARIA.
//!
//! This module provides integration with AccessKit for screen reader
//! and assistive technology support on desktop, and ARIA-based accessibility
//! for web/WASM targets.
//!
//! # Desktop Usage
//!
//! Views can be given accessibility attributes using the builder pattern:
//!
//! ```ignore
//! View::new()
//!     .label("Submit")
//!     .role(Role::Button)
//!     .description("Submit the form")
//! ```
//!
//! The accessibility tree is automatically generated from the ViewTree
//! and synchronized with the OS accessibility system via AccessKit.
//!
//! # Web/WASM Usage
//!
//! On WASM targets, use [`WebAccessibilityBridge`] to sync accessibility
//! state to the browser DOM:
//!
//! ```ignore
//! use lumina::a11y::{WebAccessibilityBridge, AccessibilityAttrs, Role};
//!
//! let mut bridge = WebAccessibilityBridge::create_with_container("a11y")?;
//! let nodes = vec![
//!     AccessibilityAttrs::new().role(Role::Button).label("Submit"),
//! ];
//! bridge.sync(&nodes)?;
//! ```
//!
//! # Text Accessibility
//!
//! Use [`TextAnnouncer`] to generate screen reader announcements for
//! cursor movement and selection changes:
//!
//! ```rust
//! use lumina::a11y::TextAnnouncer;
//!
//! let mut announcer = TextAnnouncer::new();
//! let text = "Hello World";
//!
//! // User presses Right arrow
//! if let Some(msg) = announcer.on_cursor_move(0, 1, text) {
//!     // Feed msg to screen reader via live region
//! }
//! ```

mod announcer;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
mod bridge;
mod node;
#[cfg(feature = "a11y")]
mod tree;

#[cfg(target_arch = "wasm32")]
mod web;

pub use announcer::TextAnnouncer;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
pub use bridge::AccessibilityBridge;
pub use node::{
    AccessibilityAttrs, HasPopup, Live, Role, ScrollAxis, ScrollPositionSource, SortDirection,
};
#[cfg(feature = "a11y")]
pub use tree::{
    AccessibilityAction, AccessibilityTreeBuilder, advertise_actions, build_node, convert_live,
    convert_role, convert_text_field_role, node_id_for,
};

#[cfg(target_arch = "wasm32")]
pub use web::{
    WebA11yError, WebA11yResult, WebAccessibilityBridge, has_popup_to_aria_string,
    live_to_aria_string, role_to_aria_string,
};
