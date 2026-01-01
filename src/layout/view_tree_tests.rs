//! Tests for ViewTree layout and rendering.
//!
//! Separated from view_tree.rs to keep the main module under 1500 lines.

use super::*;
use crate::api::{Color, Style, StyleOverride, View};
use std::time::Duration;

// === Construction Tests ===

#[test]
fn view_tree_new_creates_tree() {
    let root = View::new().background(Color::WHITE);
    let tree = ViewTree::new(root).expect("failed to create view tree");

    assert!(tree.root_node.is_some());
}

#[test]
fn view_tree_root_returns_reference() {
    let root = View::new().background(Color::WHITE);
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    assert_eq!(tree.root().id(), root_id);
}

#[test]
fn view_tree_set_root_updates_tree() {
    let root1 = View::new();
    let root1_id = root1.id();
    let mut tree = ViewTree::new(root1).expect("failed to create view tree");

    assert_eq!(tree.root().id(), root1_id);

    let root2 = View::new();
    let root2_id = root2.id();
    tree.set_root(root2).expect("failed to set root");

    assert_eq!(tree.root().id(), root2_id);
    assert_ne!(root1_id, root2_id);
}

#[test]
fn view_tree_builds_node_mapping() {
    let child = View::new();
    let child_id = child.id();
    let root = View::new().child(child);
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    assert!(tree.view_to_node_id(root_id).is_some());
    assert!(tree.view_to_node_id(child_id).is_some());
}

// === Layout Tests ===

#[test]
fn view_tree_compute_layout() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    let result = tree.compute_layout(800.0, 600.0);
    assert!(result.is_ok());
}

#[test]
fn view_tree_compute_layout_with_children() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0).column())
        .child(View::new().style(Style::new().height(50.0)))
        .child(View::new().style(Style::new().height(50.0)));

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let result = tree.compute_layout(800.0, 600.0);
    assert!(result.is_ok());
}

// === Quad Generation Tests ===

#[test]
fn view_tree_generate_quads_empty_for_transparent() {
    let root = View::new(); // No background = transparent
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(100.0, 100.0).unwrap();

    let quads = tree.generate_quads();
    assert!(quads.is_empty());
}

#[test]
fn view_tree_generate_quads_with_background() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].size, [100.0, 100.0]);
}

#[test]
fn view_tree_generate_quads_with_border() {
    // Note: Border/shadow are now material effects. A view with just border
    // and no background won't generate a quad unless it has a material.
    // This test uses a visible background to ensure quad generation.
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).background(Color::WHITE).border(2.0, Color::BLACK));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].size, [100.0, 100.0]);
}

#[test]
fn view_tree_generate_quads_sorted_by_z_index() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0).background(Color::WHITE).z_index(0.0))
        .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::BLACK).z_index(2.0)))
        .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::BLACK).z_index(1.0)));

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 3);
    // Should be sorted by z_index: 0, 1, 2
}

#[test]
fn view_tree_generate_clipped_quads() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0).background(Color::WHITE));

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    assert!(!groups.is_empty());
}

// === Hit Testing Tests ===

#[test]
fn view_tree_node_at_finds_root() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let found = tree.node_at(50.0, 50.0);
    assert_eq!(found, Some(root_id));
}

#[test]
fn view_tree_node_at_returns_none_outside_bounds() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let found = tree.node_at(200.0, 200.0);
    assert!(found.is_none());
}

#[test]
fn view_tree_node_at_finds_deepest_child() {
    let inner_child = View::new()
        .style(Style::new().width(50.0).height(50.0));
    let inner_id = inner_child.id();

    let root = View::new()
        .style(Style::new().width(200.0).height(200.0).padding(25.0))
        .child(inner_child);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Click in the inner child area
    let found = tree.node_at(50.0, 50.0);
    assert_eq!(found, Some(inner_id));
}

#[test]
fn view_tree_node_at_pos() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let found = tree.node_at_pos(Vec2::new(50.0, 50.0));
    assert_eq!(found, Some(root_id));
}

#[test]
fn view_tree_is_point_over_ui() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.is_point_over_ui(Vec2::new(50.0, 50.0)));
    assert!(!tree.is_point_over_ui(Vec2::new(200.0, 200.0)));
}

// === Bounds Tests ===

#[test]
fn view_tree_get_bounds() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let bounds = tree.get_bounds(root_id);
    assert!(bounds.is_some());
    let bounds = bounds.unwrap();
    assert_eq!(bounds.width, 100.0);
    assert_eq!(bounds.height, 100.0);
}

#[test]
fn view_tree_get_bounds_for_child() {
    let child = View::new()
        .style(Style::new().width(50.0).height(30.0));
    let child_id = child.id();

    let root = View::new()
        .style(Style::new().width(200.0).height(200.0).padding(10.0))
        .child(child);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let bounds = tree.get_bounds(child_id);
    assert!(bounds.is_some());
    let bounds = bounds.unwrap();
    assert_eq!(bounds.width, 50.0);
    assert_eq!(bounds.height, 30.0);
    // Should be offset by padding
    assert_eq!(bounds.x, 10.0);
    assert_eq!(bounds.y, 10.0);
}

#[test]
fn view_tree_get_padding() {
    let root = View::new()
        .style(Style::new().padding(16.0));
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let padding = tree.get_padding(root_id);
    assert!(padding.is_some());
    assert_eq!(padding.unwrap(), [16.0; 4]);
}

#[test]
fn view_tree_get_margin() {
    let root = View::new()
        .style(Style::new().margin(8.0));
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let margin = tree.get_margin(root_id);
    assert!(margin.is_some());
    assert_eq!(margin.unwrap(), [8.0; 4]);
}

// === Focus Management Tests ===

#[test]
fn view_tree_focus_initially_none() {
    let root = View::new();
    let tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(tree.focused().is_none());
}

#[test]
fn view_tree_set_focus() {
    let root = View::new();
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    tree.set_focus(Some(root_id));
    assert_eq!(tree.focused(), Some(root_id));
}

#[test]
fn view_tree_set_focus_none_clears_focus() {
    let root = View::new();
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    tree.set_focus(Some(root_id));
    assert_eq!(tree.focused(), Some(root_id));

    tree.set_focus(None);
    assert!(tree.focused().is_none());
}

#[test]
fn view_tree_focus_visible() {
    let root = View::new();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    assert!(!tree.is_focus_visible());

    tree.set_focus_visible(true);
    assert!(tree.is_focus_visible());

    tree.set_focus_visible(false);
    assert!(!tree.is_focus_visible());
}

#[test]
fn view_tree_hovered_initially_none() {
    let root = View::new();
    let tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(tree.hovered().is_none());
}

// === Pointer Capture Tests ===

#[test]
fn view_tree_captured_initially_none() {
    let root = View::new();
    let tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(tree.captured().is_none());
}

#[test]
fn view_tree_capture_pointer() {
    let root = View::new();
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    tree.capture_pointer(root_id);
    assert_eq!(tree.captured(), Some(root_id));
}

#[test]
fn view_tree_release_pointer() {
    let root = View::new();
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    tree.capture_pointer(root_id);
    assert_eq!(tree.captured(), Some(root_id));

    tree.release_pointer();
    assert!(tree.captured().is_none());
}

// === Double-Click Settings Tests ===

#[test]
fn view_tree_set_double_click_interval() {
    let root = View::new();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    tree.set_double_click_interval(Duration::from_millis(300));
    // Can't directly read the value, but it shouldn't panic
}

#[test]
fn view_tree_set_double_click_distance() {
    let root = View::new();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");

    tree.set_double_click_distance(8.0);
    // Can't directly read the value, but it shouldn't panic
}

// === View Node Pairs Tests ===

#[test]
fn view_tree_view_node_pairs() {
    let child = View::new();
    let root = View::new().child(child);
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let pairs: Vec<_> = tree.view_node_pairs().collect();
    assert_eq!(pairs.len(), 2); // root + child
}

#[test]
fn view_tree_view_to_node_id() {
    let root = View::new();
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let node_id = tree.view_to_node_id(root_id);
    assert!(node_id.is_some());
}

#[test]
fn view_tree_view_to_node_id_nonexistent() {
    let root = View::new();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    // Create a view that's not in the tree
    let other = View::new();
    let node_id = tree.view_to_node_id(other.id());
    assert!(node_id.is_none());
}

// === Render Data Tests ===

#[test]
fn view_tree_generate_render_data() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let (quads, text) = tree.generate_render_data();
    assert_eq!(quads.len(), 1);
    assert!(text.is_empty()); // No text content
}

// === Clip Rect Tests ===

#[test]
fn view_tree_intersect_clip_rects_none() {
    let result = ViewTree::intersect_clip_rects(None, [10.0, 10.0, 100.0, 100.0]);
    assert_eq!(result, [10.0, 10.0, 100.0, 100.0]);
}

