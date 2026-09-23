//! Serializable inspector protocol for external tooling.
//!
//! This module provides the wire types that external tools (Lumina Builder,
//! browser DevTools panels, VS Code extensions) use to inspect a running
//! Lumina application. The actual transport (WebSocket, WASM bridge) lives
//! in the `lumina-devtools` crate — this module only defines the data.
//!
//! # Architecture
//!
//! ```text
//! lumina (this crate)
//! ├── Inspector + InspectorData        ← in-process overlay (inspector.rs)
//! ├── WidgetSnapshot + InspectorEvent  ← serializable tree + diffs (this file)
//! └── InspectorCommand                 ← inbound commands (this file)
//!
//! lumina-devtools (separate crate)
//! ├── WebSocket adapter
//! ├── WASM bridge adapter
//! └── protocol spec
//! ```
//!
//! # Example
//!
//! ```ignore
//! use lumina::tools::{WidgetSnapshot, InspectorCommand, InspectorEvent};
//!
//! // Take a snapshot of the widget tree
//! let snapshot = view_tree.snapshot();
//! let json = serde_json::to_string(&snapshot).unwrap();
//!
//! // Process an inbound command
//! let cmd: InspectorCommand = serde_json::from_str(&incoming)?;
//! match cmd {
//!     InspectorCommand::Highlight { id } => inspector.select(ViewId(id)),
//!     InspectorCommand::RequestSnapshot => { /* send snapshot */ }
//!     _ => {}
//! }
//! ```

use serde::{Deserialize, Serialize};

use crate::api::ViewId;
use crate::layout::{Rect, ViewTree};

/// A serializable snapshot of a single widget and its children.
///
/// This is the wire format for the widget tree. It mirrors the information
/// available from [`super::InspectorData`] but is structured as a tree
/// and derives `Serialize`/`Deserialize` for transport.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WidgetSnapshot {
    /// Unique identifier for this widget (matches `ViewId.0`).
    pub id: u64,
    /// Widget type name derived from the accessibility role (e.g., "Button",
    /// "TextField", "View"). Always reflects the structural widget type,
    /// independent of any user-provided labels.
    pub type_name: String,
    /// Human-readable type/role label (e.g., "Button", "View(42)").
    pub display_label: String,
    /// Content bounds: `[x, y, width, height]`.
    pub bounds: [f32; 4],
    /// Computed padding: `[top, right, bottom, left]`.
    pub padding: [f32; 4],
    /// Computed margin: `[top, right, bottom, left]`.
    pub margin: [f32; 4],
    /// Child widgets in tree order.
    pub children: Vec<WidgetSnapshot>,

    // === Accessibility attributes ===
    /// Semantic role (e.g., "Button", "Tab", "MenuItem"). `None` for generic containers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Accessibility label set by the widget author.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Text content rendered by this view (from `.text()`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Current value (sliders, text fields).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Whether the element is disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    /// Whether the element is expanded (menus, accordions).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    /// Whether the element is selected (tabs, list items).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// Whether the element is checked (checkboxes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

/// Events emitted by the inspector to keep external tools synchronized.
///
/// External tools subscribe to this stream to maintain a live view of the
/// widget tree without polling.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InspectorEvent {
    /// The tree was fully rebuilt — request a fresh snapshot.
    TreeRebuilt,
    /// A node was added to the tree.
    NodeAdded {
        /// Parent widget ID.
        parent_id: u64,
        /// The newly added subtree.
        node: WidgetSnapshot,
    },
    /// A node was removed from the tree.
    NodeRemoved {
        /// ID of the removed widget.
        id: u64,
    },
    /// A property on a node changed (e.g., label, style).
    PropertyChanged {
        /// Widget ID.
        id: u64,
        /// Property name.
        key: String,
        /// New value as a string representation.
        value: String,
    },
    /// Layout bounds changed for a node.
    LayoutChanged {
        /// Widget ID.
        id: u64,
        /// New bounds: `[x, y, width, height]`.
        bounds: [f32; 4],
    },
}

