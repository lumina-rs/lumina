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

mod node;
mod tree;

#[cfg(target_arch = "wasm32")]
mod web;

pub use node::{AccessibilityAttrs, Live, Role};
pub use tree::{
    build_node, convert_action, convert_live, convert_role, view_id_to_node_id,
    AccessibilityAction, AccessibilityTreeBuilder,
};

#[cfg(target_arch = "wasm32")]
pub use web::{
    live_to_aria_string, role_to_aria_string, WebA11yError, WebA11yResult,
    WebAccessibilityBridge,
};