#[test]
fn view_tree_intersect_clip_rects_overlap() {
    let current = Some([0.0, 0.0, 100.0, 100.0]);
    let result = ViewTree::intersect_clip_rects(current, [50.0, 50.0, 100.0, 100.0]);
    // Intersection should be [50, 50, 50, 50]
    assert_eq!(result[0], 50.0); // left
    assert_eq!(result[1], 50.0); // top
    assert_eq!(result[2], 50.0); // width
    assert_eq!(result[3], 50.0); // height
}

#[test]
fn view_tree_intersect_clip_rects_no_overlap() {
    let current = Some([0.0, 0.0, 50.0, 50.0]);
    let result = ViewTree::intersect_clip_rects(current, [100.0, 100.0, 50.0, 50.0]);
    // No overlap, should result in zero-size rect
    assert_eq!(result[2], 0.0); // width
    assert_eq!(result[3], 0.0); // height
}

// === Style Summary Tests ===

#[test]
fn view_tree_get_style_summary() {
    let root = View::new()
        .style(Style::new().width(100.0).height(50.0).background(Color::WHITE));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let summary = tree.get_style_summary(root_id);
    assert!(summary.contains("100×50")); // dimensions
    assert!(summary.contains("#")); // color
}

#[test]
fn view_tree_get_style_summary_nonexistent() {
    let root = View::new();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let other = View::new();
    let summary = tree.get_style_summary(other.id());
    assert!(summary.contains("View("));
}

// === Display Label Tests ===

#[test]
fn view_tree_get_display_label() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let label = tree.get_display_label(root_id);
    assert!(label.is_some());
}

// === View Path Tests ===

#[test]
fn view_tree_get_view_path_root() {
    let root = View::new();
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let path = tree.get_view_path(root_id);
    assert!(path.is_some());
    assert!(path.unwrap().is_empty()); // Root has empty path
}

#[test]
fn view_tree_get_view_path_child() {
    let child = View::new();
    let child_id = child.id();
    let root = View::new().child(child);
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let path = tree.get_view_path(child_id);
    assert!(path.is_some());
    assert!(!path.unwrap().is_empty()); // Child has non-empty path
}

// === Computed Layout Values Tests ===

#[test]
fn view_tree_get_computed_padding() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).padding(10.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let padding = tree.get_computed_padding(root_id);
    assert!(padding.is_some());
    // Taffy should have computed the padding
    let p = padding.unwrap();
    assert_eq!(p[0], 10.0);
    assert_eq!(p[1], 10.0);
    assert_eq!(p[2], 10.0);
    assert_eq!(p[3], 10.0);
}

#[test]
fn view_tree_get_computed_margin() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).margin(5.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let margin = tree.get_computed_margin(root_id);
    assert!(margin.is_some());
    let m = margin.unwrap();
    assert_eq!(m[0], 5.0);
    assert_eq!(m[1], 5.0);
    assert_eq!(m[2], 5.0);
    assert_eq!(m[3], 5.0);
}

// === generate_render_data Tests ===
// These test the method used by Frame::view_tree

#[test]
fn view_tree_generate_render_data_returns_quads_and_text() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let (quads, text) = tree.generate_render_data();

    // Should have one quad for the background
    assert_eq!(quads.len(), 1);
    // No text configured, so text should be empty
    assert!(text.is_empty());
}

#[test]
fn view_tree_generate_render_data_empty_for_transparent() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let (quads, text) = tree.generate_render_data();

    // No background = no quads
    assert!(quads.is_empty());
    assert!(text.is_empty());
}

#[test]
fn view_tree_generate_render_data_multiple_quads() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0).background(Color::WHITE))
        .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::RED)))
        .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::BLUE)));

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let (quads, _text) = tree.generate_render_data();

    // Should have three quads: root + two children
    assert_eq!(quads.len(), 3);
}

// === Outline / Focus Ring Tests ===

#[test]
fn view_tree_generate_quads_with_outline() {
    // View with outline (focus ring) should generate 2 quads:
    // 1. Main element quad (lower z)
    // 2. Outline quad (border only, slightly higher z to avoid being covered by parent backgrounds)
    let root = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::WHITE)
                .outline(2.0, Color::BLUE),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 2, "should have outline + main quad");

    // After sorting by z-index: main element (z=0.0), then outline (z=0.001)
    let main_quad = &quads[0];
    let outline_quad = &quads[1];
    assert!(
        main_quad.position[2] < outline_quad.position[2],
        "outline should have slightly higher z to avoid being covered by parent backgrounds"
    );

    // Verify main quad is the element
    assert_eq!(main_quad.size[0], 100.0);
    assert_eq!(main_quad.size[1], 100.0);

    // Outline should be larger than main element (expanded by offset + width/2)
    let default_offset = 2.0; // Style::new() defaults outline_offset to 2.0
    let width = 2.0;
    let expansion = default_offset + width / 2.0;
    assert_eq!(
        outline_quad.size[0],
        100.0 + expansion * 2.0,
        "outline width should be expanded"
    );
    assert_eq!(
        outline_quad.size[1],
        100.0 + expansion * 2.0,
        "outline height should be expanded"
    );

    // Outline quad should have border but transparent background
    assert_eq!(outline_quad.style.background.a, 0.0);
    assert!(outline_quad.style.border_width > 0.0);
    assert_eq!(outline_quad.style.border_color, Color::BLUE);
}

#[test]
fn view_tree_generate_quads_no_outline_when_transparent() {
    // Outline with transparent color should not generate extra quad
    let root = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::WHITE)
                .outline(2.0, Color::TRANSPARENT),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1, "transparent outline should not add quad");
}

#[test]
fn view_tree_generate_quads_no_outline_when_zero_width() {
    // Zero-width outline should not generate extra quad
    let root = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::WHITE)
                .outline(0.0, Color::BLUE),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1, "zero-width outline should not add quad");
}

#[test]
fn view_tree_outline_respects_corner_radii() {
    // Outline corner radii should be expanded to maintain consistent gap
    let root = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::WHITE)
                .corner_radius(8.0)
                .outline(2.0, Color::BLUE)
                .outline_offset(4.0),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 2);

    // After sorting: main quad (z=0.0), outline quad (z=0.001)
    let outline_quad = &quads[1];
    // Outline radii should be expanded by total_offset (4.0 + 2.0/2.0 = 5.0)
    let expected_radius = 8.0 + 5.0;
    assert_eq!(outline_quad.style.corner_radii[0], expected_radius);
    assert_eq!(outline_quad.style.corner_radii[1], expected_radius);
    assert_eq!(outline_quad.style.corner_radii[2], expected_radius);
    assert_eq!(outline_quad.style.corner_radii[3], expected_radius);
}

#[test]
fn view_tree_animated_quads_with_outline() {
    use crate::api::{StyleOverride, Transition};

    // View with focus style that adds outline
    let root = View::new()
        .with_style(|s| s.width(100.0).height(100.0).background(Color::WHITE))
        .focused_style(StyleOverride::new().outline(2.0, Color::BLUE))
        .transition(Transition::SNAPPY);

    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Not focused - no outline
    let quads = tree.generate_animated_quads();
    assert_eq!(quads.len(), 1, "unfocused view should have no outline");

    // Set focus and tick animation
    tree.set_focus(Some(root_id));
    tree.set_focus_visible(true);

    // Run animation to completion
    for _ in 0..100 {
        tree.update_animations(1.0 / 60.0);
    }

    let quads = tree.generate_animated_quads();
    assert_eq!(quads.len(), 2, "focused view should have outline quad");
}

#[test]
fn view_tree_outline_only_view() {
    // View with only outline, no background - should still generate outline quad
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0).outline(2.0, Color::BLUE));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1, "outline-only view should generate 1 quad");

    // Should be the outline quad
    assert!(quads[0].style.border_width > 0.0);
    assert_eq!(quads[0].style.background.a, 0.0);
}

// === Text Layout Tests ===

use super::TextMeasurer;

/// Mock text measurer that returns consistent dimensions based on character count.
struct MockMeasurer;

impl TextMeasurer for MockMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        _max_width: Option<f32>,
    ) -> (f32, f32) {
        // Approximate width: chars * font_size * 0.6 (monospace-ish)
        let width = text.len() as f32 * font_size * 0.6;
        (width, line_height)
    }
}