/// Commands sent from external tools to the running application.
///
/// The application processes these to provide live editing and
/// inspection feedback.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InspectorCommand {
    /// Highlight a specific widget in the running app's overlay.
    Highlight {
        /// Widget ID to highlight.
        id: u64,
    },
    /// Select a widget (click-equivalent from external tool).
    Select {
        /// Widget ID to select.
        id: u64,
    },
    /// Clear the current highlight/selection.
    ClearSelection,
    /// Set a property on a widget (live editing).
    SetProperty {
        /// Widget ID.
        id: u64,
        /// Property name.
        key: String,
        /// New value as a string.
        value: String,
    },
    /// Request a full tree snapshot.
    RequestSnapshot,
    /// Request window position and size info.
    RequestWindowInfo,
    /// Request a new window content size in logical pixels.
    ///
    /// This is a request to the windowing system: the window manager may
    /// clamp the size (minimum size, display bounds) or apply it
    /// asynchronously. Tools should query the resulting size afterwards
    /// rather than assuming the request was honored.
    Resize {
        /// Target content width in logical pixels.
        width: f32,
        /// Target content height in logical pixels.
        height: f32,
    },
}

impl ViewTree {
    /// Produces a serializable snapshot of the entire widget tree.
    ///
    /// This walks the view hierarchy and collects bounds, padding, margin,
    /// and display labels for every node. The result can be serialized to
    /// JSON and sent to external tooling.
    ///
    /// Requires layout to have been computed first (via [`compute_layout`] or
    /// [`compute_layout_with_text`]).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut tree = ViewTree::new(root)?;
    /// tree.compute_layout(800.0, 600.0)?;
    /// let snapshot = tree.snapshot();
    /// let json = serde_json::to_string_pretty(&snapshot).unwrap();
    /// ```
    pub fn snapshot(&self) -> WidgetSnapshot {
        self.snapshot_view(self.root())
    }

    /// Produces a snapshot for a single view subtree by its ID.
    ///
    /// Returns `None` if the view is not found in the tree.
    pub fn snapshot_of(&self, view_id: ViewId) -> Option<WidgetSnapshot> {
        let view = self.view_at(view_id)?;
        Some(self.snapshot_view(view))
    }

    /// Maps tree-local bounds through this tree's render transform, so an
    /// overlay laid out in its own box (a centered modal, an edge drawer)
    /// reports where it is on screen. The pivot is the root's bounds, the same
    /// context pointer routing uses when it decides whether an overlay was hit.
    fn tree_transform_to_window(&self, bounds: Rect) -> Rect {
        let Some(transform) = self.transform() else {
            return bounds;
        };
        let root = self.cached_bounds().unwrap_or(bounds);
        let (x, y) = transform.apply_scale(bounds.x, bounds.y, &root);
        Rect::new(
            x,
            y,
            bounds.width * transform.scale,
            bounds.height * transform.scale,
        )
    }

    fn snapshot_view(&self, view: &crate::api::View) -> WidgetSnapshot {
        let view_id = view.id();
        let id = view_id.0;

        let display_label = self
            .get_display_label(view_id)
            .unwrap_or_else(|| format!("View({})", id));

        let bounds = self
            .get_rendered_bounds(view_id)
            .map(|r| self.tree_transform_to_window(r))
            .map(|r| [r.x, r.y, r.width, r.height])
            .unwrap_or([0.0; 4]);

        let padding = self.get_computed_padding(view_id).unwrap_or([0.0; 4]);
        let margin = self.get_computed_margin(view_id).unwrap_or([0.0; 4]);

        let children = view
            .child_views()
            .iter()
            .map(|child| self.snapshot_view(child))
            .collect();

        let type_name = self.get_type_name(view_id);

        // Text content from the view's .text() call
        let text = view.text_content().map(|tc| tc.text.clone());

        // Accessibility attributes (behind a11y feature)
        let (role, label, value, disabled, expanded, selected, checked) = {
            let a = &view.a11y;
            let role = match a.role {
                crate::a11y::Role::GenericContainer => None,
                _ => Some(self.get_type_name(view_id)),
            };
            (
                role,
                a.label.clone(),
                a.value.clone(),
                if a.disabled { Some(true) } else { None },
                a.expanded,
                a.selected,
                a.checked,
            )
        };

        WidgetSnapshot {
            id,
            type_name,
            display_label,
            bounds,
            padding,
            margin,
            children,
            role,
            label,
            text,
            value,
            disabled,
            expanded,
            selected,
            checked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::Space;
    use crate::api::{Color, View};
    use crate::layout::RenderTransform;

    fn create_test_tree() -> ViewTree {
        let grandchild = View::new().with_style(|mut s| {
            s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
            s.width = 20.0.into();
            s.height = 20.0.into();
            s
        });

        let child = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 1.0, 0.0, 1.0);
                s.width = 50.0.into();
                s.height = 50.0.into();
                s = s.padding(Space::Px(5.0));
                s.margin = [2.0, 2.0, 2.0, 2.0];
                s
            })
            .child(grandchild);

