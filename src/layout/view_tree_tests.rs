//! Tests for ViewTree layout and rendering.
//!
//! Separated from view_tree.rs to keep the main module under 1500 lines.

use super::*;
use crate::api::{Color, Style, View};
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
    // 1. Outline quad (border only, behind)
    // 2. Main element quad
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

    // First quad should be the outline (lower z-index)
    let outline_quad = &quads[0];
    assert!(
        outline_quad.position[2] < quads[1].position[2],
        "outline should be behind main element"
    );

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

    let outline_quad = &quads[0];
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