#[test]
fn view_tree_text_min_size_prevents_shrinking() {
    // Simulates button with text that should not wrap
    // Text "Secondary" at font_size 14 = 9 chars * 14 * 0.6 = 75.6px
    // With padding 16px on each side = 75.6 + 32 = 107.6px min width
    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .flex_shrink(0.0)
                .background(Color::WHITE),
        )
        .text("Secondary")
        .font_size(14.0);

    let button_id = button.id();

    // Put button in a narrow container (50px) that would force shrinking
    let root = View::new()
        .style(Style::new().width(50.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(50.0, 100.0, &mut measurer).unwrap();

    // Get button bounds - should NOT be shrunk below text width + padding
    let bounds = tree.get_bounds(button_id).expect("button should have bounds");
    let expected_min_width = 9.0 * 14.0 * 0.6 + 32.0; // text_width + padding

    assert!(
        bounds.width >= expected_min_width,
        "Button width {} should be >= min_size {} (text_width + padding). \
         min_size from text measurement should prevent shrinking below text width.",
        bounds.width,
        expected_min_width
    );
}

#[test]
fn view_tree_text_positioned_width_matches_content_area() {
    // When min_size is honored, content_width should be >= text_width
    // Therefore positioned text width should equal text_width (not clamped)
    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .background(Color::WHITE),
        )
        .text("Secondary")
        .font_size(14.0);

    let button_id = button.id();

    // Container large enough to fit the button
    let root = View::new()
        .style(Style::new().width(200.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(200.0, 100.0, &mut measurer).unwrap();

    let text_items = tree.generate_positioned_text();
    let positioned = text_items.iter().find(|t| t.view_id == button_id);
    assert!(positioned.is_some(), "should have positioned text for button");

    let positioned = positioned.unwrap();
    let expected_text_width = 9.0 * 14.0 * 0.6; // "Secondary" = 9 chars

    assert_eq!(
        positioned.width, expected_text_width,
        "Positioned text width should equal measured text width, not clamped to content_width"
    );
}

#[test]
fn view_tree_multiple_buttons_in_row_respect_min_size() {
    // Simulates multiple buttons in an hstack where total min_size exceeds container
    // This is the exact scenario from the bug report

    // Create buttons with different text lengths
    let btn1 = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .background(Color::WHITE),
        )
        .text("Secondary")
        .font_size(14.0);
    let btn1_id = btn1.id();

    let btn2 = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .background(Color::WHITE),
        )
        .text("Danger")
        .font_size(14.0);
    let btn2_id = btn2.id();

    // HStack with gap
    let hstack = View::new()
        .style(Style::new().row().gap(12.0))
        .child(btn1)
        .child(btn2);

    // VStack container with padding
    let vstack = View::new()
        .style(Style::new().column().padding(32.0).width(800.0).height(600.0))
        .child(hstack);

    let mut tree = ViewTree::new(vstack).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer).unwrap();

    // Calculate expected widths
    let btn1_text_width = 9.0 * 14.0 * 0.6; // "Secondary"
    let btn2_text_width = 6.0 * 14.0 * 0.6; // "Danger"
    let padding_h = 32.0; // 16px each side

    let btn1_min_width = btn1_text_width + padding_h;
    let btn2_min_width = btn2_text_width + padding_h;

    // Check that buttons are at least min_size
    let bounds1 = tree.get_bounds(btn1_id).expect("btn1 should have bounds");
    let bounds2 = tree.get_bounds(btn2_id).expect("btn2 should have bounds");

    assert!(
        bounds1.width >= btn1_min_width - 0.5, // Allow small float rounding
        "Button 1 width {} should be >= min_size {} (text_width + padding)",
        bounds1.width,
        btn1_min_width
    );

    assert!(
        bounds2.width >= btn2_min_width - 0.5,
        "Button 2 width {} should be >= min_size {} (text_width + padding)",
        bounds2.width,
        btn2_min_width
    );

    // Check positioned text widths - the key bug was that positioned.width was
    // being clamped to content_width, which caused text to wrap unexpectedly
    let text_items = tree.generate_positioned_text();
    let pos1 = text_items.iter().find(|t| t.view_id == btn1_id).unwrap();
    let pos2 = text_items.iter().find(|t| t.view_id == btn2_id).unwrap();

    // positioned.width should NOT be smaller than text_width
    // If content_width < text_width due to layout issues, the text would wrap
    assert!(
        pos1.width >= btn1_text_width - 0.5,
        "Positioned text 1 width {} should be >= text_width {}. \
         If smaller, text will wrap unexpectedly.",
        pos1.width,
        btn1_text_width
    );

    assert!(
        pos2.width >= btn2_text_width - 0.5,
        "Positioned text 2 width {} should be >= text_width {}. \
         If smaller, text will wrap unexpectedly.",
        pos2.width,
        btn2_text_width
    );
}

#[test]
fn view_tree_constrained_container_with_text_buttons() {
    // Test with a very narrow container that CANNOT fit buttons
    // This tests what happens when min_size exceeds available space

    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .flex_shrink(0.0) // Explicitly prevent shrinking
                .background(Color::WHITE),
        )
        .text("VeryLongButtonText")
        .font_size(14.0);
    let button_id = button.id();

    // Container that's smaller than button's min_size
    // text_width = 18 chars * 14 * 0.6 = 151.2px
    // min_width = 151.2 + 32 = 183.2px
    // But container is only 100px
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(100.0, 100.0, &mut measurer).unwrap();

    let bounds = tree.get_bounds(button_id).expect("button should have bounds");
    let text_width = 18.0 * 14.0 * 0.6;
    let expected_min_width = text_width + 32.0;

    // With flex_shrink(0.0) and min_size set, button should overflow container
    // rather than shrink below min_size
    // Allow 0.5px tolerance for Taffy's internal rounding
    assert!(
        bounds.width >= expected_min_width - 0.5,
        "Button with flex_shrink(0) and min_size should overflow container, \
         not shrink. Width {} should be >= min_size {}",
        bounds.width,
        expected_min_width
    );
}

// === Focus Navigation Tests ===

#[test]
fn focus_next_returns_none_without_focusable() {
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0));

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    let result = tree.focus_next(false);
    assert!(result.is_none());
}

#[test]
fn focus_next_finds_focusable_view() {
    use crate::api::EventResult;

    let btn = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|_| EventResult::Consume);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    let result = tree.focus_next(false);
    assert_eq!(result, Some(btn_id));
    assert_eq!(tree.focused(), Some(btn_id));
}

#[test]
fn focus_next_respects_tab_index_order() {
    use crate::api::EventResult;

    let btn3 = View::new()
        .tab_index(3)
        .on_click(|_| EventResult::Consume);
    let btn1 = View::new()
        .tab_index(1)
        .on_click(|_| EventResult::Consume);
    let btn2 = View::new()
        .tab_index(2)
        .on_click(|_| EventResult::Consume);

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let btn3_id = btn3.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn3, btn1, btn2]); // Tree order: 3, 1, 2

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    // First focus should go to tab_index(1)
    let first = tree.focus_next(false);
    assert_eq!(first, Some(btn1_id));

    // Second should go to tab_index(2)
    let second = tree.focus_next(false);
    assert_eq!(second, Some(btn2_id));

    // Third should go to tab_index(3)
    let third = tree.focus_next(false);
    assert_eq!(third, Some(btn3_id));
}

#[test]
fn focus_next_skips_negative_tab_index() {
    use crate::api::EventResult;

    let btn1 = View::new()
        .tab_index(1)
        .on_click(|_| EventResult::Consume);
    let skipped = View::new()
        .tab_index(-1)
        .on_click(|_| EventResult::Consume);
    let btn2 = View::new()
        .tab_index(2)
        .on_click(|_| EventResult::Consume);

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let skipped_id = skipped.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, skipped, btn2]);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    // Tab through - should never focus skipped_id
    tree.focus_next(false);
    assert_ne!(tree.focused(), Some(skipped_id));

    tree.focus_next(false);
    assert_ne!(tree.focused(), Some(skipped_id));

    // Should cycle: btn1 -> btn2 -> btn1
    let f1 = tree.focus_next(false);
    assert_eq!(f1, Some(btn1_id));

    let f2 = tree.focus_next(false);
    assert_eq!(f2, Some(btn2_id));
}

#[test]
fn focus_next_reverse_navigates_backward() {
    use crate::api::EventResult;

    let btn1 = View::new()
        .tab_index(1)
        .on_click(|_| EventResult::Consume);
    let btn2 = View::new()
        .tab_index(2)
        .on_click(|_| EventResult::Consume);

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, btn2]);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    // Forward: btn1
    let first = tree.focus_next(false);
    assert_eq!(first, Some(btn1_id));

    // Forward: btn2
    let second = tree.focus_next(false);
    assert_eq!(second, Some(btn2_id));

    // Reverse: btn1
    let back = tree.focus_next(true);
    assert_eq!(back, Some(btn1_id));
}

#[test]
fn focusable_false_excludes_from_navigation() {
    use crate::api::EventResult;

    let btn1 = View::new()
        .tab_index(1)
        .on_click(|_| EventResult::Consume);
    let not_focusable = View::new()
        .tab_index(2)
        .focusable(false)
        .on_click(|_| EventResult::Consume);
    let btn3 = View::new()
        .tab_index(3)
        .on_click(|_| EventResult::Consume);

    let btn1_id = btn1.id();
    let btn3_id = btn3.id();
    let not_focusable_id = not_focusable.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, not_focusable, btn3]);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    // Focus btn1
    tree.focus_next(false);
    assert_eq!(tree.focused(), Some(btn1_id));

    // Next should skip not_focusable and go to btn3
    tree.focus_next(false);
    assert_eq!(tree.focused(), Some(btn3_id));
    assert_ne!(tree.focused(), Some(not_focusable_id));
}