        let root = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s.width = 200.0.into();
                s.height = 200.0.into();
                s = s.padding(Space::Px(10.0));
                s
            })
            .child(child);

        let mut tree = ViewTree::new(root).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();
        tree
    }

    // === WidgetSnapshot tests ===

    #[test]
    fn snapshot_captures_root() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();

        assert_eq!(snapshot.bounds[2], 200.0); // width
        assert_eq!(snapshot.bounds[3], 200.0); // height
        assert!(!snapshot.display_label.is_empty());
        assert!(!snapshot.type_name.is_empty());
    }

    #[test]
    fn snapshot_captures_children() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();

        assert_eq!(snapshot.children.len(), 1);
        let child = &snapshot.children[0];
        assert_eq!(child.bounds[2], 50.0); // width
        assert_eq!(child.bounds[3], 50.0); // height
    }

    #[test]
    fn snapshot_captures_grandchildren() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();

        assert_eq!(snapshot.children[0].children.len(), 1);
        let grandchild = &snapshot.children[0].children[0];
        assert_eq!(grandchild.bounds[2], 20.0);
        assert_eq!(grandchild.bounds[3], 20.0);
        assert!(grandchild.children.is_empty());
    }

    #[test]
    fn snapshot_captures_padding() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();

        // Root has 10px padding on all sides
        assert_eq!(snapshot.padding, [10.0, 10.0, 10.0, 10.0]);

        // Child has 5px padding on all sides
        let child = &snapshot.children[0];
        assert_eq!(child.padding, [5.0, 5.0, 5.0, 5.0]);
    }

    #[test]
    fn snapshot_captures_margin() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();

        // Child has 2px margin on all sides
        let child = &snapshot.children[0];
        assert_eq!(child.margin, [2.0, 2.0, 2.0, 2.0]);
    }

    #[test]
    fn snapshot_ids_are_unique() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();

        let mut ids = Vec::new();
        collect_ids(&snapshot, &mut ids);
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(ids.len(), unique.len(), "IDs must be unique");
    }

    #[test]
    fn snapshot_reports_transformed_tree_in_window_space() {
        let mut tree = create_test_tree();
        tree.set_transform(RenderTransform::with_offset(300.0, 240.0));
        let snapshot = tree.snapshot();

        assert_eq!(snapshot.bounds, [300.0, 240.0, 200.0, 200.0]);
        // Root padding 10 + child margin 2, then the tree's offset.
        let child = &snapshot.children[0];
        assert_eq!(child.bounds[0], 312.0);
        assert_eq!(child.bounds[1], 252.0);
    }

    #[test]
    fn snapshot_of_finds_subtree() {
        let tree = create_test_tree();
        let full = tree.snapshot();

        let child_id = ViewId(full.children[0].id);
        let sub = tree.snapshot_of(child_id);
        assert!(sub.is_some());

        let sub = sub.unwrap();
        assert_eq!(sub.id, full.children[0].id);
        assert_eq!(sub.children.len(), 1);
    }

    #[test]
    fn snapshot_of_returns_none_for_missing() {
        let tree = create_test_tree();
        assert!(tree.snapshot_of(ViewId(999999)).is_none());
    }

    #[test]
    fn snapshot_leaf_has_empty_children() {
        let leaf = View::new().with_style(|s| s.width(10.0).height(10.0));
        let mut tree = ViewTree::new(leaf).expect("failed");
        tree.compute_layout(800.0, 600.0).unwrap();

        let snapshot = tree.snapshot();
        assert!(snapshot.children.is_empty());
    }

    // === Serialization round-trip tests ===

    #[test]
    fn snapshot_serializes_to_json() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(json.contains("type_name"));
        assert!(json.contains("display_label"));
        assert!(json.contains("bounds"));
        assert!(json.contains("children"));
    }

    #[test]
    fn snapshot_round_trips_json() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();
        let json = serde_json::to_string(&snapshot).unwrap();
        let deserialized: WidgetSnapshot = serde_json::from_str(&json).unwrap();

        assert_eq!(snapshot.id, deserialized.id);
        assert_eq!(snapshot.type_name, deserialized.type_name);
        assert_eq!(snapshot.bounds, deserialized.bounds);
        assert_eq!(snapshot.padding, deserialized.padding);
        assert_eq!(snapshot.margin, deserialized.margin);
        assert_eq!(snapshot.children.len(), deserialized.children.len());
    }

    #[test]
    fn inspector_event_serializes() {
        let events = vec![
            InspectorEvent::TreeRebuilt,
            InspectorEvent::NodeRemoved { id: 42 },
            InspectorEvent::LayoutChanged {
                id: 1,
                bounds: [10.0, 20.0, 100.0, 50.0],
            },
            InspectorEvent::PropertyChanged {
                id: 1,
                key: "label".to_string(),
                value: "Hello".to_string(),
            },
        ];

        for event in &events {
            let json = serde_json::to_string(event).unwrap();
            let deserialized: InspectorEvent = serde_json::from_str(&json).unwrap();
            // Verify round-trip doesn't panic
            let _ = serde_json::to_string(&deserialized).unwrap();
        }
    }

    #[test]
    fn inspector_command_serializes() {
        let commands = vec![
            InspectorCommand::Highlight { id: 1 },
            InspectorCommand::Select { id: 2 },
            InspectorCommand::ClearSelection,
            InspectorCommand::SetProperty {
                id: 3,
                key: "width".to_string(),
                value: "100.0".to_string(),
            },
            InspectorCommand::RequestSnapshot,
            InspectorCommand::Resize {
                width: 600.0,
                height: 400.0,
            },
        ];

        for cmd in &commands {
            let json = serde_json::to_string(cmd).unwrap();
            let deserialized: InspectorCommand = serde_json::from_str(&json).unwrap();
            let _ = serde_json::to_string(&deserialized).unwrap();
        }
    }

    #[test]
    fn inspector_command_deserializes_from_json() {
        let json = r#"{"Highlight":{"id":42}}"#;
        let cmd: InspectorCommand = serde_json::from_str(json).unwrap();
        match cmd {
            InspectorCommand::Highlight { id } => assert_eq!(id, 42),
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn resize_command_deserializes_from_json() {
        let json = r#"{"Resize":{"width":600.0,"height":400.0}}"#;
        let cmd: InspectorCommand = serde_json::from_str(json).unwrap();
        match cmd {
            InspectorCommand::Resize { width, height } => {
                assert_eq!(width, 600.0);
                assert_eq!(height, 400.0);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn node_added_event_round_trips() {
        let tree = create_test_tree();
        let snapshot = tree.snapshot();
        let event = InspectorEvent::NodeAdded {
            parent_id: 0,
            node: snapshot,
        };

        let json = serde_json::to_string(&event).unwrap();
        let deserialized: InspectorEvent = serde_json::from_str(&json).unwrap();
        match deserialized {
            InspectorEvent::NodeAdded { parent_id, node } => {
                assert_eq!(parent_id, 0);
                assert!(!node.children.is_empty());
            }
            _ => panic!("wrong variant"),
        }
    }

    // === Helper ===

    fn collect_ids(snapshot: &WidgetSnapshot, ids: &mut Vec<u64>) {
        ids.push(snapshot.id);
        for child in &snapshot.children {
            collect_ids(child, ids);
        }
    }
}
