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
//! In the browser the same tree is published as ARIA elements laid over the
//! canvas by [`WebAccessibilityBridge`]. A [`Renderer`](crate::backend::Renderer)
//! creates one for its canvas and publishes every frame, exactly as it does
//! through AccessKit on desktop; an app that drives the compositor itself
//! creates its own:
//!
//! ```ignore
//! use lumina::a11y::{DomFocusOwner, WebAccessibilityBridge};
//!
//! let mut bridge = WebAccessibilityBridge::create_with_container("a11y")?;
//! // After layout, each frame:
//! bridge.update(&tree, focused, DomFocusOwner::Bridge)?;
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

mod action;
mod announcer;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
mod bridge;
mod node;
pub(crate) mod publish;
#[cfg(feature = "a11y")]
mod tree;

#[cfg(target_arch = "wasm32")]
mod web;

pub use action::AccessibilityAction;
pub use announcer::TextAnnouncer;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
pub use bridge::AccessibilityBridge;
pub use node::{
    AccessibilityAttrs, HasPopup, Live, Role, ScrollAxis, ScrollPositionSource, SortDirection,
};
pub use publish::{Advertised, PublishedNodeId, published_attrs};
#[cfg(feature = "a11y")]
pub use tree::{
    AccessibilityTreeBuilder, advertise_actions, build_node, convert_live, convert_role,
    convert_text_field_role, node_id_for, node_id_for_key,
};

#[cfg(target_arch = "wasm32")]
pub use web::{
    DomFocusOwner, WebA11yError, WebA11yResult, WebAccessibilityBridge, has_popup_to_aria_string,
    live_to_aria_string, role_to_aria_string,
};