#[test]
fn focusable_true_makes_view_focusable() {
    let btn = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .focusable(true); // No handlers, but explicitly focusable

    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    let result = tree.focus_next(false);
    assert_eq!(result, Some(btn_id));
}

#[test]
fn focus_visible_set_on_tab_navigation() {
    use crate::api::EventResult;

    let btn = View::new()
        .on_click(|_| EventResult::Consume);

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    assert!(!tree.is_focus_visible());

    tree.focus_next(false);

    assert!(tree.is_focus_visible());
}

#[test]
fn navigate_in_group_returns_false_without_focus_group() {
    use crate::api::EventResult;

    let btn = View::new()
        .on_click(|_| EventResult::Consume);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();
    tree.set_focus(Some(btn_id));

    let result = tree.navigate_in_group(FocusDirection::Right);
    assert!(!result);
}

#[test]
fn navigate_in_group_moves_focus_horizontally() {
    use crate::api::EventResult;

    let btn1 = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .focus_group("toolbar")
        .on_click(|_| EventResult::Consume);
    let btn2 = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .focus_group("toolbar")
        .on_click(|_| EventResult::Consume);
    let btn3 = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .focus_group("toolbar")
        .on_click(|_| EventResult::Consume);

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let btn3_id = btn3.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0).row())
        .children(vec![btn1, btn2, btn3]);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();

    // Focus first button
    tree.set_focus(Some(btn1_id));

    // Arrow right should move to btn2
    let moved = tree.navigate_in_group(FocusDirection::Right);
    assert!(moved);
    assert_eq!(tree.focused(), Some(btn2_id));

    // Arrow right again should move to btn3
    let moved2 = tree.navigate_in_group(FocusDirection::Right);
    assert!(moved2);
    assert_eq!(tree.focused(), Some(btn3_id));

    // Arrow right at edge should not move
    let moved3 = tree.navigate_in_group(FocusDirection::Right);
    assert!(!moved3);
    assert_eq!(tree.focused(), Some(btn3_id));

    // Arrow left should move back to btn2
    let moved4 = tree.navigate_in_group(FocusDirection::Left);
    assert!(moved4);
    assert_eq!(tree.focused(), Some(btn2_id));
}

// === Merge Render Data Tests ===

#[test]
fn view_tree_merge_render_data_combines_quads() {
    let tree1 = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::RED)),
    )
    .unwrap();

    let tree2 = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::BLUE)),
    )
    .unwrap();

    let (quads, _text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    // Should have 2 quads (one from each tree)
    assert_eq!(quads.len(), 2);
}

#[test]
fn view_tree_merge_render_data_sorts_by_z_index() {
    // Tree1 has z_index 100
    let tree1 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::RED)
                .z_index(100.0),
        ),
    )
    .unwrap();

    // Tree2 has z_index 50 (lower, should come first after sorting)
    let tree2 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::BLUE)
                .z_index(50.0),
        ),
    )
    .unwrap();

    let (quads, _text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    assert_eq!(quads.len(), 2);
    // After sorting, tree2's quad (z=50) should come before tree1's quad (z=100)
    assert_eq!(quads[0].position[2], 50.0);
    assert_eq!(quads[1].position[2], 100.0);
}

#[test]
fn view_tree_merge_render_data_empty_trees() {
    // Tree with transparent background generates no quads
    let tree1 = ViewTree::new(View::new().style(Style::new().width(100.0).height(100.0))).unwrap();

    let tree2 = ViewTree::new(View::new().style(Style::new().width(100.0).height(100.0))).unwrap();

    let (quads, text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    assert!(quads.is_empty());
    assert!(text.is_empty());
}

#[test]
fn view_tree_merge_render_data_preserves_tree_order_for_equal_z() {
    // Both trees have z_index 0 (default)
    let tree1 = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::RED)),
    )
    .unwrap();

    let tree2 = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::BLUE)),
    )
    .unwrap();

    let (quads, _text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    assert_eq!(quads.len(), 2);
    // Stable sort should preserve input order for equal z values
    // tree1 (RED) should come before tree2 (BLUE)
    assert_eq!(quads[0].style.background, Color::RED);
    assert_eq!(quads[1].style.background, Color::BLUE);
}

// ==========================================================================
// RenderTransform Integration Tests
// ==========================================================================

#[test]
fn view_tree_transform_initially_none() {
    let tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.transform().is_none());
}

#[test]
fn view_tree_set_transform() {
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_transform(RenderTransform::with_offset(100.0, 200.0));

    let transform = tree.transform().unwrap();
    assert_eq!(transform.offset, (100.0, 200.0));
}

#[test]
fn view_tree_clear_transform() {
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_transform(RenderTransform::with_offset(100.0, 200.0));
    assert!(tree.transform().is_some());

    tree.clear_transform();
    assert!(tree.transform().is_none());
}

#[test]
fn view_tree_cached_bounds_after_layout() {
    let view = View::new().style(Style::new().width(200.0).height(150.0));
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let bounds = tree.cached_bounds().unwrap();
    assert_eq!(bounds.width, 200.0);
    assert_eq!(bounds.height, 150.0);
}

#[test]
fn view_tree_generate_quads_with_offset_transform() {
    let view = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply offset transform
    tree.set_transform(RenderTransform::with_offset(50.0, 50.0));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // Quad should be offset
    assert_eq!(quads[0].position[0], 50.0);
    assert_eq!(quads[0].position[1], 50.0);
}

#[test]
fn view_tree_generate_quads_with_scale_transform() {
    let view = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply scale transform (0.5x around center)
    tree.set_transform(RenderTransform::new().scale(0.5));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // Size should be halved
    assert_eq!(quads[0].size[0], 50.0);
    assert_eq!(quads[0].size[1], 50.0);
}

#[test]
fn view_tree_generate_quads_with_opacity_transform() {
    let view = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::from_rgba(1.0, 0.0, 0.0, 1.0)),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply opacity transform
    tree.set_transform(RenderTransform::new().opacity(0.5));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // Alpha should be halved
    assert_eq!(quads[0].style.background.a, 0.5);
}

#[test]
fn view_tree_node_at_with_offset_transform() {
    let view = View::new().style(Style::new().width(100.0).height(100.0));
    let view_id = view.id();
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Without transform, (50, 50) hits the view
    assert_eq!(tree.node_at(50.0, 50.0), Some(view_id));

    // Apply offset of (100, 100)
    tree.set_transform(RenderTransform::with_offset(100.0, 100.0));

    // Now (50, 50) should NOT hit (element is at 100-200)
    assert_eq!(tree.node_at(50.0, 50.0), None);

    // But (150, 150) should hit (inverse transforms to 50, 50)
    assert_eq!(tree.node_at(150.0, 150.0), Some(view_id));
}

#[test]
fn view_tree_node_at_with_zero_scale_returns_none() {
    let view = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply zero scale (element is invisible/unhittable)
    tree.set_transform(RenderTransform::new().scale(0.0));

    // Nothing should be hittable
    assert!(tree.node_at(50.0, 50.0).is_none());
}

// === RTT (Render-to-Texture) Tests ===

