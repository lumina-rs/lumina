//! Accessibility support via AccessKit.
//!
//! This module provides integration with AccessKit for screen reader
//! and assistive technology support.
//!
//! # Usage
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

mod node;
mod tree;

pub use node::{AccessibilityAttrs, Live, Role};
pub use tree::{
    build_node, convert_action, convert_live, convert_role, view_id_to_node_id,
    AccessibilityAction, AccessibilityTreeBuilder,
};
