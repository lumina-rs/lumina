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
//! ├── WidgetSnapshot                  ← serializable tree (this file)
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
//! use lumina::tools::{WidgetSnapshot, InspectorCommand};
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

use crate::api::{AlignItems, Dimension, FlexDirection, JustifyContent, ViewId};
use crate::layout::{PaintFrame, Rect, ViewTree, rendered_placement};

/// A serializable snapshot of a single widget and its children.
///
/// This is the wire format for the widget tree. It mirrors the information
/// available from [`super::InspectorData`] but is structured as a tree
/// and derives `Serialize`/`Deserialize` for transport.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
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
    /// Whether the element currently has keyboard focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
}

impl WidgetSnapshot {
    /// Shortens widget type names for compact inspector and MCP badge display.
    #[must_use]
    pub fn abbreviate_type(type_name: &str) -> &str {
        match type_name {
            "Container" => "Box",
            "TextField" => "Input",
            "Navigation" => "Nav",
            "ProgressBar" => "Progress",
            "RadioButton" => "Radio",
            "StaticText" => "Text",
            other => other,
        }
    }
}

/// Indicates how a view's live overrides are anchored across reactive rebuilds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum KeyStability {
    /// View has an explicit `.key(...)` set by the author; overrides follow it
    /// reliably across structural changes.
    Explicit,
    /// View relies on a positional auto-key (`__...`); overrides persist across
    /// identical-structure rebuilds, but sibling insertion/removal can shift them.
    #[default]
    Positional,
}