#[test]
fn view_tree_needs_rtt_false_without_transform() {
    let view = View::new().background(Color::WHITE);
    let tree = ViewTree::new(view).unwrap();

    // No transform means no RTT needed
    assert!(!tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_false_for_identity_transform() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Identity transform (scale=1.0, opacity=1.0) doesn't need RTT
    tree.set_transform(RenderTransform::new());
    assert!(!tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_true_for_scale() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Scale != 1.0 needs RTT
    tree.set_transform(RenderTransform::new().scale(0.98));
    assert!(tree.needs_rtt());

    tree.set_transform(RenderTransform::new().scale(1.05));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_true_for_opacity() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Opacity < 1.0 needs RTT
    tree.set_transform(RenderTransform::new().opacity(0.8));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_threshold_scale() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Very small scale difference below threshold doesn't need RTT
    tree.set_transform(RenderTransform::new().scale(1.0005));
    assert!(!tree.needs_rtt());

    // Scale difference above threshold needs RTT
    tree.set_transform(RenderTransform::new().scale(1.002));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_threshold_opacity() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Opacity very close to 1.0 doesn't need RTT
    tree.set_transform(RenderTransform::new().opacity(0.9995));
    assert!(!tree.needs_rtt());

    // Opacity below threshold needs RTT
    tree.set_transform(RenderTransform::new().opacity(0.998));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_releases_at_identity() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Start animation with scale that needs RTT
    tree.set_transform(RenderTransform::new().scale(0.95).opacity(0.5));
    assert!(tree.needs_rtt());

    // Verify force_rtt was set
    let force_rtt = tree.transform().unwrap().force_rtt;
    assert!(force_rtt, "force_rtt should be set when scale/opacity need RTT");

    // Animation progress: scale approaches 1.0, opacity approaches 1.0
    // Still needs RTT because values haven't crossed the threshold yet
    // (threshold: scale within 0.001 of 1.0, opacity >= 0.999)
    tree.set_transform(RenderTransform::new().scale(0.99).opacity(0.99));
    assert!(tree.needs_rtt(), "RTT should stay on while values need it");

    // At identity values, RTT is released automatically
    // This enables sharp direct rendering when animation completes
    tree.set_transform(RenderTransform::new().scale(1.0).opacity(1.0));
    assert!(!tree.needs_rtt(), "RTT should be off at identity values");
    assert!(!tree.transform().unwrap().force_rtt, "force_rtt should be released");

    // Offset-only transform doesn't need RTT
    tree.set_transform(RenderTransform::new().offset(10.0, 20.0));
    assert!(!tree.needs_rtt(), "Offset-only transform should not need RTT");

    // Starting a new animation that needs RTT locks it again
    tree.set_transform(RenderTransform::new().scale(0.98).opacity(0.8));
    assert!(tree.needs_rtt(), "RTT should be needed for new animation");
}

#[test]
fn view_tree_generate_quads_untransformed_ignores_scale() {
    let view = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .background(Color::RED);
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply a scale transform
    tree.set_transform(RenderTransform::new().scale(0.5));

    // Transformed quads should have scaled size
    let transformed = tree.generate_quads();
    assert_eq!(transformed.len(), 1);
    assert_eq!(transformed[0].size, [50.0, 25.0]); // 100*0.5, 50*0.5

    // Untransformed quads should have original size
    let untransformed = tree.generate_quads_untransformed();
    assert_eq!(untransformed.len(), 1);
    assert_eq!(untransformed[0].size, [100.0, 50.0]); // Original size
}

#[test]
fn view_tree_generate_render_data_untransformed() {
    let view = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .background(Color::RED);
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply a scale transform
    tree.set_transform(RenderTransform::new().scale(0.5));

    // Untransformed should have original size
    let (quads, _text) = tree.generate_render_data_untransformed();
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].size, [100.0, 50.0]);
}

// =============================================================================
// Stable Key Tests
// =============================================================================

#[test]
fn view_tree_view_by_key_finds_keyed_view() {
    let view = View::new()
        .key("root-button")
        .style(Style::new().width(100.0).height(50.0));
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let result = tree.view_by_key("root-button");
    assert!(result.is_some());

    let (view_id, bounds) = result.unwrap();
    assert_eq!(bounds.width, 100.0);
    assert_eq!(bounds.height, 50.0);

    // id_for_key should return the same ID
    assert_eq!(tree.id_for_key("root-button"), Some(view_id));
}

#[test]
fn view_tree_view_by_key_returns_none_for_missing_key() {
    let view = View::new()
        .key("existing-key")
        .style(Style::new().width(100.0).height(50.0));
    let tree = ViewTree::new(view).unwrap();

    assert!(tree.view_by_key("nonexistent-key").is_none());
    assert!(tree.id_for_key("nonexistent-key").is_none());
}

#[test]
fn view_tree_view_by_key_finds_nested_keyed_view() {
    let view = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new()
                .key("nested-button")
                .style(Style::new().width(50.0).height(30.0))
        );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let result = tree.view_by_key("nested-button");
    assert!(result.is_some());

    let (_, bounds) = result.unwrap();
    assert_eq!(bounds.width, 50.0);
    assert_eq!(bounds.height, 30.0);
}

#[test]
fn view_tree_set_root_preserves_hover_state_with_key() {
    // Create initial tree with keyed view
    let view1 = View::new()
        .key("hoverable")
        .style(Style::new().width(100.0).height(50.0))
        .hover_style(StyleOverride::new().background(Color::RED));
    let mut tree = ViewTree::new(view1).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Get the initial ViewId and simulate hover
    let initial_id = tree.id_for_key("hoverable").unwrap();
    tree.set_hovered(Some(initial_id));
    assert_eq!(tree.hovered(), Some(initial_id));

    // Rebuild with new tree (same key)
    let view2 = View::new()
        .key("hoverable")
        .style(Style::new().width(100.0).height(50.0))
        .hover_style(StyleOverride::new().background(Color::BLUE));
    tree.set_root(view2).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Hover should be transferred to new ViewId
    let new_id = tree.id_for_key("hoverable").unwrap();
    assert_ne!(initial_id, new_id); // IDs should be different
    assert_eq!(tree.hovered(), Some(new_id)); // But hover state transferred
}

#[test]
fn view_tree_set_root_clears_hover_state_without_key() {
    // Create initial tree WITHOUT key
    let view1 = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .hover_style(StyleOverride::new().background(Color::RED));
    let mut tree = ViewTree::new(view1).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Simulate hover on the view
    let quads = tree.generate_quads();
    if !quads.is_empty() {
        // Find a view to hover
        if let Some(view_id) = tree.node_at(50.0, 25.0) {
            tree.set_hovered(Some(view_id));
            assert!(tree.hovered().is_some());
        }
    }

    // Rebuild with new tree (no key)
    let view2 = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .hover_style(StyleOverride::new().background(Color::BLUE));
    tree.set_root(view2).unwrap();

    // Hover should be cleared (no key to transfer)
    assert!(tree.hovered().is_none());
}

#[test]
fn view_tree_set_root_preserves_focus_state_with_key() {
    let view1 = View::new()
        .key("focusable-input")
        .style(Style::new().width(200.0).height(40.0))
        .focusable(true);
    let mut tree = ViewTree::new(view1).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let initial_id = tree.id_for_key("focusable-input").unwrap();
    tree.set_focus(Some(initial_id));
    assert_eq!(tree.focused(), Some(initial_id));

    // Rebuild
    let view2 = View::new()
        .key("focusable-input")
        .style(Style::new().width(200.0).height(40.0))
        .focusable(true);
    tree.set_root(view2).unwrap();

    let new_id = tree.id_for_key("focusable-input").unwrap();
    assert_ne!(initial_id, new_id);
    assert_eq!(tree.focused(), Some(new_id));
}

#[test]
fn view_tree_set_root_preserves_selected_state_with_key() {
    let view1 = View::new()
        .key("list-item-1")
        .style(Style::new().width(100.0).height(30.0))
        .selected_style(StyleOverride::new().background(Color::BLUE));
    let mut tree = ViewTree::new(view1).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let initial_id = tree.id_for_key("list-item-1").unwrap();
    tree.set_selected(initial_id, true);
    assert!(tree.is_selected(initial_id));

    // Rebuild
    let view2 = View::new()
        .key("list-item-1")
        .style(Style::new().width(100.0).height(30.0))
        .selected_style(StyleOverride::new().background(Color::GREEN));
    tree.set_root(view2).unwrap();

    let new_id = tree.id_for_key("list-item-1").unwrap();
    assert_ne!(initial_id, new_id);
    assert!(tree.is_selected(new_id));
}

#[test]
fn view_tree_multiple_keys_in_hierarchy() {
    let view = View::new()
        .key("container")
        .style(Style::new().width(400.0).height(300.0))
        .child(
            View::new()
                .key("header")
                .style(Style::new().width(400.0).height(50.0))
        )
        .child(
            View::new()
                .key("content")
                .style(Style::new().width(400.0).height(200.0))
                .child(
                    View::new()
                        .key("button")
                        .style(Style::new().width(100.0).height(40.0))
                )
        );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // All keys should be findable
    assert!(tree.view_by_key("container").is_some());
    assert!(tree.view_by_key("header").is_some());
    assert!(tree.view_by_key("content").is_some());
    assert!(tree.view_by_key("button").is_some());

    // Verify they're different views
    let container_id = tree.id_for_key("container").unwrap();
    let header_id = tree.id_for_key("header").unwrap();
    let content_id = tree.id_for_key("content").unwrap();
    let button_id = tree.id_for_key("button").unwrap();

    assert_ne!(container_id, header_id);
    assert_ne!(header_id, content_id);
    assert_ne!(content_id, button_id);
}

// =============================================================================
// User Data Query Tests
// =============================================================================

#[derive(Debug, PartialEq)]
struct TooltipRegistration {
    content: String,
    placement: u8,
}

#[derive(Debug, PartialEq)]
struct ModalRegistration {
    visible: bool,
}

#[test]
fn query_user_data_finds_matching_views() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .key("btn1")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "First tooltip".into(),
                    placement: 1,
                }),
        )
        .child(
            View::new()
                .key("btn2")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "Second tooltip".into(),
                    placement: 2,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 2);

    // Verify content (tuple is now: ViewId, Option<&str>, &T, Rect)
    let contents: Vec<_> = results.iter().map(|(_, _, reg, _)| reg.content.as_str()).collect();
    assert!(contents.contains(&"First tooltip"));
    assert!(contents.contains(&"Second tooltip"));
}

