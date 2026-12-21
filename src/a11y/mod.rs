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
//! canvas by `WebAccessibilityBridge` (on `wasm32`). A [`Renderer`](crate::backend::Renderer)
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
//! A text field's caret and selection reach a screen reader from the edit
//! state of the view holding its text
//! ([`View::text_edit_info`](crate::api::View::text_edit_info)), never from an
//! attribute. On desktop the frame that draws the text publishes it as
//! AccessKit text runs: its lines, characters and caret as drawn. The reader
//! then announces caret moves itself, as the user's own settings ask. On the
//! web, while a field is edited, `WebIme`'s focused `<input>` or `<textarea>`
//! carries the field's identity and states (sent through `PlatformOutput`) and
//! mirrors its text/selection so browsers announce caret moves natively while
//! the ARIA bridge hides its shadow twin until editing ends.

mod action;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
mod bridge;
mod node;
pub(crate) mod publish;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
pub(crate) mod text_layout;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
mod text_runs;
#[cfg(feature = "a11y")]
mod tree;

#[cfg(target_arch = "wasm32")]
mod web;

pub use action::AccessibilityAction;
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