macro_rules! define_live_properties {
    (
        $(
            $(#[$field_meta:meta])*
            $variant:ident($ty:ty) {
                $(#[$prop_meta:meta])*
            }
        ),* $(,)?
    ) => {
        /// Identifies which live-editable property is targeted for clearing or diff reporting.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[non_exhaustive]
        pub enum LivePropertyField {
            $(
                $(#[$field_meta])*
                $variant,
            )*
        }

        /// A typed live-editing property patch applied to a running `View` without restart.
        ///
        /// Colors are encoded as sRGBA `[r, g, b, a]` in `0.0..=1.0` (matching CSS/hex
        /// tooling) and converted to linear [`Color`](crate::api::Color) on application.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "field", content = "value", rename_all = "snake_case")]
        #[non_exhaustive]
        pub enum LiveProperty {
            $(
                $(#[$prop_meta])*
                $variant($ty),
            )*
        }

        impl LiveProperty {
            /// Returns the discriminant identifying which property field this patch targets.
            #[must_use]
            pub const fn field(&self) -> LivePropertyField {
                match self {
                    $(Self::$variant(_) => LivePropertyField::$variant,)*
                }
            }
        }
    };
}

define_live_properties! {
    /// Padding `[top, right, bottom, left]` in logical pixels.
    Padding([f32; 4]) {
        /// Padding `[top, right, bottom, left]` in logical pixels.
    },
    /// Margin `[top, right, bottom, left]` in logical pixels.
    Margin([f32; 4]) {
        /// Margin `[top, right, bottom, left]` in logical pixels.
    },
    /// Gap between children in logical pixels.
    Gap(f32) {
        /// Gap between children in logical pixels.
    },
    /// Authored width (`Auto`, `Px`, or `Percent`).
    Width(Dimension) {
        /// Authored width (`Auto`, `Px`, or `Percent`).
    },
    /// Authored height (`Auto`, `Px`, or `Percent`).
    Height(Dimension) {
        /// Authored height (`Auto`, `Px`, or `Percent`).
    },
    /// Authored minimum width.
    MinWidth(Dimension) {
        /// Authored minimum width.
    },
    /// Authored minimum height.
    MinHeight(Dimension) {
        /// Authored minimum height.
    },
    /// Authored maximum width.
    MaxWidth(Dimension) {
        /// Authored maximum width.
    },
    /// Authored maximum height.
    MaxHeight(Dimension) {
        /// Authored maximum height.
    },
    /// Flex layout direction.
    FlexDirection(FlexDirection) {
        /// Flex layout direction.
    },
    /// Main-axis justification.
    JustifyContent(JustifyContent) {
        /// Main-axis justification.
    },
    /// Cross-axis alignment.
    AlignItems(AlignItems) {
        /// Cross-axis alignment.
    },
    /// Flex grow factor.
    FlexGrow(f32) {
        /// Flex grow factor (`>= 0.0`).
    },
    /// Flex shrink factor.
    FlexShrink(f32) {
        /// Flex shrink factor (`>= 0.0`).
    },
    /// Background color.
    Background([f32; 4]) {
        /// Background color in sRGBA `[r, g, b, a]`.
    },
    /// Uniform border width.
    BorderWidth(f32) {
        /// Uniform border width in logical pixels (`>= 0.0`; `0.0` clears borders).
    },
    /// Border color.
    BorderColor([f32; 4]) {
        /// Border color in sRGBA `[r, g, b, a]`.
    },
    /// Corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    CornerRadius([f32; 4]) {
        /// Corner radii `[top_left, top_right, bottom_right, bottom_left]` in logical pixels.
    },
    /// Box opacity.
    Opacity(f32) {
        /// Box opacity (`0.0..=1.0`).
    },
    /// Rendered text string.
    Text(String) {
        /// Rendered text string (only applies to views with text content).
    },
    /// Text font size.
    FontSize(f32) {
        /// Font size in logical pixels (only applies to views with text content).
    },
    /// Text color.
    TextColor([f32; 4]) {
        /// Text color in sRGBA `[r, g, b, a]`.
    },
}

/// Authored editable style and text properties for a single inspected view,
/// together with its active live-override state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LiveStyleSnapshot {
    /// Widget ID (`ViewId.0`).
    pub id: u64,
    /// How live overrides on this view survive reactive rebuilds.
    pub key_stability: KeyStability,
    /// Padding `[top, right, bottom, left]` in logical pixels.
    pub padding: [f32; 4],
    /// Margin `[top, right, bottom, left]` in logical pixels.
    pub margin: [f32; 4],
    /// Gap between children in logical pixels.
    pub gap: f32,
    /// Authored width.
    pub width: Dimension,
    /// Authored height.
    pub height: Dimension,
    /// Authored minimum width.
    pub min_width: Dimension,
    /// Authored minimum height.
    pub min_height: Dimension,
    /// Authored maximum width.
    pub max_width: Dimension,
    /// Authored maximum height.
    pub max_height: Dimension,
    /// Flex layout direction.
    pub flex_direction: FlexDirection,
    /// Main-axis justification.
    pub justify_content: JustifyContent,
    /// Cross-axis alignment.
    pub align_items: AlignItems,
    /// Flex grow factor.
    pub flex_grow: f32,
    /// Flex shrink factor.
    pub flex_shrink: f32,
    /// Background color in sRGBA `[r, g, b, a]`.
    pub background: [f32; 4],
    /// Representative border width in logical pixels (`0.0` when no border).
    pub border_width: f32,
    /// Representative border color in sRGBA `[r, g, b, a]`.
    pub border_color: [f32; 4],
    /// Corner radii `[top_left, top_right, bottom_right, bottom_left]` in logical pixels.
    pub corner_radius: [f32; 4],
    /// Box opacity (`0.0..=1.0`).
    pub opacity: f32,
    /// Rendered text string if this view carries text content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Font size in logical pixels if this view carries text content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    /// Effective text color in sRGBA `[r, g, b, a]` (explicit text color or
    /// style's inherited `text_color`, if set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<[f32; 4]>,
    /// Fields currently overridden by active live edits on this view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overridden_fields: Vec<LivePropertyField>,
    /// Total number of active overridden properties across the entire app
    /// (for toolbar "Reset All (N)" indicators).
    #[serde(default)]
    pub total_override_count: usize,
}

/// Commands sent from external tools to the running application.
///
/// The application processes these to provide live editing and
/// inspection feedback.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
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
    /// Request the editable style snapshot for a single inspected widget.
    RequestNodeStyle {
        /// Widget ID to inspect.
        id: u64,
    },
    /// Apply a typed live-editing property override on a widget.
    SetProperty {
        /// Widget ID.
        id: u64,
        /// Typed property patch to apply.
        property: LiveProperty,
    },
    /// Clear one live-editing property override on a widget, restoring its base value.
    ClearProperty {
        /// Widget ID.
        id: u64,
        /// Property field to restore.
        field: LivePropertyField,
    },
    /// Clear every active live-editing property override across the app.
    ClearAllProperties,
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
    /// Requires layout to have been computed first (via [`Self::compute_layout`] or
    /// [`Self::compute_layout_with_text`]).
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
        self.snapshot_view(self.root(), Some(PaintFrame::ROOT), &mut Vec::new())
    }

    /// Produces a snapshot for a single view subtree by its ID.
    ///
    /// Its bounds and labels are the ones the full snapshot reports, which
    /// depend on everything above the view, so this costs a full snapshot.
    ///
    /// Returns `None` if the view is not found in the tree.
    pub fn snapshot_of(&self, view_id: ViewId) -> Option<WidgetSnapshot> {
        fn find(node: WidgetSnapshot, id: u64) -> Option<WidgetSnapshot> {
            if node.id == id {
                return Some(node);
            }
            node.children.into_iter().find_map(|child| find(child, id))
        }
        find(self.snapshot(), view_id.0)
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

    /// Snapshots `view` and everything below it in one walk.
    ///
    /// Each view's box and label depend on the views above it, so they travel
    /// down with the walk instead of being searched for from the root once per
    /// view: `frame` is the painted frame `view` is placed in (`None` below a
    /// view with no layout, where nothing has a box), and `path` the parts of
    /// its [`get_view_path`](ViewTree::get_view_path), the label of a view with
    /// no label or role of its own.
    fn snapshot_view(
        &self,
        view: &crate::api::View,
        frame: Option<PaintFrame>,
        path: &mut Vec<String>,
    ) -> WidgetSnapshot {
        let view_id = view.id();
        let id = view_id.0;

        let display_label =
            self.display_label_of(view, || (!path.is_empty()).then(|| path.join(" > ")));

        let placement = frame.and_then(|frame| rendered_placement(self, view, frame));
        let bounds = placement
            .map(|(r, _)| self.tree_transform_to_window(r))
            .map(|r| [r.x, r.y, r.width, r.height])
            .unwrap_or([0.0; 4]);
        let child_frame = placement.map(|(_, children)| children);

        let padding = self.get_computed_padding(view_id).unwrap_or([0.0; 4]);
        let margin = self.get_computed_margin(view_id).unwrap_or([0.0; 4]);

        let depth = path.len();
        path.push(
            view.a11y()
                .label
                .clone()
                .unwrap_or_else(|| format!("View({id})")),
        );
        let mut children = Vec::with_capacity(view.child_views().len());
        for (index, child) in view.child_views().iter().enumerate() {
            path.push(
                child
                    .a11y()
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("child[{index}]")),
            );
            children.push(self.snapshot_view(child, child_frame, path));
            path.pop();
        }
        path.truncate(depth);

        let type_name = Self::type_name_of(view);

        // Text content from the view's .text() call
        let text = view.text_content().map(|tc| tc.text.clone());

        // Accessibility attributes (behind a11y feature)
        let (role, label, value, disabled, expanded, selected, checked) = {
            let a = view.a11y();
            let role = match a.role {
                crate::a11y::Role::GenericContainer => None,
                _ => Some(type_name.clone()),
            };
            (
                role,
                a.label.clone(),
                a.published_value().map(std::borrow::Cow::into_owned),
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
            focused: None,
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
                s = s.padding(Space::Px(5.0)).margin(2.0);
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

    /// Tooling sees what assistive technology sees: a password's value is
    /// its bullets, never its text.
    #[test]
    fn a_password_fields_snapshot_shows_its_bullets() {
        let field = View::new()
            .key("pw")
            .role(crate::a11y::Role::TextField)
            .a11y_value("hunter2")
            .ime_content(crate::api::ImeContentType::new(
                crate::api::ImeContentKind::Password,
            ));
        let mut tree = ViewTree::new(View::new().child(field)).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        let snapshot = tree.snapshot();

        let field = snapshot.children.first().expect("the field");
        assert_eq!(field.value, Some("\u{2022}".repeat(7)));
    }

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

    /// A tree that exercises every input to a view's position and label:
    /// scroll offsets, subtree scale, translation, rotation, accessibility
    /// labels and roles, and unlabeled views several levels deep.
    fn varied_tree() -> ViewTree {
        use crate::Overflow;
        use crate::a11y::Role;

        let leaf = |w: f32| View::new().with_style(move |s| s.width(w).height(30.0));
        let rows = (0..6).map(|_| leaf(120.0));
        let scroller = View::new()
            .with_style(|mut s| {
                s.overflow = Overflow::Scroll;
                s.width = 200.0.into();
                s.height = 90.0.into();
                s.column()
            })
            .children(rows);
        let rotated = View::new()
            .with_style(|mut s| {
                s.rotation = 0.4;
                s.width = 60.0.into();
                s.height = 40.0.into();
                s
            })
            .child(leaf(20.0).child(leaf(10.0)));
        let panel = View::new()
            .with_style(|mut s| {
                s.subtree_scale = 1.5;
                s.translation = [12.0, 6.0];
                s = s.padding(Space::Px(4.0));
                s
            })
            .child(rotated)
            .child(leaf(40.0).label("Inner"));
        let root = View::new()
            .with_style(|s| {
                s.width(600.0)
                    .height(400.0)
                    .padding(Space::Px(8.0))
                    .column()
            })
            .child(leaf(80.0).role(Role::Heading { level: 2 }))
            .child(leaf(80.0).role(Role::Button).label("Save"))
            .child(panel)
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        let scroller = tree.root().child_views()[3].id();
        tree.set_scroll_offset_current(scroller, 0.0, -45.0);
        tree
    }

    /// Every node of a snapshot, depth first.
    fn nodes(snapshot: &WidgetSnapshot) -> Vec<&WidgetSnapshot> {
        let mut out = vec![snapshot];
        for child in &snapshot.children {
            out.extend(nodes(child));
        }
        out
    }

    #[test]
    fn snapshot_agrees_with_the_per_view_queries() {
        let mut tree = varied_tree();
        tree.set_transform(RenderTransform::with_offset(30.0, 20.0));
        let snapshot = tree.snapshot();
        let all = nodes(&snapshot);
        assert_eq!(all.len(), 15, "every view is in the snapshot");

        for node in all {
            let id = ViewId(node.id);
            let bounds = tree
                .get_rendered_bounds(id)
                .map(|r| tree.tree_transform_to_window(r))
                .map(|r| [r.x, r.y, r.width, r.height])
                .unwrap_or([0.0; 4]);
            assert_eq!(node.bounds, bounds, "bounds of {:?}", node.display_label);
            assert_eq!(
                Some(&node.display_label),
                tree.get_display_label(id).as_ref(),
                "label of view {}",
                node.id
            );
            assert_eq!(node.type_name, tree.get_type_name(id));
        }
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
        assert_eq!(deserialized.focused, None);
        assert!(
            !json.contains("\"focused\""),
            "focused: None must be omitted on the wire"
        );
    }

    #[test]
    fn widget_snapshot_focused_serde_and_abbreviate_type() {
        let mut snap = WidgetSnapshot {
            id: 7,
            type_name: "TextField".to_string(),
            focused: Some(true),
            ..Default::default()
        };
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"focused\":true"));
        let decoded: WidgetSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.focused, Some(true));

        // Missing `focused` field defaults to None for wire compatibility.
        snap.focused = None;
        let json_no_focused = serde_json::to_string(&snap).unwrap();
        assert!(!json_no_focused.contains("focused"));
        let decoded_none: WidgetSnapshot = serde_json::from_str(&json_no_focused).unwrap();
        assert_eq!(decoded_none.focused, None);

        assert_eq!(WidgetSnapshot::abbreviate_type("Container"), "Box");
        assert_eq!(WidgetSnapshot::abbreviate_type("TextField"), "Input");
        assert_eq!(WidgetSnapshot::abbreviate_type("Navigation"), "Nav");
        assert_eq!(WidgetSnapshot::abbreviate_type("ProgressBar"), "Progress");
        assert_eq!(WidgetSnapshot::abbreviate_type("RadioButton"), "Radio");
        assert_eq!(WidgetSnapshot::abbreviate_type("StaticText"), "Text");
        assert_eq!(WidgetSnapshot::abbreviate_type("Button"), "Button");
    }

    #[test]
    fn inspector_command_serializes() {
        let commands = vec![
            InspectorCommand::Highlight { id: 1 },
            InspectorCommand::Select { id: 2 },
            InspectorCommand::ClearSelection,
            InspectorCommand::RequestNodeStyle { id: 3 },
            InspectorCommand::SetProperty {
                id: 3,
                property: LiveProperty::Width(Dimension::Px(100.0)),
            },
            InspectorCommand::SetProperty {
                id: 3,
                property: LiveProperty::Background([0.2, 0.4, 0.8, 1.0]),
            },
            InspectorCommand::SetProperty {
                id: 3,
                property: LiveProperty::FlexDirection(FlexDirection::Column),
            },
            InspectorCommand::ClearProperty {
                id: 3,
                field: LivePropertyField::Width,
            },
            InspectorCommand::ClearAllProperties,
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

    // === Helper ===

    fn collect_ids(snapshot: &WidgetSnapshot, ids: &mut Vec<u64>) {
        ids.push(snapshot.id);
        for child in &snapshot.children {
            collect_ids(child, ids);
        }
    }
}