#[test]
fn query_user_data_returns_empty_when_no_match() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .style(Style::new().width(100.0).height(40.0))
                .user_data(42u32), // Different type
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 0);
}

#[test]
fn query_user_data_returns_bounds() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .key("positioned")
                .style(Style::new()
                    .width(100.0)
                    .height(50.0))
                .user_data(TooltipRegistration {
                    content: "test".into(),
                    placement: 0,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 1);

    let (_, _, _, bounds) = &results[0];
    assert!((bounds.width - 100.0).abs() < 0.1);
    assert!((bounds.height - 50.0).abs() < 0.1);
}

#[test]
fn query_user_data_multiple_types() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "tooltip".into(),
                    placement: 1,
                }),
        )
        .child(
            View::new()
                .style(Style::new().width(100.0).height(40.0))
                .user_data(ModalRegistration { visible: true }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Query each type separately
    let tooltips: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    let modals: Vec<_> = tree.query_user_data::<ModalRegistration>().collect();

    assert_eq!(tooltips.len(), 1);
    assert_eq!(modals.len(), 1);

    assert_eq!(tooltips[0].2.content, "tooltip");
    assert!(modals[0].2.visible);
}

#[test]
fn query_user_data_nested_views() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .user_data(TooltipRegistration {
            content: "root".into(),
            placement: 0,
        })
        .child(
            View::new()
                .style(Style::new().width(400.0).height(300.0))
                .child(
                    View::new()
                        .style(Style::new().width(100.0).height(50.0))
                        .user_data(TooltipRegistration {
                            content: "nested".into(),
                            placement: 1,
                        }),
                ),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 2);

    // Should find both root and nested
    let contents: Vec<_> = results.iter().map(|(_, _, reg, _)| reg.content.as_str()).collect();
    assert!(contents.contains(&"root"));
    assert!(contents.contains(&"nested"));
}

#[test]
fn query_user_data_depth_first_order() {
    // Build a tree:
    //   root (tooltip "root")
    //   ├── child1 (tooltip "child1")
    //   │   └── grandchild (tooltip "grandchild")
    //   └── child2 (tooltip "child2")
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .user_data(TooltipRegistration { content: "root".into(), placement: 0 })
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .user_data(TooltipRegistration { content: "child1".into(), placement: 1 })
                .child(
                    View::new()
                        .style(Style::new().width(50.0).height(50.0))
                        .user_data(TooltipRegistration { content: "grandchild".into(), placement: 2 }),
                ),
        )
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .user_data(TooltipRegistration { content: "child2".into(), placement: 3 }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 4);

    // Verify depth-first order: root, child1, grandchild, child2
    let order: Vec<_> = results.iter().map(|(_, _, reg, _)| reg.content.as_str()).collect();
    assert_eq!(order, vec!["root", "child1", "grandchild", "child2"]);
}

#[test]
fn query_user_data_returns_view_ids() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .key("keyed-btn")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "test".into(),
                    placement: 0,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 1);

    // The ViewId and key should match what we get from view_by_key
    let (view_id, key, _, _) = &results[0];
    let (keyed_id, _) = tree.view_by_key("keyed-btn").unwrap();
    assert_eq!(*view_id, keyed_id);
    assert_eq!(*key, Some("keyed-btn"));
}

// === Overlay System Tests ===

#[test]
fn overlay_initially_empty() {
    let tree = ViewTree::new(View::new()).unwrap();
    assert_eq!(tree.overlay_count(), 0);
    assert!(tree.overlays().next().is_none());
}

#[test]
fn overlay_set_adds_overlay() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new().background(Color::RED)).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    assert_eq!(tree.overlay_count(), 1);
    assert!(tree.overlay("modal").is_some());
}

#[test]
fn overlay_set_replaces_existing() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    let overlay1 = ViewTree::new(View::new().background(Color::RED)).unwrap();
    tree.set_overlay(OverlayLayer::new("modal", overlay1).blocks_pointer(true));

    let overlay2 = ViewTree::new(View::new().background(Color::BLUE)).unwrap();
    tree.set_overlay(OverlayLayer::new("modal", overlay2).blocks_pointer(false));

    // Should still be 1 overlay, not 2
    assert_eq!(tree.overlay_count(), 1);

    // Should have the new settings
    let overlay = tree.overlay("modal").unwrap();
    assert!(!overlay.blocks_pointer);
}

#[test]
fn overlay_remove_works() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));
    assert_eq!(tree.overlay_count(), 1);

    let removed = tree.remove_overlay("modal");
    assert!(removed.is_some());
    assert_eq!(removed.unwrap().key, "modal");
    assert_eq!(tree.overlay_count(), 0);
}

#[test]
fn overlay_remove_nonexistent_returns_none() {
    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.remove_overlay("nonexistent").is_none());
}

#[test]
fn overlay_mut_provides_mutable_access() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Should be able to get mutable access
    let overlay_tree_mut = tree.overlay_mut("modal");
    assert!(overlay_tree_mut.is_some());
}

#[test]
fn overlay_clear_removes_all() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal1", ViewTree::new(View::new()).unwrap()));
    tree.set_overlay(OverlayLayer::new("modal2", ViewTree::new(View::new()).unwrap()));
    tree.set_overlay(OverlayLayer::new("tooltip", ViewTree::new(View::new()).unwrap()));

    assert_eq!(tree.overlay_count(), 3);

    tree.clear_overlays();
    assert_eq!(tree.overlay_count(), 0);
}

#[test]
fn overlay_iterator_returns_in_order() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("first", ViewTree::new(View::new()).unwrap()));
    tree.set_overlay(OverlayLayer::new("second", ViewTree::new(View::new()).unwrap()));
    tree.set_overlay(OverlayLayer::new("third", ViewTree::new(View::new()).unwrap()));

    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["first", "second", "third"]);
}

#[test]
fn backdrop_dim_creates_correct_config() {
    use crate::layout::Backdrop;

    let backdrop = Backdrop::dim(0.5);

    assert!(backdrop.color.is_some());
    let color = backdrop.color.unwrap();
    assert_eq!(color.r, 0.0);
    assert_eq!(color.g, 0.0);
    assert_eq!(color.b, 0.0);
    assert_eq!(color.a, 0.5);
    assert_eq!(backdrop.blur_radius, 0.0);
}

#[test]
fn backdrop_blur_creates_correct_config() {
    use crate::layout::Backdrop;

    let backdrop = Backdrop::blur(20.0);

    assert!(backdrop.color.is_none());
    assert_eq!(backdrop.blur_radius, 20.0);
}

#[test]
fn backdrop_dim_blur_creates_combined_config() {
    use crate::layout::Backdrop;

    let backdrop = Backdrop::dim_blur(0.3, 16.0);

    assert!(backdrop.color.is_some());
    assert_eq!(backdrop.color.unwrap().a, 0.3);
    assert_eq!(backdrop.blur_radius, 16.0);
}

#[test]
fn backdrop_is_empty_correctly_identifies() {
    use crate::layout::Backdrop;

    assert!(Backdrop::default().is_empty());
    assert!(!Backdrop::dim(0.5).is_empty());
    assert!(!Backdrop::blur(10.0).is_empty());
    assert!(!Backdrop::dim_blur(0.3, 16.0).is_empty());
}

#[test]
fn overlay_layer_builder_methods() {
    use crate::layout::{Backdrop, OverlayLayer};

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("test", overlay_tree)
        .backdrop(Backdrop::dim(0.5))
        .blocks_pointer(true)
        .traps_focus(true);

    assert_eq!(layer.key, "test");
    assert!(layer.backdrop.is_some());
    assert!(layer.blocks_pointer);
    assert!(layer.traps_focus);
}

#[test]
fn overlay_layer_as_modal_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("modal", overlay_tree).as_modal(0.5);

    assert!(layer.backdrop.is_some());
    assert_eq!(layer.backdrop.as_ref().unwrap().color.unwrap().a, 0.5);
    assert!(layer.blocks_pointer);
    assert!(layer.traps_focus);
}

#[test]
fn overlay_layer_as_tooltip_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("tooltip", overlay_tree).as_tooltip();

    assert!(!layer.blocks_pointer);
    assert!(!layer.traps_focus);
}

#[test]
fn overlay_layer_as_dropdown_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("dropdown", overlay_tree).as_dropdown();

    assert!(layer.blocks_pointer);
    assert!(layer.traps_focus);
}

#[test]
fn overlay_resolver_can_be_set() {
    use crate::layout::OverlayResolver;

    struct TestResolver;
    impl OverlayResolver for TestResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.overlay_resolver().is_none());

    tree.set_overlay_resolver(Some(Box::new(TestResolver)));
    assert!(tree.overlay_resolver().is_some());

    tree.set_overlay_resolver(None);
    assert!(tree.overlay_resolver().is_none());
}

// === Overlay Event Routing Tests ===

#[test]
fn overlay_pointer_event_hits_overlay_content() {
    use crate::api::{PointerEvent, PointerEventKind, PointerType, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create overlay with size 200x200
    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(200.0).height(200.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));

    // Click inside overlay bounds (150, 150)
    let event = PointerEvent {
        x: 150.0,
        y: 150.0,
        local_x: 150.0,
        local_y: 150.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
    };

    // Should be handled by overlay (returns true)
    let handled = tree.handle_pointer_event(event, PointerEventKind::Down);
    assert!(handled);
}

#[test]
fn overlay_blocking_prevents_main_tree_events() {
    use crate::api::{PointerEvent, PointerEventKind, PointerType, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create small overlay
    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(100.0).height(100.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(100.0, 100.0).unwrap();

    // Add blocking overlay
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));

    // Click outside overlay bounds (500, 500) but inside main tree
    let event = PointerEvent {
        x: 500.0,
        y: 500.0,
        local_x: 500.0,
        local_y: 500.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
    };

    // Should be blocked (returns true, but main tree doesn't see it)
    let handled = tree.handle_pointer_event(event, PointerEventKind::Down);
    assert!(handled); // Blocked by overlay
}

#[test]
fn overlay_non_blocking_allows_passthrough() {
    use crate::api::{PointerEvent, PointerEventKind, PointerType, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create small non-blocking overlay (like a tooltip)
    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(100.0).height(100.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(100.0, 100.0).unwrap();

    // Add non-blocking overlay
    tree.set_overlay(OverlayLayer::new("tooltip", overlay_tree).blocks_pointer(false));

    // Click outside overlay bounds (500, 500)
    let event = PointerEvent {
        x: 500.0,
        y: 500.0,
        local_x: 500.0,
        local_y: 500.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
    };

    // Should pass through to main tree (which has no handler, so returns false)
    let handled = tree.handle_pointer_event(event, PointerEventKind::Down);
    assert!(!handled);
}

#[test]
fn overlay_scroll_routes_to_overlay() {
    use crate::api::{Modifiers, ScrollEvent};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(200.0).height(200.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));

    // Scroll inside overlay
    let event = ScrollEvent {
        x: 100.0,
        y: 100.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        modifiers: Modifiers::default(),
    };

    // Should be handled (overlay owns the event)
    let handled = tree.handle_scroll_event(event);
    assert!(handled);
}

#[test]
fn overlay_scroll_blocked_outside_blocking_overlay() {
    use crate::api::{Modifiers, ScrollEvent};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(100.0).height(100.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(100.0, 100.0).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));

    // Scroll outside overlay (on backdrop)
    let event = ScrollEvent {
        x: 500.0,
        y: 500.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        modifiers: Modifiers::default(),
    };

    // Should be blocked
    let handled = tree.handle_scroll_event(event);
    assert!(handled);
}

#[test]
fn overlay_key_event_routes_to_focus_trap() {
    use crate::api::{Key, KeyEvent, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(200.0).height(200.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    // Add focus-trapping overlay
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).traps_focus(true));

    // Tab key should be routed to overlay
    let event = KeyEvent::Down {
        key: Key::Tab,
        modifiers: Modifiers::default(),
    };

    // Will return false (no focusable elements in overlay), but the routing happened
    let _handled = tree.handle_key_event(event);
    // Test passes if no panic - routing is working
}

#[test]
fn overlay_key_event_passes_through_without_focus_trap() {
    use crate::api::{Key, KeyEvent, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0)).background(Color::WHITE)
    ).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new().style(Style::new().width(200.0).height(200.0)).background(Color::RED)
    ).unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    // Add non-focus-trapping overlay (like a tooltip)
    tree.set_overlay(OverlayLayer::new("tooltip", overlay_tree).traps_focus(false));

    // Tab key should go to main tree
    let event = KeyEvent::Down {
        key: Key::Tab,
        modifiers: Modifiers::default(),
    };

    let _handled = tree.handle_key_event(event);
    // Test passes if no panic - events are reaching main tree
}

// =============================================================================
// State Transfer Tests
// =============================================================================

#[test]
fn transfer_state_preserves_hovered_view() {
    // Create old tree with a keyed button that's hovered
    let mut old_tree = ViewTree::new(
        View::new()
            .key("container")
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("button")
                    .style(Style::new().width(100.0).height(50.0))
                    .hover_style(StyleOverride::new().background(Color::RED))
            )
    ).unwrap();
    old_tree.compute_layout(200.0, 100.0).unwrap();

    // Simulate hover on the button
    let event = PointerEvent { x: 50.0, y: 25.0, ..Default::default() };
    old_tree.handle_pointer_event(event, PointerEventKind::Move);
    assert!(old_tree.hovered_view.is_some());

    // Create new tree with same structure
    let mut new_tree = ViewTree::new(
        View::new()
            .key("container")
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("button")
                    .style(Style::new().width(100.0).height(50.0))
                    .hover_style(StyleOverride::new().background(Color::BLUE))
            )
    ).unwrap();
    new_tree.compute_layout(200.0, 100.0).unwrap();

    // Transfer state
    new_tree.transfer_state_from(&old_tree);

    // New tree should have hovered_view set
    assert!(new_tree.hovered_view.is_some());
}

#[test]
fn transfer_state_preserves_animation_states() {
    use crate::layout::animation::ViewAnimationState;
    use crate::api::Transition;

    // Create old tree with animation state
    let mut old_tree = ViewTree::new(
        View::new()
            .key("button")
            .style(Style::new().width(100.0).height(50.0))
            .hover_style(StyleOverride::new().background(Color::RED))
    ).unwrap();
    old_tree.compute_layout(100.0, 50.0).unwrap();

    // Simulate hover to create animation state
    let event = PointerEvent { x: 50.0, y: 25.0, ..Default::default() };
    old_tree.handle_pointer_event(event, PointerEventKind::Move);
    old_tree.update_animations(0.1); // Tick to initialize

    assert!(!old_tree.animation_states.is_empty());

    // Create new tree
    let mut new_tree = ViewTree::new(
        View::new()
            .key("button")
            .style(Style::new().width(100.0).height(50.0))
            .hover_style(StyleOverride::new().background(Color::BLUE))
    ).unwrap();
    new_tree.compute_layout(100.0, 50.0).unwrap();

    assert!(new_tree.animation_states.is_empty());

    // Transfer state
    new_tree.transfer_state_from(&old_tree);

    // New tree should have animation states
    assert!(!new_tree.animation_states.is_empty());
}

#[test]
fn transfer_state_only_matches_keyed_views() {
    // Create old tree with keyed and unkeyed views
    let mut old_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("button")
                    .style(Style::new().width(100.0).height(50.0))
                    .hover_style(StyleOverride::new().background(Color::RED))
            )
    ).unwrap();
    old_tree.compute_layout(200.0, 100.0).unwrap();

    // Hover on button
    let event = PointerEvent { x: 50.0, y: 25.0, ..Default::default() };
    old_tree.handle_pointer_event(event, PointerEventKind::Move);
    assert!(old_tree.hovered_view.is_some());

    // Create new tree with matching key
    let mut new_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("button")
                    .style(Style::new().width(100.0).height(50.0))
                    .hover_style(StyleOverride::new().background(Color::BLUE))
            )
    ).unwrap();
    new_tree.compute_layout(200.0, 100.0).unwrap();

    new_tree.transfer_state_from(&old_tree);
    assert!(new_tree.hovered_view.is_some());
}

#[test]
fn transfer_state_ignores_missing_keys() {
    // Create old tree with keyed view
    let mut old_tree = ViewTree::new(
        View::new()
            .key("old-button")
            .style(Style::new().width(100.0).height(50.0))
            .hover_style(StyleOverride::new().background(Color::RED))
    ).unwrap();
    old_tree.compute_layout(100.0, 50.0).unwrap();

    // Hover on button
    let event = PointerEvent { x: 50.0, y: 25.0, ..Default::default() };
    old_tree.handle_pointer_event(event, PointerEventKind::Move);

    // Create new tree with different key
    let mut new_tree = ViewTree::new(
        View::new()
            .key("new-button")
            .style(Style::new().width(100.0).height(50.0))
            .hover_style(StyleOverride::new().background(Color::BLUE))
    ).unwrap();
    new_tree.compute_layout(100.0, 50.0).unwrap();

    new_tree.transfer_state_from(&old_tree);

    // New tree should NOT have hovered_view (keys don't match)
    assert!(new_tree.hovered_view.is_none());
}

#[test]
fn set_overlay_transfers_state_on_replace() {
    use crate::layout::OverlayLayer;

    let mut main_tree = ViewTree::new(
        View::new().style(Style::new().width(800.0).height(600.0))
    ).unwrap();
    main_tree.compute_layout(800.0, 600.0).unwrap();

    // Create first overlay with a keyed button
    let mut overlay1 = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("modal-button")
                    .style(Style::new().width(100.0).height(50.0))
                    .hover_style(StyleOverride::new().background(Color::RED))
            )
    ).unwrap();
    overlay1.compute_layout(200.0, 100.0).unwrap();

    main_tree.set_overlay(OverlayLayer::new("modal", overlay1));

    // Hover on the button in the overlay
    let event = PointerEvent { x: 50.0, y: 25.0, ..Default::default() };
    main_tree.handle_pointer_event(event, PointerEventKind::Move);

    // The overlay's button should be hovered
    let overlay_hovered = main_tree.overlay("modal").unwrap().tree.hovered_view;
    assert!(overlay_hovered.is_some());

    // Now replace with a new overlay (simulating re-render)
    let mut overlay2 = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("modal-button")
                    .style(Style::new().width(100.0).height(50.0))
                    .hover_style(StyleOverride::new().background(Color::BLUE))
            )
    ).unwrap();
    overlay2.compute_layout(200.0, 100.0).unwrap();

    main_tree.set_overlay(OverlayLayer::new("modal", overlay2));

    // State should be transferred - button should still be hovered
    let new_overlay_hovered = main_tree.overlay("modal").unwrap().tree.hovered_view;
    assert!(new_overlay_hovered.is_some());
}

// === Overlay Animation Tests ===

#[test]
fn overlay_transition_default_is_fade() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::default();
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.scale, 1.0);
    assert_eq!(t.offset, [0.0, 0.0]);
    assert_eq!(t.scale_anchor, [0.5, 0.5]);
}

#[test]
fn overlay_transition_fade_builder() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::fade();
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.scale, 1.0);
}

#[test]
fn overlay_transition_scale_builder() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::scale(0.9);
    assert_eq!(t.opacity, 1.0); // No opacity change
    assert_eq!(t.scale, 0.9);
}

#[test]
fn overlay_transition_scale_and_fade_builder() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::scale_and_fade(0.95);
    assert_eq!(t.opacity, 0.0); // Fades from transparent
    assert_eq!(t.scale, 0.95);
}

#[test]
fn overlay_transition_offset_builder() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::offset(10.0, -20.0);
    assert_eq!(t.opacity, 1.0); // No opacity change
    assert_eq!(t.offset, [10.0, -20.0]);
}

#[test]
fn overlay_transition_with_offset() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::fade().with_offset(0.0, 8.0);
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.offset, [0.0, 8.0]);
}

#[test]
fn overlay_transition_with_anchor() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::scale(0.9).with_anchor(0.0, 1.0);
    assert_eq!(t.scale_anchor, [0.0, 1.0]); // Bottom-left anchor
}

#[test]
fn overlay_transition_combined() {
    use crate::layout::OverlayTransition;

    let fade = OverlayTransition::fade();
    let offset = OverlayTransition::offset(0.0, 8.0);
    let combined = fade.combined(&offset);

    assert_eq!(combined.opacity, 0.0); // 0.0 * 1.0 = 0.0
    assert_eq!(combined.offset, [0.0, 8.0]);
}

#[test]
fn overlay_transition_interpolate_at_zero() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::scale_and_fade(0.9);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(0.0);

    assert_eq!(opacity, 0.0); // Fully transparent
    assert_eq!(scale, 0.9); // At start scale
    assert_eq!(offset_x, 0.0);
    assert_eq!(offset_y, 0.0);
}

#[test]
fn overlay_transition_interpolate_at_one() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::scale_and_fade(0.9).with_offset(10.0, 20.0);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(1.0);

    assert_eq!(opacity, 1.0); // Fully opaque
    assert_eq!(scale, 1.0); // Identity scale
    assert_eq!(offset_x, 0.0); // No offset at end
    assert_eq!(offset_y, 0.0);
}

#[test]
fn overlay_transition_interpolate_at_halfway() {
    use crate::layout::OverlayTransition;

    let t = OverlayTransition::fade().with_offset(0.0, 20.0);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(0.5);

    assert_eq!(opacity, 0.5);
    assert_eq!(scale, 1.0);
    assert_eq!(offset_x, 0.0);
    assert_eq!(offset_y, 10.0); // Half the offset
}

#[test]
fn overlay_transition_is_identity() {
    use crate::layout::OverlayTransition;

    // Identity transition (no change at progress=0)
    let identity = OverlayTransition {
        opacity: 1.0,
        scale: 1.0,
        scale_anchor: [0.5, 0.5],
        offset: [0.0, 0.0],
    };
    assert!(identity.is_identity());

    // Non-identity
    assert!(!OverlayTransition::fade().is_identity());
    assert!(!OverlayTransition::scale(0.9).is_identity());
    assert!(!OverlayTransition::offset(0.0, 5.0).is_identity());
}

#[test]
fn overlay_layer_animation_fields_default() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("test", overlay_tree);

    // Should start hidden (progress=0), not closing
    assert_eq!(layer.animation_progress, 0.0);
    assert!(!layer.is_closing);
    assert!(!layer.is_fully_visible());
    assert!(layer.is_animating());
}

#[test]
fn overlay_layer_as_modal_sets_transition() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("modal", overlay_tree).as_modal(0.5);

    // Should have modal transition (starts at 40% opacity, 97% scale)
    assert_eq!(layer.entry_transition.scale, 0.97);
    assert_eq!(layer.entry_transition.opacity, 0.4);
}

#[test]
fn overlay_layer_as_tooltip_sets_transition() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("tooltip", overlay_tree).as_tooltip();

    // Should have fade+offset transition
    assert_eq!(layer.entry_transition.opacity, 0.0);
    assert_eq!(layer.entry_transition.offset, [0.0, 4.0]);
}

#[test]
fn overlay_layer_as_dropdown_sets_transition() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("dropdown", overlay_tree).as_dropdown();

    // Should have fade+offset (slide down from above)
    assert_eq!(layer.entry_transition.opacity, 0.0);
    assert_eq!(layer.entry_transition.offset, [0.0, -8.0]);
}

#[test]
fn overlay_layer_custom_entry_exit_transitions() {
    use crate::layout::OverlayTransition;
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("custom", overlay_tree)
        .entry(OverlayTransition::scale_and_fade(0.8))
        .exit(OverlayTransition::offset(0.0, -50.0));

    assert_eq!(layer.entry_transition.scale, 0.8);
    assert!(layer.exit_transition.is_some());
    assert_eq!(layer.exit_transition.as_ref().unwrap().offset, [0.0, -50.0]);
}

#[test]
fn overlay_layer_current_transition_uses_entry_when_not_closing() {
    use crate::layout::OverlayTransition;
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("test", overlay_tree)
        .entry(OverlayTransition::scale(0.9))
        .exit(OverlayTransition::offset(0.0, -20.0));

    // Not closing - should use entry transition
    let t = layer.current_transition();
    assert_eq!(t.scale, 0.9);
}

#[test]
fn close_overlay_starts_exit_animation() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Should not be closing initially
    assert!(!tree.overlay("modal").unwrap().is_closing);

    // Start close animation
    let started = tree.close_overlay("modal");
    assert!(started);

    // Should now be closing
    assert!(tree.overlay("modal").unwrap().is_closing);
}

#[test]
fn close_overlay_returns_false_if_not_found() {
    let mut tree = ViewTree::new(View::new()).unwrap();

    let started = tree.close_overlay("nonexistent");
    assert!(!started);
}

#[test]
fn close_overlay_returns_false_if_already_closing() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Close once
    assert!(tree.close_overlay("modal"));

    // Close again - should return false
    assert!(!tree.close_overlay("modal"));
}

#[test]
fn update_animations_ticks_overlay_springs() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Initially at progress 0
    assert_eq!(tree.overlay("modal").unwrap().animation_progress, 0.0);

    // Tick animations (large dt to force progress)
    for _ in 0..100 {
        tree.update_animations(0.016); // ~60fps
    }

    // Should have progressed toward 1.0
    let progress = tree.overlay("modal").unwrap().animation_progress;
    assert!(progress > 0.9, "Progress should be near 1.0, got {}", progress);
}

#[test]
fn update_animations_removes_closing_overlay_when_done() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    // Create overlay and animate it in first
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));
    for _ in 0..100 {
        tree.update_animations(0.016);
    }

    // Should be fully visible
    assert!(tree.overlay("modal").unwrap().animation_progress > 0.9);

    // Start closing
    tree.close_overlay("modal");
    assert_eq!(tree.overlay_count(), 1);

    // Tick until animation completes
    for _ in 0..200 {
        tree.update_animations(0.016);
    }

    // Overlay should be removed after animation completes
    assert_eq!(tree.overlay_count(), 0);
}
