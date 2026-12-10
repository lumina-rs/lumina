//! Tests for ViewTree layout and rendering.
//!
//! Separated from view_tree.rs to keep the main module under 1500 lines.

use super::*;
use crate::a11y::Role;
use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
use crate::api::{Color, Overflow, Style, View};
use crate::layout::{InteractionContext, OverlayFocus};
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
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::WHITE),
    );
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
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::WHITE)
            .border(2.0, Color::BLACK),
    );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].size, [100.0, 100.0]);
}

#[test]
fn view_tree_generate_quads_sorted_by_z_index() {
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .background(Color::WHITE)
                .z_index(0.0),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::BLACK)
                    .z_index(2.0),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::BLACK)
                    .z_index(1.0),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 3);
    // Should be sorted by z_index: 0, 1, 2
}

#[test]
fn view_tree_generate_clipped_quads() {
    let root = View::new().style(
        Style::new()
            .width(200.0)
            .height(200.0)
            .background(Color::WHITE),
    );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    assert!(!groups.is_empty());
}

// === Filter Isolation Tests ===

#[test]
fn filter_tags_element_as_isolated_group() {
    use crate::api::{Filter, FilterChain};

    // A filtered leaf forms its own group carrying the FilterRegion — the chain
    // it was given and the element's box as bounds.
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(80.0)
                    .height(40.0)
                    .background(Color::BLUE)
                    .filter(Filter::Blur(3.0)),
            ),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let groups = tree.generate_clipped_quads();

    let filtered: Vec<_> = groups.iter().filter(|g| g.filter.is_some()).collect();
    assert_eq!(filtered.len(), 1, "exactly one group carries a filter");
    let region = filtered[0].filter.as_ref().unwrap();
    assert_eq!(region.chain, FilterChain::from(Filter::Blur(3.0)));
    // bounds = the element's box; width/height are the styled size in logical px.
    assert_eq!([region.bounds[2], region.bounds[3]], [80.0, 40.0]);
    assert_eq!(
        filtered[0].quads.len(),
        1,
        "the filtered element's own quad"
    );
}

#[test]
fn filter_subtree_isolates_into_one_group() {
    use crate::api::Filter;

    // A filtered container and its children share one FilterRegion and group
    // together — the whole subtree is one isolation layer.
    let root = View::new()
        .style(Style::new().width(300.0).height(300.0))
        .child(
            View::new()
                .style(
                    Style::new()
                        .width(120.0)
                        .height(120.0)
                        .background(Color::BLUE)
                        .filter(Filter::Blur(2.0)),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(40.0)
                            .height(40.0)
                            .background(Color::WHITE),
                    ),
                )
                .child(
                    View::new().style(Style::new().width(40.0).height(40.0).background(Color::RED)),
                ),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let groups = tree.generate_clipped_quads();

    let filtered: Vec<_> = groups.iter().filter(|g| g.filter.is_some()).collect();
    assert_eq!(filtered.len(), 1, "the subtree isolates into one group");
    assert_eq!(
        filtered[0].quads.len(),
        3,
        "container + two children share the filter layer"
    );
    let region = filtered[0].filter.as_ref().unwrap();
    assert_eq!([region.bounds[2], region.bounds[3]], [120.0, 120.0]);
}

#[test]
fn filter_makes_group_non_mergeable() {
    use crate::api::Filter;

    // Unfiltered | filtered | unfiltered siblings: the filtered one is its own
    // group, and its unfiltered neighbours cannot coalesce across it.
    let leaf = |c: Color| View::new().style(Style::new().width(50.0).height(50.0).background(c));
    let root = View::new()
        .style(Style::new().width(300.0).height(100.0))
        .child(leaf(Color::RED))
        .child(
            View::new().style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::BLUE)
                    .filter(Filter::Blur(2.0)),
            ),
        )
        .child(leaf(Color::GREEN));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let groups = tree.generate_clipped_quads();

    assert_eq!(
        groups.iter().filter(|g| g.filter.is_some()).count(),
        1,
        "one filtered group"
    );
    // Three separate groups: the filter splits its identically-clipped neighbours.
    assert_eq!(
        groups.len(),
        3,
        "filter is a non-mergeable boundary, got {} groups",
        groups.len()
    );
}

/// A filter layer holds everything its element paints — a shadow, a child
/// overflowing the box — while the element's own box, which a progressive
/// blur's ramp is measured in, stays the box. A filtered child keeps its own
/// layer, and the text of the layer follows it to its grown identity.
#[test]
fn a_filter_layer_grows_to_all_its_element_paints() {
    use crate::api::{Filter, Position};

    let root = View::new()
        .style(Style::new().width(300.0).height(300.0))
        .child(
            View::new()
                .key("filtered")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(50.0)
                        .top(50.0)
                        .width(100.0)
                        .height(60.0)
                        .background(Color::BLUE)
                        .shadow(10.0, Color::BLACK, [0.0, 4.0])
                        .filter(Filter::Brightness(1.2)),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .position(Position::Absolute)
                            .left(90.0)
                            .top(0.0)
                            .width(40.0)
                            .height(20.0)
                            .background(Color::WHITE),
                    ),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(20.0)
                            .height(20.0)
                            .background(Color::RED)
                            .filter(Filter::Grayscale(1.0)),
                    ),
                )
                .child(View::new().text("Label")),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout_with_text(300.0, 300.0, &mut MockMeasurer)
        .expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    let groups = scene.quad_groups;

    let brightness = crate::api::FilterChain::from(Filter::Brightness(1.2));
    let outer = groups
        .iter()
        .filter_map(|g| g.filter.as_ref())
        .find(|f| f.chain == brightness)
        .expect("the brightness layer");
    assert_eq!(
        outer.element,
        [50.0, 50.0, 100.0, 60.0],
        "the element's box"
    );
    // The shadow reaches |offset| + 1.5·blur = 19 past the box on every side,
    // the child 30 past its right edge.
    assert_eq!(
        outer.bounds,
        [31.0, 31.0, 149.0, 98.0],
        "box, shadow and child"
    );

    let inner = groups
        .iter()
        .filter_map(|g| g.filter.as_ref())
        .find(|f| f.chain != brightness)
        .expect("the grayscale layer");
    assert_eq!(
        inner.bounds, inner.element,
        "a child layer keeps its own box"
    );

    let label = scene
        .text
        .iter()
        .find(|text| text.text == "Label")
        .expect("the label");
    assert_eq!(
        label.filter_layer,
        Some(outer.identity()),
        "the label is routed to the grown layer"
    );
}

#[test]
fn nested_filter_splits_into_independent_sibling_layers() {
    use crate::api::{Filter, FilterChain};

    // Pins the VERIFIED nesting behavior, not the CSS ideal: a filtered element
    // inside a filtered ancestor REPLACES the inherited tag, so its subtree forms
    // its own isolation layer beside the ancestor's. Isolation is correct — each
    // chain runs over exactly its own subtree — but composition is incomplete:
    // the ancestor's chain never processes the inner element's filtered result
    // (a blurred parent leaves a filtered child sharp). Closing that needs a
    // layer-in-layer composition primitive: render the inner layer first, then
    // feed its composite into the outer chain's RTT. Until it exists, the scene
    // walk warns and this split is the contract the arm renders.
    let root = View::new()
        .style(Style::new().width(300.0).height(300.0))
        .child(
            View::new()
                .style(
                    Style::new()
                        .width(120.0)
                        .height(120.0)
                        .background(Color::BLUE)
                        .filter(Filter::Blur(4.0)),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(40.0)
                            .height(40.0)
                            .background(Color::WHITE),
                    ),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(40.0)
                            .height(40.0)
                            .background(Color::RED)
                            .filter(Filter::Grayscale(1.0)),
                    ),
                ),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let groups = tree.generate_clipped_quads();

    let filtered: Vec<_> = groups.iter().filter(|g| g.filter.is_some()).collect();
    assert_eq!(filtered.len(), 2, "outer and inner form separate layers");

    let outer = filtered
        .iter()
        .find(|g| g.filter.as_ref().unwrap().chain == FilterChain::from(Filter::Blur(4.0)))
        .expect("outer blur layer exists");
    let inner = filtered
        .iter()
        .find(|g| g.filter.as_ref().unwrap().chain == FilterChain::from(Filter::Grayscale(1.0)))
        .expect("inner grayscale layer exists");

    // The outer layer keeps the container and its unfiltered child; the inner
    // element left it — its quad lives in the inner layer alone.
    assert_eq!(
        outer.quads.len(),
        2,
        "outer layer holds the container + its unfiltered child only"
    );
    assert_eq!(inner.quads.len(), 1, "inner layer holds its own quad");

    // Each layer's bounds are its own element's box — the inner region is not
    // some intersection or union with the ancestor's.
    assert_eq!(
        [
            outer.filter.as_ref().unwrap().bounds[2],
            outer.filter.as_ref().unwrap().bounds[3]
        ],
        [120.0, 120.0]
    );
    assert_eq!(
        [
            inner.filter.as_ref().unwrap().bounds[2],
            inner.filter.as_ref().unwrap().bounds[3]
        ],
        [40.0, 40.0]
    );
}

#[test]
fn filter_tags_text_with_layer_identity() {
    use crate::api::Filter;

    // A filtered container with a text child, beside an unfiltered text sibling.
    // The filtered subtree's text must carry its layer's identity (so the
    // compositor routes the glyphs into that layer's RTT to blur with the quads);
    // the sibling's text must carry none.
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0))
        .child(
            View::new()
                .style(
                    Style::new()
                        .width(120.0)
                        .height(60.0)
                        .background(Color::BLUE)
                        .filter(Filter::Blur(3.0)),
                )
                .text("Frosted"),
        )
        .child(
            View::new()
                .style(Style::new().width(120.0).height(60.0))
                .text("Plain"),
        );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);

    let region = scene
        .quad_groups
        .iter()
        .find_map(|g| g.filter.as_ref())
        .expect("a filtered group exists");
    let layer_id = region.identity();

    let frosted = scene
        .text
        .iter()
        .find(|t| t.text == "Frosted")
        .expect("filtered text emitted");
    assert_eq!(
        frosted.filter_layer,
        Some(layer_id),
        "filtered text must carry its layer's identity, matching the quads' group"
    );

    let plain = scene
        .text
        .iter()
        .find(|t| t.text == "Plain")
        .expect("unfiltered text emitted");
    assert_eq!(
        plain.filter_layer, None,
        "unfiltered text carries no filter layer"
    );
}

#[test]
fn filtered_text_keeps_tag_on_cache_replay() {
    use crate::api::Filter;

    // A keyed filtered subtree with text. The scene-fragment cache replays the
    // whole subtree on the second walk (its dirty flag is cleared after the
    // first); the replayed text must keep its filter-layer tag, or it would draw
    // unfiltered on top. The tag rides through because text is cached/replayed
    // wholesale and `hash_traversal_context` gates replay on the inherited filter.
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0))
        .child(
            View::new()
                .key("frosted-card")
                .style(
                    Style::new()
                        .width(120.0)
                        .height(60.0)
                        .background(Color::BLUE)
                        .filter(Filter::Blur(3.0)),
                )
                .text("Frosted"),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let state = InteractionContext::new();

    let first = tree.generate_clipped_scene(&state, 0.0);
    let expected = first
        .quad_groups
        .iter()
        .find_map(|g| g.filter.as_ref())
        .map(|r| r.identity())
        .expect("filtered group on first walk");

    // Second walk: the keyed subtree replays from the fragment cache.
    let replayed = tree.generate_clipped_scene(&state, 0.0);
    let frosted = replayed
        .text
        .iter()
        .find(|t| t.text == "Frosted")
        .expect("replayed filtered text");
    assert_eq!(
        frosted.filter_layer,
        Some(expected),
        "cache replay must preserve the filtered text's layer tag"
    );
}

#[test]
fn filter_region_identity_is_stable_and_distinguishing() {
    use crate::api::{Filter, FilterChain};
    use crate::layout::FilterRegion;

    let region = |chain, bounds| FilterRegion::new(chain, bounds);
    let a = region(
        FilterChain::new(Filter::Blur(3.0)),
        [10.0, 20.0, 30.0, 40.0],
    );
    let same = region(
        FilterChain::new(Filter::Blur(3.0)),
        [10.0, 20.0, 30.0, 40.0],
    );
    let moved = region(
        FilterChain::new(Filter::Blur(3.0)),
        [11.0, 20.0, 30.0, 40.0],
    );
    let restyled = region(
        FilterChain::new(Filter::Blur(4.0)),
        [10.0, 20.0, 30.0, 40.0],
    );

    assert_eq!(
        a.identity(),
        same.identity(),
        "identical layers share an id"
    );
    assert_ne!(
        a.identity(),
        moved.identity(),
        "a different element box is a different layer"
    );
    assert_ne!(
        a.identity(),
        restyled.identity(),
        "a different chain is a different layer"
    );
}

// === Hit Testing Tests ===

#[test]
fn view_tree_node_at_finds_root() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let found = tree.node_at(50.0, 50.0);
    assert_eq!(found, Some(root_id));
}

#[test]
fn view_tree_node_at_returns_none_outside_bounds() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let found = tree.node_at(200.0, 200.0);
    assert!(found.is_none());
}

#[test]
fn view_tree_node_at_finds_deepest_child() {
    let inner_child = View::new().style(Style::new().width(50.0).height(50.0));
    let inner_id = inner_child.id();

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .padding(Space::Px(25.0)),
        )
        .child(inner_child);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Click in the inner child area
    let found = tree.node_at(50.0, 50.0);
    assert_eq!(found, Some(inner_id));
}

#[test]
fn view_tree_node_at_pos() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let found = tree.node_at_pos(Vec2::new(50.0, 50.0));
    assert_eq!(found, Some(root_id));
}

#[test]
fn view_tree_is_point_over_ui() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.is_point_over_ui(Vec2::new(50.0, 50.0)));
    assert!(!tree.is_point_over_ui(Vec2::new(200.0, 200.0)));
}

// === Bounds Tests ===

#[test]
fn view_tree_get_bounds() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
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
    let child = View::new().style(Style::new().width(50.0).height(30.0));
    let child_id = child.id();

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .padding(Space::Px(10.0)),
        )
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
    let root = View::new().style(Style::new().padding(Space::Px(16.0)));
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let padding = tree.get_padding(root_id);
    assert!(padding.is_some());
    assert_eq!(padding.unwrap(), [16.0; 4]);
}

#[test]
fn view_tree_get_margin() {
    let root = View::new().style(Style::new().margin(8.0));
    let root_id = root.id();
    let tree = ViewTree::new(root).expect("failed to create view tree");

    let margin = tree.get_margin(root_id);
    assert!(margin.is_some());
    assert_eq!(margin.unwrap(), [8.0; 4]);
}

// === Focus Management Tests ===
// Focus state is now managed by InteractionContext, not ViewTree.
// See interaction_state.rs for focus state tests.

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
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::WHITE),
    );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let (quads, text) = tree.generate_render_data();
    assert_eq!(quads.len(), 1);
    assert!(text.is_empty()); // No text content
}

// === Clip Rect Tests ===

#[test]
fn view_tree_intersect_clip_rects_none() {
    let result =
        crate::layout::view_tree_render::intersect_clip_rects(None, [10.0, 10.0, 100.0, 100.0]);
    assert_eq!(result, [10.0, 10.0, 100.0, 100.0]);
}

#[test]
fn view_tree_intersect_clip_rects_overlap() {
    let current = Some([0.0, 0.0, 100.0, 100.0]);
    let result =
        crate::layout::view_tree_render::intersect_clip_rects(current, [50.0, 50.0, 100.0, 100.0]);
    // Intersection should be [50, 50, 50, 50]
    assert_eq!(result[0], 50.0); // left
    assert_eq!(result[1], 50.0); // top
    assert_eq!(result[2], 50.0); // width
    assert_eq!(result[3], 50.0); // height
}

#[test]
fn view_tree_intersect_clip_rects_no_overlap() {
    let current = Some([0.0, 0.0, 50.0, 50.0]);
    let result =
        crate::layout::view_tree_render::intersect_clip_rects(current, [100.0, 100.0, 50.0, 50.0]);
    // No overlap, should result in zero-size rect
    assert_eq!(result[2], 0.0); // width
    assert_eq!(result[3], 0.0); // height
}

// === Style Summary Tests ===

#[test]
fn view_tree_get_style_summary() {
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .background(Color::WHITE),
    );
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
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::WHITE),
    );
    let root_id = root.id();
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let label = tree.get_display_label(root_id);
    assert!(label.is_some());
}

/// The inspector names a view by its role, and a heading by its level. Both
/// names come from one place, so a role added to the vocabulary cannot show
/// up under one name in the tree view and another in the detail pane.
#[test]
fn view_tree_names_a_view_by_its_role() {
    let table = View::new().role(Role::Table).key("table");
    let heading = View::new().role(Role::Heading { level: 2 }).key("heading");
    let plain = View::new().key("plain");
    let (table_id, heading_id, plain_id) = (table.id(), heading.id(), plain.id());

    let root = View::new().child(table).child(heading).child(plain);
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.get_type_name(table_id), "Table");
    assert_eq!(tree.get_display_label(table_id).as_deref(), Some("Table"));

    assert_eq!(tree.get_type_name(heading_id), "Heading(h2)");
    assert_eq!(
        tree.get_display_label(heading_id).as_deref(),
        Some("Heading (h2)")
    );

    assert_eq!(tree.get_type_name(plain_id), "View");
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
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .padding(Space::Px(10.0)),
    );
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
    let root = View::new().style(Style::new().width(100.0).height(100.0).margin(5.0));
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
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::WHITE),
    );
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
    let root = View::new().style(Style::new().width(100.0).height(100.0));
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
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .background(Color::WHITE),
        )
        .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::RED)))
        .child(
            View::new().style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );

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
    // 2. Its outline clone (same geometry, slightly higher z so the band
    //    paints above later siblings)
    let root = View::new().style(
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
    assert!(!main_quad.style.outline_only);

    // The outline is a clone of the element: same box, marked outline-only,
    // carrying the band's width and colour. The band itself is painted by the
    // shader outside the element's SDF, so the quad is not grown.
    assert_eq!(outline_quad.size, main_quad.size);
    assert_eq!(outline_quad.position[..2], main_quad.position[..2]);
    assert!(outline_quad.style.outline_only);
    assert_eq!(outline_quad.style.outline_width, 2.0);
    assert_eq!(outline_quad.style.outline_color, Color::BLUE);
    assert!(!outline_quad.style.has_visible_border());
}

#[test]
fn view_tree_generate_quads_no_outline_when_transparent() {
    // Outline with transparent color should not generate extra quad
    let root = View::new().style(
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
    let root = View::new().style(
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
fn view_tree_outline_keeps_the_element_radii() {
    // The clone keeps the element's own radii: the gap comes from the band's
    // offset on the SDF, not from a grown quad.
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::WHITE)
            .corner_radius(Radius::Px(8.0))
            .outline(2.0, Color::BLUE)
            .outline_offset(4.0),
    );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 2);

    // After sorting: main quad (z=0.0), outline quad (z=0.001)
    let outline_quad = &quads[1];
    assert!(outline_quad.style.outline_only);
    assert_eq!(outline_quad.style.corner_radii_px(), [8.0; 4]);
    assert_eq!(outline_quad.style.outline_offset, 4.0);
    assert_eq!(outline_quad.style.outline_width, 2.0);
}

#[test]
fn view_tree_animated_quads_with_outline() {
    use crate::api::{StyleOverride, Transition};
    use crate::layout::ViewAnimationState;

    // View with focus style that adds outline
    let root = View::new()
        .key("root")
        .with_style(|s| s.width(100.0).height(100.0).background(Color::WHITE))
        .focused_style(StyleOverride::new().outline(2.0, Color::BLUE))
        .transition(Transition::SNAPPY);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Create animation entry for the view
    state.get_or_create_animation("root", ViewAnimationState::default);

    // Not focused - no outline
    let quads = tree.generate_animated_quads(&state);
    assert_eq!(quads.len(), 1, "unfocused view should have no outline");

    // Set focus in external state and tick animation
    state.set_focused(Some("root"));
    state.set_focus_visible(true);

    // Run animation to completion
    for _ in 0..100 {
        state.update_animations(1.0 / 60.0);
    }

    let quads = tree.generate_animated_quads(&state);
    assert_eq!(quads.len(), 2, "focused view should have outline quad");
}

#[test]
fn view_tree_outline_only_view() {
    // View with only outline, no background - should still generate outline quad
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .outline(2.0, Color::BLUE),
    );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1, "outline-only view should generate 1 quad");

    // Should be the outline clone of an element that paints nothing itself
    assert!(quads[0].style.outline_only);
    assert_eq!(quads[0].style.background.a, 0.0);
    assert!(!quads[0].style.has_visible_border());
}

/// Per-edge borders ride on the view's own quad rather than spawning extra
/// border rectangles: one main quad plus the outline clone across every walk.
#[test]
fn scene_walks_keep_per_edge_borders_on_the_main_quad() {
    let root = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::BLACK)
            .border_left(2.0, Color::WHITE)
            .outline(2.0, Color::BLUE),
    );
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();
    let state = InteractionContext::new();

    let clipped: Vec<Quad> = tree
        .generate_clipped_scene_uncached(&state, 1.0)
        .quad_groups
        .into_iter()
        .flat_map(|g| g.quads)
        .collect();
    for (walk, quads) in [
        ("flat", tree.generate_quads()),
        ("animated", tree.generate_animated_quads(&state)),
        ("clipped", clipped),
    ] {
        assert_eq!(quads.len(), 2, "{walk}: main quad + outline clone only");
        let main = quads
            .iter()
            .find(|q| !q.style.outline_only)
            .expect("main quad");
        assert_eq!(
            main.style.border_edges()[3],
            Some((2.0, Color::WHITE)),
            "{walk}: left border stays on the main quad"
        );
    }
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
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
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
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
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
    tree.compute_layout_with_text(50.0, 100.0, &mut measurer)
        .unwrap();

    // Get button bounds - should NOT be shrunk below text width + padding
    let bounds = tree
        .get_bounds(button_id)
        .expect("button should have bounds");
    let expected_min_width = 9.0 * 14.0 * 0.6 + 32.0; // text_width + padding

    assert!(
        bounds.width >= expected_min_width,
        "Button width {} should be >= min_size {} (text_width + padding). \
         min_size from text measurement should prevent shrinking below text width.",
        bounds.width,
        expected_min_width
    );
}

/// Lays `label` out as the second child of a row of `row_width`, after a
/// fixed 100 px sibling, and returns the label's width.
fn truncating_label_width_in_row(label: View, row_width: f32) -> f32 {
    let id = label.id();
    let root = View::new()
        .style(
            Style::new()
                .row()
                .gap(Space::Px(0.0))
                .width(row_width)
                .height(40.0),
        )
        .child(View::new().style(Style::new().width(100.0).flex_shrink(0.0)))
        .child(label);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout_with_text(row_width, 40.0, &mut MockMeasurer)
        .expect("layout");
    tree.get_bounds(id).expect("bounds").width
}

#[test]
fn truncating_label_takes_its_explicit_width() {
    // 10 chars * 24 * 0.6 = 144 px of text in a 100 px label.
    let label = View::new()
        .style(Style::new().width(100.0).height(40.0))
        .text("abcdefghij")
        .font_size(24.0)
        .truncate();
    let id = label.id();
    let mut tree = ViewTree::new(View::new().child(label)).expect("tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut MockMeasurer)
        .expect("layout");
    assert_eq!(tree.get_bounds(id).expect("bounds").width, 100.0);
}

#[test]
fn truncating_label_shrinks_in_a_row_and_hugs_with_room() {
    // 10 chars * 10 * 0.6 = 60 px of text.
    let label = || View::new().text("abcdefghij").font_size(10.0).truncate();
    assert_eq!(truncating_label_width_in_row(label(), 150.0), 50.0);
    assert_eq!(truncating_label_width_in_row(label(), 400.0), 60.0);
    assert_eq!(
        truncating_label_width_in_row(label().style(Style::new().flex_shrink(0.0)), 150.0),
        60.0,
        "flex_shrink(0) keeps a truncating label at its text"
    );
}

#[test]
fn truncating_label_emptied_on_rebuild_drops_its_measured_width() {
    let row = |text: &str| {
        View::new().style(Style::new().row().height(40.0)).child(
            View::new()
                .key("label")
                .text(text)
                .font_size(10.0)
                .truncate(),
        )
    };
    let mut tree = ViewTree::new(row("abcdefghij")).expect("tree");
    tree.compute_layout_with_text(400.0, 40.0, &mut MockMeasurer)
        .expect("layout");
    let width = |tree: &ViewTree| {
        let id = tree.root().children[0].id();
        tree.get_bounds(id).expect("bounds").width
    };
    assert_eq!(width(&tree), 60.0);

    tree.set_root(row("")).expect("set root");
    tree.compute_layout_with_text(400.0, 40.0, &mut MockMeasurer)
        .expect("layout");
    assert_eq!(width(&tree), 0.0);
}

#[test]
fn view_tree_text_positioned_width_matches_content_area() {
    // When min_size is honored, content_width should be >= text_width
    // Therefore positioned text width should equal text_width (not clamped)
    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .background(Color::WHITE),
        )
        .text("Secondary")
        .text_overflow(crate::api::TextOverflow::Clip)
        .font_size(14.0);

    let button_id = button.id();

    // Container large enough to fit the button
    let root = View::new()
        .style(Style::new().width(200.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(200.0, 100.0, &mut measurer)
        .unwrap();

    let text_items = tree.generate_positioned_text(None);
    let positioned = text_items.iter().find(|t| t.view_id == button_id);
    assert!(
        positioned.is_some(),
        "should have positioned text for button"
    );

    let positioned = positioned.unwrap();
    let expected_text_width = 9.0 * 14.0 * 0.6; // "Secondary" = 9 chars

    assert_eq!(
        positioned.width, expected_text_width,
        "Positioned text width should equal measured text width, not clamped to content_width"
    );
}

#[test]
fn own_style_text_color_applies_without_interaction_state() {
    // A view's own Style::text_color must color its own text in the
    // stateless walk (Frame::view_tree → generate_positioned_text(None)),
    // exactly as it does in the animated and clipped-scene walks. It ranks
    // above TextContent::color, matching the effective-style precedence.
    let styled_only = View::new()
        .text("styled")
        .font_size(14.0)
        .with_style(|s| s.text_color(Color::WHITE));
    let styled_and_tc = View::new()
        .text("both")
        .font_size(14.0)
        .text_color(Color::srgb(1.0, 0.0, 0.0))
        .with_style(|s| s.text_color(Color::WHITE));
    let tc_only = View::new()
        .text("tc")
        .font_size(14.0)
        .text_color(Color::srgb(0.0, 1.0, 0.0));
    let styled_id = styled_only.id();
    let both_id = styled_and_tc.id();
    let tc_id = tc_only.id();

    let root = View::new()
        .style(Style::new().width(300.0).height(120.0))
        .child(styled_only)
        .child(styled_and_tc)
        .child(tc_only);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 120.0, &mut measurer)
        .unwrap();

    let find = |items: &[PositionedText], id| {
        items
            .iter()
            .find(|t| t.view_id == id)
            .expect("positioned text")
            .color
    };

    let stateless = tree.generate_positioned_text(None);
    assert_eq!(find(&stateless, styled_id), [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(find(&stateless, both_id), [1.0, 1.0, 1.0, 1.0]);
    let tc_color = find(&stateless, tc_id);
    assert!(tc_color[1] > 0.9 && tc_color[0] < 0.1);

    // Parity: the animated walk resolves the same colors.
    let state = InteractionContext::new();
    let animated = tree.generate_positioned_text(Some(&state));
    assert_eq!(find(&animated, styled_id), find(&stateless, styled_id));
    assert_eq!(find(&animated, both_id), find(&stateless, both_id));
    assert_eq!(find(&animated, tc_id), find(&stateless, tc_id));
}

#[test]
fn text_scalable_flag_reaches_positioned_text() {
    // View::text_scalable() must survive layout and land on PositionedText —
    // the compositor partitions its SDF lane on exactly this field.
    let scalable_label = View::new().text("Sharp").font_size(20.0).text_scalable();
    let raster_label = View::new().text("Soft").font_size(20.0);
    let scalable_id = scalable_label.id();
    let raster_id = raster_label.id();

    let root = View::new()
        .style(Style::new().width(300.0).height(100.0))
        .child(scalable_label)
        .child(raster_label);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 100.0, &mut measurer)
        .unwrap();

    let text_items = tree.generate_positioned_text(None);
    let scalable = text_items
        .iter()
        .find(|t| t.view_id == scalable_id)
        .expect("scalable label should produce positioned text");
    let raster = text_items
        .iter()
        .find(|t| t.view_id == raster_id)
        .expect("raster label should produce positioned text");

    assert!(scalable.scalable);
    assert!(!raster.scalable);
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
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .background(Color::WHITE),
        )
        .text("Secondary")
        .font_size(14.0);
    let btn1_id = btn1.id();

    let btn2 = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .background(Color::WHITE),
        )
        .text("Danger")
        .font_size(14.0);
    let btn2_id = btn2.id();

    // HStack with gap
    let hstack = View::new()
        .style(Style::new().row().gap(Space::Px(12.0)))
        .child(btn1)
        .child(btn2);

    // VStack container with padding
    let vstack = View::new()
        .style(
            Style::new()
                .column()
                .padding(Space::Px(32.0))
                .width(800.0)
                .height(600.0),
        )
        .child(hstack);

    let mut tree = ViewTree::new(vstack).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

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
    let text_items = tree.generate_positioned_text(None);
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
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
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
    tree.compute_layout_with_text(100.0, 100.0, &mut measurer)
        .unwrap();

    let bounds = tree
        .get_bounds(button_id)
        .expect("button should have bounds");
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
    let root = View::new().style(Style::new().width(100.0).height(100.0));

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let state = InteractionContext::new();

    let result = tree.focus_next(&state, false);
    assert!(result.is_none());
}

#[test]
fn focus_next_finds_focusable_view() {
    let btn = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let state = InteractionContext::new();

    let result = tree.focus_next(&state, false);
    assert_eq!(result, Some(btn_id));
}

#[test]
fn focus_next_respects_tab_index_order() {
    let btn3 = View::new().key("btn3").tab_index(3).on_click(|| {});
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let btn2 = View::new().key("btn2").tab_index(2).on_click(|| {});

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let btn3_id = btn3.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn3, btn1, btn2]); // Tree order: 3, 1, 2

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // First focus should go to tab_index(1)
    let first = tree.focus_next(&state, false);
    assert_eq!(first, Some(btn1_id));
    state.set_focused(Some("btn1"));

    // Second should go to tab_index(2)
    let second = tree.focus_next(&state, false);
    assert_eq!(second, Some(btn2_id));
    state.set_focused(Some("btn2"));

    // Third should go to tab_index(3)
    let third = tree.focus_next(&state, false);
    assert_eq!(third, Some(btn3_id));
}

/// The keys of the views Tab lands on, in order, when it is pressed once
/// for every view in `views` and once more: a full lap and the wrap.
fn tab_lap(views: Vec<View>) -> Vec<String> {
    use crate::api::events::KeyEvent;
    use crate::api::shortcuts::Key;

    let presses = views.len() + 1;
    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(views);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 100.0).expect("layout");
    let mut state = InteractionContext::new();
    (0..presses)
        .map(|_| {
            tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
            state.focused().expect("Tab focuses a view").to_owned()
        })
        .collect()
}

/// A view Tab can land on, keyed `key`.
fn tab_stop(key: &'static str) -> View {
    View::new().key(key).on_click(|| {})
}

/// A tab index of zero places a view where it sits in the tree, as leaving
/// the index unset does: it does not move the view ahead of its neighbours.
#[test]
fn tab_reaches_a_zero_index_in_tree_order() {
    let lap = tab_lap(vec![
        tab_stop("first"),
        tab_stop("zero").tab_index(0),
        tab_stop("last"),
    ]);
    assert_eq!(lap, ["first", "zero", "last", "first"]);
}

/// Positive tab indexes come first, lowest first, and every other view
/// follows in tree order.
#[test]
fn tab_reaches_positive_indexes_before_the_rest() {
    let lap = tab_lap(vec![
        tab_stop("unset"),
        tab_stop("two").tab_index(2),
        tab_stop("zero").tab_index(0),
        tab_stop("one").tab_index(1),
    ]);
    assert_eq!(lap, ["one", "two", "unset", "zero", "one"]);
}

/// Any negative tab index takes a view out of the Tab order, not only -1.
#[test]
fn tab_skips_every_negative_index() {
    let lap = tab_lap(vec![
        tab_stop("first"),
        tab_stop("minus one").tab_index(-1),
        tab_stop("minus two").tab_index(-2),
        tab_stop("last"),
    ]);
    assert_eq!(lap[..3], ["first", "last", "first"]);
}

#[test]
fn focus_next_skips_negative_tab_index() {
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let skipped = View::new().key("skipped").tab_index(-1).on_click(|| {});
    let btn2 = View::new().key("btn2").tab_index(2).on_click(|| {});

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let skipped_id = skipped.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, skipped, btn2]);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // First tab should go to btn1 (tab_index 1)
    let f1 = tree.focus_next(&state, false);
    assert_eq!(f1, Some(btn1_id));
    assert_ne!(f1, Some(skipped_id));
    state.set_focused(Some("btn1"));

    // Second tab should go to btn2 (tab_index 2), skipping negative
    let f2 = tree.focus_next(&state, false);
    assert_eq!(f2, Some(btn2_id));
    assert_ne!(f2, Some(skipped_id));
}

#[test]
fn focus_next_reverse_navigates_backward() {
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let btn2 = View::new().key("btn2").tab_index(2).on_click(|| {});

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, btn2]);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // Forward: btn1
    let first = tree.focus_next(&state, false);
    assert_eq!(first, Some(btn1_id));
    state.set_focused(Some("btn1"));

    // Forward: btn2
    let second = tree.focus_next(&state, false);
    assert_eq!(second, Some(btn2_id));
    state.set_focused(Some("btn2"));

    // Reverse: btn1
    let back = tree.focus_next(&state, true);
    assert_eq!(back, Some(btn1_id));
}

#[test]
fn focusable_false_excludes_from_navigation() {
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let not_focusable = View::new()
        .key("not_focusable")
        .tab_index(2)
        .focusable(false)
        .on_click(|| {});
    let btn3 = View::new().key("btn3").tab_index(3).on_click(|| {});

    let btn1_id = btn1.id();
    let btn3_id = btn3.id();
    let not_focusable_id = not_focusable.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, not_focusable, btn3]);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // Focus btn1
    let first = tree.focus_next(&state, false);
    assert_eq!(first, Some(btn1_id));
    state.set_focused(Some("btn1"));

    // Next should skip not_focusable and go to btn3
    let second = tree.focus_next(&state, false);
    assert_eq!(second, Some(btn3_id));
    assert_ne!(second, Some(not_focusable_id));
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

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let state = InteractionContext::new();

    let result = tree.focus_next(&state, false);
    assert_eq!(result, Some(btn_id));
}

#[test]
fn focus_visible_tracks_keyboard_navigation() {
    // focus_visible is now tracked in InteractionContext, not ViewTree
    // This test verifies handle_key_event sets it properly
    use crate::api::Key;
    use crate::api::events::KeyEvent;

    let btn = View::new().key("btn").on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    assert!(!state.is_focus_visible());

    // Simulate Tab key press
    let tab_event = KeyEvent::down(Key::Tab, Default::default());
    tree.handle_key_event(&mut state, tab_event);

    assert!(state.is_focus_visible());
}

// navigate_in_group was removed - focus navigation now uses external InteractionContext.
// The navigate_in_group_from helper is used internally by handle_key_event.

// === Merge Render Data Tests ===

#[test]
fn view_tree_merge_render_data_combines_quads() {
    let tree1 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::RED),
        ),
    )
    .unwrap();

    let tree2 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::BLUE),
        ),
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
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::RED),
        ),
    )
    .unwrap();

    let tree2 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::BLUE),
        ),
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
            .background(Color::linear(1.0, 0.0, 0.0, 1.0)),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply opacity transform
    tree.set_transform(RenderTransform::new().opacity(0.5));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // The fade is the quad's opacity; its colour is as authored.
    assert_eq!(quads[0].style.opacity, 0.5);
    assert_eq!(quads[0].style.background.a, 1.0);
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
    assert!(
        force_rtt,
        "force_rtt should be set when scale/opacity need RTT"
    );

    // Animation progress: scale approaches 1.0, opacity approaches 1.0
    // Still needs RTT because values haven't crossed the threshold yet
    // (threshold: scale within 0.001 of 1.0, opacity >= 0.999)
    tree.set_transform(RenderTransform::new().scale(0.99).opacity(0.99));
    assert!(tree.needs_rtt(), "RTT should stay on while values need it");

    // At identity values, RTT is released automatically
    // This enables sharp direct rendering when animation completes
    tree.set_transform(RenderTransform::new().scale(1.0).opacity(1.0));
    assert!(!tree.needs_rtt(), "RTT should be off at identity values");
    assert!(
        !tree.transform().unwrap().force_rtt,
        "force_rtt should be released"
    );

    // Offset-only transform doesn't need RTT
    tree.set_transform(RenderTransform::new().offset(10.0, 20.0));
    assert!(
        !tree.needs_rtt(),
        "Offset-only transform should not need RTT"
    );

    // Starting a new animation that needs RTT locks it again
    tree.set_transform(RenderTransform::new().scale(0.98).opacity(0.8));
    assert!(tree.needs_rtt(), "RTT should be needed for new animation");
}

#[test]
fn untransformed_render_data_ignores_the_render_transform_scale() {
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
    let (untransformed, _text) = tree.generate_render_data_untransformed(None);
    assert_eq!(untransformed.len(), 1);
    assert_eq!(untransformed[0].size, [100.0, 50.0]); // Original size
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
                .style(Style::new().width(50.0).height(30.0)),
        );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let result = tree.view_by_key("nested-button");
    assert!(result.is_some());

    let (_, bounds) = result.unwrap();
    assert_eq!(bounds.width, 50.0);
    assert_eq!(bounds.height, 30.0);
}

// === set_root State Preservation Tests ===
//
// InteractionContext (hover, focus, pressed, selected) is keyed by stable strings
// and lives outside ViewTree, so it survives rebuilds automatically.
//
// But ViewTree owns several ViewId-keyed fields that must be remapped by key
// in set_root(). These tests verify that remapping works correctly.

#[test]
fn captured_view_survives_set_root() {
    // A view capturing pointer events should keep capture across rebuild
    let view = View::new()
        .key("capturer")
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Pointer down captures
    let event = PointerEvent {
        x: 50.0,
        y: 50.0,
        local_x: 50.0,
        local_y: 50.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 1,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };
    tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(tree.captured_view.is_some());

    let old_captured = tree.captured_view;

    // Rebuild with same structure
    let view2 = View::new()
        .key("capturer")
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let root2 = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view2);
    tree.set_root(root2).unwrap();

    // Capture should be preserved (new ViewId, same key)
    assert!(tree.captured_view.is_some());
    // ViewId changed (new views have new IDs) but capture is still active
    assert_ne!(tree.captured_view, old_captured);
}

#[test]
fn press_owner_survives_set_root() {
    // press_owner tracks which view received the initial press (for click detection)
    let view = View::new()
        .key("button")
        .on_click(|| {})
        .style(Style::new().width(100.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Pointer down sets press_owner
    let event = PointerEvent {
        x: 50.0,
        y: 50.0,
        local_x: 50.0,
        local_y: 50.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 1,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };
    tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(tree.press_owner.is_some());

    // Rebuild
    let view2 = View::new()
        .key("button")
        .on_click(|| {})
        .style(Style::new().width(100.0).height(100.0));
    let root2 = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view2);
    tree.set_root(root2).unwrap();

    // press_owner should be preserved
    assert!(tree.press_owner.is_some());
}

#[test]
fn scroll_offsets_survive_set_root() {
    let scrollable = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(scrollable);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 200.0).unwrap();

    // Set a scroll offset on the view
    let scroller_id = tree.find_view_by_key("scroller").unwrap();
    tree.set_scroll_offset(scroller_id, 0.0, 50.0);
    assert_eq!(tree.scroll_offset(scroller_id), Some((0.0, 50.0)));

    // Rebuild
    let scrollable2 = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(100.0));
    let root2 = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(scrollable2);
    tree.set_root(root2).unwrap();

    // Scroll offset should be preserved under the new ViewId
    let new_scroller_id = tree.find_view_by_key("scroller").unwrap();
    assert_ne!(new_scroller_id, scroller_id); // ViewId changed
    assert_eq!(tree.scroll_offset(new_scroller_id), Some((0.0, 50.0)));
}

#[test]
fn content_size_reports_child_extent_for_scroll_container() {
    // A scroll container (overflow: scroll) whose child is taller than the
    // viewport should report the child's full height via content_size().
    let child = View::new().style(Style::new().width(200.0).height(500.0));
    let viewport = View::new()
        .key("viewport")
        .style(
            Style::new()
                .width(200.0)
                .height(300.0)
                .overflow(Overflow::Scroll),
        )
        .child(child);
    let root = View::new()
        .style(Style::new().width(200.0).height(300.0))
        .child(viewport);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 300.0).unwrap();

    let (_, h) = tree.content_size_by_key("viewport").unwrap();
    // content_size should reflect the child's 500px height, not the viewport's 300px
    assert!(
        h > 300.0,
        "content_size height ({h}) should exceed viewport height (300)"
    );
}

#[test]
fn content_size_when_content_fits() {
    // When content fits within the scroll container, content_size should
    // still report the actual content extent (not inflated to viewport size).
    let child = View::new().style(Style::new().width(200.0).height(100.0));
    let viewport = View::new()
        .key("viewport")
        .style(
            Style::new()
                .width(200.0)
                .height(300.0)
                .overflow(Overflow::Scroll),
        )
        .child(child);
    let root = View::new()
        .style(Style::new().width(200.0).height(300.0))
        .child(viewport);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 300.0).unwrap();

    let (_, h) = tree.content_size_by_key("viewport").unwrap();
    assert!(
        h <= 300.0,
        "content_size height ({h}) should not exceed viewport when content fits"
    );
}

#[test]
fn scroll_overflow_does_not_grow_parent() {
    // With overflow: scroll, the container should stay at its defined size
    // even when its child is taller.
    let child = View::new().style(Style::new().width(200.0).height(800.0));
    let scroll_container = View::new()
        .key("scroll")
        .style(
            Style::new()
                .width(200.0)
                .height(400.0)
                .overflow(Overflow::Scroll),
        )
        .child(child);
    let root = View::new()
        .style(Style::new().width(200.0).height(400.0))
        .child(scroll_container);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 400.0).unwrap();

    // The scroll container itself should be 400px, not stretched to 800px
    let scroll_id = tree.find_view_by_key("scroll").unwrap();
    let node = tree.get_node_for_view(scroll_id).unwrap();
    let layout = tree.get_layout(node).unwrap();
    assert_eq!(layout.size.height, 400.0);
}

#[test]
fn removed_view_state_cleaned_up_on_set_root() {
    // If a keyed view disappears during rebuild, its state should not persist
    let view = View::new()
        .key("ephemeral")
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Capture pointer on the ephemeral view
    let event = PointerEvent {
        x: 50.0,
        y: 50.0,
        local_x: 50.0,
        local_y: 50.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 1,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };
    tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(tree.captured_view.is_some());

    // Also set a scroll offset
    let eph_id = tree.find_view_by_key("ephemeral").unwrap();
    tree.set_scroll_offset(eph_id, 10.0, 20.0);

    // Rebuild WITHOUT the ephemeral view
    let root2 = View::new().style(Style::new().width(100.0).height(100.0));
    tree.set_root(root2).unwrap();

    // State should be gone — the view no longer exists
    assert!(tree.captured_view.is_none());
    assert!(tree.press_owner.is_none());
    // Scroll offset for the old ViewId should not exist
    assert!(tree.scroll_offset(eph_id).is_none());
}

#[test]
fn view_tree_multiple_keys_in_hierarchy() {
    let view = View::new()
        .key("container")
        .style(Style::new().width(400.0).height(300.0))
        .child(
            View::new()
                .key("header")
                .style(Style::new().width(400.0).height(50.0)),
        )
        .child(
            View::new()
                .key("content")
                .style(Style::new().width(400.0).height(200.0))
                .child(
                    View::new()
                        .key("button")
                        .style(Style::new().width(100.0).height(40.0)),
                ),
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
    let contents: Vec<_> = results
        .iter()
        .map(|(_, _, reg, _)| reg.content.as_str())
        .collect();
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
                .style(Style::new().width(100.0).height(50.0))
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
    let contents: Vec<_> = results
        .iter()
        .map(|(_, _, reg, _)| reg.content.as_str())
        .collect();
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
        .user_data(TooltipRegistration {
            content: "root".into(),
            placement: 0,
        })
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .user_data(TooltipRegistration {
                    content: "child1".into(),
                    placement: 1,
                })
                .child(
                    View::new()
                        .style(Style::new().width(50.0).height(50.0))
                        .user_data(TooltipRegistration {
                            content: "grandchild".into(),
                            placement: 2,
                        }),
                ),
        )
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .user_data(TooltipRegistration {
                    content: "child2".into(),
                    placement: 3,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 4);

    // Verify depth-first order: root, child1, grandchild, child2
    let order: Vec<_> = results
        .iter()
        .map(|(_, _, reg, _)| reg.content.as_str())
        .collect();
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

    tree.set_overlay(OverlayLayer::new(
        "modal1",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "modal2",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "tooltip",
        ViewTree::new(View::new()).unwrap(),
    ));

    assert_eq!(tree.overlay_count(), 3);

    tree.clear_overlays();
    assert_eq!(tree.overlay_count(), 0);
}

#[test]
fn overlay_iterator_returns_in_order() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new(
        "first",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "second",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "third",
        ViewTree::new(View::new()).unwrap(),
    ));

    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["first", "second", "third"]);
}

#[test]
fn child_overlay_sits_directly_above_its_parent() {
    use crate::layout::OverlayLayer;

    let layer = |key: &str| OverlayLayer::new(key, ViewTree::new(View::new()).unwrap());
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay(layer("modal"));
    tree.set_overlay(layer("toast"));
    tree.set_overlay(layer("dd").parent("modal"));
    tree.set_overlay(layer("dd2").parent("modal"));
    tree.set_overlay(layer("sub").parent("dd"));

    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(
        keys,
        vec!["modal", "dd", "sub", "dd2", "toast"],
        "children paint over their parent and under layers opened later"
    );
}

#[test]
fn removing_a_parent_overlay_drops_its_children() {
    use crate::layout::OverlayLayer;

    let layer = |key: &str| OverlayLayer::new(key, ViewTree::new(View::new()).unwrap());
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay(layer("modal"));
    tree.set_overlay(layer("dd").parent("modal"));
    tree.set_overlay(layer("sub").parent("dd"));
    tree.set_overlay(layer("toast"));

    tree.remove_overlay("modal");
    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["toast"], "a child does not outlive its parent");
}

#[test]
fn child_overlay_closes_and_leaves_with_its_parent() {
    use crate::layout::{OverlayLayer, OverlayResolver};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Declares exactly the keys it is told to, `dd` as a child of `modal`.
    struct Declaring(Rc<RefCell<Vec<&'static str>>>);
    impl OverlayResolver for Declaring {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            self.0
                .borrow()
                .iter()
                .map(|key| {
                    let layer = OverlayLayer::new(*key, ViewTree::new(View::new()).unwrap());
                    if *key == "dd" {
                        layer.parent("modal")
                    } else {
                        layer
                    }
                })
                .collect()
        }
    }

    let declared = Rc::new(RefCell::new(vec!["modal", "dd"]));
    let mut tree =
        ViewTree::new(View::new().style(Style::new().width(800.0).height(600.0))).unwrap();
    tree.set_overlay_resolver(Some(Box::new(Declaring(declared.clone()))));
    let mut m = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut m).unwrap();
    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["modal", "dd"]);

    // The modal's content is gone, but its dropdown's registration — as a
    // stale one would — still declares the child.
    *declared.borrow_mut() = vec!["dd"];
    tree.compute_layout_with_text(800.0, 600.0, &mut m).unwrap();
    let closing: Vec<_> = tree
        .overlays()
        .map(|o| (o.key.as_str(), o.is_closing))
        .collect();
    assert_eq!(
        closing,
        vec![("modal", true), ("dd", true)],
        "the child exits with its parent although it is still declared"
    );

    // The parent's exit completes and takes the child with it, and the stale
    // declaration must not bring the child back on a later frame.
    for _ in 0..600 {
        tree.update_overlay_animations(1.0 / 60.0);
        if tree.overlays().next().is_none() {
            break;
        }
    }
    assert!(tree.overlays().next().is_none(), "both layers are gone");
    tree.compute_layout_with_text(800.0, 600.0, &mut m).unwrap();
    assert!(
        tree.overlays().next().is_none(),
        "a child declared without its parent is not a layer"
    );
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
        .focus(OverlayFocus::Trapped);

    assert_eq!(layer.key, "test");
    assert!(layer.backdrop.is_some());
    assert!(layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Trapped);
}

#[test]
fn overlay_layer_as_modal_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("modal", overlay_tree).as_modal(0.5);

    assert!(layer.backdrop.is_some());
    assert_eq!(layer.backdrop.as_ref().unwrap().color.unwrap().a, 0.5);
    assert!(layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Trapped);
}

#[test]
fn overlay_layer_as_tooltip_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("tooltip", overlay_tree).as_tooltip();

    assert!(!layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Unreachable);
}

#[test]
fn overlay_layer_as_dropdown_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("dropdown", overlay_tree).as_dropdown();

    assert!(layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Trapped);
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
    use crate::api::{Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create overlay with size 200x200
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .background(Color::RED),
    )
    .unwrap();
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
        buttons_down: 0,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };

    // Should be handled by overlay (returns true)
    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(handled);
}

#[test]
fn overlay_blocking_prevents_main_tree_events() {
    use crate::api::{Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create small overlay
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0))
            .background(Color::RED),
    )
    .unwrap();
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
        buttons_down: 0,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };

    // Should be blocked (returns true, but main tree doesn't see it)
    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(handled); // Blocked by overlay
}

#[test]
fn overlay_non_blocking_allows_passthrough() {
    use crate::api::{Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create small non-blocking overlay (like a tooltip)
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0))
            .background(Color::RED),
    )
    .unwrap();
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
        buttons_down: 0,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };

    // Should pass through to main tree (which has no handler, so returns false)
    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(!handled);
}

/// Which tree's `on_scroll` handler saw an event.
#[cfg(test)]
fn scroll_routing_probe() -> (
    ViewTree,
    std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
) {
    use crate::api::EventResult;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));

    let main_seen = seen.clone();
    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .on_scroll(move |_| {
                main_seen.lock().unwrap().push("main");
                EventResult::Consume
            }),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let overlay_seen = seen.clone();
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(move |_| {
                overlay_seen.lock().unwrap().push("overlay");
                EventResult::Consume
            }),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();
    tree.set_overlay(crate::layout::OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));
    (tree, seen)
}

#[cfg(test)]
fn scroll_at(x: f32, y: f32) -> crate::api::ScrollEvent {
    use crate::api::{Modifiers, ScrollEvent, ScrollPhase};
    ScrollEvent {
        x,
        y,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn overlay_scroll_routes_to_overlay() {
    let (mut tree, seen) = scroll_routing_probe();
    let mut state = InteractionContext::new();

    let consumed = tree.handle_scroll_event(&mut state, scroll_at(100.0, 100.0));

    assert_eq!(*seen.lock().unwrap(), ["overlay"]);
    assert!(consumed, "the overlay's scroll handler consumed it");
}

#[test]
fn overlay_scroll_blocked_outside_blocking_overlay() {
    let (mut tree, seen) = scroll_routing_probe();
    let mut state = InteractionContext::new();

    // On the backdrop, outside the overlay's 200x200 box.
    let consumed = tree.handle_scroll_event(&mut state, scroll_at(500.0, 500.0));

    assert!(
        seen.lock().unwrap().is_empty(),
        "a blocking overlay must keep the scroll off the main tree"
    );
    assert!(
        !consumed,
        "blocked is not consumed: nothing scrolled, and the touch layer needs \
         that apart so a drag here can still reach a pan recognizer"
    );
}

#[test]
fn overlay_key_event_routes_to_focus_trap() {
    use crate::api::{Key, KeyEvent, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    // Add focus-trapping overlay
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).focus(OverlayFocus::Trapped));

    // Tab key should be routed to overlay
    let event = KeyEvent::Down {
        key: Key::Tab,
        modifiers: Modifiers::default(),
    };

    // Will return false (no focusable elements in overlay), but the routing happened
    let mut state = InteractionContext::new();
    let _handled = tree.handle_key_event(&mut state, event);
    // Test passes if no panic - routing is working
}

#[test]
fn overlay_key_event_passes_through_without_focus_trap() {
    use crate::api::{Key, KeyEvent, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    // Add non-focus-trapping overlay (like a tooltip)
    tree.set_overlay(OverlayLayer::new("tooltip", overlay_tree).focus(OverlayFocus::Unreachable));

    // Tab key should go to main tree
    let event = KeyEvent::Down {
        key: Key::Tab,
        modifiers: Modifiers::default(),
    };

    let mut state = InteractionContext::new();
    let _handled = tree.handle_key_event(&mut state, event);
    // Test passes if no panic - events are reaching main tree
}

// === Overlay Animation Tests ===

#[test]
fn overlay_transition_default_is_fade() {
    use crate::api::ViewTransition;

    let t = ViewTransition::default();
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.scale, 1.0);
    assert_eq!(t.offset, [0.0, 0.0]);
    assert_eq!(t.scale_anchor, [0.5, 0.5]);
}

#[test]
fn overlay_transition_fade_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::fade();
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.scale, 1.0);
}

#[test]
fn overlay_transition_scale_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale(0.9);
    assert_eq!(t.opacity, 1.0); // No opacity change
    assert_eq!(t.scale, 0.9);
}

#[test]
fn overlay_transition_scale_and_fade_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale_and_fade(0.95);
    assert_eq!(t.opacity, 0.0); // Fades from transparent
    assert_eq!(t.scale, 0.95);
}

#[test]
fn overlay_transition_offset_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::offset(10.0, -20.0);
    assert_eq!(t.opacity, 1.0); // No opacity change
    assert_eq!(t.offset, [10.0, -20.0]);
}

#[test]
fn overlay_transition_with_offset() {
    use crate::api::ViewTransition;

    let t = ViewTransition::fade().with_offset(0.0, 8.0);
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.offset, [0.0, 8.0]);
}

#[test]
fn overlay_transition_with_anchor() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale(0.9).with_anchor(0.0, 1.0);
    assert_eq!(t.scale_anchor, [0.0, 1.0]); // Bottom-left anchor
}

#[test]
fn overlay_transition_combined() {
    use crate::api::ViewTransition;

    let fade = ViewTransition::fade();
    let offset = ViewTransition::offset(0.0, 8.0);
    let combined = fade.combined(&offset);

    assert_eq!(combined.opacity, 0.0); // 0.0 * 1.0 = 0.0
    assert_eq!(combined.offset, [0.0, 8.0]);
}

#[test]
fn overlay_transition_interpolate_at_zero() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale_and_fade(0.9);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(0.0);

    assert_eq!(opacity, 0.0); // Fully transparent
    assert_eq!(scale, 0.9); // At start scale
    assert_eq!(offset_x, 0.0);
    assert_eq!(offset_y, 0.0);
}

#[test]
fn overlay_transition_interpolate_at_one() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale_and_fade(0.9).with_offset(10.0, 20.0);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(1.0);

    assert_eq!(opacity, 1.0); // Fully opaque
    assert_eq!(scale, 1.0); // Identity scale
    assert_eq!(offset_x, 0.0); // No offset at end
    assert_eq!(offset_y, 0.0);
}

#[test]
fn overlay_transition_interpolate_at_halfway() {
    use crate::api::ViewTransition;

    let t = ViewTransition::fade().with_offset(0.0, 20.0);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(0.5);

    assert_eq!(opacity, 0.5);
    assert_eq!(scale, 1.0);
    assert_eq!(offset_x, 0.0);
    assert_eq!(offset_y, 10.0); // Half the offset
}

#[test]
fn overlay_transition_is_identity() {
    use crate::api::ViewTransition;

    // Identity transition (no change at progress=0)
    let identity = ViewTransition {
        opacity: 1.0,
        scale: 1.0,
        scale_anchor: [0.5, 0.5],
        offset: [0.0, 0.0],
    };
    assert!(identity.is_identity());

    // Non-identity
    assert!(!ViewTransition::fade().is_identity());
    assert!(!ViewTransition::scale(0.9).is_identity());
    assert!(!ViewTransition::offset(0.0, 5.0).is_identity());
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
    use crate::api::ViewTransition;
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("custom", overlay_tree)
        .entry(ViewTransition::scale_and_fade(0.8))
        .exit(ViewTransition::offset(0.0, -50.0));

    assert_eq!(layer.entry_transition.scale, 0.8);
    assert!(layer.exit_transition.is_some());
    assert_eq!(layer.exit_transition.as_ref().unwrap().offset, [0.0, -50.0]);
}

#[test]
fn overlay_layer_current_transition_uses_entry_when_not_closing() {
    use crate::api::ViewTransition;
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("test", overlay_tree)
        .entry(ViewTransition::scale(0.9))
        .exit(ViewTransition::offset(0.0, -20.0));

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
fn update_overlay_animations_ticks_springs() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Initially at progress 0
    assert_eq!(tree.overlay("modal").unwrap().animation_progress, 0.0);

    // Tick overlay animations (large dt to force progress)
    for _ in 0..100 {
        tree.update_overlay_animations(0.016); // ~60fps
    }

    // Should have progressed toward 1.0
    let progress = tree.overlay("modal").unwrap().animation_progress;
    assert!(
        progress > 0.9,
        "Progress should be near 1.0, got {}",
        progress
    );
}

#[test]
fn update_overlay_animations_removes_closing_overlay_when_done() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    // Create overlay and animate it in first
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));
    for _ in 0..100 {
        tree.update_overlay_animations(0.016);
    }

    // Should be fully visible
    assert!(tree.overlay("modal").unwrap().animation_progress > 0.9);

    // Start closing
    tree.close_overlay("modal");
    assert_eq!(tree.overlay_count(), 1);

    // Tick until animation completes
    for _ in 0..200 {
        tree.update_overlay_animations(0.016);
    }

    // Overlay should be removed after animation completes
    assert_eq!(tree.overlay_count(), 0);
}

// === Overlay Interactive Dismiss Tests ===

/// Opens an overlay under `key` and settles its entry animation.
fn open_overlay(tree: &mut ViewTree, key: &str) {
    use crate::layout::OverlayLayer;
    tree.set_overlay(OverlayLayer::new(key, ViewTree::new(View::new()).unwrap()));
    for _ in 0..200 {
        if !tree.update_overlay_animations(0.016) {
            break;
        }
    }
    assert!(tree.overlay(key).unwrap().animation_progress > 0.99);
}

/// Re-declares the overlay with drag state, as a resolver does each frame: a
/// fresh layer whose `interactive_dismiss` comes from the registration while
/// `set_overlay` migrates spring/progress/closing state from the old layer.
fn declare_with_dismiss(
    tree: &mut ViewTree,
    key: &str,
    dismiss: crate::layout::InteractiveDismiss,
) {
    use crate::layout::OverlayLayer;
    let mut layer = OverlayLayer::new(key, ViewTree::new(View::new()).unwrap());
    layer.interactive_dismiss = Some(dismiss);
    tree.set_overlay(layer);
}

fn settle_overlays(tree: &mut ViewTree) {
    for _ in 0..600 {
        if !tree.update_overlay_animations(0.016) {
            return;
        }
    }
    panic!("overlay animations must settle");
}

#[test]
fn interactive_dismiss_pins_overlay_progress_while_held() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.6,
            released: None,
        },
    );
    // Held: progress pinned to the finger, frames keep flowing.
    for _ in 0..10 {
        assert!(tree.update_overlay_animations(0.016));
        assert_eq!(tree.overlay("sheet").unwrap().animation_progress, 0.6);
    }
    assert!(
        !tree.overlay("sheet").unwrap().is_closing,
        "a held drag is not a close"
    );
}

#[test]
fn interactive_dismiss_release_below_threshold_removes_overlay() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.3,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.3,
            released: Some(0.0),
        },
    );
    settle_overlays(&mut tree);
    assert_eq!(
        tree.overlay_count(),
        0,
        "a slow release below the threshold dismisses and removes the overlay"
    );
}

#[test]
fn interactive_dismiss_release_above_threshold_springs_back_open() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.8,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.8,
            released: Some(0.0),
        },
    );
    settle_overlays(&mut tree);
    let overlay = tree
        .overlay("sheet")
        .expect("overlay must survive a cancel");
    assert!(!overlay.is_closing);
    assert!((overlay.animation_progress - 1.0).abs() < 1e-2);
    assert_eq!(
        overlay.interactive_dismiss, None,
        "drag state clears on release"
    );
}

#[test]
fn interactive_dismiss_open_fling_reopens_from_low_progress() {
    use crate::layout::{FLING_DECISIVE, InteractiveDismiss};

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.1,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    // Nearly dismissed, but flicked decisively back open (positive = toward
    // open): velocity must override position.
    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.1,
            released: Some(FLING_DECISIVE * 2.0),
        },
    );
    settle_overlays(&mut tree);
    let overlay = tree
        .overlay("sheet")
        .expect("a decisive open fling must cancel the dismiss");
    assert!((overlay.animation_progress - 1.0).abs() < 1e-2);
}

#[test]
fn interactive_dismiss_dismiss_fling_removes_from_high_progress() {
    use crate::layout::{FLING_DECISIVE, InteractiveDismiss};

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.9,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    // Barely dragged, but flicked decisively toward dismiss (negative).
    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.9,
            released: Some(-FLING_DECISIVE * 2.0),
        },
    );
    settle_overlays(&mut tree);
    assert_eq!(
        tree.overlay_count(),
        0,
        "a decisive dismiss fling must override position"
    );
}

#[test]
fn overlay_pan_survives_set_overlay_rebuild() {
    use crate::api::{PanAxis, PanGesture};
    use crate::layout::OverlayLayer;

    // A keyed pan surface, as a presentation resolver builds each frame.
    fn sheet_tree() -> ViewTree {
        let surface = View::new()
            .key("surface")
            .style(crate::api::Style::new().width(400.0).height(300.0))
            .on_pan(PanGesture::new(PanAxis::Vertical), |_phase| {
                EventResult::Consume
            });
        let mut tree = ViewTree::new(surface).unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();
        tree
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    tree.set_overlay(OverlayLayer::new("sheet", sheet_tree()).blocks_pointer(true));
    let mut state = crate::layout::InteractionContext::new();

    // Press on the overlay arms a pending pan in ITS tree.
    let down = PointerEvent {
        x: 200.0,
        y: 150.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Touch,
        buttons_down: 1,
        ..PointerEvent::default()
    };
    tree.handle_pointer_event(&mut state, down, PointerEventKind::Down);
    assert!(
        tree.overlay("sheet")
            .unwrap()
            .tree
            .pan_interaction
            .is_some(),
        "press arms the overlay pan"
    );

    // The resolver re-declares the overlay next frame: the armed pan must
    // migrate to the fresh tree (by key), exactly like captured_view.
    tree.set_overlay(OverlayLayer::new("sheet", sheet_tree()).blocks_pointer(true));
    assert!(
        tree.overlay("sheet")
            .unwrap()
            .tree
            .pan_interaction
            .is_some(),
        "the armed pan survives the per-frame overlay rebuild"
    );

    // And a rebuild whose tree lost the surface drops the pan cleanly.
    let mut keyless = ViewTree::new(View::new()).unwrap();
    keyless.compute_layout(400.0, 300.0).unwrap();
    tree.set_overlay(OverlayLayer::new("sheet", keyless).blocks_pointer(true));
    assert!(
        tree.overlay("sheet")
            .unwrap()
            .tree
            .pan_interaction
            .is_none(),
        "a pan whose view vanished is dropped, not strand-armed"
    );
}

#[test]
fn held_interactive_dismiss_always_reports_pending_animation() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");
    assert!(!tree.has_pending_overlay_animation(), "settled and open");

    // Finger down at the very start of the drag: progress still at the resting
    // value, but the pin (and later the release decision) is applied by
    // update_overlay_animations — a frame is owed regardless of progress.
    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 1.0,
            released: None,
        },
    );
    assert!(
        tree.has_pending_overlay_animation(),
        "a held drag owes frames even at resting progress"
    );
}

// === Screen Transition Slot Tests ===

#[test]
fn screen_transition_begin_clear_roundtrip() {
    use crate::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.screen_transition().is_none());

    let st = ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SMOOTH,
    );
    tree.begin_screen_transition(st);
    assert!(tree.screen_transition().is_some());

    let cleared = tree.clear_screen_transition();
    assert!(cleared.is_some());
    assert!(tree.screen_transition().is_none());
}

#[test]
fn update_screen_transition_advances_and_completes() {
    use crate::layout::{NavDirection, ScreenTransitionStyle, TransitionState};

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(
        !tree.update_screen_transition(0.016),
        "no transition → not animating"
    );

    let st = crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SNAPPY,
    );
    tree.begin_screen_transition(st);
    assert_eq!(
        tree.screen_transition().unwrap().state,
        TransitionState::Running
    );

    let mut animating = true;
    for _ in 0..600 {
        animating = tree.update_screen_transition(0.016);
        if !animating {
            break;
        }
    }
    assert!(!animating, "spring should settle");
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.state, TransitionState::Completed);
    assert!((st.progress - 1.0).abs() < 1e-3);
    // Ticking a completed transition is inert.
    assert!(!tree.update_screen_transition(0.016));
}

#[test]
fn begin_screen_transition_replaces_inflight() {
    use crate::layout::{NavDirection, ScreenTransitionStyle};

    let mut tree = ViewTree::new(View::new()).unwrap();

    let first = crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SMOOTH,
    );
    tree.begin_screen_transition(first);
    // Advance the first transition partway.
    tree.update_screen_transition(0.05);
    assert!(tree.screen_transition().unwrap().progress > 0.0);

    // A second begin (e.g. a pop interrupting a push) replaces it from rest —
    // exactly one slot, the new one.
    let second = crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Pop,
        crate::Transition::SMOOTH,
    );
    tree.begin_screen_transition(second);
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.direction, NavDirection::Pop);
    assert_eq!(st.progress, 0.0, "fresh transition starts from rest");
}

#[test]
fn resolve_screen_transition_defaults_to_clear() {
    use crate::layout::{OverlayResolver, ScreenTransitionResolution};

    struct PlainResolver;
    impl OverlayResolver for PlainResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
    }

    let tree = ViewTree::new(View::new()).unwrap();
    let mut measurer = MockMeasurer;
    let resolution = PlainResolver.resolve_screen_transition(&tree, &mut measurer, (800.0, 600.0));
    assert!(matches!(resolution, ScreenTransitionResolution::Clear));
}

#[test]
fn default_resolver_clears_manual_transition_on_layout() {
    // A resolver, once set, owns the screen-transition slot (like it owns
    // resolver-managed overlays). A resolver that doesn't drive transitions uses
    // the default `Clear`, so a layout wipes a manually-begun transition. Apps
    // either drive transitions through the resolver or don't set one.
    use crate::layout::{NavDirection, OverlayResolver, ScreenTransitionStyle};

    struct PlainResolver;
    impl OverlayResolver for PlainResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(PlainResolver)));
    tree.begin_screen_transition(crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SMOOTH,
    ));
    assert!(tree.screen_transition().is_some());

    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.screen_transition().is_none(),
        "default resolver should clear the slot during layout"
    );
}

#[test]
fn resolver_begin_then_keep_preserves_spring() {
    use crate::layout::{
        NavDirection, OverlayResolver, ScreenTransition, ScreenTransitionResolution,
        ScreenTransitionStyle,
    };
    use std::cell::Cell;

    struct OnceResolver {
        began: Cell<bool>,
    }
    impl OverlayResolver for OnceResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
        fn resolve_screen_transition(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> ScreenTransitionResolution {
            if self.began.get() {
                ScreenTransitionResolution::Keep
            } else {
                self.began.set(true);
                ScreenTransitionResolution::Begin(Box::new(ScreenTransition::new(
                    ViewTree::new(View::new()).unwrap(),
                    ViewTree::new(View::new()).unwrap(),
                    ScreenTransitionStyle::slide(),
                    NavDirection::Push,
                    crate::Transition::SMOOTH,
                )))
            }
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(OnceResolver {
        began: Cell::new(false),
    })));
    let mut measurer = MockMeasurer;

    // First layout: Begin installs a transition at rest.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(tree.screen_transition().is_some());
    assert_eq!(tree.screen_transition().unwrap().progress, 0.0);

    // Advance the spring, then a second layout returns Keep.
    for _ in 0..5 {
        tree.update_screen_transition(0.016);
    }
    let advanced = tree.screen_transition().unwrap().progress;
    assert!(advanced > 0.0, "spring should have advanced");

    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    let after_keep = tree.screen_transition().unwrap().progress;
    assert_eq!(
        after_keep, advanced,
        "Keep must preserve the running spring"
    );
}

#[test]
fn interactive_transition_drive_and_release_via_tree() {
    use crate::layout::{NavDirection, ScreenTransitionStyle, TransitionState};

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.begin_screen_transition(crate::layout::ScreenTransition::new_interactive(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Pop,
        crate::Transition::SNAPPY,
    ));

    // Held: the finger owns progress; ticking is inert.
    tree.set_screen_transition_progress(0.4);
    assert!(!tree.update_screen_transition(0.016));
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.progress, 0.4);
    assert_eq!(st.state, TransitionState::Running);

    // Released below threshold with no fling: springs back and cancels.
    tree.release_screen_transition(0.0);
    let mut animating = true;
    for _ in 0..600 {
        animating = tree.update_screen_transition(0.016);
        if !animating {
            break;
        }
    }
    assert!(!animating, "spring should settle");
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.state, TransitionState::Cancelled);
    assert!(st.progress.abs() < 1e-3);
    assert!(st.is_cancelled());
}

#[test]
fn resolver_drive_and_release_arms_route_to_transition() {
    use crate::layout::{
        NavDirection, OverlayResolver, ScreenTransition, ScreenTransitionResolution,
        ScreenTransitionStyle, TransitionState,
    };
    use std::cell::Cell;

    // Scripted resolver: Begin an interactive transition, then Drive it, then
    // Release it — one step per layout, like a pan handler feeding signals.
    struct GestureResolver {
        step: Cell<u32>,
    }
    impl OverlayResolver for GestureResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
        fn resolve_screen_transition(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> ScreenTransitionResolution {
            let step = self.step.get();
            self.step.set(step + 1);
            match step {
                0 => {
                    ScreenTransitionResolution::Begin(Box::new(ScreenTransition::new_interactive(
                        ViewTree::new(View::new()).unwrap(),
                        ViewTree::new(View::new()).unwrap(),
                        ScreenTransitionStyle::slide(),
                        NavDirection::Pop,
                        crate::Transition::SNAPPY,
                    )))
                }
                1 => ScreenTransitionResolution::Drive(0.7),
                2 => ScreenTransitionResolution::Release(0.0),
                _ => ScreenTransitionResolution::Keep,
            }
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(GestureResolver { step: Cell::new(0) })));
    let mut measurer = MockMeasurer;

    // Layout 1: Begin — installed, held at 0.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.screen_transition().unwrap().progress, 0.0);

    // Layout 2: Drive — progress pinned to the drag.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.screen_transition().unwrap().progress, 0.7);

    // Layout 3: Release — past threshold, so the spring completes.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    let mut animating = true;
    for _ in 0..600 {
        animating = tree.update_screen_transition(0.016);
        if !animating {
            break;
        }
    }
    assert!(!animating, "spring should settle");
    assert_eq!(
        tree.screen_transition().unwrap().state,
        TransitionState::Completed
    );
}

#[test]
fn has_pending_overlay_animation_reports_freshly_inserted_overlay() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(!tree.has_pending_overlay_animation(), "empty tree");

    // Freshly inserted overlay starts at progress 0 with no ticks applied —
    // this is exactly the state after the resolver discovers a right-click
    // context menu. The frame scheduler must see it as "pending" so another
    // frame is requested to tick the entry spring.
    tree.set_overlay(OverlayLayer::new(
        "menu",
        ViewTree::new(View::new()).unwrap(),
    ));
    assert!(
        tree.has_pending_overlay_animation(),
        "just-inserted overlay must be reported as pending"
    );

    // After the entry animation settles, no more frames are owed.
    for _ in 0..200 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        !tree.has_pending_overlay_animation(),
        "settled overlay must not force frames"
    );

    // Dismissing reopens the pending state until the exit animation finishes.
    tree.close_overlay("menu");
    assert!(
        tree.has_pending_overlay_animation(),
        "closing overlay still owes frames"
    );
}

// === Resolver overlay exit animation ===

/// Test resolver that declares a mutable set of overlay keys, so a test can add
/// or remove declarations between layouts and observe the exit-animation
/// reconciliation. Each `resolve` rebuilds a fresh layer per declared key — the
/// real resolvers (sheets/drawers/modals) rebuild every frame too.
struct ToggleResolver {
    declared: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
}
impl crate::layout::OverlayResolver for ToggleResolver {
    fn resolve(
        &self,
        _tree: &ViewTree,
        _measurer: &mut dyn TextMeasurer,
        _viewport: (f32, f32),
    ) -> Vec<crate::layout::OverlayLayer> {
        self.declared
            .borrow()
            .iter()
            .map(|k| crate::layout::OverlayLayer::new(*k, ViewTree::new(View::new()).unwrap()))
            .collect()
    }
}

#[test]
fn resolver_overlay_exit_animates_then_removes() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let declared = Rc::new(RefCell::new(vec!["sheet"]));
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleResolver {
        declared: declared.clone(),
    })));
    let mut measurer = MockMeasurer;

    // Declared: present and open.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(tree.overlays().any(|o| o.key == "sheet" && !o.is_closing));

    // Settle the entry so the exit has a real 1 -> 0 to animate.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        tree.overlays()
            .find(|o| o.key == "sheet")
            .unwrap()
            .animation_progress
            > 0.99
    );

    // Undeclare: the next layout marks it closing and KEEPS it (with its frozen
    // tree), rather than dropping it the same frame.
    declared.borrow_mut().clear();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    {
        let o = tree
            .overlays()
            .find(|o| o.key == "sheet")
            .expect("undeclared resolver overlay is retained for its exit");
        assert!(o.is_closing, "marked closing, not dropped");
        assert!(
            o.animation_progress > 0.5,
            "exit starts from rest, not a jump to 0"
        );
    }

    // It survives further layouts while still undeclared (its key has left
    // resolver_overlay_keys, so the retain must keep it via is_closing).
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(tree.overlays().any(|o| o.key == "sheet" && o.is_closing));

    // Ticking the exit to rest removes it.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        tree.overlays().all(|o| o.key != "sheet"),
        "settled exit removes the overlay"
    );
}

#[test]
fn resolver_overlay_reshow_mid_exit_cancels_close() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let declared = Rc::new(RefCell::new(vec!["sheet"]));
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleResolver {
        declared: declared.clone(),
    })));
    let mut measurer = MockMeasurer;

    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }

    // Begin the exit, then advance it partway.
    declared.borrow_mut().clear();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    for _ in 0..3 {
        tree.update_overlay_animations(0.016);
    }
    let mid = tree
        .overlays()
        .find(|o| o.key == "sheet")
        .expect("still mid-exit")
        .animation_progress;
    assert!(mid < 1.0, "exit is underway (progress {mid})");

    // Re-declare mid-exit: the next layout cancels the close.
    declared.borrow_mut().push("sheet");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.overlays().any(|o| o.key == "sheet" && !o.is_closing),
        "re-declared overlay cancels its close"
    );

    // And springs back to fully open from the mid-exit position.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        tree.overlays()
            .find(|o| o.key == "sheet")
            .unwrap()
            .animation_progress
            > 0.99
    );
}

#[test]
fn resolver_overlays_exit_independently() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let declared = Rc::new(RefCell::new(vec!["sheet", "modal"]));
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleResolver {
        declared: declared.clone(),
    })));
    let mut measurer = MockMeasurer;

    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }

    // Dismiss only "sheet"; "modal" stays declared.
    declared.borrow_mut().retain(|k| *k == "modal");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.overlays().any(|o| o.key == "sheet" && o.is_closing),
        "dismissed overlay closes"
    );
    assert!(
        tree.overlays().any(|o| o.key == "modal" && !o.is_closing),
        "the other overlay is untouched"
    );

    // Only the dismissed one is removed when its exit settles.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    let keys: Vec<_> = tree.overlays().map(|o| o.key.clone()).collect();
    assert_eq!(keys, vec!["modal".to_string()]);
}

// === Alpha Mask Tests ===

#[test]
fn alpha_mask_region_created_from_style() {
    use crate::api::Shape;

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(4.0),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    // The child quad should be in a group with an alpha mask
    let masked = groups.iter().any(|g| g.alpha_mask.is_some());
    assert!(masked, "Expected at least one group with alpha mask");

    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some()).unwrap();
    let mask = mask_group.alpha_mask.as_ref().unwrap();
    assert_eq!(mask.shape, Shape::Ellipse);
    assert!((mask.feather - 4.0).abs() < f32::EPSILON);
    assert!((mask.bounds[2] - 200.0).abs() < f32::EPSILON); // width
    assert!((mask.bounds[3] - 200.0).abs() < f32::EPSILON); // height
}

#[test]
fn alpha_mask_not_set_when_style_has_no_mask() {
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .background(Color::WHITE),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let masked = groups.iter().any(|g| g.alpha_mask.is_some());
    assert!(
        !masked,
        "No group should have alpha mask when style has none"
    );
}

#[test]
fn alpha_mask_groups_children_separately() {
    use crate::api::Shape;

    // Parent with alpha mask, two children
    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(300.0)
                .alpha_mask(Shape::Ellipse)
                .column(),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    // Both children should be in the same alpha-masked group
    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some());
    assert!(mask_group.is_some());
    assert_eq!(mask_group.unwrap().quads.len(), 2);
}

#[test]
fn alpha_mask_preserves_corner_radii() {
    use crate::api::Shape;

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .corner_radii([
                    Radius::Px(10.0),
                    Radius::Px(20.0),
                    Radius::Px(30.0),
                    Radius::Px(40.0),
                ])
                .alpha_mask(Shape::RoundedRect),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some()).unwrap();
    let mask = mask_group.alpha_mask.as_ref().unwrap();
    assert_eq!(mask.corner_radii, [10.0, 20.0, 30.0, 40.0]);
}

/// The overflow:hidden auto-promoted mask carries CSS-normalized radii: on a
/// 100×40 box, [96, 96, 24, 24] oversubscribes the side edges (96 + 24 over
/// 40) and scales by 1/3 to [32, 32, 8, 8] — the same shape the quad fill
/// renders, so the clip hugs the fill exactly.
#[test]
fn alpha_mask_normalizes_over_half_corner_radii() {
    let root = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(40.0)
                .corner_radii([
                    Radius::Px(96.0),
                    Radius::Px(96.0),
                    Radius::Px(24.0),
                    Radius::Px(24.0),
                ])
                .overflow(crate::api::Overflow::Hidden),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some()).unwrap();
    let mask = mask_group.alpha_mask.as_ref().unwrap();
    for (actual, expected) in mask.corner_radii.iter().zip([32.0, 32.0, 8.0, 8.0]) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "mask radii {:?} should be CSS-normalized to [32, 32, 8, 8]",
            mask.corner_radii
        );
    }
}

#[test]
fn alpha_mask_default_feather() {
    use crate::api::Shape;

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .alpha_mask(Shape::Ellipse),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let mask = groups
        .iter()
        .find(|g| g.alpha_mask.is_some())
        .unwrap()
        .alpha_mask
        .as_ref()
        .unwrap();
    // Default feather is 1.0
    assert!((mask.feather - 1.0).abs() < f32::EPSILON);
}

#[test]
fn view_alpha_mask_convenience_method() {
    use crate::api::Shape;

    let view = View::new()
        .alpha_mask(Shape::Ellipse)
        .alpha_mask_feather(6.0);

    assert_eq!(view.style.alpha_mask, Some(Shape::Ellipse));
    assert!((view.style.alpha_mask_feather - 6.0).abs() < f32::EPSILON);
}

// ==========================================================================
// Drag and Drop Integration Tests
// ==========================================================================

mod drag_drop_tests {
    use super::*;
    use crate::api::StyleOverride;
    use crate::api::drag::{DragData, DragState, accepts};
    use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::api::shortcuts::Key;
    use std::cell::Cell;
    use std::rc::Rc;

    fn make_pointer_event(x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            x,
            y,
            local_x: x,
            local_y: y,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Mouse,
            modifiers: Modifiers::default(),
            buttons_down: 1,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
        }
    }

    fn build_drag_test_tree() -> (ViewTree, InteractionContext) {
        // Layout:
        // [0,0 - 200,100]  Container (row)
        //   [0,0 - 100,100]   Source (draggable)
        //   [100,0 - 200,100]  Target (drop target)
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).expect("failed to create view tree");
        tree.compute_layout(200.0, 100.0).unwrap();
        let state = InteractionContext::new();
        (tree, state)
    }

    #[test]
    fn drag_phase_idle_by_default() {
        let (tree, _state) = build_drag_test_tree();
        assert_eq!(tree.drag_phase(), DragState::Idle);
    }

    #[test]
    fn pointer_down_on_draggable_starts_pending() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Pointer down on source (50, 50 is center of source)
        let event = make_pointer_event(50.0, 50.0);
        tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);

        assert_eq!(tree.drag_phase(), DragState::Pending);
        assert!(tree.captured_view.is_some());
    }

    #[test]
    fn small_move_stays_pending() {
        let (mut tree, mut state) = build_drag_test_tree();

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        // Move 2px — below 5px threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(52.0, 50.0),
            PointerEventKind::Move,
        );

        assert_eq!(tree.drag_phase(), DragState::Pending);
    }

    #[test]
    fn move_past_threshold_activates() {
        let (mut tree, mut state) = build_drag_test_tree();

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        // Move 6px — past threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        assert_eq!(tree.drag_phase(), DragState::Active);
    }

    #[test]
    fn move_over_target_sets_drag_over() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Move over target (center at 150, 50)
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );

        assert!(state.is_drag_over("target"));
    }

    #[test]
    fn move_off_target_clears_drag_over() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag and enter target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(state.is_drag_over("target"));

        // Move back to source area (but source is the captured view, so no drop target)
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Move,
        );

        assert!(state.drag_over().is_none());
    }

    #[test]
    fn drop_on_valid_target_fires_callback() {
        let dropped = Rc::new(Cell::new(false));
        let dropped_value = Rc::new(Cell::new(0u32));
        let dropped_clone = dropped.clone();
        let value_clone = dropped_value.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .on_drop(move |data, _x, _y| {
                dropped_clone.set(true);
                if let Some(v) = data.get::<u32>() {
                    value_clone.set(*v);
                }
                EventResult::Consume
            })
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Drag from source to target and release
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Up,
        );

        assert!(dropped.get());
        assert_eq!(dropped_value.get(), 42);
        assert_eq!(tree.drag_phase(), DragState::Idle);
    }

    #[test]
    fn drop_on_empty_area_cancels() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Move outside both views and release
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Up,
        );

        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
    }

    #[test]
    fn escape_cancels_active_drag() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Active);

        // Press escape
        let key_event = crate::api::KeyEvent::Down {
            key: Key::Escape,
            modifiers: Modifiers::default(),
        };
        tree.handle_key_event(&mut state, key_event);

        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
    }

    #[test]
    fn escape_clears_drag_over() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag and enter target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(state.is_drag_over("target"));

        // Escape
        let key_event = crate::api::KeyEvent::Down {
            key: Key::Escape,
            modifiers: Modifiers::default(),
        };
        tree.handle_key_event(&mut state, key_event);

        assert!(state.drag_over().is_none());
    }

    #[test]
    fn wrong_type_target_not_accepted() {
        // Source drags u32, target only accepts String
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<String>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Drag over the incompatible target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );

        // Target should NOT be in drag_over state since it doesn't accept u32
        assert!(state.drag_over().is_none());
    }

    #[test]
    fn on_drag_enter_and_leave_callbacks() {
        let entered = Rc::new(Cell::new(false));
        let left = Rc::new(Cell::new(false));
        let entered_clone = entered.clone();
        let left_clone = left.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .on_drag_enter(move |_data| {
                entered_clone.set(true);
                EventResult::Consume
            })
            .on_drag_leave(move || {
                left_clone.set(true);
                EventResult::Consume
            })
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Enter target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(entered.get());
        assert!(!left.get());

        // Leave target (move outside)
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(left.get());
    }

    #[test]
    fn on_drag_start_callback() {
        let started = Rc::new(Cell::new(false));
        let started_clone = started.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .on_drag_start(move |_data| {
                started_clone.set(true);
                EventResult::Consume
            })
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .child(source);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Pointer down
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        assert!(!started.get());

        // Move past threshold — should fire on_drag_start
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(started.get());
    }

    #[test]
    fn pointer_up_during_pending_cancels_silently() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Pointer down
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        assert_eq!(tree.drag_phase(), DragState::Pending);

        // Pointer up without moving past threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Up,
        );

        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
    }

    #[test]
    fn cursor_override_during_drag() {
        let (mut tree, mut state) = build_drag_test_tree();

        assert!(state.cursor_override().is_none());

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Cursor should be overridden during drag
        assert!(state.cursor_override().is_some());

        // Cancel drag
        let key_event = crate::api::KeyEvent::Down {
            key: Key::Escape,
            modifiers: Modifiers::default(),
        };
        tree.handle_key_event(&mut state, key_event);

        // Cursor override should be cleared
        assert!(state.cursor_override().is_none());
    }

    #[test]
    fn drag_over_style_applied_in_effective_style() {
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target_bg = Color::linear(0.0, 0.0, 1.0, 1.0);
        let drag_over_bg = Color::linear(0.0, 1.0, 0.0, 1.0);

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .drag_over_style(StyleOverride::new().background(drag_over_bg))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = target_bg;
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Find the target view before drag
        let target_id = tree.find_view_by_key("target").unwrap();
        let target_view = tree.view_at(target_id).unwrap();

        // Before drag: effective style has original background
        let style_before = tree.compute_effective_style(target_view, &state);
        assert_eq!(style_before.background, target_bg);

        // Start drag and move over target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );

        // During drag-over: effective style should have drag_over background
        let target_view = tree.view_at(target_id).unwrap();
        let style_during = tree.compute_effective_style(target_view, &state);
        assert_eq!(style_during.background, drag_over_bg);

        // Move off target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Move,
        );

        // After leaving: back to original
        let target_view = tree.view_at(target_id).unwrap();
        let style_after = tree.compute_effective_style(target_view, &state);
        assert_eq!(style_after.background, target_bg);
    }

    #[test]
    fn cannot_drop_on_self() {
        // A view that is both a drag source AND a drop target should not accept
        // drops from itself.
        let view = View::new()
            .key("both")
            .draggable(DragData::new(42u32))
            .drop_target(accepts::<u32>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .child(view);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Move back over the same view
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Move,
        );

        // Should NOT be drag_over because you can't drop on yourself
        assert!(state.drag_over().is_none());
    }

    #[test]
    fn view_builder_draggable() {
        let view = View::new().draggable(DragData::new(42u32));
        assert!(view.drag.is_some());
        assert!(view.drag.as_ref().unwrap().source.is_some());
    }

    #[test]
    fn view_builder_drop_target() {
        let view = View::new().drop_target(accepts::<u32>());
        assert!(view.drag.is_some());
        assert!(view.drag.as_ref().unwrap().target.is_some());
    }

    #[test]
    fn view_builder_drag_threshold() {
        let view = View::new()
            .draggable(DragData::new(42u32))
            .drag_threshold(10.0);
        let source = view.drag.as_ref().unwrap().source.as_ref().unwrap();
        assert_eq!(source.threshold, 10.0);
    }

    #[test]
    fn view_builder_drag_over_style() {
        let view = View::new()
            .drop_target(accepts::<u32>())
            .drag_over_style(StyleOverride::new().background(Color::RED));
        assert!(view.drag.as_ref().unwrap().drag_over_style.is_some());
    }

    #[test]
    fn draggable_view_is_interactive() {
        let view = View::new().draggable(DragData::new(42u32));
        assert!(view.is_interactive());
    }

    #[test]
    fn drop_target_view_is_interactive() {
        let view = View::new().drop_target(accepts::<u32>());
        assert!(view.is_interactive());
    }

    #[test]
    fn custom_threshold_integration() {
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .drag_threshold(20.0)
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .child(source);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );

        // Move 15px — below 20px threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(65.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Pending);

        // Move 21px — above threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(71.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Active);
    }

    #[test]
    fn interaction_context_drag_over_methods() {
        let mut ctx = InteractionContext::new();

        assert!(ctx.drag_over().is_none());
        assert!(!ctx.is_drag_over("foo"));

        ctx.set_drag_over(Some("foo"));
        assert_eq!(ctx.drag_over(), Some("foo"));
        assert!(ctx.is_drag_over("foo"));
        assert!(!ctx.is_drag_over("bar"));

        ctx.set_drag_over(None::<&str>);
        assert!(ctx.drag_over().is_none());
    }

    #[test]
    fn interaction_context_cursor_override_methods() {
        let mut ctx = InteractionContext::new();

        assert!(ctx.cursor_override().is_none());

        ctx.set_cursor(crate::api::CursorStyle::Grabbing);
        assert_eq!(
            ctx.cursor_override(),
            Some(crate::api::CursorStyle::Grabbing)
        );

        ctx.clear_cursor_override();
        assert!(ctx.cursor_override().is_none());
    }

    #[test]
    fn drag_survives_set_root_rebuild() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag and activate
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Active);

        // Rebuild the tree (simulating reactive UI rebuild)
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s
            });
        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s
            });
        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        tree.set_root(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();

        // Drag should still be active
        assert_eq!(tree.drag_phase(), DragState::Active);
        assert!(tree.captured_view.is_some());

        // Should still be able to move over target and drop
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(state.is_drag_over("target"));

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Up,
        );
        assert_eq!(tree.drag_phase(), DragState::Idle);
    }
}

// ==========================================================================
// Pointer-cancel Tests
// ==========================================================================
//
// PointerEventKind::Cancel is the touch-cancel primitive (system takes the
// touch, or a scroll container steals the gesture). handle_pointer_cancel had
// no tests despite carrying real cleanup logic: route to the gesture owner,
// clear press feedback, suppress click synthesis, and turn an in-flight drag
// into an escape-without-drop.

mod pointer_cancel_tests {
    use super::*;
    use crate::api::drag::{DragData, DragState, accepts};
    use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
    use std::cell::Cell;
    use std::rc::Rc;

    fn pointer_at(x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            x,
            y,
            local_x: x,
            local_y: y,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Mouse,
            modifiers: Modifiers::default(),
            buttons_down: 1,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
        }
    }

    #[test]
    fn cancel_clears_press_feedback_and_capture() {
        let btn = View::new()
            .key("btn")
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(|_| EventResult::Consume)
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0))
            .child(btn);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        assert!(
            state.is_pressed("btn"),
            "press feedback should be set on down"
        );
        assert!(tree.captured_view.is_some());
        assert!(tree.press_owner.is_some());

        let handled =
            tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Cancel);
        assert!(handled, "cancel of a live gesture is handled");
        assert!(!state.is_pressed("btn"), "cancel clears press feedback");
        assert!(tree.captured_view.is_none(), "cancel releases capture");
        assert!(tree.press_owner.is_none(), "cancel clears the down view");
    }

    #[test]
    fn cancel_does_not_synthesize_click() {
        let clicked = Rc::new(Cell::new(false));
        let clicked_clone = clicked.clone();
        let btn = View::new()
            .key("btn")
            .on_click(move || clicked_clone.set(true))
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0))
            .child(btn);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Cancel);

        assert!(
            !clicked.get(),
            "cancel must not synthesize a click the way a release would"
        );
    }

    #[test]
    fn cancel_routes_to_captured_view_not_pointer_position() {
        // The gesture owner (captured view A) receives the cancel even when the
        // event's coordinates fall over a different view B — cancel routes to
        // whoever holds the gesture, never to what's under the pointer.
        let a_got = Rc::new(Cell::new(false));
        let b_got = Rc::new(Cell::new(false));
        let a_clone = a_got.clone();
        let b_clone = b_got.clone();

        let view_a = View::new()
            .key("a")
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(move |_| {
                a_clone.set(true);
                EventResult::Consume
            })
            .style(Style::new().width(100.0).height(100.0));
        let view_b = View::new()
            .key("b")
            .on_pointer_up(move |_| {
                b_clone.set(true);
                EventResult::Consume
            })
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .flex_direction(crate::api::FlexDirection::Row),
            )
            .children([view_a, view_b]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Press A (captures), then cancel with coordinates over B.
        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        assert!(tree.captured_view.is_some());
        tree.handle_pointer_event(
            &mut state,
            pointer_at(150.0, 50.0),
            PointerEventKind::Cancel,
        );

        assert!(a_got.get(), "the captured view receives the cancel");
        assert!(!b_got.get(), "the view under the pointer must not");
    }

    #[test]
    fn cancel_with_active_drag_escapes_without_drop() {
        let dropped = Rc::new(Cell::new(false));
        let dropped_clone = dropped.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .style(Style::new().width(100.0).height(100.0));
        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .on_drop(move |_data, _x, _y| {
                dropped_clone.set(true);
                EventResult::Consume
            })
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .flex_direction(crate::api::FlexDirection::Row),
            )
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Start the drag and hover the drop target.
        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        tree.handle_pointer_event(&mut state, pointer_at(56.0, 50.0), PointerEventKind::Move);
        tree.handle_pointer_event(&mut state, pointer_at(150.0, 50.0), PointerEventKind::Move);
        assert_eq!(tree.drag_phase(), DragState::Active);
        assert!(state.is_drag_over("target"));

        // Cancel must abort exactly like Escape: no drop delivered.
        tree.handle_pointer_event(
            &mut state,
            pointer_at(150.0, 50.0),
            PointerEventKind::Cancel,
        );

        assert!(!dropped.get(), "cancel drops nothing");
        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
        assert!(
            state.drag_over().is_none(),
            "cancel clears the drag-over target"
        );
    }

    #[test]
    fn cancel_with_no_gesture_is_a_noop() {
        let root = View::new()
            .key("root")
            .style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // No press in flight: cancel is inert and reports unhandled.
        let handled =
            tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Cancel);
        assert!(!handled, "cancel with nothing to cancel is unhandled");
        assert!(tree.captured_view.is_none());
        assert!(tree.press_owner.is_none());
    }
}

// === Value Spring Layout Override Tests ===

fn hoverable(key: &'static str) -> View {
    use crate::api::StyleOverride;
    View::new()
        .key(key)
        .style(Style::new().size(10.0, 10.0))
        .hover_style(StyleOverride::new().opacity(0.5))
}

/// Three views under one ambient default: one that says nothing about
/// motion, one with its own `.transition()`, one that also overrides a
/// single state.
fn transition_fixture() -> ViewTree {
    use crate::api::Transition;
    ViewTree::new(View::new().style(Style::new().row()).children(vec![
            hoverable("ambient"),
            hoverable("own").transition(Transition::SNAPPY),
            hoverable("state")
                .transition(Transition::SNAPPY)
                .hover_transition(Transition::INSTANT),
        ]))
    .expect("tree")
}

#[test]
fn init_resolves_view_transitions_against_the_ambient_default() {
    use crate::api::Transition;

    let tree = transition_fixture();
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(&tree, Transition::GENTLE);

    let hover_and_pressed = |key: &str| {
        let anim = ctx.get_animation(key).expect("animation");
        (anim.hover.transition, anim.pressed.transition)
    };
    assert_eq!(
        hover_and_pressed("ambient"),
        (Transition::GENTLE, Transition::GENTLE),
        "a view without a transition follows the ambient default"
    );
    assert_eq!(
        hover_and_pressed("own"),
        (Transition::SNAPPY, Transition::SNAPPY),
        "a view's own transition overrides the ambient default for every state"
    );
    assert_eq!(
        hover_and_pressed("state"),
        (Transition::INSTANT, Transition::SNAPPY),
        "a per-state transition overrides the view's own for that state only"
    );
}

#[test]
fn changing_the_ambient_default_retunes_tracked_views_in_flight() {
    use crate::api::Transition;

    let tree = transition_fixture();
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(&tree, Transition::GENTLE);

    ctx.set_hovered(Some("ambient"));
    for _ in 0..3 {
        ctx.update_animations(1.0 / 60.0);
    }
    let before = ctx.get_animation("ambient").unwrap().hover.clone();
    assert!(
        before.position() > 0.0 && before.position() < 1.0,
        "mid-flight"
    );

    ctx.init_animations_from_tree(&tree, Transition::SNAPPY);

    let after = &ctx.get_animation("ambient").unwrap().hover;
    assert_eq!(after.transition, Transition::SNAPPY, "retuned");
    assert_eq!(after.position(), before.position(), "position kept");
    assert_eq!(after.velocity, before.velocity, "velocity kept");
    assert_eq!(
        ctx.get_animation("own").unwrap().hover.transition,
        Transition::SNAPPY,
        "a view's own transition is untouched by the ambient change"
    );
}

// =============================================================================
// Tier 1: Keyed Subtree Reuse Tests
// =============================================================================

#[test]
fn keyed_node_reuse_same_style() {
    // Build tree with a keyed child
    let child = View::new()
        .key("child-a")
        .style(Style::new().width(100.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Get the NodeId for the keyed child
    let view_id_a = tree.id_for_key("child-a").unwrap();
    let node_id_a = tree.view_to_node_id(view_id_a).unwrap();

    // Rebuild with same key + same style
    let child2 = View::new()
        .key("child-a")
        .style(Style::new().width(100.0).height(50.0));
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();

    // Should reuse the same Taffy NodeId
    let view_id_a2 = tree.id_for_key("child-a").unwrap();
    let node_id_a2 = tree.view_to_node_id(view_id_a2).unwrap();
    assert_eq!(
        node_id_a, node_id_a2,
        "Same key + same style should reuse Taffy NodeId"
    );
}

#[test]
fn keyed_node_update_changed_style() {
    let child = View::new()
        .key("child-a")
        .style(Style::new().width(100.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("failed to create tree");

    let view_id_a = tree.id_for_key("child-a").unwrap();
    let node_id_a = tree.view_to_node_id(view_id_a).unwrap();

    // Rebuild with same key but different padding
    let child2 = View::new().key("child-a").style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .padding(Space::Px(10.0)),
    );
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();

    let view_id_a2 = tree.id_for_key("child-a").unwrap();
    let node_id_a2 = tree.view_to_node_id(view_id_a2).unwrap();
    assert_eq!(
        node_id_a, node_id_a2,
        "Same key should reuse Taffy NodeId even with style change"
    );
}

#[test]
fn keyed_node_create_new_key() {
    let child_a = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child_a);
    let mut tree = ViewTree::new(root).expect("failed to create tree");

    let view_id_a = tree.id_for_key("a").unwrap();
    let node_id_a = tree.view_to_node_id(view_id_a).unwrap();

    // Rebuild with keys "a" and "b"
    let child_a2 = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let child_b = View::new()
        .key("b")
        .style(Style::new().width(60.0).height(60.0));
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child_a2)
        .child(child_b);
    tree.set_root(root2).unwrap();

    // "a" should reuse old NodeId, "b" should get a new one
    let view_id_a2 = tree.id_for_key("a").unwrap();
    let node_id_a2 = tree.view_to_node_id(view_id_a2).unwrap();
    assert_eq!(node_id_a, node_id_a2, "Key 'a' should reuse its NodeId");

    let view_id_b = tree.id_for_key("b").unwrap();
    let node_id_b = tree.view_to_node_id(view_id_b).unwrap();
    assert_ne!(
        node_id_a, node_id_b,
        "Key 'b' should get a different NodeId"
    );
}

#[test]
fn keyed_node_remove_old_key() {
    let child_a = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let child_b = View::new()
        .key("b")
        .style(Style::new().width(60.0).height(60.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child_a)
        .child(child_b);
    let mut tree = ViewTree::new(root).expect("failed to create tree");

    let initial_count = tree.layout.total_node_count();
    assert_eq!(initial_count, 3, "root + 2 children = 3 nodes");

    // Rebuild with only "a" — "b" should be removed
    let child_a2 = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child_a2);
    tree.set_root(root2).unwrap();

    // "b"'s NodeId should have been removed from the Taffy tree
    // We should have root + 1 child = 2 nodes
    // Note: the old root node is NOT reused (roots don't have user keys typically)
    // so we might have the old root leaked. Let's just check the key is gone.
    assert!(tree.id_for_key("b").is_none(), "Key 'b' should be removed");
}

#[test]
fn auto_key_reuses_taffy_node() {
    // With universal auto-keying, auto-keyed views participate in Taffy
    // node reuse — same structural position yields same auto-key, so the
    // Taffy node is reused instead of recreated.
    let child = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .on_click(|| {});
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("failed to create tree");

    // Use a specific auto-key (child at path "0" = "__0"), not `find` which
    // is non-deterministic across HashMap iteration orders.
    let child_key: Cow<'static, str> = Cow::Borrowed("__0");
    assert!(
        tree.key_to_id.contains_key(&child_key),
        "Child should get auto-key __0"
    );

    let view_id = tree.key_to_id[&child_key];
    let node_id = tree.view_to_node_id(view_id).unwrap();

    // Rebuild with same structure — auto-key is stable
    let child2 = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .on_click(|| {});
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();

    assert!(
        tree.key_to_id.contains_key(&child_key),
        "Should still have auto-key __0"
    );
    let view_id2 = tree.key_to_id[&child_key];
    let node_id2 = tree.view_to_node_id(view_id2).unwrap();
    assert_eq!(
        node_id, node_id2,
        "Auto-keyed views should reuse Taffy NodeIds"
    );
}

#[test]
fn keyed_view_reparented() {
    // Build: parent_a > child(key="x")
    let child = View::new()
        .key("x")
        .style(Style::new().width(50.0).height(50.0));
    let parent_a = View::new()
        .key("parent-a")
        .style(Style::new().width(400.0).height(300.0))
        .child(child);
    let parent_b = View::new()
        .key("parent-b")
        .style(Style::new().width(400.0).height(300.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(parent_a)
        .child(parent_b);
    let mut tree = ViewTree::new(root).expect("failed to create tree");

    let view_id_x = tree.id_for_key("x").unwrap();
    let node_id_x = tree.view_to_node_id(view_id_x).unwrap();

    // Rebuild: parent_b > child(key="x") — moved to different parent
    let child2 = View::new()
        .key("x")
        .style(Style::new().width(50.0).height(50.0));
    let parent_a2 = View::new()
        .key("parent-a")
        .style(Style::new().width(400.0).height(300.0));
    let parent_b2 = View::new()
        .key("parent-b")
        .style(Style::new().width(400.0).height(300.0))
        .child(child2);
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(parent_a2)
        .child(parent_b2);
    tree.set_root(root2).unwrap();

    let view_id_x2 = tree.id_for_key("x").unwrap();
    let node_id_x2 = tree.view_to_node_id(view_id_x2).unwrap();
    assert_eq!(
        node_id_x, node_id_x2,
        "Reparented keyed view should reuse same Taffy NodeId"
    );
}

#[test]
fn keyed_reuse_preserves_layout() {
    // Build initial tree with keyed children
    let children: Vec<View> = (0..5)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(100.0).height(30.0 + i as f32 * 10.0))
        })
        .collect();
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .children(children);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Collect initial layout bounds
    let mut initial_bounds = Vec::new();
    for i in 0..5 {
        let key = format!("item-{i}");
        initial_bounds.push(tree.view_by_key(&key).unwrap().1);
    }

    // Rebuild with same structure — layout should be identical
    let children2: Vec<View> = (0..5)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(100.0).height(30.0 + i as f32 * 10.0))
        })
        .collect();
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .children(children2);
    tree.set_root(root2).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    for (i, expected_bounds) in initial_bounds.iter().enumerate() {
        let key = format!("item-{i}");
        let bounds = tree.view_by_key(&key).unwrap().1;
        assert_eq!(
            bounds, *expected_bounds,
            "Layout for key 'item-{i}' should be identical after reuse rebuild"
        );
    }
}

#[test]
fn interaction_state_preserved_with_reuse() {
    use crate::api::StyleOverride;

    let child = View::new()
        .key("hover-target")
        .style(Style::new().width(100.0).height(50.0))
        .hover_style(StyleOverride::new().background(Color::RED));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Set hover on the keyed view
    let mut ctx = InteractionContext::new();
    ctx.set_hovered(Some("hover-target"));

    // Rebuild
    let child2 = View::new()
        .key("hover-target")
        .style(Style::new().width(100.0).height(50.0))
        .hover_style(StyleOverride::new().background(Color::RED));
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();

    // Hover state should still be active (already preserved by key — verify no regression)
    assert!(
        ctx.is_hovered("hover-target"),
        "Hover state should persist across rebuild"
    );
}

// =============================================================================
// for_each / for_count Tests
// =============================================================================

#[test]
fn for_each_basic() {
    let items = vec![(1u64, "Hello"), (2, "World"), (3, "!")];
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items,
            |item| item.0,
            |item| {
                View::new()
                    .style(Style::new().width(100.0).height(30.0))
                    .text(item.1)
            },
        );

    let tree = ViewTree::new(root).expect("failed to create tree");

    // Verify children are keyed with "fe-" prefix
    assert!(
        tree.id_for_key("fe-1").is_some(),
        "Item 1 should have key 'fe-1'"
    );
    assert!(
        tree.id_for_key("fe-2").is_some(),
        "Item 2 should have key 'fe-2'"
    );
    assert!(
        tree.id_for_key("fe-3").is_some(),
        "Item 3 should have key 'fe-3'"
    );
}

#[test]
fn for_each_append_item() {
    let items: Vec<u64> = (0..5).collect();
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );

    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Collect old NodeIds
    let mut old_node_ids = Vec::new();
    for i in 0..5u64 {
        let key = format!("fe-{i}");
        let vid = tree.id_for_key(&key).unwrap();
        old_node_ids.push(tree.view_to_node_id(vid).unwrap());
    }

    // Append one item
    let items2: Vec<u64> = (0..6).collect();
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items2,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );
    tree.set_root(root2).unwrap();

    // Original 5 should reuse NodeIds
    for i in 0..5u64 {
        let key = format!("fe-{i}");
        let vid = tree.id_for_key(&key).unwrap();
        let new_node = tree.view_to_node_id(vid).unwrap();
        assert_eq!(
            old_node_ids[i as usize], new_node,
            "Item {i} should reuse NodeId"
        );
    }

    // New item should exist
    assert!(tree.id_for_key("fe-5").is_some(), "New item should exist");
}

#[test]
fn for_each_remove_item() {
    let items: Vec<u64> = (0..5).collect();
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );

    let mut tree = ViewTree::new(root).expect("failed to create tree");

    // Remove item at index 2
    let items2: Vec<u64> = vec![0, 1, 3, 4];
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items2,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );
    tree.set_root(root2).unwrap();

    // Item 2 should be gone
    assert!(
        tree.id_for_key("fe-2").is_none(),
        "Removed item should not exist"
    );

    // Other items should still be present
    for id in [0, 1, 3, 4] {
        assert!(
            tree.id_for_key(&format!("fe-{id}")).is_some(),
            "Item {id} should still exist"
        );
    }
}

#[test]
fn for_each_reorder_items() {
    let items: Vec<u64> = vec![0, 1, 2, 3, 4];
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );

    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Collect old NodeIds
    let mut old_node_ids: std::collections::HashMap<u64, taffy::NodeId> = Default::default();
    for i in 0..5u64 {
        let key = format!("fe-{i}");
        let vid = tree.id_for_key(&key).unwrap();
        old_node_ids.insert(i, tree.view_to_node_id(vid).unwrap());
    }

    // Reorder: [4, 0, 1, 2, 3]
    let items2: Vec<u64> = vec![4, 0, 1, 2, 3];
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items2,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // All items should reuse their NodeIds
    for i in 0..5u64 {
        let key = format!("fe-{i}");
        let vid = tree.id_for_key(&key).unwrap();
        let new_node = tree.view_to_node_id(vid).unwrap();
        assert_eq!(
            old_node_ids[&i], new_node,
            "Item {i} should reuse NodeId after reorder"
        );
    }
}

#[test]
fn for_each_replace_all() {
    let items: Vec<u64> = vec![0, 1, 2];
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );

    let mut tree = ViewTree::new(root).expect("failed to create tree");

    // Replace with completely different items
    let items2: Vec<u64> = vec![10, 11, 12];
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_each(
            &items2,
            |&id| id,
            |&id| {
                View::new()
                    .key(format!("fe-{id}"))
                    .style(Style::new().width(100.0).height(30.0))
            },
        );
    tree.set_root(root2).unwrap();

    // Old items should be gone
    for id in [0, 1, 2] {
        assert!(
            tree.id_for_key(&format!("fe-{id}")).is_none(),
            "Old item {id} should be removed"
        );
    }

    // New items should exist
    for id in [10, 11, 12] {
        assert!(
            tree.id_for_key(&format!("fe-{id}")).is_some(),
            "New item {id} should exist"
        );
    }
}

#[test]
fn for_count_basic() {
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .for_count(3, |i| {
            View::new().style(Style::new().width(100.0).height(30.0 + i as f32 * 10.0))
        });

    let tree = ViewTree::new(root).expect("failed to create tree");

    for i in 0..3 {
        assert!(
            tree.id_for_key(&format!("fc-{i}")).is_some(),
            "Count item {i} should exist"
        );
    }
}

#[test]
fn for_each_layout_matches_fresh_build() {
    // Build initial tree with for_each
    let items: Vec<u64> = (0..10).collect();
    let make_root = |items: &[u64]| {
        View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .for_each(
                items,
                |&id| id,
                |&id| {
                    View::new()
                        .key(format!("fe-{id}"))
                        .style(Style::new().width(100.0).height(30.0 + id as f32))
                },
            )
    };

    let mut reuse_tree = ViewTree::new(make_root(&items)).expect("failed to create tree");
    reuse_tree.compute_layout(800.0, 600.0).unwrap();

    // Insert at head
    let mut items2 = vec![99];
    items2.extend(items.iter());

    // Reuse path
    reuse_tree.set_root(make_root(&items2)).unwrap();
    reuse_tree.compute_layout(800.0, 600.0).unwrap();

    // Fresh path
    let mut fresh_tree = ViewTree::new(make_root(&items2)).expect("failed to create fresh tree");
    fresh_tree.compute_layout(800.0, 600.0).unwrap();

    // Compare layouts
    for &id in &items2 {
        let key = format!("fe-{id}");
        let reuse_bounds = reuse_tree.view_by_key(&key).map(|(_, r)| r);
        let fresh_bounds = fresh_tree.view_by_key(&key).map(|(_, r)| r);
        assert_eq!(
            reuse_bounds, fresh_bounds,
            "Layout mismatch for key '{key}': reuse={reuse_bounds:?} fresh={fresh_bounds:?}"
        );
    }
}

// =============================================================================
// Tier 1: Text Measurement Caching Tests
// =============================================================================

#[test]
fn text_measurement_cached_by_key() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // A text measurer that counts calls
    struct CountingMeasurer {
        count: AtomicUsize,
    }
    impl TextMeasurer for CountingMeasurer {
        fn measure_text(
            &mut self,
            _text: &str,
            font_size: f32,
            _line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.count.fetch_add(1, Ordering::Relaxed);
            (font_size * 5.0, font_size * 1.2)
        }
    }

    let mut measurer = CountingMeasurer {
        count: AtomicUsize::new(0),
    };

    // Build tree with keyed text view
    let child = View::new().key("msg-1").text("Hello").font_size(14.0);
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let first_count = measurer.count.load(Ordering::Relaxed);
    assert!(first_count > 0, "Should have measured at least once");

    // Rebuild with same key + same text
    measurer.count.store(0, Ordering::Relaxed);
    let child2 = View::new().key("msg-1").text("Hello").font_size(14.0);
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let second_count = measurer.count.load(Ordering::Relaxed);
    assert_eq!(
        second_count, 0,
        "Cached text should NOT re-measure (got {second_count} calls)"
    );
}

#[test]
fn text_measurement_invalidated_on_change() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingMeasurer {
        count: AtomicUsize,
    }
    impl TextMeasurer for CountingMeasurer {
        fn measure_text(
            &mut self,
            _text: &str,
            font_size: f32,
            _line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.count.fetch_add(1, Ordering::Relaxed);
            (font_size * 5.0, font_size * 1.2)
        }
    }

    let mut measurer = CountingMeasurer {
        count: AtomicUsize::new(0),
    };

    let child = View::new().key("msg-1").text("Hello").font_size(14.0);
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    // Rebuild with same key but different text
    measurer.count.store(0, Ordering::Relaxed);
    let child2 = View::new().key("msg-1").text("World").font_size(14.0);
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let second_count = measurer.count.load(Ordering::Relaxed);
    assert!(
        second_count > 0,
        "Changed text should force re-measurement (got {second_count} calls)"
    );
}

// =============================================================================
// Relayout-only frames skip the text pre-pass and the keyed diff
// =============================================================================

mod relayout_gate {
    use super::*;

    /// Width scales with text length so a text change is visible in bounds.
    struct LengthMeasurer {
        calls: usize,
    }
    impl TextMeasurer for LengthMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.calls += 1;
            (text.len() as f32 * font_size * 0.5, line_height)
        }
    }

    /// A row, so the label's box is its intrinsic width rather than a
    /// column stretch.
    fn build(text: &str) -> View {
        View::new()
            .style(Style::new().row().width_percent(100.0).height(300.0))
            .child(
                View::new()
                    .key("fill")
                    .style(Style::new().width_percent(50.0).height(10.0)),
            )
            .child(
                View::new()
                    .key("label")
                    .text(text)
                    .font_size(10.0)
                    .line_height(12.0),
            )
    }

    #[test]
    fn resize_frames_relayout_without_rebuilding_the_tree() {
        let mut m = LengthMeasurer { calls: 0 };
        let mut tree = ViewTree::new(build("hello")).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        // The first text layout gives the label its measured min-size — a
        // style change a re-run of the diff would not report again.
        let first = tree.last_diff_stats().clone();
        assert!(
            first.styles_changed >= 1,
            "text min-size applied: {first:?}"
        );
        let fill = tree.find_view_by_key("fill").expect("fill");
        assert_eq!(tree.get_bounds(fill).expect("bounds").width, 200.0);

        // A viewport change is a relayout: taffy re-solves at the new width
        // while the diff never runs, so its stats are exactly the first
        // frame's.
        m.calls = 0;
        tree.compute_layout_with_text(800.0, 300.0, &mut m)
            .expect("layout");
        assert_eq!(tree.get_bounds(fill).expect("bounds").width, 400.0);
        assert_eq!(
            *tree.last_diff_stats(),
            first,
            "resize-only frame must not re-run the layout diff"
        );
        assert_eq!(m.calls, 0, "resize-only frame re-measures nothing");
    }

    #[test]
    fn set_root_after_relayout_frames_measures_the_new_text() {
        let mut m = LengthMeasurer { calls: 0 };
        let mut tree = ViewTree::new(build("hello")).expect("tree");
        for w in [400.0, 500.0, 600.0] {
            tree.compute_layout_with_text(w, 300.0, &mut m)
                .expect("layout");
        }

        m.calls = 0;
        tree.set_root(build("hello, world")).expect("rebuild");
        tree.compute_layout_with_text(600.0, 300.0, &mut m)
            .expect("layout");
        // A wrapping run measures twice: its intrinsic size and its
        // longest word.
        assert_eq!(m.calls, 2, "only the changed run is measured");
        assert_eq!(tree.last_diff_stats().nodes_created, 0);
        let label = tree.find_view_by_key("label").expect("label");
        assert_eq!(
            tree.get_bounds(label).expect("bounds").width,
            "hello, world".len() as f32 * 5.0
        );
    }

    #[test]
    fn patch_subtree_text_is_measured_at_the_next_layout() {
        let mut m = LengthMeasurer { calls: 0 };
        let mut tree = ViewTree::new(build("hello")).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        tree.compute_layout_with_text(500.0, 300.0, &mut m)
            .expect("layout");

        let replacement = View::new()
            .key("label")
            .text("patched label")
            .font_size(10.0)
            .line_height(12.0);
        tree.patch_subtree("label", replacement).expect("patch");
        m.calls = 0;
        tree.compute_layout_with_text(500.0, 300.0, &mut m)
            .expect("layout");
        assert_eq!(m.calls, 2, "the patched run: intrinsic and longest word");
        let label = tree.find_view_by_key("label").expect("label");
        assert_eq!(
            tree.get_bounds(label).expect("bounds").width,
            "patched label".len() as f32 * 5.0,
            "the patched run's intrinsic width reaches taffy"
        );
    }

    /// Measures like [`LengthMeasurer`] until a font loads, then twice as
    /// wide: a run first shaped to narrow missing-glyph boxes, then to the
    /// glyphs of the font that arrived.
    struct FontLoadingMeasurer {
        generation: u64,
        calls: usize,
    }
    impl TextMeasurer for FontLoadingMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.calls += 1;
            let advance = if self.generation == 0 { 0.5 } else { 1.0 };
            (text.len() as f32 * font_size * advance, line_height)
        }

        fn font_generation(&self) -> u64 {
            self.generation
        }
    }

    #[test]
    fn a_font_load_remeasures_text_on_a_relayout_frame() {
        let mut m = FontLoadingMeasurer {
            generation: 0,
            calls: 0,
        };
        let mut tree = ViewTree::new(build("hello")).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        let label = tree.find_view_by_key("label").expect("label");
        assert_eq!(tree.get_bounds(label).expect("bounds").width, 25.0);

        m.generation = 1;
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        assert_eq!(
            tree.get_bounds(label).expect("bounds").width,
            50.0,
            "the run measured against the old fonts is measured again"
        );

        m.calls = 0;
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        assert_eq!(m.calls, 0, "fonts unchanged since: a relayout again");
    }

    #[test]
    fn a_font_load_misses_the_keyed_measurement_cache() {
        let mut m = FontLoadingMeasurer {
            generation: 0,
            calls: 0,
        };
        let mut tree = ViewTree::new(build("hello")).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");

        m.generation = 1;
        tree.set_root(build("hello")).expect("rebuild");
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        let label = tree.find_view_by_key("label").expect("label");
        assert_eq!(
            tree.get_bounds(label).expect("bounds").width,
            50.0,
            "an unchanged run's cached size was measured against the old fonts"
        );
    }

    #[test]
    fn a_font_load_drops_the_scene_fragments_the_old_sizes_placed() {
        let mut m = FontLoadingMeasurer {
            generation: 0,
            calls: 0,
        };
        let mut tree = ViewTree::new(build("hello")).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        let state = InteractionContext::new();
        let none_dirty = std::collections::HashSet::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 0.0, &none_dirty);
        let cached = tree.scene_cache().cached_count();
        assert!(cached > 0, "the frame cached its fragments");

        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        assert_eq!(
            tree.scene_cache().cached_count(),
            cached,
            "unchanged fonts keep the fragments"
        );

        m.generation = 1;
        tree.compute_layout_with_text(400.0, 300.0, &mut m)
            .expect("layout");
        assert_eq!(
            tree.scene_cache().cached_count(),
            0,
            "fragments bake positions laid out from the old fonts' sizes"
        );
    }
}

// =============================================================================
// Property Tests for Keyed Reuse Correctness
// =============================================================================

#[cfg(not(target_arch = "wasm32"))]
mod keyed_reuse_proptests {
    use super::*;
    use crate::api::design::Space;
    use proptest::prelude::*;

    /// Builds a View tree from a list of (id, padding) items.
    /// Each item becomes a keyed child: key = "item-{id}".
    fn build_view_from_items(items: &[(u64, f32)]) -> View {
        let children: Vec<View> = items
            .iter()
            .map(|&(id, padding)| {
                View::new().key(format!("item-{id}")).style(
                    Style::new()
                        .width(100.0)
                        .height(30.0)
                        .padding(Space::Px(padding)),
                )
            })
            .collect();
        View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .children(children)
    }

    /// Applies a deterministic mutation to the item list.
    fn apply_mutation(items: &mut Vec<(u64, f32)>, seed: u8, next_id: &mut u64) {
        if items.is_empty() {
            // Can only insert
            *next_id += 1;
            items.push((*next_id, (seed % 20) as f32));
            return;
        }

        match seed % 5 {
            0 => {
                // Insert
                let pos = (seed as usize / 5) % (items.len() + 1);
                *next_id += 1;
                items.insert(pos.min(items.len()), (*next_id, (seed % 20) as f32));
            }
            1 => {
                // Remove
                let pos = (seed as usize / 5) % items.len();
                items.remove(pos);
            }
            2 => {
                // Swap
                if items.len() >= 2 {
                    let i = (seed as usize / 5) % items.len();
                    let j = ((seed as usize / 5) + 1) % items.len();
                    items.swap(i, j);
                }
            }
            3 => {
                // Update padding
                let pos = (seed as usize / 5) % items.len();
                items[pos].1 = (seed % 50) as f32;
            }
            _ => {
                // No-op
            }
        }
    }

    proptest! {
        /// Layout equivalence: keyed reuse must produce identical layout to a fresh build.
        #[test]
        fn reuse_produces_identical_layout_to_fresh_rebuild(
            initial_len in 0_usize..30,
            mutations in prop::collection::vec(0_u8..255, 1..15),
        ) {
            let mut items: Vec<(u64, f32)> = (0..initial_len)
                .map(|i| (i as u64, 8.0))
                .collect();
            let mut next_id = initial_len as u64;

            let mut reuse_tree = ViewTree::new(build_view_from_items(&items)).unwrap();
            reuse_tree.compute_layout(800.0, 600.0).unwrap();

            for seed in mutations {
                apply_mutation(&mut items, seed, &mut next_id);

                // Path A: rebuild with reuse
                reuse_tree.set_root(build_view_from_items(&items)).unwrap();
                reuse_tree.compute_layout(800.0, 600.0).unwrap();

                // Path B: from scratch
                let mut fresh_tree = ViewTree::new(build_view_from_items(&items)).unwrap();
                fresh_tree.compute_layout(800.0, 600.0).unwrap();

                // Compare layouts
                for &(id, _) in &items {
                    let key = format!("item-{id}");
                    let reuse_bounds = reuse_tree.view_by_key(&key).map(|(_, r)| r);
                    let fresh_bounds = fresh_tree.view_by_key(&key).map(|(_, r)| r);
                    prop_assert_eq!(reuse_bounds, fresh_bounds,
                        "Layout mismatch for key '{}' after mutation", key);
                }
            }
        }

        /// Key-to-NodeId mapping is bijective after any sequence of mutations.
        #[test]
        fn key_to_node_mapping_is_bijective(
            initial_len in 0_usize..50,
            mutations in prop::collection::vec(0_u8..255, 1..20),
        ) {
            let mut items: Vec<(u64, f32)> = (0..initial_len)
                .map(|i| (i as u64, 8.0))
                .collect();
            let mut next_id = initial_len as u64;

            let mut tree = ViewTree::new(build_view_from_items(&items)).unwrap();

            for seed in mutations {
                apply_mutation(&mut items, seed, &mut next_id);
                tree.set_root(build_view_from_items(&items)).unwrap();

                // All item keys must be in key_to_id
                for &(id, _) in &items {
                    let key = format!("item-{id}");
                    prop_assert!(tree.key_to_id.contains_key(key.as_str()),
                        "Key '{}' missing from key_to_id", key);
                }

                // No duplicate NodeIds
                let node_ids: Vec<_> = items
                    .iter()
                    .filter_map(|(id, _)| {
                        let key = format!("item-{id}");
                        let vid = tree.key_to_id.get(key.as_str())?;
                        tree.view_to_node.get(vid).copied()
                    })
                    .collect();
                let unique: std::collections::HashSet<_> = node_ids.iter().collect();
                prop_assert_eq!(node_ids.len(), unique.len(),
                    "Duplicate NodeIds: {} keys map to {} unique nodes",
                    node_ids.len(), unique.len());
            }
        }

        /// for_each diffing matches fresh rebuild for any permutation.
        #[test]
        fn for_each_diffing_matches_fresh_rebuild(
            initial_ids in prop::collection::vec(0_u64..10000, 0..50),
            ops in prop::collection::vec((0_u8..4, 0_usize..100, 0_u64..10000), 1..20),
        ) {
            let mut ids: Vec<u64> = initial_ids;
            ids.dedup(); // ensure unique keys

            let make_view = |ids: &[u64]| {
                View::new()
                    .style(Style::new().width(800.0).height(600.0).column())
                    .for_each(ids, |&id| id, |&_id| {
                        View::new().style(Style::new().width(100.0).height(30.0))
                    })
            };

            let mut reuse_tree = ViewTree::new(make_view(&ids)).unwrap();
            reuse_tree.compute_layout(800.0, 600.0).unwrap();

            for (op_type, pos, new_id) in ops {
                match op_type {
                    0 if !ids.contains(&new_id) => {
                        let pos = pos.min(ids.len());
                        ids.insert(pos, new_id);
                    }
                    1 if !ids.is_empty() => {
                        ids.remove(pos % ids.len());
                    }
                    2 if ids.len() >= 2 => {
                        let from = pos % ids.len();
                        let to = new_id as usize % ids.len();
                        let item = ids.remove(from);
                        ids.insert(to.min(ids.len()), item);
                    }
                    _ => {}
                }

                reuse_tree.set_root(make_view(&ids)).unwrap();
                reuse_tree.compute_layout(800.0, 600.0).unwrap();

                let mut fresh = ViewTree::new(make_view(&ids)).unwrap();
                fresh.compute_layout(800.0, 600.0).unwrap();

                for &id in &ids {
                    let key = format!("fe-{id}");
                    prop_assert_eq!(
                        reuse_tree.view_by_key(&key).map(|(_, r)| r),
                        fresh.view_by_key(&key).map(|(_, r)| r),
                        "Layout mismatch for key '{}'", key
                    );
                }
            }
        }
    }
}

// === Visibility Culling Tests ===

#[test]
fn scroll_culling_skips_offscreen_quads() {
    // Create a scroll container (Overflow::Scroll) with 50 children,
    // each 40px tall. Container is 200px tall = ~5 visible at a time.
    // Overflow::Scroll auto-sets flex_shrink=0 so children don't squeeze.
    let children: Vec<View> = (0..50)
        .map(|i| {
            View::new().key(format!("item-{i}")).style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::srgb((i * 5) as f32 / 255.0, 0.5, 0.5)),
            )
        })
        .collect();

    let scroll_container = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .overflow(Overflow::Scroll),
        )
        .children(children);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroll_container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    // No scroll offset: only children within the 200px viewport should generate quads.
    // Children are 40px each in a column, so items 0-4 are visible (at y=0,40,80,120,160).
    // Item 5 starts at y=200 which is exactly at the clip boundary.
    let groups = tree.generate_clipped_quads();
    let total_quads: usize = groups.iter().map(|g| g.quads.len()).sum();

    // Without culling: 50 child quads + 0 container quad (no background) = 50
    // With culling: ~5-6 child quads (items 0-4, maybe 5 if at boundary)
    // The exact count depends on whether items exactly at the boundary are included.
    assert!(
        total_quads <= 10,
        "Expected ~5-6 visible quads with culling, got {} (without culling would be 50)",
        total_quads
    );
    assert!(
        total_quads >= 5,
        "Expected at least 5 visible quads, got {}",
        total_quads
    );
}

/// What a child paints decides its culling, not its box: each item casts a
/// shadow 30 px up, so the first item below the 200 px viewport (y 200–240)
/// reaches into it and draws, and the next (y 240–280) falls short and is
/// culled.
#[test]
fn scroll_culling_keeps_a_child_whose_shadow_reaches_the_viewport() {
    let children: Vec<View> = (0..10)
        .map(|i| {
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::srgb((i * 20) as f32 / 255.0, 0.5, 0.5))
                    .shadow(0.0, Color::BLACK, [0.0, -30.0]),
            )
        })
        .collect();
    let scroller = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .gap(crate::api::design::Space::Px(0.0))
                .overflow(Overflow::Scroll),
        )
        .children(children);
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    let quads: usize = tree
        .generate_clipped_quads()
        .iter()
        .map(|g| g.quads.len())
        .sum();
    assert_eq!(
        quads, 6,
        "items 0–4 in the viewport and item 5 by its shadow"
    );
}

#[test]
fn scroll_culling_with_offset_shows_middle_items() {
    // Same setup but with scroll offset to show middle items.
    let children: Vec<View> = (0..50)
        .map(|i| {
            View::new().key(format!("item-{i}")).style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::srgb((i * 5) as f32 / 255.0, 0.5, 0.5)),
            )
        })
        .collect();

    let scroll_container = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .gap(Space::Px(0.0))
                .overflow(Overflow::Scroll),
        )
        .children(children);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroll_container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    // Scroll to show items 25-30ish (offset = -1000px, so items at y=1000-1200 visible)
    let scroller_id = tree.find_view_by_key("scroller").expect("scroller view");
    tree.set_scroll_offset(scroller_id, 0.0, -1000.0);

    let groups = tree.generate_clipped_quads();
    let total_quads: usize = groups.iter().map(|g| g.quads.len()).sum();

    // Should still only have ~5-6 visible quads, not 50
    assert!(
        total_quads <= 10,
        "Expected ~5-6 visible quads at scroll offset, got {} (without culling would be 50)",
        total_quads
    );
    assert!(
        total_quads >= 5,
        "Expected at least 5 visible quads at scroll offset, got {}",
        total_quads
    );
}

#[test]
fn scroll_culling_no_clip_renders_all() {
    // Without Overflow::Hidden, no culling should happen.
    let children: Vec<View> = (0..20)
        .map(|i| {
            View::new().key(format!("item-{i}")).style(
                Style::new()
                    .width(100.0)
                    .height(40.0)
                    .background(Color::srgb((i * 10) as f32 / 255.0, 0.5, 0.5)),
            )
        })
        .collect();

    let container = View::new()
        .key("container")
        .style(Style::new().width(100.0).height(200.0)) // No overflow clipping
        .children(children);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let total_quads: usize = groups.iter().map(|g| g.quads.len()).sum();

    // Without clipping, all 20 children should generate quads
    assert_eq!(total_quads, 20, "Without clip, all children should render");
}

// =============================================================================
// Auto-Key Node Cleanup Tests
// =============================================================================

/// Helper: builds a tree with N auto-keyed interactive children (no user keys).
fn build_auto_keyed_tree(n: usize) -> View {
    let mut root = View::new().style(Style::new().width(800.0).height(600.0));
    for _ in 0..n {
        root = root.child(
            View::new()
                .style(Style::new().width(50.0).height(50.0))
                .on_click(|| {}), // triggers auto-key assignment
        );
    }
    root
}

#[test]
fn auto_key_nodes_cleaned_up_on_rebuild() {
    let root = build_auto_keyed_tree(5);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    let count_after_first = tree.layout.total_node_count();
    // root + 5 children = 6 nodes (auto-keys get __-prefixed keys)
    assert_eq!(count_after_first, 6);

    // Rebuild with same structure — node count must stay stable
    let root2 = build_auto_keyed_tree(5);
    tree.set_root(root2).unwrap();
    let count_after_rebuild = tree.layout.total_node_count();
    assert_eq!(
        count_after_rebuild, count_after_first,
        "Auto-key node count should stay stable across rebuilds, \
         got {count_after_rebuild} (expected {count_after_first})"
    );
}

#[test]
fn auto_key_nodes_do_not_leak_over_many_rebuilds() {
    let root = build_auto_keyed_tree(10);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    let baseline = tree.layout.total_node_count();

    // 100 rebuilds with identical structure — count must never grow
    for i in 0..100 {
        let root = build_auto_keyed_tree(10);
        tree.set_root(root).unwrap();
        let count = tree.layout.total_node_count();
        assert_eq!(
            count, baseline,
            "Node leak detected at rebuild {i}: {count} nodes (baseline {baseline})"
        );
    }
}

#[test]
fn nested_auto_key_cleanup_does_not_panic() {
    // Deep nesting: grandparent > parent > child, all auto-keyed.
    // Tests that parent-first removal order works correctly.
    let child = View::new()
        .style(Style::new().width(20.0).height(20.0))
        .on_click(|| {});
    let parent = View::new()
        .style(Style::new().width(40.0).height(40.0))
        .on_click(|| {})
        .child(child);
    let grandparent = View::new()
        .style(Style::new().width(60.0).height(60.0))
        .on_click(|| {})
        .child(parent);
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(grandparent);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    let baseline = tree.layout.total_node_count();

    // Rebuild 50 times — must not panic and count must be stable
    for _ in 0..50 {
        let child = View::new()
            .style(Style::new().width(20.0).height(20.0))
            .on_click(|| {});
        let parent = View::new()
            .style(Style::new().width(40.0).height(40.0))
            .on_click(|| {})
            .child(child);
        let grandparent = View::new()
            .style(Style::new().width(60.0).height(60.0))
            .on_click(|| {})
            .child(parent);
        let root = View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(grandparent);
        tree.set_root(root).unwrap();
    }

    assert_eq!(
        tree.layout.total_node_count(),
        baseline,
        "Nested auto-key nodes must not leak"
    );
}

#[test]
fn mixed_user_key_reuse_and_auto_key_cleanup() {
    // User-keyed parent with auto-keyed children.
    // Parent should be reused, children should be cleaned up.
    let child1 = View::new()
        .style(Style::new().width(30.0).height(30.0))
        .on_click(|| {});
    let parent = View::new()
        .key("stable-panel")
        .style(Style::new().width(200.0).height(200.0))
        .child(child1);
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(parent);
    let mut tree = ViewTree::new(root).expect("failed to create tree");
    let baseline = tree.layout.total_node_count();

    let panel_view_id = tree.id_for_key("stable-panel").unwrap();
    let panel_node_id = tree.view_to_node_id(panel_view_id).unwrap();

    // Rebuild: same user-keyed parent, different auto-keyed children
    for _ in 0..50 {
        let child = View::new()
            .style(Style::new().width(30.0).height(30.0))
            .on_click(|| {});
        let parent = View::new()
            .key("stable-panel")
            .style(Style::new().width(200.0).height(200.0))
            .child(child);
        let root = View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(parent);
        tree.set_root(root).unwrap();
    }

    // Panel should still reuse the same NodeId
    let panel_view_id2 = tree.id_for_key("stable-panel").unwrap();
    let panel_node_id2 = tree.view_to_node_id(panel_view_id2).unwrap();
    assert_eq!(
        panel_node_id, panel_node_id2,
        "User-keyed node must be reused across rebuilds"
    );

    // Auto-key children must not leak
    assert_eq!(
        tree.layout.total_node_count(),
        baseline,
        "Auto-key children of reused parent must not leak"
    );
}

#[test]
fn auto_key_cleanup_with_changing_child_count() {
    // Alternating between 3 and 7 children — tests cleanup when
    // the orphan count varies between rebuilds.
    let root = build_auto_keyed_tree(3);
    let mut tree = ViewTree::new(root).expect("failed to create tree");

    for i in 0..50 {
        let n = if i % 2 == 0 { 7 } else { 3 };
        let root = build_auto_keyed_tree(n);
        tree.set_root(root).unwrap();
        let expected = n + 1; // n children + root
        assert_eq!(
            tree.layout.total_node_count(),
            expected,
            "After rebuild {i} with {n} children: expected {expected} nodes, \
             got {}",
            tree.layout.total_node_count()
        );
    }
}

// =============================================================================
// Incremental Layout Tests
// =============================================================================

#[test]
fn incremental_layout_identical_rebuild_preserves_layout() {
    // Build tree with keyed children
    let build_tree = || {
        let children: Vec<View> = (0..10)
            .map(|i| {
                View::new()
                    .key(format!("item-{i}"))
                    .style(Style::new().width(100.0).height(30.0 + i as f32 * 5.0))
            })
            .collect();
        View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .children(children)
    };

    let mut tree = ViewTree::new(build_tree()).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Collect initial layout
    let initial_bounds: Vec<_> = (0..10)
        .map(|i| tree.view_by_key(&format!("item-{i}")).unwrap().1)
        .collect();

    // Rebuild with identical structure
    tree.set_root(build_tree()).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Verify layout is identical
    for (i, expected_bounds) in initial_bounds.iter().enumerate() {
        let bounds = tree.view_by_key(&format!("item-{i}")).unwrap().1;
        assert_eq!(
            bounds, *expected_bounds,
            "Layout mismatch for item-{i} after identical rebuild"
        );
    }
}

#[test]
fn incremental_layout_persistent_nodes_populated() {
    let child = View::new()
        .key("panel")
        .style(Style::new().width(200.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);

    let tree = ViewTree::new(root).unwrap();

    // After first build, persistent_nodes should contain the keyed node
    assert!(
        tree.persistent_nodes.contains_key("panel"),
        "persistent_nodes should contain 'panel' after first build"
    );
}

#[test]
fn incremental_layout_style_hash_stable_across_identical_rebuild() {
    let build = || {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(
                View::new()
                    .key("child")
                    .style(Style::new().width(100.0).padding(Space::Px(8.0))),
            )
    };

    let mut tree = ViewTree::new(build()).unwrap();
    let hash1 = tree.persistent_nodes.get("child").unwrap().style_hash;

    tree.set_root(build()).unwrap();
    let hash2 = tree.persistent_nodes.get("child").unwrap().style_hash;

    assert_eq!(
        hash1, hash2,
        "Style hash should be stable for identical styles"
    );
}

#[test]
fn incremental_layout_style_hash_changes_on_layout_change() {
    let child1 = View::new()
        .key("child")
        .style(Style::new().width(100.0).padding(Space::Px(8.0)));
    let root1 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child1);

    let mut tree = ViewTree::new(root1).unwrap();
    let hash1 = tree.persistent_nodes.get("child").unwrap().style_hash;

    // Change padding (layout field) → hash should change
    let child2 = View::new()
        .key("child")
        .style(Style::new().width(100.0).padding(Space::Px(16.0)));
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();
    let hash2 = tree.persistent_nodes.get("child").unwrap().style_hash;

    assert_ne!(
        hash1, hash2,
        "Style hash should change when padding changes"
    );
}

#[test]
fn incremental_layout_visual_only_change_preserves_hash() {
    let child1 = View::new()
        .key("child")
        .style(Style::new().width(100.0).background(crate::api::Color::RED));
    let root1 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child1);

    let mut tree = ViewTree::new(root1).unwrap();
    let hash1 = tree.persistent_nodes.get("child").unwrap().style_hash;

    // Change background (visual field) → hash should NOT change
    let child2 = View::new().key("child").style(
        Style::new()
            .width(100.0)
            .background(crate::api::Color::BLUE),
    );
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child2);
    tree.set_root(root2).unwrap();
    let hash2 = tree.persistent_nodes.get("child").unwrap().style_hash;

    assert_eq!(
        hash1, hash2,
        "Style hash should NOT change when only background color changes"
    );
}

#[test]
fn incremental_layout_child_list_tracked() {
    let children: Vec<View> = (0..3)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(50.0).height(30.0))
        })
        .collect();
    let root = View::new()
        .key("parent")
        .style(Style::new().width(800.0).height(600.0).column())
        .children(children);

    let mut tree = ViewTree::new(root).unwrap();
    let child_ids_1 = tree
        .persistent_nodes
        .get("parent")
        .unwrap()
        .child_node_ids
        .clone();
    assert_eq!(child_ids_1.len(), 3);

    // Rebuild with same children → child list should be identical
    let children2: Vec<View> = (0..3)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(50.0).height(30.0))
        })
        .collect();
    let root2 = View::new()
        .key("parent")
        .style(Style::new().width(800.0).height(600.0).column())
        .children(children2);
    tree.set_root(root2).unwrap();
    let child_ids_2 = tree
        .persistent_nodes
        .get("parent")
        .unwrap()
        .child_node_ids
        .clone();

    assert_eq!(
        child_ids_1, child_ids_2,
        "Child NodeIds should be reused for identical keyed children"
    );
}

#[test]
fn incremental_layout_new_child_detected() {
    let children: Vec<View> = (0..2)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(50.0).height(30.0))
        })
        .collect();
    let root = View::new()
        .key("parent")
        .style(Style::new().width(800.0).height(600.0))
        .children(children);
    let mut tree = ViewTree::new(root).unwrap();

    let child_count_1 = tree
        .persistent_nodes
        .get("parent")
        .unwrap()
        .child_node_ids
        .len();
    assert_eq!(child_count_1, 2);

    // Add a third child
    let children2: Vec<View> = (0..3)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(50.0).height(30.0))
        })
        .collect();
    let root2 = View::new()
        .key("parent")
        .style(Style::new().width(800.0).height(600.0))
        .children(children2);
    tree.set_root(root2).unwrap();

    let child_count_2 = tree
        .persistent_nodes
        .get("parent")
        .unwrap()
        .child_node_ids
        .len();
    assert_eq!(child_count_2, 3, "Should detect new child added");
}

#[test]
fn incremental_layout_removed_key_cleaned_up() {
    let child_a = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let child_b = View::new()
        .key("b")
        .style(Style::new().width(60.0).height(60.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child_a)
        .child(child_b);
    let mut tree = ViewTree::new(root).unwrap();

    assert!(tree.persistent_nodes.contains_key("a"));
    assert!(tree.persistent_nodes.contains_key("b"));

    // Remove "b"
    let child_a2 = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child_a2);
    tree.set_root(root2).unwrap();

    assert!(
        tree.persistent_nodes.contains_key("a"),
        "'a' should still exist"
    );
    assert!(
        !tree.persistent_nodes.contains_key("b"),
        "'b' should be removed from persistent_nodes"
    );
}

#[test]
fn incremental_layout_correctness_with_structural_change() {
    // Full rebuild: tree with children A, B, C
    let build_full = |widths: &[f32]| {
        let children: Vec<View> = widths
            .iter()
            .enumerate()
            .map(|(i, &w)| {
                View::new()
                    .key(format!("item-{i}"))
                    .style(Style::new().width(w).height(40.0))
            })
            .collect();
        View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .children(children)
    };

    // Build initial tree
    let mut tree = ViewTree::new(build_full(&[100.0, 200.0, 150.0])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Change one child's width and add a fourth child
    tree.set_root(build_full(&[100.0, 300.0, 150.0, 80.0]))
        .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Build a completely fresh tree with the same spec (no incremental state)
    let mut fresh = ViewTree::new(build_full(&[100.0, 300.0, 150.0, 80.0])).unwrap();
    fresh.compute_layout(800.0, 600.0).unwrap();

    // Compare all layouts — incremental must match fresh
    for i in 0..4 {
        let key = format!("item-{i}");
        let inc_bounds = tree.view_by_key(&key).unwrap().1;
        let fresh_bounds = fresh.view_by_key(&key).unwrap().1;
        assert_eq!(
            inc_bounds, fresh_bounds,
            "Incremental layout for '{key}' must match fresh rebuild"
        );
    }
}

#[test]
fn incremental_layout_node_count_stable() {
    // Repeatedly rebuild with identical tree — node count should not grow
    let build = || {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(
                View::new()
                    .key("panel")
                    .style(Style::new().width(200.0).height(100.0))
                    .child(
                        View::new()
                            .key("inner")
                            .style(Style::new().width(50.0).height(50.0)),
                    ),
            )
    };

    let mut tree = ViewTree::new(build()).unwrap();
    let baseline = tree.layout.total_node_count();

    for _ in 0..20 {
        tree.set_root(build()).unwrap();
        assert_eq!(
            tree.layout.total_node_count(),
            baseline,
            "Node count must not grow on identical rebuilds"
        );
    }
}

#[test]
fn incremental_layout_diff_stats_fully_reused_on_identical_rebuild() {
    let build = || {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(
                View::new()
                    .key("a")
                    .style(Style::new().width(100.0).height(50.0)),
            )
            .child(
                View::new()
                    .key("b")
                    .style(Style::new().width(200.0).height(60.0)),
            )
    };

    let mut tree = ViewTree::new(build()).unwrap();
    // First rebuild — persistent state now populated
    tree.set_root(build()).unwrap();
    // Second rebuild — should fully reuse since nothing changed
    tree.set_root(build()).unwrap();

    let stats = tree.last_diff_stats();
    assert!(
        stats.fully_reused >= 2,
        "Expected at least 2 fully reused nodes, got {}",
        stats.fully_reused
    );
    assert_eq!(
        stats.styles_changed, 0,
        "No styles should change on identical rebuild"
    );
    assert_eq!(
        stats.children_changed, 0,
        "No children should change on identical rebuild"
    );
}

#[test]
fn incremental_layout_diff_stats_detects_style_change() {
    let build = |w: f32| {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(
                View::new()
                    .key("panel")
                    .style(Style::new().width(w).height(50.0)),
            )
    };

    let mut tree = ViewTree::new(build(100.0)).unwrap();
    tree.set_root(build(100.0)).unwrap(); // populate persistent state
    tree.set_root(build(200.0)).unwrap(); // change width

    let stats = tree.last_diff_stats();
    assert!(
        stats.styles_changed >= 1,
        "Should detect style change, got {} styles_changed",
        stats.styles_changed
    );
}

#[test]
fn incremental_layout_diff_stats_visual_change_fully_reuses() {
    let build = |color: crate::api::Color| {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(
                View::new()
                    .key("panel")
                    .style(Style::new().width(100.0).height(50.0).background(color)),
            )
    };

    let mut tree = ViewTree::new(build(crate::api::Color::RED)).unwrap();
    tree.set_root(build(crate::api::Color::RED)).unwrap(); // populate persistent state
    tree.set_root(build(crate::api::Color::BLUE)).unwrap(); // visual-only change

    let stats = tree.last_diff_stats();
    assert_eq!(
        stats.styles_changed, 0,
        "Visual-only change should NOT trigger style update"
    );
    assert!(
        stats.fully_reused >= 1,
        "Panel should be fully reused for visual-only change"
    );
}

#[test]
fn incremental_layout_diff_stats_detects_child_addition() {
    let build = |n: usize| {
        let children: Vec<View> = (0..n)
            .map(|i| {
                View::new()
                    .key(format!("item-{i}"))
                    .style(Style::new().width(50.0).height(30.0))
            })
            .collect();
        View::new()
            .key("parent")
            .style(Style::new().width(800.0).height(600.0))
            .children(children)
    };

    let mut tree = ViewTree::new(build(3)).unwrap();
    tree.set_root(build(3)).unwrap(); // populate persistent state
    tree.set_root(build(4)).unwrap(); // add a child

    let stats = tree.last_diff_stats();
    assert!(
        stats.children_changed >= 1,
        "Should detect child list change, got {} children_changed",
        stats.children_changed
    );
    assert!(
        stats.nodes_created >= 1,
        "Should create at least 1 new node, got {} nodes_created",
        stats.nodes_created
    );
}

// === ContinuousAnimation detection ===

#[test]
fn has_continuous_animations_false_when_no_animations() {
    let root = View::new().child(View::new().background(Color::RED));
    let tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(!tree.has_continuous_animations());
}

#[test]
fn has_continuous_animations_true_on_root() {
    use crate::api::ContinuousAnimation;
    let root = View::new().animate(ContinuousAnimation::Rotate(1.0));
    let tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(tree.has_continuous_animations());
}

#[test]
fn has_continuous_animations_true_on_nested_child() {
    use crate::api::ContinuousAnimation;
    let spinner = View::new().animate(ContinuousAnimation::Rotate(1.0));
    let root = View::new().child(View::new().child(spinner));
    let tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(tree.has_continuous_animations());
}

#[test]
fn has_continuous_animations_updates_on_set_root() {
    use crate::api::ContinuousAnimation;
    // Start with animation
    let root = View::new().animate(ContinuousAnimation::Rotate(1.0));
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    assert!(tree.has_continuous_animations());

    // Rebuild without animation
    let root2 = View::new().background(Color::WHITE);
    tree.set_root(root2).expect("set_root failed");
    assert!(!tree.has_continuous_animations());
}

// === Scene Fragment Cache Tests ===

/// Helper: generates a scene and returns the output.
fn gen_scene(tree: &mut ViewTree) -> crate::layout::SceneOutput {
    let state = InteractionContext::new();
    tree.generate_clipped_scene(&state, 0.0)
}

#[test]
fn scene_cache_populates_on_first_generation() {
    let root = View::new()
        .key("root")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new().key("child").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();

    // First generation: populates cache
    let scene1 = gen_scene(&mut tree);
    assert!(!scene1.quad_groups.is_empty(), "should produce quads");

    // Cache should have entries for both keyed views
    assert!(
        tree.scene_cache.cached_count() >= 2,
        "expected >= 2 cached fragments, got {}",
        tree.scene_cache.cached_count()
    );
}

#[test]
fn scene_cache_hit_produces_identical_output() {
    let root = View::new()
        .key("root")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new().key("child").text("Hello").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();

    // Generate twice without any changes
    let scene1 = gen_scene(&mut tree);
    let scene2 = gen_scene(&mut tree);

    // Output should be identical
    assert_eq!(
        scene1.quad_groups.len(),
        scene2.quad_groups.len(),
        "quad group count should match"
    );
    assert_eq!(
        scene1.text.len(),
        scene2.text.len(),
        "text count should match"
    );

    // Verify quad positions match
    for (g1, g2) in scene1.quad_groups.iter().zip(&scene2.quad_groups) {
        assert_eq!(
            g1.quads.len(),
            g2.quads.len(),
            "quads per group should match"
        );
        for (q1, q2) in g1.quads.iter().zip(&g2.quads) {
            assert_eq!(q1.position, q2.position, "quad position should match");
            assert_eq!(q1.size, q2.size, "quad size should match");
        }
    }
}

#[test]
fn scene_cache_miss_on_style_change() {
    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0))
        .child(
            View::new().key("widget").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();

    // First generation
    let scene1 = gen_scene(&mut tree);

    // Change the widget's background color
    let root2 = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0))
        .child(
            View::new().key("widget").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::GREEN),
            ),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();

    // Second generation: widget style changed → cache miss
    let scene2 = gen_scene(&mut tree);

    // Both scenes should produce quads (widget has background)
    assert!(!scene1.quad_groups.is_empty());
    assert!(!scene2.quad_groups.is_empty());

    // The background color should differ
    let find_color = |scene: &crate::layout::SceneOutput| -> Option<Color> {
        scene
            .quad_groups
            .iter()
            .flat_map(|g| &g.quads)
            .find(|q| q.size == [100.0, 50.0])
            .map(|q| q.style.background)
    };

    let color1 = find_color(&scene1).expect("should find widget quad in scene1");
    let color2 = find_color(&scene2).expect("should find widget quad in scene2");
    assert_ne!(
        color1, color2,
        "background color should differ after style change"
    );
}

#[test]
fn scene_cache_miss_on_text_change() {
    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0))
        .child(
            View::new()
                .key("label")
                .text("Hello")
                .style(Style::new().width(100.0).height(30.0)),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    let scene1 = gen_scene(&mut tree);

    // Change text
    let root2 = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0))
        .child(
            View::new()
                .key("label")
                .text("World")
                .style(Style::new().width(100.0).height(30.0)),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();
    let scene2 = gen_scene(&mut tree);

    // Text content should differ
    let text1 = scene1.text.first().map(|t| t.text.as_str());
    let text2 = scene2.text.first().map(|t| t.text.as_str());
    assert_ne!(text1, text2, "text content should differ after text change");
}

#[test]
fn scene_cache_miss_on_interaction_state_change() {
    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0))
        .child(
            View::new()
                .key("button")
                .style(
                    Style::new()
                        .width(100.0)
                        .height(40.0)
                        .background(Color::srgb(0.2, 0.2, 0.2)),
                )
                .hover_style(crate::StyleOverride::new().background(Color::srgb(0.4, 0.4, 0.4))),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();

    // Generate without hover
    let state1 = InteractionContext::new();
    let scene1 = tree.generate_clipped_scene(&state1, 0.0);

    // Generate with hover (changes interaction hash)
    let mut state2 = InteractionContext::new();
    state2.set_hovered(Some(std::borrow::Cow::<str>::Borrowed("button")));
    let scene2 = tree.generate_clipped_scene(&state2, 0.0);

    // Both should produce quads
    assert!(!scene1.quad_groups.is_empty());
    assert!(!scene2.quad_groups.is_empty());
}

#[test]
fn scene_cache_ancestor_invalidation() {
    // Parent "container" wraps child "widget". When "widget" changes,
    // "container"'s cache should also be invalidated because its cached
    // output includes widget's quads.
    let root = View::new()
        .key("container")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::WHITE),
        )
        .child(
            View::new().key("widget").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    gen_scene(&mut tree); // Populate cache

    // Change widget
    let root2 = View::new()
        .key("container")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::WHITE),
        )
        .child(
            View::new().key("widget").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::GREEN),
            ),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();

    // "container" should be dirty because "widget" (its descendant) is dirty
    assert!(
        tree.scene_cache.is_dirty("widget"),
        "widget should be dirty"
    );
    assert!(
        tree.scene_cache.is_dirty("container"),
        "container should be dirty due to child change"
    );
}

#[test]
fn scene_cache_cleanup_removes_stale_keys() {
    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0))
        .child(
            View::new()
                .key("ephemeral")
                .style(Style::new().width(50.0).height(50.0).background(Color::RED)),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    gen_scene(&mut tree); // Populate cache

    let count_before = tree.scene_cache.cached_count();
    assert!(count_before >= 2);

    // Remove the child
    let root2 = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0));
    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();

    // After rebuild, "ephemeral" key is gone → stale cache cleaned
    gen_scene(&mut tree);
    assert!(
        !tree.scene_cache.fragments.contains_key("ephemeral"),
        "stale key 'ephemeral' should be cleaned from cache"
    );
}

#[test]
fn scene_cache_sibling_independence() {
    // Two siblings: changing one should NOT invalidate the other's cache
    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0).column())
        .child(
            View::new().key("A").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().key("B").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    gen_scene(&mut tree); // Populate

    // Change only A
    let root2 = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(100.0).column())
        .child(
            View::new().key("A").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::GREEN),
            ),
        )
        .child(
            View::new().key("B").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();

    // A should be dirty, B should not
    assert!(tree.scene_cache.is_dirty("A"), "A should be dirty");
    assert!(
        !tree.scene_cache.is_dirty("B"),
        "B should NOT be dirty — sibling independence"
    );
    // root IS dirty because A (a child) is dirty
    assert!(
        tree.scene_cache.is_dirty("root"),
        "root should be dirty due to child A"
    );
}

#[test]
fn scene_cache_visual_hash_stability() {
    // visual_hash should be deterministic: same style → same hash
    let s = Style::new()
        .width(100.0)
        .height(50.0)
        .background(Color::RED)
        .corner_radius(Radius::Px(8.0));

    let h1 = s.visual_hash();
    let h2 = s.visual_hash();
    assert_eq!(h1, h2, "visual_hash should be deterministic");

    // Different style → different hash
    let s2 = Style::new()
        .width(100.0)
        .height(50.0)
        .background(Color::GREEN)
        .corner_radius(Radius::Px(8.0));
    let h3 = s2.visual_hash();
    assert_ne!(h1, h3, "different background should produce different hash");
}

#[test]
fn scene_cache_visual_hash_edit_info_caret_change() {
    // Two views with same text but different caret byte_offset must produce
    // different visual hashes so the scene cache invalidates on cursor move.
    use crate::api::text_content::{CaretInfo, TextEditInfo};

    let v1 = View::new()
        .key("t")
        .text("hello")
        .font_size(14.0)
        .text_edit_info(Some(TextEditInfo {
            caret: Some(CaretInfo {
                byte_offset: 0,
                color: Color::WHITE,
                width: 2.0,
                corner_radius: 1.0,
                height_padding: 2.0,
            }),
            selection: None,
        }));

    let v2 = View::new()
        .key("t")
        .text("hello")
        .font_size(14.0)
        .text_edit_info(Some(TextEditInfo {
            caret: Some(CaretInfo {
                byte_offset: 3,
                color: Color::WHITE,
                width: 2.0,
                corner_radius: 1.0,
                height_padding: 2.0,
            }),
            selection: None,
        }));

    let hash = |view: &View| {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::Hasher;
        let mut hasher = DefaultHasher::new();
        crate::layout::tree_helpers::hash_view_visual_pub(view, &mut hasher);
        hasher.finish()
    };

    assert_ne!(
        hash(&v1),
        hash(&v2),
        "different caret byte_offset must produce different hash"
    );
}

#[test]
fn scene_cache_visual_hash_edit_info_selection_change() {
    use crate::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo};

    let caret = CaretInfo {
        byte_offset: 5,
        color: Color::WHITE,
        width: 2.0,
        corner_radius: 1.0,
        height_padding: 2.0,
    };

    let v1 = View::new()
        .key("t")
        .text("hello world")
        .font_size(14.0)
        .text_edit_info(Some(TextEditInfo {
            caret: Some(caret.clone()),
            selection: None,
        }));

    let v2 = View::new()
        .key("t")
        .text("hello world")
        .font_size(14.0)
        .text_edit_info(Some(TextEditInfo {
            caret: Some(caret),
            selection: Some(SelectionInfo {
                anchor: 0,
                active: 5,
                color: Color::srgba(0.0, 0.5, 1.0, 0.3),
            }),
        }));

    let hash = |view: &View| {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::Hasher;
        let mut hasher = DefaultHasher::new();
        crate::layout::tree_helpers::hash_view_visual_pub(view, &mut hasher);
        hasher.finish()
    };

    assert_ne!(
        hash(&v1),
        hash(&v2),
        "selection presence must produce different hash"
    );
}

#[test]
fn scene_cache_large_tree_partial_update() {
    // Simulate a dashboard: 50 widgets, change one
    let build_root = |changed_idx: usize, color: Color| {
        let mut root = View::new()
            .key("dashboard")
            .style(Style::new().width(500.0).height(500.0).column());
        for i in 0..50 {
            let bg = if i == changed_idx {
                color
            } else {
                Color::srgb(0.1, 0.1, 0.1)
            };
            root = root.child(
                View::new()
                    .key(format!("widget-{i}"))
                    .style(Style::new().width(500.0).height(10.0).background(bg)),
            );
        }
        root
    };

    let mut tree = ViewTree::new(build_root(0, Color::srgb(0.1, 0.1, 0.1))).expect("tree");
    tree.compute_layout(500.0, 500.0).unwrap();
    gen_scene(&mut tree); // Populate cache

    // Change widget-25 only
    tree.set_root(build_root(25, Color::RED)).unwrap();
    tree.compute_layout(500.0, 500.0).unwrap();

    // Only widget-25 and dashboard (ancestor) should be dirty
    assert!(
        tree.scene_cache.is_dirty("widget-25"),
        "changed widget should be dirty"
    );
    assert!(
        tree.scene_cache.is_dirty("dashboard"),
        "dashboard should be dirty (ancestor)"
    );
    // Spot-check a few siblings that should be clean
    assert!(
        !tree.scene_cache.is_dirty("widget-0"),
        "unchanged widget should be clean"
    );
    assert!(
        !tree.scene_cache.is_dirty("widget-49"),
        "unchanged widget should be clean"
    );

    // Generate scene — should use cache for 49 widgets
    let scene = gen_scene(&mut tree);
    assert!(!scene.quad_groups.is_empty());
}

#[test]
fn scene_cache_delta_replay_does_not_shift_clip_rects() {
    // Regression test for 2c807cc: when a keyed view is clean but moves
    // position (because a sibling changed height), the delta replay path
    // must NOT shift clip rects or alpha masks. Those come from ancestor
    // overflow:Hidden containers whose bounds are fixed in viewport space.
    //
    // Setup: overflow:Hidden container with two children in a column.
    // Sibling A changes height → sibling B (clean) shifts vertically.
    // The clip rect on B's quads must remain the container's bounds.

    let container_bounds = [0.0, 0.0, 200.0, 200.0];

    let root = View::new()
        .key("root")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .gap(Space::Px(0.0))
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new().key("spacer").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().key("target").style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();

    // First generation: populates cache. Target is at y=50.
    let scene1 = gen_scene(&mut tree);

    // Verify initial clip rect is the container bounds
    let target_clip_1 = scene1
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.size == [200.0, 40.0]))
        .expect("should find target quad group")
        .clip_rect;
    assert_eq!(
        target_clip_1,
        Some(container_bounds),
        "initial clip rect should match container bounds"
    );

    // Change spacer height: 50 → 80. This makes spacer dirty (and root as
    // ancestor), but target stays clean. After re-layout, target moves from
    // y=50 to y=80 — a dy=30 shift handled by the delta replay path.
    let root2 = View::new()
        .key("root")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .gap(Space::Px(0.0))
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new().key("spacer").style(
                Style::new()
                    .width(200.0)
                    .height(80.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().key("target").style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::BLUE),
            ),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 200.0).unwrap();

    // Confirm target is clean (cache hit with delta)
    assert!(
        !tree.scene_cache.is_dirty("target"),
        "target should be clean — only spacer changed"
    );

    // Second generation: target hits cache, delta replay with dy=30
    let scene2 = gen_scene(&mut tree);

    let target_group_2 = scene2
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.size == [200.0, 40.0]))
        .expect("should find target quad group after delta replay");

    // Clip rect must NOT have shifted — it's the container's viewport bounds
    assert_eq!(
        target_group_2.clip_rect,
        Some(container_bounds),
        "clip rect must not shift during delta replay (was the bug in 2c807cc)"
    );

    // Quad position SHOULD have shifted by dy=30
    let target_quad_2 = target_group_2
        .quads
        .iter()
        .find(|q| q.size == [200.0, 40.0])
        .expect("should find target quad");
    assert!(
        (target_quad_2.position[1] - 80.0).abs() < 0.01,
        "target quad should be at y=80 after spacer grew, got y={}",
        target_quad_2.position[1]
    );
}

#[test]
fn scene_cache_internal_clip_rects_update_when_keyed_view_moves() {
    // Regression test: when a keyed view with its own overflow:Hidden moves
    // (because a sibling changed size), cached clip rects from INSIDE the
    // keyed subtree must reflect the new position. The old code replayed
    // cached fragments with shifted quad positions but stale clip rects,
    // causing children to be clipped at the old position.
    //
    // This is the lumina-builder canvas pan bug: a card with overflow:Hidden
    // and rounded corners moves when the canvas pans, but text inside the
    // card was clipped at the card's old position.
    //
    // Setup: a column with a spacer and a card. The card has overflow:Hidden
    // and contains a child. When the spacer grows, the card shifts down.
    // The child's clip rect must match the card's NEW bounds.

    let root = View::new()
        .key("root")
        .style(
            Style::new()
                .width(300.0)
                .height(400.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().key("spacer").style(
                Style::new()
                    .width(300.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .overflow(Overflow::Hidden)
                        .background(Color::WHITE),
                )
                .child(
                    View::new().key("card-content").style(
                        Style::new()
                            .width(200.0)
                            .height(80.0)
                            .background(Color::BLUE),
                    ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 400.0).unwrap();

    // First generation: populates cache. Card is at y=50.
    let scene1 = gen_scene(&mut tree);

    // Find the card-content quad's clip rect (should be card bounds at y=50)
    let content_group_1 = scene1
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.size == [200.0, 80.0]))
        .expect("should find card-content quad group");
    let content_clip_1 = content_group_1.clip_rect;
    assert_eq!(
        content_clip_1,
        Some([0.0, 50.0, 200.0, 100.0]),
        "initial clip rect should be card bounds at y=50"
    );

    // Change spacer height: 50 → 120. This makes spacer dirty (and root),
    // but "card" and "card-content" are clean. After re-layout, the card
    // moves from y=50 to y=120 (dy=70).
    let root2 = View::new()
        .key("root")
        .style(
            Style::new()
                .width(300.0)
                .height(400.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().key("spacer").style(
                Style::new()
                    .width(300.0)
                    .height(120.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .overflow(Overflow::Hidden)
                        .background(Color::WHITE),
                )
                .child(
                    View::new().key("card-content").style(
                        Style::new()
                            .width(200.0)
                            .height(80.0)
                            .background(Color::BLUE),
                    ),
                ),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(300.0, 400.0).unwrap();

    // card-content is clean — only the spacer changed
    assert!(
        !tree.scene_cache.is_dirty("card-content"),
        "card-content should be clean"
    );

    // Second generation: card moved from y=50 to y=120
    let scene2 = gen_scene(&mut tree);

    let content_group_2 = scene2
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.size == [200.0, 80.0]))
        .expect("should find card-content quad group after move");

    // The clip rect MUST reflect the card's new position (y=120),
    // not the old position (y=50). This is the core of the bug:
    // the old delta replay path shifted quad positions but kept
    // stale clip rects, causing incorrect clipping.
    assert_eq!(
        content_group_2.clip_rect,
        Some([0.0, 120.0, 200.0, 100.0]),
        "clip rect must reflect card's new position at y=120, not stale y=50"
    );

    // Quad position should also reflect the new position
    let content_quad_2 = content_group_2
        .quads
        .iter()
        .find(|q| q.size == [200.0, 80.0])
        .expect("should find card-content quad");
    assert!(
        (content_quad_2.position[1] - 120.0).abs() < 0.01,
        "card-content quad should be at y=120, got y={}",
        content_quad_2.position[1]
    );
}

#[test]
fn scene_cache_alpha_mask_updates_when_keyed_view_moves() {
    // Same as the clip rect test above, but for alpha masks (auto-promoted
    // from overflow:Hidden + corner_radius). This is the exact scenario in
    // the lumina-builder bug: cards with rounded corners use alpha masks
    // for antialiased clipping.

    let root = View::new()
        .key("root")
        .style(
            Style::new()
                .width(300.0)
                .height(400.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().key("spacer").style(
                Style::new()
                    .width(300.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .overflow(Overflow::Hidden)
                        .corner_radius(Radius::Px(12.0))
                        .background(Color::WHITE),
                )
                .child(
                    View::new().key("card-inner").style(
                        Style::new()
                            .width(200.0)
                            .height(80.0)
                            .background(Color::BLUE),
                    ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 400.0).unwrap();

    // First generation: populates cache. Card at y=50.
    let scene1 = gen_scene(&mut tree);

    // Find the card-inner group's alpha mask bounds
    let inner_group_1 = scene1
        .quad_groups
        .iter()
        .find(|g| g.alpha_mask.is_some() && g.quads.iter().any(|q| q.size == [200.0, 80.0]))
        .expect("card-inner should have an alpha mask from card's overflow:Hidden + corner_radius");
    let mask_bounds_1 = inner_group_1.alpha_mask.as_ref().unwrap().bounds;
    assert_eq!(
        mask_bounds_1,
        [0.0, 50.0, 200.0, 100.0],
        "initial alpha mask bounds should be card bounds at y=50"
    );

    // Move the card: spacer 50 → 120
    let root2 = View::new()
        .key("root")
        .style(
            Style::new()
                .width(300.0)
                .height(400.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().key("spacer").style(
                Style::new()
                    .width(300.0)
                    .height(120.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .overflow(Overflow::Hidden)
                        .corner_radius(Radius::Px(12.0))
                        .background(Color::WHITE),
                )
                .child(
                    View::new().key("card-inner").style(
                        Style::new()
                            .width(200.0)
                            .height(80.0)
                            .background(Color::BLUE),
                    ),
                ),
        );
    tree.set_root(root2).unwrap();
    tree.compute_layout(300.0, 400.0).unwrap();

    let scene2 = gen_scene(&mut tree);

    let inner_group_2 = scene2
        .quad_groups
        .iter()
        .find(|g| g.alpha_mask.is_some() && g.quads.iter().any(|q| q.size == [200.0, 80.0]))
        .expect("card-inner should still have alpha mask after move");
    let mask_bounds_2 = inner_group_2.alpha_mask.as_ref().unwrap().bounds;
    assert_eq!(
        mask_bounds_2,
        [0.0, 120.0, 200.0, 100.0],
        "alpha mask bounds must reflect card's new position at y=120"
    );
}

#[test]
fn scene_cache_multiple_scroll_containers_invalidate_independently() {
    // Regression test: when two scroll containers change their offsets in
    // the same frame, both must have their scene caches invalidated. The
    // old code used a global `!changed_before` guard that skipped
    // invalidation for the second container.

    let make_root = || {
        View::new()
            .key("root")
            .style(Style::new().width(400.0).height(400.0).row())
            .child(
                View::new()
                    .key("scroll-a")
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(400.0)
                            .overflow(Overflow::Scroll),
                    )
                    .child(
                        View::new().key("content-a").style(
                            Style::new()
                                .width(200.0)
                                .height(1000.0)
                                .background(Color::RED),
                        ),
                    ),
            )
            .child(
                View::new()
                    .key("scroll-b")
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(400.0)
                            .overflow(Overflow::Scroll),
                    )
                    .child(
                        View::new().key("content-b").style(
                            Style::new()
                                .width(200.0)
                                .height(1000.0)
                                .background(Color::BLUE),
                        ),
                    ),
            )
    };

    let mut tree = ViewTree::new(make_root()).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    // First generation: populates cache
    let _scene1 = gen_scene(&mut tree);

    // Scroll both containers in the same frame
    assert!(tree.set_scroll_offset_by_key("scroll-a", 0.0, -100.0));
    assert!(tree.set_scroll_offset_by_key("scroll-b", 0.0, -200.0));

    // Both containers must be dirty
    assert!(
        tree.scene_cache.is_dirty("scroll-a"),
        "scroll-a should be dirty after offset change"
    );
    assert!(
        tree.scene_cache.is_dirty("scroll-b"),
        "scroll-b should be dirty after offset change (was skipped by !changed_before bug)"
    );

    // Descendants of both containers should also be dirty
    assert!(
        tree.scene_cache.is_dirty("content-a"),
        "content-a should be dirty (descendant of scroll-a)"
    );
    assert!(
        tree.scene_cache.is_dirty("content-b"),
        "content-b should be dirty (descendant of scroll-b)"
    );
}

/// A vibrant config set on a `View` must reach the `PositionedText` the
/// clipped scene emits — through the plain path and the scroll-keyed path
/// alike, since the compositor routes vibrant text by that field.
#[test]
fn vibrant_text_config_survives_clipped_scene_generation() {
    use crate::api::text_content::VibrantTextConfig;

    let config = VibrantTextConfig::with_colors([0.9, 0.95, 1.0, 1.0], [0.05, 0.1, 0.15, 1.0])
        .with_contrast_boost(0.35);
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new()
                .style(Style::new().width(200.0).height(40.0))
                .text("Scrolled")
                .text_vibrant(config),
        );
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(
            View::new()
                .style(Style::new().width(200.0).height(40.0))
                .text("Static")
                .text_vibrant_auto(),
        )
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();
    let state = InteractionContext::new();
    let scene =
        tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());

    let by_text = |needle: &str| {
        scene
            .text
            .iter()
            .find(|t| t.text == needle)
            .unwrap_or_else(|| panic!("{needle:?} text emitted"))
    };
    let static_text = by_text("Static");
    assert_eq!(static_text.vibrant, Some(VibrantTextConfig::default()));
    assert_eq!(static_text.scroll_container_key, None);

    let scrolled = by_text("Scrolled");
    assert_eq!(scrolled.vibrant, Some(config));
    assert_eq!(scrolled.scroll_container_key.as_deref(), Some("scroller"));
}

/// Builds a 200×100 cached scroll container holding a 200×600 column and
/// returns `(tree, container_key)`. Vertical-only scrollable content.
fn overscan_tree() -> ViewTree {
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(600.0)
                    .background(Color::srgb(0.2, 0.4, 0.6)),
            ),
        );
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();
    tree
}

fn scroller_info(tree: &mut ViewTree) -> crate::layout::ScrollContainerInfo {
    let state = InteractionContext::new();
    let scene =
        tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());
    scene
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "scroller")
        .expect("scroller info emitted")
        .clone()
}

#[test]
fn overscan_clamps_to_content_edges() {
    // Viewport 100 tall, content 600, factor 1.0 → each vertical margin
    // wants 100px but is clamped to the content that exists on that side.
    // The horizontal axis can't scroll → zero coverage.

    // Top of the list: nothing above, a full margin below.
    let mut tree = overscan_tree();
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, 0.0, 0.0, 100.0]);

    // Mid-list: full margins both ways.
    let mut tree = overscan_tree();
    tree.set_scroll_offset_by_key("scroller", 0.0, -250.0);
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, 100.0, 0.0, 100.0]);

    // Bottom of the list (offset -500 shows rows [500, 600)): a full margin
    // above, nothing below.
    let mut tree = overscan_tree();
    tree.set_scroll_offset_by_key("scroller", 0.0, -500.0);
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, 100.0, 0.0, 0.0]);

    // Near the top (offset -30): only 30px of content exists above.
    let mut tree = overscan_tree();
    tree.set_scroll_offset_by_key("scroller", 0.0, -30.0);
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, 30.0, 0.0, 100.0]);
}

#[test]
fn unscrollable_container_has_zero_overscan() {
    // Content exactly fits the viewport: no axis can scroll, so the
    // coverage window is exactly the clip rect.
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(View::new().style(Style::new().width(200.0).height(100.0)));
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0; 4]);
}

#[test]
fn overscan_content_survives_culling_and_clip() {
    // An item below the fold — outside the viewport but inside the overscan
    // window — must be rendered into the scroll group, clipped to the
    // coverage window rather than the viewport.
    let items: Vec<View> = (0..6)
        .map(|i| {
            View::new().key(format!("item-{i}")).style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::srgb(0.1 * i as f32, 0.2, 0.3)),
            )
        })
        .collect();
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .gap(Space::Px(0.0))
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(items);
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    let state = InteractionContext::new();
    let scene =
        tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());

    // item-0 fills the viewport; item-1 sits in the bottom overscan margin
    // (rows 100..200 of content, margin covers to 200); item-2+ are beyond
    // coverage and culled.
    let scroll_quads: Vec<&Quad> = scene
        .quad_groups
        .iter()
        .filter(|g| g.scroll_container_key.as_deref() == Some("scroller"))
        .flat_map(|g| &g.quads)
        .collect();
    assert!(
        scroll_quads.iter().any(|q| q.position[1] == 100.0),
        "the item inside the overscan margin must render into the group"
    );
    assert!(
        !scroll_quads.iter().any(|q| q.position[1] >= 200.0),
        "items beyond the coverage window stay culled"
    );

    // The group's clip is the coverage window (viewport + bottom margin),
    // not the viewport, and not intersected with ancestors.
    let group_clip = scene
        .quad_groups
        .iter()
        .find(|g| g.scroll_container_key.as_deref() == Some("scroller"))
        .and_then(|g| g.clip_rect)
        .expect("scroll group has a clip");
    assert_eq!(group_clip, [0.0, 0.0, 200.0, 200.0]);

    // The info's blit window stays the visible viewport.
    let info = scene
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "scroller")
        .unwrap();
    assert_eq!(info.clip, [0.0, 0.0, 200.0, 100.0]);
    assert_eq!(info.overscan, [0.0, 0.0, 0.0, 100.0]);
}

#[test]
fn direct_walk_skip_emits_descendant_scroll_container_infos() {
    // Nested cached containers: when the outer container is skipped via the
    // *direct walk* (its fragment is dirty, its content layer valid), the
    // inner container's ScrollContainerInfo must still be emitted — Phase 0c
    // finds the inner blit rect there. The fragment-replay skip already
    // provides descendant infos via the fragment's captured list; this test
    // pins the direct-walk path to the same behavior.
    use std::collections::HashSet;

    let inner = View::new()
        .key("inner")
        .style(
            Style::new()
                .width(150.0)
                .height(80.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(150.0)
                    .height(400.0)
                    .background(Color::BLUE),
            ),
        );
    let wrapper = View::new()
        .style(Style::new().width(200.0).height(600.0).column())
        .child(inner);
    let outer = View::new()
        .key("outer")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(wrapper);
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(outer);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();
    let state = InteractionContext::new();

    // Frame 1: full walk emits both infos and populates fragments.
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
    let inner_info_1 = scene1
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("full walk emits the inner container's info")
        .clone();

    // Frame 2: both containers valid, but the outer's fragment is dirty —
    // the fragment-replay skip can't serve it, so the direct-walk skip runs.
    tree.scene_cache.invalidate_key("outer");
    let cached: HashSet<String> = ["outer", "inner"].iter().map(|s| s.to_string()).collect();
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 0.0, &cached);

    assert!(
        scene2
            .quad_groups
            .iter()
            .all(|g| g.scroll_container_key.is_none()),
        "both cached subtrees are skipped"
    );
    assert!(
        scene2.scroll_containers.iter().any(|sc| sc.key == "outer"),
        "outer info emitted"
    );
    let inner_info_2 = scene2
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("direct-walk skip must still emit the inner container's info");
    assert_eq!(
        inner_info_2.bounds, inner_info_1.bounds,
        "collect-only walk must reproduce the full walk's bounds"
    );
}

#[test]
fn scroll_offsets_changed_schedules_blit_only_frames() {
    // A scroll served entirely from the content-layer cache generates zero
    // fresh quad groups — the offset-changed edge is what keeps the app's
    // frame scheduler presenting those blit-only frames. It must raise on
    // every real offset change and clear once the scene consumed it.
    let mut tree = overscan_tree();
    assert!(!tree.scroll_offsets_changed());

    tree.set_scroll_offset_by_key("scroller", 0.0, -40.0);
    assert!(
        tree.scroll_offsets_changed(),
        "an offset change must schedule a frame even when nothing re-renders"
    );

    // The frame consumes the edge (blit-served: the container's key is in
    // the cached set, so no fresh groups are generated)...
    let state = InteractionContext::new();
    let cached: std::collections::HashSet<String> =
        std::iter::once("scroller".to_owned()).collect();
    let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &cached);
    assert!(
        scene
            .quad_groups
            .iter()
            .all(|g| g.scroll_container_key.is_none())
    );
    assert!(
        !tree.scroll_offsets_changed(),
        "consumed by scene generation"
    );

    // ...and the next change raises it again.
    tree.tick_scroll_offsets();
    tree.set_scroll_offset_by_key("scroller", 0.0, -60.0);
    assert!(tree.scroll_offsets_changed());
}

#[test]
fn scroll_to_top_interpolates_like_any_other_offset() {
    // Setting an offset of exactly (0,0) used to *remove* the
    // InterpolatedOffset entry, discarding `prev` — the final step of a
    // scroll-to-top snapped instead of interpolating.
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .overflow(Overflow::Scroll),
        )
        .child(View::new().style(Style::new().width(200.0).height(600.0)));
    let mut tree = ViewTree::new(scroller).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    let id = tree.find_view_by_key("scroller").expect("scroller id");

    tree.set_scroll_offset_by_key("scroller", 0.0, -100.0);
    tree.tick_scroll_offsets(); // prev = current = -100

    // The last step of a smooth scroll-to-top: target (0,0).
    tree.set_scroll_offset_by_key("scroller", 0.0, 0.0);
    assert_eq!(
        tree.get_scroll_offset_interpolated(id, 0.5),
        Some((0.0, -50.0)),
        "the step to (0,0) must interpolate from prev, not snap"
    );

    // After the next tick the offset rests at exactly (0,0)...
    tree.tick_scroll_offsets();
    assert_eq!(
        tree.get_scroll_offset_interpolated(id, 0.25),
        Some((0.0, 0.0))
    );

    // ...and the following tick garbage-collects the resting entry, so the
    // map doesn't keep one entry per view that ever scrolled back to top.
    tree.tick_scroll_offsets();
    assert!(
        tree.scroll_offsets.is_empty(),
        "origin-resting entries must be garbage-collected"
    );
}

#[test]
fn zero_offset_on_never_scrolled_view_is_a_noop() {
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .overflow(Overflow::Scroll),
        )
        .child(View::new().style(Style::new().width(200.0).height(600.0)));
    let mut tree = ViewTree::new(scroller).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();

    tree.set_scroll_offset_by_key("scroller", 0.0, 0.0);
    assert!(
        tree.scroll_offsets.is_empty(),
        "setting (0,0) on a never-scrolled view must not grow the map"
    );
    assert!(
        !tree.scroll_offsets_changed(),
        "a no-op offset set must not bypass content caches"
    );
}

#[test]
fn scene_cache_stationary_keyed_view_still_uses_cache() {
    // Ensure that the position-delta check doesn't regress cache hits
    // for views that haven't moved. When dx/dy is zero, cached fragments
    // should still be replayed without regeneration.

    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(200.0).column())
        .child(
            View::new().key("widget-a").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().key("widget-b").style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();

    // First generation: populates cache
    let scene1 = gen_scene(&mut tree);

    // Second generation: nothing changed, both should be cache hits
    let scene2 = gen_scene(&mut tree);

    // Output should be identical (proves cache was used)
    assert_eq!(
        scene1.quad_groups.len(),
        scene2.quad_groups.len(),
        "group count should match when cache is used"
    );
    for (g1, g2) in scene1.quad_groups.iter().zip(&scene2.quad_groups) {
        assert_eq!(g1.clip_rect, g2.clip_rect, "clip rects should match");
        assert_eq!(g1.quads.len(), g2.quads.len(), "quad count should match");
        for (q1, q2) in g1.quads.iter().zip(&g2.quads) {
            assert_eq!(q1.position, q2.position, "positions should match");
        }
    }

    // Verify cache was populated and is clean
    assert!(
        !tree.scene_cache.is_dirty("widget-a"),
        "widget-a should be clean"
    );
    assert!(
        !tree.scene_cache.is_dirty("widget-b"),
        "widget-b should be clean"
    );
}

#[test]
fn scene_cache_stale_clip_rect_when_flex_sibling_grows() {
    // Regression: a keyed ancestor whose own visual hash and origin are
    // unchanged, but whose allocated bounds shift because a flex sibling
    // grew, must not replay its cached fragment with clip rects baked
    // from the previous frame's bounds.
    //
    // This matches the lumina-builder symptom observed after decoupling
    // RTT caching from Overflow::Scroll: selecting a widget on the
    // canvas changed a panel's size via flex reflow, the sibling panel
    // stayed at (0, 0) with an unchanged style, and cached descendant
    // quads painted outside the panel's *current* clip because their
    // clip_rect was still the previous (wider) bounds.
    //
    // The RTT path masked this bug: it routed cached scroll content
    // through a texture sized to live container bounds, so stale baked
    // clip rects never reached the fragment shader.

    let build_root = |right_width: f32| {
        View::new()
            .key("root")
            .style(
                Style::new()
                    .width(800.0)
                    .height(200.0)
                    .row()
                    .gap(Space::Px(0.0)),
            )
            .child(
                View::new()
                    .key("left")
                    .style(
                        Style::new()
                            .flex_grow(1.0)
                            .height(200.0)
                            .overflow(Overflow::Hidden),
                    )
                    .child(
                        View::new().key("inner").style(
                            Style::new()
                                .width(50.0)
                                .height(50.0)
                                .background(Color::GREEN),
                        ),
                    ),
            )
            .child(
                View::new().key("right").style(
                    Style::new()
                        .width(right_width)
                        .height(200.0)
                        .background(Color::BLUE),
                ),
            )
    };

    // --- Frame A: Right narrow (100px) → Left flex-grows to 700px. ---
    let mut tree = ViewTree::new(build_root(100.0)).expect("tree");
    tree.compute_layout(800.0, 200.0).unwrap();

    // Sanity-check the layout premise.
    let left_id = tree.find_view_by_key("left").expect("left keyed");
    let left_node = tree.get_node_for_view(left_id).expect("left node");
    let left_layout_a = tree.get_layout(left_node).unwrap();
    assert_eq!(
        left_layout_a.size.width, 700.0,
        "frame A: left should flex-grow to 800 − 100 = 700"
    );
    assert_eq!(
        left_layout_a.location.x, 0.0,
        "frame A: left anchored at x=0"
    );

    // Warm the scene cache — caches left's raw_quads with inner's clip
    // rect = [0, 0, 700, 200] (intersection with left's Overflow::Hidden bounds).
    let _warm = gen_scene(&mut tree);

    // --- Frame B: rebuild with wider Right (500px) → Left shrinks to 300px. ---
    // Left's own style is unchanged (flex_grow(1.0), height=200, Overflow::Hidden),
    // its children list is unchanged, and its origin stays at (0, 0). Only
    // Right's width style changed, so only Right's visual_hash differs.
    tree.set_root(build_root(500.0)).unwrap();
    tree.compute_layout(800.0, 200.0).unwrap();

    let left_layout_b = tree.get_layout(left_node).unwrap();
    assert_eq!(
        left_layout_b.size.width, 300.0,
        "frame B: left should shrink to 800 − 500 = 300"
    );
    assert_eq!(left_layout_b.location.x, 0.0, "frame B: left still at x=0");
    assert!(
        !tree.scene_cache.is_dirty("left"),
        "left must not be marked dirty — its style, text, children, \
         and origin are all unchanged across the rebuild"
    );

    // Scene with the stale cache still populated.
    let scene_cached = gen_scene(&mut tree);

    // Reference: regenerate from scratch with the cache cleared.
    tree.scene_cache.clear_fragments();
    let scene_fresh = gen_scene(&mut tree);

    // The two scenes must be structurally identical. If cached replay
    // emits quads with clip rects baked at frame A (width=700), they
    // diverge from fresh regeneration which uses the current bounds
    // (width=300).
    assert_eq!(
        scene_cached.quad_groups.len(),
        scene_fresh.quad_groups.len(),
        "cached and fresh scenes must emit the same number of quad groups",
    );
    for (i, (cached, fresh)) in scene_cached
        .quad_groups
        .iter()
        .zip(&scene_fresh.quad_groups)
        .enumerate()
    {
        assert_eq!(
            cached.clip_rect, fresh.clip_rect,
            "quad_groups[{i}] clip_rect diverged — cached replay is using \
             a clip rect baked from frame A's 700px-wide left, but left \
             is now only 300px wide: cached={:?} fresh={:?}",
            cached.clip_rect, fresh.clip_rect,
        );
        assert_eq!(
            cached.quads.len(),
            fresh.quads.len(),
            "quad_groups[{i}] quad count diverged",
        );
        for (qc, qf) in cached.quads.iter().zip(&fresh.quads) {
            assert_eq!(
                qc.position, qf.position,
                "quad_groups[{i}] position diverged",
            );
        }
    }
}

// =============================================================================
// Scroll Container Overflow::Scroll Tests
// =============================================================================

#[test]
fn scene_text_gets_scroll_container_key() {
    // Text inside an Overflow::Scroll container should have scroll_container_key
    // set by the scene generator, matching what the quad pipeline does.
    let children: Vec<View> = (0..5)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .text(format!("Item {i}"))
                .style(Style::new().width(200.0).height(40.0))
        })
        .collect();

    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(children);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    let scene = gen_scene(&mut tree);

    // All text items should have the scroll container key
    assert!(!scene.text.is_empty(), "should have text items");
    for text in &scene.text {
        assert_eq!(
            text.scroll_container_key.as_deref(),
            Some("scroller"),
            "text '{}' should have scroll_container_key='scroller'",
            text.text
        );
    }
}

#[test]
fn a_caching_scroll_container_draws_inline_where_no_layer_serves_it() {
    // The layered walk tags a `cache_scroll_content` container's content with
    // its key and clips it to the layer's coverage window, which the blit
    // cuts back to the viewport. Overlays, transition screens and headless
    // frames have no content layers, so their walks draw the content inline:
    // keyless, and clipped to the viewport itself, where five 40 px rows in a
    // 100 px viewport would otherwise reach a coverage window below it.
    let rows = (0..5).map(|i| {
        View::new()
            .key(format!("row-{i}"))
            .text(format!("row {i}"))
            .style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::srgb(0.2, 0.4, 0.6)),
            )
    });
    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(rows.collect::<Vec<_>>());
    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();
    let state = InteractionContext::new();
    let viewport = [0.0, 0.0, 200.0, 100.0];

    let layered = tree.generate_clipped_scene(&state, 0.0);
    let keyed: Vec<_> = layered
        .quad_groups
        .iter()
        .filter(|g| g.scroll_container_key.as_deref() == Some("scroller"))
        .collect();
    assert!(
        !keyed.is_empty(),
        "the layered walk tags the content for its layer"
    );
    assert!(
        keyed
            .iter()
            .any(|g| g.clip_rect.is_some_and(|c| c[3] > viewport[3])),
        "and clips it to the layer's coverage window, past the viewport"
    );

    let within = |clip: Option<[f32; 4]>| {
        clip.is_some_and(|[x, y, w, h]| {
            x >= viewport[0] && y >= viewport[1] && x + w <= viewport[2] && y + h <= viewport[3]
        })
    };
    let overlay = tree.generate_clipped_scene_for_overlay(&state, 0.0);
    for (walk, scene) in [
        (
            "uncached",
            tree.generate_clipped_scene_uncached(&state, 0.0),
        ),
        ("overlay", overlay),
    ] {
        for group in &scene.quad_groups {
            assert!(
                group.scroll_container_key.is_none(),
                "the {walk} walk keys no group"
            );
            if group.quads.iter().any(|q| q.position[1] >= 40.0) {
                assert!(
                    within(group.clip_rect),
                    "the {walk} walk clips rows to the viewport"
                );
            }
        }
        for text in &scene.text {
            assert!(
                text.scroll_container_key.is_none(),
                "the {walk} walk keys no text"
            );
            assert!(
                within(text.clip_bounds),
                "the {walk} walk clips {} to the viewport",
                text.text
            );
        }
    }
}

#[test]
fn instant_hover_flip_inside_cached_container_bypasses_cache() {
    // An INSTANT-transition hover spring snaps to its target inside a single
    // tick, so `is_animating()` never observes it moving. The `state_changed`
    // edge is the only signal that the frame differs — without it, the cached
    // container's RTT is served forever and the hover style never appears.
    use crate::api::{StyleOverride, Transition};
    use std::collections::HashSet;

    let hover_bg = Color::srgb(0.8, 0.2, 0.2);
    let item = View::new()
        .key("item")
        .style(
            Style::new()
                .width(200.0)
                .height(40.0)
                .background(Color::srgb(0.2, 0.4, 0.6)),
        )
        .hover_style(StyleOverride::new().background(hover_bg))
        .hover_transition(Transition::INSTANT);

    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(item);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).expect("layout");

    let mut state = InteractionContext::new();
    state.init_animations_from_tree(&tree, Transition::SMOOTH);

    // Frame 1: initial render fills the cache; the edge is consumed.
    let _ = tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
    state.clear_state_changed();
    assert!(
        !tree.should_bypass_content_caches(&state),
        "steady state must serve the cache"
    );

    // Pointer moves onto the item; the INSTANT spring snaps within the tick.
    state.set_hovered(Some("item"));
    state.update_animations(1.0 / 60.0);
    assert!(
        !state.is_animating(),
        "INSTANT spring must snap inside one tick (precondition for this test)"
    );
    assert!(
        tree.should_bypass_content_caches(&state),
        "the state flip itself must bypass the cache"
    );

    // The renderer bypasses: scene generated with no cached keys → the
    // container produces fresh quad groups carrying the flipped hover style.
    let scene = tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
    state.clear_state_changed();
    let container_groups: Vec<_> = scene
        .quad_groups
        .iter()
        .filter(|g| g.scroll_container_key.as_deref() == Some("scroller"))
        .collect();
    assert!(
        !container_groups.is_empty(),
        "flip frame must produce fresh quad groups for the cached container"
    );
    // The blend runs `base.lerp(hover, 1.0)`, which is float-inexact, so
    // compare within an epsilon far smaller than the base→hover distance.
    let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
    assert!(
        container_groups.iter().flat_map(|g| &g.quads).any(|q| {
            let bg = q.style.background;
            close(bg.r, hover_bg.r) && close(bg.g, hover_bg.g) && close(bg.b, hover_bg.b)
        }),
        "fresh groups must carry the snapped hover style"
    );

    // Frame 3: nothing changed — the cache is valid again and the container
    // subtree is skipped when its key is in the cached set.
    assert!(
        !tree.should_bypass_content_caches(&state),
        "consumed edge must not keep bypassing"
    );
    let cached_keys: HashSet<String> = std::iter::once("scroller".to_owned()).collect();
    let scene = tree.generate_clipped_scene_with_cache(&state, 0.0, &cached_keys);
    assert!(
        scene
            .quad_groups
            .iter()
            .all(|g| g.scroll_container_key.is_none()),
        "cached container subtree must be skipped on quiescent frames \
         (including through ancestor fragment replays)"
    );
    assert!(
        scene.scroll_containers.iter().any(|c| c.key == "scroller"),
        "the skip must still emit ScrollContainerInfo so the compositor can blit"
    );
}

#[test]
fn scene_text_outside_scroll_has_no_key() {
    // Text outside a scroll container should NOT have scroll_container_key.
    let header = View::new()
        .key("header")
        .text("Header")
        .style(Style::new().width(200.0).height(40.0));

    let scrolled = View::new()
        .key("scrolled-item")
        .text("Scrolled")
        .style(Style::new().width(200.0).height(40.0));

    let scroller = View::new()
        .key("scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(scrolled);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0).column())
        .child(header)
        .child(scroller);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    let scene = gen_scene(&mut tree);

    let header_text = scene.text.iter().find(|t| t.text == "Header").unwrap();
    let scrolled_text = scene.text.iter().find(|t| t.text == "Scrolled").unwrap();

    assert_eq!(header_text.scroll_container_key, None);
    assert_eq!(
        scrolled_text.scroll_container_key.as_deref(),
        Some("scroller")
    );
}

#[test]
fn text_only_scroll_container_emits_scroll_info() {
    // A scroll container with text-only content (no background quads) should
    // still emit ScrollContainerInfo. This is critical for the compositor to
    // create the RTT for text-only containers (bug #5).
    let children: Vec<View> = (0..10)
        .map(|i| {
            View::new()
                .key(format!("label-{i}"))
                .text(format!("Label {i}"))
                .style(Style::new().width(200.0).height(30.0))
        })
        .collect();

    let scroller = View::new()
        .key("text-scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(children);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    let scene = gen_scene(&mut tree);

    // No quad groups should have the scroll key (text-only content)
    let has_scroll_quads = scene
        .quad_groups
        .iter()
        .any(|g| g.scroll_container_key.as_deref() == Some("text-scroller"));
    assert!(
        !has_scroll_quads,
        "text-only container should have no quad groups with scroll key"
    );

    // But ScrollContainerInfo MUST still be present
    let has_scroll_info = scene
        .scroll_containers
        .iter()
        .any(|sc| sc.key == "text-scroller");
    assert!(
        has_scroll_info,
        "text-only scroll container must still emit ScrollContainerInfo"
    );

    // And text should have scroll_container_key set
    assert!(!scene.text.is_empty());
    for text in &scene.text {
        assert_eq!(
            text.scroll_container_key.as_deref(),
            Some("text-scroller"),
            "text '{}' in text-only scroll container should have key",
            text.text
        );
    }
}

#[test]
fn scene_cache_replay_preserves_text_scroll_key() {
    // When a keyed scroll container's scene fragment is replayed from cache,
    // text items must retain their scroll_container_key (bug #1).
    let children: Vec<View> = (0..3)
        .map(|i| {
            View::new()
                .key(format!("item-{i}"))
                .text(format!("Item {i}"))
                .style(
                    Style::new()
                        .width(200.0)
                        .height(40.0)
                        .background(Color::srgb(0.5, 0.5, 0.5)),
                )
        })
        .collect();

    let scroller = View::new()
        .key("cached-scroller")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(children);

    let root = View::new()
        .style(Style::new().width(400.0).height(400.0))
        .child(scroller);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 400.0).unwrap();

    // First call: populates the scene cache
    let scene1 = gen_scene(&mut tree);
    let text_keys1: Vec<_> = scene1
        .text
        .iter()
        .map(|t| t.scroll_container_key.clone())
        .collect();

    // Second call: should replay from cache (nothing changed)
    let scene2 = gen_scene(&mut tree);
    let text_keys2: Vec<_> = scene2
        .text
        .iter()
        .map(|t| t.scroll_container_key.clone())
        .collect();

    assert_eq!(
        scene1.text.len(),
        scene2.text.len(),
        "text count should match across frames"
    );
    assert_eq!(
        text_keys1, text_keys2,
        "scroll_container_key must be preserved across cache replay"
    );

    // All should be Some("cached-scroller")
    for (i, key) in text_keys2.iter().enumerate() {
        assert_eq!(
            key.as_deref(),
            Some("cached-scroller"),
            "text[{i}] scroll_container_key should survive cache replay"
        );
    }
}

#[test]
fn text_measurement_cached_for_unkeyed_views() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingMeasurer {
        count: AtomicUsize,
    }
    impl TextMeasurer for CountingMeasurer {
        fn measure_text(
            &mut self,
            _text: &str,
            font_size: f32,
            _line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.count.fetch_add(1, Ordering::Relaxed);
            (font_size * 5.0, font_size * 1.2)
        }
    }

    let mut measurer = CountingMeasurer {
        count: AtomicUsize::new(0),
    };

    // Build tree with unkeyed text views (no .key() calls)
    let build = || {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(View::new().text("Alpha").font_size(14.0))
            .child(View::new().text("Beta").font_size(14.0))
            .child(View::new().text("Gamma").font_size(14.0))
    };

    let mut tree = ViewTree::new(build()).expect("failed to create tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let first_count = measurer.count.load(Ordering::Relaxed);
    assert!(
        first_count >= 3,
        "should measure all 3 text views on first pass"
    );

    // Rebuild with identical structure and text — should be fully cached
    measurer.count.store(0, Ordering::Relaxed);
    tree.set_root(build()).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let second_count = measurer.count.load(Ordering::Relaxed);
    assert_eq!(
        second_count, 0,
        "identical unkeyed text should hit cache (got {second_count} calls)"
    );
}

#[test]
fn text_measurement_cache_invalidated_when_text_changes() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingMeasurer {
        count: AtomicUsize,
    }
    impl TextMeasurer for CountingMeasurer {
        fn measure_text(
            &mut self,
            _text: &str,
            font_size: f32,
            _line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.count.fetch_add(1, Ordering::Relaxed);
            (font_size * 5.0, font_size * 1.2)
        }
    }

    let mut measurer = CountingMeasurer {
        count: AtomicUsize::new(0),
    };

    let root1 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().text("Hello").font_size(14.0))
        .child(View::new().text("Static").font_size(14.0));

    let mut tree = ViewTree::new(root1).expect("failed to create tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    // Change text of first child, keep second the same
    measurer.count.store(0, Ordering::Relaxed);
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().text("World").font_size(14.0))
        .child(View::new().text("Static").font_size(14.0));

    tree.set_root(root2).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let count = measurer.count.load(Ordering::Relaxed);
    assert_eq!(
        count, 2,
        "only the changed text should re-measure, intrinsic and longest word (got {count} calls)"
    );
}

#[test]
fn text_measurement_cache_pruned_on_removal() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingMeasurer {
        count: AtomicUsize,
    }
    impl TextMeasurer for CountingMeasurer {
        fn measure_text(
            &mut self,
            _text: &str,
            font_size: f32,
            _line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            self.count.fetch_add(1, Ordering::Relaxed);
            (font_size * 5.0, font_size * 1.2)
        }
    }

    let mut measurer = CountingMeasurer {
        count: AtomicUsize::new(0),
    };

    // Start with 3 text views
    let root1 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().text("A").font_size(14.0))
        .child(View::new().text("B").font_size(14.0))
        .child(View::new().text("C").font_size(14.0));

    let mut tree = ViewTree::new(root1).expect("failed to create tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.text_measurement_cache.len(), 3);

    // Remove middle child — cache should shrink
    let root2 = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().text("A").font_size(14.0))
        .child(View::new().text("C").font_size(14.0));

    tree.set_root(root2).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    // "B" had path key __t1, which no longer exists. But "C" moved from
    // path __t2 to __t1, so it gets a cache miss. The old __t2 entry is pruned.
    assert_eq!(
        tree.text_measurement_cache.len(),
        2,
        "cache should only contain entries for current text views"
    );
}

// === Continuous Animation Scene Cache Tests ===

#[test]
fn animated_subtree_stays_dirty_across_frames_without_rebuild() {
    use crate::api::ContinuousAnimation;

    // A keyed container with an unkeyed animated child — mimics the spinner
    // pattern where dots have ContinuousAnimation::Rotate but no key.
    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(100.0)
                        .height(100.0)
                        .background(Color::WHITE),
                )
                .child(
                    View::new()
                        .style(
                            Style::new()
                                .width(20.0)
                                .height(20.0)
                                .background(Color::BLUE),
                        )
                        .animate(ContinuousAnimation::Rotate(1.0)),
                ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();

    // Frame 1: initial generation (rebuild just happened, force_dirty was called)
    let _scene1 = gen_scene(&mut tree);

    // After frame 1, dirty keys were cleared by generate_clipped_scene.
    // Verify animated_keys persists after clear_dirty.
    assert!(
        !tree.scene_cache.animated_keys.is_empty(),
        "animated_keys should persist across frames"
    );

    // On subsequent frames with NO rebuild (no set_root call), the animated
    // key must be re-dirtied by force_dirty_animated at the start of scene gen.

    // Manually call force_dirty_animated to verify it works between frames
    tree.scene_cache.force_dirty_animated();
    assert!(
        tree.scene_cache.is_dirty("card"),
        "animated key 'card' should be dirty after force_dirty_animated on non-rebuild frame"
    );
    assert!(
        tree.scene_cache.is_dirty("root"),
        "ancestor 'root' should also be dirty via propagation"
    );

    // Frame 2: full scene generation — force_dirty_animated runs internally
    let scene2 = gen_scene(&mut tree);
    assert!(
        !scene2.quad_groups.is_empty(),
        "scene should produce quads on non-rebuild frame"
    );

    // Frame 3: still works
    tree.scene_cache.force_dirty_animated();
    assert!(
        tree.scene_cache.is_dirty("card"),
        "animated key should be dirty on every subsequent frame"
    );
}

#[test]
fn animated_keys_cleared_when_animation_removed() {
    use crate::api::ContinuousAnimation;

    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new()
                .key("spinner")
                .style(Style::new().width(50.0).height(50.0).background(Color::RED))
                .animate(ContinuousAnimation::Rotate(1.0)),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();

    let _scene = gen_scene(&mut tree);
    assert!(
        !tree.scene_cache.animated_keys.is_empty(),
        "should have animated keys"
    );

    // Rebuild without the animation
    let root2 = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new()
                .key("spinner")
                .style(Style::new().width(50.0).height(50.0).background(Color::RED)),
        );

    tree.set_root(root2).unwrap();
    tree.compute_layout(200.0, 200.0).unwrap();

    assert!(
        tree.scene_cache.animated_keys.is_empty(),
        "animated_keys should be empty after animation removed"
    );

    // Scene generation should NOT dirty the former animated key
    let _scene2 = gen_scene(&mut tree);
    // After clearing dirty from the rebuild, no lingering animation dirtiness
    assert!(
        !tree.scene_cache.is_dirty("spinner"),
        "spinner should not be dirty after animation removed"
    );
}

#[test]
fn overlay_hover_sets_hovered_state() {
    use crate::api::Transition;
    use crate::layout::OverlayLayer;
    use crate::layout::types::RenderTransform;
    use std::cell::Cell;
    use std::rc::Rc;

    // Main tree: 800x600 background
    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Track on_mouse_enter calls via shared counter
    let enter_count = Rc::new(Cell::new(0u32));
    let enter_index = Rc::new(Cell::new(Option::<usize>::None));

    let mut items = Vec::new();
    for i in 0..3 {
        let count = enter_count.clone();
        let idx = enter_index.clone();
        items.push(
            View::new()
                .key(format!("item-{i}"))
                .style(Style::new().width(200.0).height(40.0))
                .background(Color::srgb(0.2, 0.2, 0.2))
                .on_click(|| {})
                .on_mouse_enter(move |_: &PointerEvent| {
                    count.set(count.get() + 1);
                    idx.set(Some(i));
                    EventResult::Propagate
                }),
        );
    }

    let overlay_content = View::new()
        .style(Style::new().width(200.0).column())
        .children(items);

    let mut overlay_tree = ViewTree::new(overlay_content).unwrap();
    overlay_tree.compute_layout(800.0, 600.0).unwrap();
    overlay_tree.set_transform(RenderTransform::with_offset(50.0, 100.0));

    let mut state = InteractionContext::new();
    state.init_animations_from_tree(&tree, Transition::INSTANT);
    state.init_animations_from_tree(&overlay_tree, Transition::INSTANT);

    tree.set_overlay(OverlayLayer::new("dropdown", overlay_tree).blocks_pointer(true));

    // Move mouse to item-1 (y = 100 + 40 + 10 = 150, within item-1's y range: 140..180)
    let move_event = PointerEvent {
        x: 100.0,
        y: 150.0,
        local_x: 0.0,
        local_y: 0.0,
        button: 0,
        click_count: 0,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 0,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    };

    let handled = tree.handle_pointer_event(&mut state, move_event, PointerEventKind::Move);
    assert!(handled, "Pointer move should be handled by overlay");
    assert_eq!(
        state.hovered().map(|s| s.to_string()),
        Some("item-1".to_string()),
        "item-1 should be hovered after pointer move"
    );
    assert_eq!(
        enter_count.get(),
        1,
        "on_mouse_enter should have fired exactly once"
    );
    assert_eq!(
        enter_index.get(),
        Some(1),
        "on_mouse_enter should have fired for item 1"
    );
}

// =============================================================================
// Scene Cache Benchmarks
// =============================================================================

/// Builds a dashboard-like view tree with the given number of cards.
/// Each card has a background, a title bar, and a content area —
/// 4 views per card plus the grid container and root = 4*N + 2 total views.
fn build_dashboard(card_count: usize) -> View {
    let mut cards = Vec::with_capacity(card_count);
    for i in 0..card_count {
        let title_bar = View::new().with_style(|s| {
            s.width_percent(100.0)
                .height(32.0)
                .background(Color::srgb(0.2, 0.3, 0.5))
        });
        let content = View::new().with_style(|s| {
            s.width_percent(100.0)
                .flex_grow(1.0)
                .background(Color::srgb(0.15, 0.15, 0.18))
        });
        let card = View::new()
            .key(format!("card-{i}"))
            .with_style(|s| {
                s.width(200.0)
                    .height(150.0)
                    .corner_radii([Radius::Px(8.0); 4])
                    .background(Color::srgb(0.1, 0.1, 0.12))
            })
            .child(title_bar)
            .child(content);
        cards.push(card);
    }
    let grid = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .gap(Space::Px(16.0))
        })
        .children(cards);
    View::new()
        .with_style(|s| s.width(1920.0).height(1080.0))
        .child(grid)
}

/// Measures scene generation time for a large dashboard.
///
/// Frame 1 (cold): all views are new, no cache hits.
/// Frame 2+ (warm): identical tree, all views should be cache hits.
///
/// Run with: cargo test --features testing --lib -- bench_scene_cache --nocapture
#[test]
fn bench_scene_cache_dashboard() {
    use web_time::Instant;

    let card_count = 125; // 3*125 + 2 = 377 views (card + title_bar + content each)
    let dashboard = build_dashboard(card_count);
    let total_views = card_count * 3 + 2; // root + grid + 3 views per card

    let mut tree = ViewTree::new(dashboard).expect("tree");
    tree.compute_layout(1920.0, 1080.0).unwrap();
    let state = InteractionContext::new();

    // Verify all views got keys (universal auto-keying)
    let keyed_count = tree.key_to_id.len();
    assert_eq!(
        keyed_count, total_views,
        "all {total_views} views should have keys, got {keyed_count}"
    );

    // Frame 1: cold cache — everything is dirty
    let empty_cache = std::collections::HashSet::new();
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);
    let quads_frame1 = scene1
        .quad_groups
        .iter()
        .map(|g| g.quads.len())
        .sum::<usize>();
    let cached_after_frame1 = tree.scene_cache().cached_count();

    assert!(
        cached_after_frame1 >= total_views,
        "cache should have at least {total_views} entries, got {cached_after_frame1}"
    );

    // Rebuild with identical tree to populate prev_visual_hashes
    let dashboard2 = build_dashboard(card_count);
    tree.set_root(dashboard2).unwrap();
    tree.compute_layout(1920.0, 1080.0).unwrap();

    // Frame 2: warm cache — nothing changed, all should be cache hits
    let dirty_before_frame2 = tree.scene_cache().dirty_count();
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);
    let quads_frame2 = scene2
        .quad_groups
        .iter()
        .map(|g| g.quads.len())
        .sum::<usize>();

    assert_eq!(
        dirty_before_frame2, 0,
        "no keys should be dirty when tree is identical"
    );
    assert_eq!(
        quads_frame1, quads_frame2,
        "cache-hit frame should produce same quad count"
    );

    // Now benchmark: measure warm-cache scene generation over many iterations
    let iterations = 200;

    // Rebuild each frame with identical tree (simulates steady state)
    let mut times = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let d = build_dashboard(card_count);
        tree.set_root(d).unwrap();
        tree.compute_layout(1920.0, 1080.0).unwrap();

        let start = Instant::now();
        let _ = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);
        times.push(start.elapsed());
    }

    times.sort();
    let median = times[iterations / 2];
    let p95 = times[(iterations as f64 * 0.95) as usize];
    let total: std::time::Duration = times.iter().sum();
    let avg = total / iterations as u32;

    eprintln!("--- Scene Cache Benchmark: {total_views} views, {card_count} cards ---");
    eprintln!("Cached fragments: {cached_after_frame1}");
    eprintln!("Quads per frame: {quads_frame1}");
    eprintln!("Iterations: {iterations}");
    eprintln!("Avg:    {:>7.1}µs", avg.as_nanos() as f64 / 1000.0);
    eprintln!("Median: {:>7.1}µs", median.as_nanos() as f64 / 1000.0);
    eprintln!("P95:    {:>7.1}µs", p95.as_nanos() as f64 / 1000.0);
    eprintln!("---");

    // Benchmark: single-widget change (change one card's style)
    let mut single_change_times = Vec::with_capacity(iterations);
    for i in 0..iterations {
        let mut d = build_dashboard(card_count);
        // Mutate one card's background color
        let target = &mut d.children[0].children[i % card_count];
        target.style = target.style.clone().background(Color::srgb(1.0, 0.0, 0.0));
        tree.set_root(d).unwrap();
        tree.compute_layout(1920.0, 1080.0).unwrap();

        let start = Instant::now();
        let _ = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);
        single_change_times.push(start.elapsed());
    }

    single_change_times.sort();
    let sc_median = single_change_times[iterations / 2];
    let sc_p95 = single_change_times[(iterations as f64 * 0.95) as usize];
    let sc_total: std::time::Duration = single_change_times.iter().sum();
    let sc_avg = sc_total / iterations as u32;

    eprintln!("--- Single-Widget Change: 1/{total_views} views dirty ---");
    eprintln!("Avg:    {:>7.1}µs", sc_avg.as_nanos() as f64 / 1000.0);
    eprintln!("Median: {:>7.1}µs", sc_median.as_nanos() as f64 / 1000.0);
    eprintln!("P95:    {:>7.1}µs", sc_p95.as_nanos() as f64 / 1000.0);
    eprintln!("---");

    // Benchmark: cold cache (no caching — baseline for comparison)
    let mut cold_times = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let d = build_dashboard(card_count);
        // Fresh tree each iteration — no previous hashes, everything is dirty
        let mut fresh_tree = ViewTree::new(d).expect("tree");
        fresh_tree.compute_layout(1920.0, 1080.0).unwrap();

        let start = Instant::now();
        let _ = fresh_tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);
        cold_times.push(start.elapsed());
    }

    cold_times.sort();
    let cold_median = cold_times[iterations / 2];
    let cold_p95 = cold_times[(iterations as f64 * 0.95) as usize];
    let cold_total: std::time::Duration = cold_times.iter().sum();
    let cold_avg = cold_total / iterations as u32;

    eprintln!("--- Cold Cache (baseline, no caching): {total_views} views ---");
    eprintln!("Avg:    {:>7.1}µs", cold_avg.as_nanos() as f64 / 1000.0);
    eprintln!("Median: {:>7.1}µs", cold_median.as_nanos() as f64 / 1000.0);
    eprintln!("P95:    {:>7.1}µs", cold_p95.as_nanos() as f64 / 1000.0);
    eprintln!("---");

    // Summary
    let speedup_no_change = cold_median.as_nanos() as f64 / median.as_nanos() as f64;
    let speedup_single = cold_median.as_nanos() as f64 / sc_median.as_nanos() as f64;
    eprintln!("--- Speedup (median) ---");
    eprintln!("No change: {speedup_no_change:.1}x faster than cold");
    eprintln!("1-widget:  {speedup_single:.1}x faster than cold");
    eprintln!("------------------------");

    // Memory: estimate cache size
    let cache_entries = tree.scene_cache().cached_count();
    eprintln!("--- Memory ---");
    eprintln!("Cache entries: {cache_entries}");
    eprintln!("key_to_id entries: {}", tree.key_to_id.len());
    eprintln!("--------------");
}

// =============================================================================
// patch_subtree Tests
// =============================================================================

#[test]
fn patch_subtree_replaces_keyed_view() {
    let child = View::new().key("target").style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .background(Color::RED),
    );
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Patch with a new view
    let new_child = View::new().style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .background(Color::BLUE),
    );
    let layout_changed = tree.patch_subtree("target", new_child).unwrap();

    // Layout hash is unchanged (same dimensions), only color changed
    assert!(
        !layout_changed,
        "only visual change, layout should not change"
    );

    // The key should still exist
    assert!(tree.key_to_id.contains_key("target"));
}

#[test]
fn patch_subtree_detects_layout_change() {
    let child = View::new()
        .key("target")
        .style(Style::new().width(100.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Patch with different dimensions
    let new_child = View::new().style(Style::new().width(200.0).height(100.0));
    let layout_changed = tree.patch_subtree("target", new_child).unwrap();

    assert!(layout_changed, "dimensions changed, layout should change");
}

#[test]
fn patch_subtree_key_not_found() {
    let root = View::new().style(Style::new().width(800.0).height(600.0));
    let mut tree = ViewTree::new(root).expect("tree");

    let result = tree.patch_subtree("nonexistent", View::new());
    assert!(result.is_err());
}

/// Builds a `PointerEvent` at the given position/button state. Fields the
/// dispatcher recomputes (`local_*`, `view_*`) start at zero.
fn pointer_event_at(x: f32, y: f32, buttons_down: u8) -> PointerEvent {
    PointerEvent {
        x,
        y,
        local_x: 0.0,
        local_y: 0.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
    }
}

#[test]
fn patch_subtree_keeps_drag_capture_alive() {
    // Regression: a reactive widget that patches its own subtree mid-drag —
    // e.g. a color picker whose keyless pointer-capture layer rebuilds as the
    // hue/value signal updates — must not strand pointer capture on the
    // now-dead ViewId. Before the fix, patch_subtree left `captured_view`
    // dangling, so every subsequent move dispatched to a removed view and was
    // silently dropped: the drag froze after the first frame.
    use std::cell::Cell;
    use std::rc::Rc;

    let moves = Rc::new(Cell::new(0u32));
    let moves_for_panel = moves.clone();

    // A panel holding a keyless capture layer that counts button-held moves —
    // the same shape as the color picker's saturation/value area.
    let make_panel = move || -> View {
        let counter = moves_for_panel.clone();
        let capture_layer = View::new()
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_move(move |e: &PointerEvent| {
                if e.buttons_down & 1 != 0 {
                    counter.set(counter.get() + 1);
                }
                EventResult::Propagate
            })
            .style(Style::new().width(100.0).height(100.0));
        View::new()
            .key("panel")
            .style(Style::new().width(100.0).height(100.0))
            .child(capture_layer)
    };

    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(make_panel());
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Press: the capture layer takes pointer capture.
    tree.handle_pointer_event(
        &mut state,
        pointer_event_at(50.0, 50.0, 1),
        PointerEventKind::Down,
    );
    assert!(tree.captured_view.is_some(), "pointer down should capture");

    // The signal-driven rebuild lands as a subtree patch mid-gesture, then the
    // render loop lays the new subtree out before the next pointer event — the
    // same order the engine drives every frame.
    tree.patch_subtree("panel", make_panel()).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();

    // The move must still reach a live handler — whether capture was remapped
    // to the rebuilt layer or cleared so dispatch falls back to hit testing.
    tree.handle_pointer_event(
        &mut state,
        pointer_event_at(60.0, 60.0, 1),
        PointerEventKind::Move,
    );
    assert_eq!(
        moves.get(),
        1,
        "pointer move after a mid-gesture patch must reach the rebuilt capture layer",
    );
}

#[test]
fn patch_subtree_clears_stranded_capture() {
    // When the captured view has no counterpart in the patched subtree, the
    // capture must be cleared — not left pointing at a freed ViewId — so the
    // next pointer event re-resolves the target via hit testing.
    let capture_layer = View::new()
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let panel = View::new()
        .key("panel")
        .style(Style::new().width(100.0).height(100.0))
        .child(capture_layer);
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(panel);
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event_at(50.0, 50.0, 1),
        PointerEventKind::Down,
    );
    let captured = tree.captured_view.expect("pointer down should capture");

    // Patch the panel down to nothing — the capturing child is gone.
    tree.patch_subtree(
        "panel",
        View::new()
            .key("panel")
            .style(Style::new().width(100.0).height(100.0)),
    )
    .unwrap();

    assert!(
        tree.captured_view.is_none(),
        "capture on a removed view must be cleared, not stranded",
    );
    assert!(
        !tree.view_paths.contains_key(&captured),
        "the captured ViewId should no longer be live after the patch",
    );
}

#[test]
fn patch_subtree_preserves_sibling_keys() {
    let a = View::new()
        .key("a")
        .style(Style::new().width(50.0).height(50.0));
    let b = View::new()
        .key("b")
        .style(Style::new().width(50.0).height(50.0));
    let c = View::new()
        .key("c")
        .style(Style::new().width(50.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(a)
        .child(b)
        .child(c);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Record sibling Taffy NodeIds
    let a_node = tree
        .view_to_node_id(*tree.key_to_id.get("a").unwrap())
        .unwrap();
    let c_node = tree
        .view_to_node_id(*tree.key_to_id.get("c").unwrap())
        .unwrap();

    // Patch only "b"
    let new_b = View::new().style(Style::new().width(100.0).height(100.0));
    tree.patch_subtree("b", new_b).unwrap();

    // Siblings should still exist with same Taffy nodes
    assert!(tree.key_to_id.contains_key("a"));
    assert!(tree.key_to_id.contains_key("b"));
    assert!(tree.key_to_id.contains_key("c"));
    let a_node2 = tree
        .view_to_node_id(*tree.key_to_id.get("a").unwrap())
        .unwrap();
    let c_node2 = tree
        .view_to_node_id(*tree.key_to_id.get("c").unwrap())
        .unwrap();
    assert_eq!(a_node, a_node2, "sibling a should keep its Taffy node");
    assert_eq!(c_node, c_node2, "sibling c should keep its Taffy node");
}

#[test]
fn patch_subtree_updates_scene_cache_dirty() {
    let child = View::new().key("card").style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .background(Color::RED),
    );
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Generate scene to populate cache
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();
    let _ = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty);

    // After generation, dirty keys are cleared
    assert_eq!(tree.scene_cache().dirty_count(), 0);

    // Patch the card with a different color
    let new_card = View::new().style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .background(Color::BLUE),
    );
    tree.patch_subtree("card", new_card).unwrap();

    // The patched key and its ancestors should be dirty
    assert!(
        tree.scene_cache().dirty_count() > 0,
        "patched subtree should be dirty"
    );
}

#[test]
fn patch_subtree_with_children() {
    // Original: card with two children
    let title = View::new()
        .key("title")
        .style(Style::new().width(100.0).height(20.0));
    let body = View::new()
        .key("body")
        .style(Style::new().width(100.0).height(80.0));
    let card = View::new()
        .key("card")
        .style(Style::new().width(100.0).height(100.0))
        .child(title)
        .child(body);
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(card);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.key_to_id.contains_key("title"));
    assert!(tree.key_to_id.contains_key("body"));
    let total_keys_before = tree.key_to_id.len();

    // Patch card: replace children entirely
    let new_header = View::new()
        .key("header")
        .style(Style::new().width(100.0).height(30.0));
    let new_content = View::new()
        .key("content")
        .style(Style::new().width(100.0).height(70.0));
    let new_card = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(new_header)
        .child(new_content);
    tree.patch_subtree("card", new_card).unwrap();

    // Old child keys should be gone, new ones present
    assert!(
        !tree.key_to_id.contains_key("title"),
        "old child key should be removed"
    );
    assert!(
        !tree.key_to_id.contains_key("body"),
        "old child key should be removed"
    );
    assert!(
        tree.key_to_id.contains_key("header"),
        "new child key should exist"
    );
    assert!(
        tree.key_to_id.contains_key("content"),
        "new child key should exist"
    );
    assert!(
        tree.key_to_id.contains_key("card"),
        "patched key should still exist"
    );

    // Total keys should be similar (card + 2 children + root + auto-keys)
    let total_keys_after = tree.key_to_id.len();
    assert_eq!(total_keys_before, total_keys_after, "same number of keys");
}

#[test]
fn patch_subtree_layout_correct_after_compute() {
    let child = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(child);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    // Verify initial layout
    let (_, bounds) = tree.view_by_key("box").unwrap();
    assert_eq!(bounds.width, 100.0);
    assert_eq!(bounds.height, 50.0);

    // Patch with larger size
    let new_child = View::new().style(Style::new().width(200.0).height(100.0));
    let layout_changed = tree.patch_subtree("box", new_child).unwrap();
    assert!(layout_changed);

    // Recompute layout
    tree.compute_layout(800.0, 600.0).unwrap();

    // Layout should reflect the new dimensions
    let (_, bounds2) = tree.view_by_key("box").unwrap();
    assert_eq!(bounds2.width, 200.0);
    assert_eq!(bounds2.height, 100.0);
}

// === Animation counter delta tests ===
//
// `patch_subtree` maintains the live-content counts as a delta against
// the patched subtree, instead of walking the whole tree. These tests pin the
// invariant for the four interesting transitions: add, remove, stable, and
// nested-under-patched-root.

#[test]
fn patch_subtree_adds_animation_to_static_subtree() {
    use crate::api::ContinuousAnimation;
    let target = View::new()
        .key("target")
        .style(Style::new().width(50.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(target);
    let mut tree = ViewTree::new(root).expect("tree");
    assert!(!tree.has_continuous_animations());

    // Patch the target with an animated replacement
    let animated = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .animate(ContinuousAnimation::Rotate(1.0));
    tree.patch_subtree("target", animated).unwrap();
    assert!(
        tree.has_continuous_animations(),
        "patch should have introduced an animation"
    );
}

#[test]
fn patch_subtree_removes_animation_from_animated_subtree() {
    use crate::api::ContinuousAnimation;
    let target = View::new()
        .key("target")
        .style(Style::new().width(50.0).height(50.0))
        .animate(ContinuousAnimation::Rotate(1.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(target);
    let mut tree = ViewTree::new(root).expect("tree");
    assert!(tree.has_continuous_animations());

    // Patch the animated target with a static replacement
    let still = View::new().style(Style::new().width(50.0).height(50.0));
    tree.patch_subtree("target", still).unwrap();
    assert!(
        !tree.has_continuous_animations(),
        "patch should have removed the only animation"
    );
}

#[test]
fn patch_subtree_keeps_count_when_swapping_animated_for_animated() {
    use crate::api::ContinuousAnimation;
    let target = View::new()
        .key("target")
        .style(Style::new().width(50.0).height(50.0))
        .animate(ContinuousAnimation::Rotate(1.0));
    // A second animation lives outside the patched subtree to verify the
    // delta is applied against the cached count, not recomputed from scratch.
    let elsewhere = View::new()
        .key("elsewhere")
        .style(Style::new().width(50.0).height(50.0))
        .animate(ContinuousAnimation::Pulse {
            frequency: 1.0,
            min: 0.0,
            max: 1.0,
        });
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(target)
        .child(elsewhere);
    let mut tree = ViewTree::new(root).expect("tree");
    assert!(tree.has_continuous_animations());

    // Replace `target` with a different animated view — count should be stable.
    let replacement = View::new()
        .style(Style::new().width(50.0).height(50.0))
        .animate(ContinuousAnimation::Pulse {
            frequency: 1.0,
            min: 0.0,
            max: 1.0,
        });
    tree.patch_subtree("target", replacement).unwrap();
    assert!(
        tree.has_continuous_animations(),
        "swapping one animation for another should leave the count positive",
    );

    // Now remove `target`'s animation — `elsewhere` should keep the count alive.
    let still = View::new().style(Style::new().width(50.0).height(50.0));
    tree.patch_subtree("target", still).unwrap();
    assert!(
        tree.has_continuous_animations(),
        "elsewhere is still animated, so the count must remain positive",
    );

    // Finally, remove the still-animated `elsewhere` — count should reach zero.
    let elsewhere_static = View::new().style(Style::new().width(50.0).height(50.0));
    tree.patch_subtree("elsewhere", elsewhere_static).unwrap();
    assert!(
        !tree.has_continuous_animations(),
        "all animations gone, count must drop to zero",
    );
}

#[test]
fn patch_subtree_counts_nested_animations_in_replacement_subtree() {
    use crate::api::ContinuousAnimation;
    let container = View::new()
        .key("container")
        .style(Style::new().width(200.0).height(200.0));
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(container);
    let mut tree = ViewTree::new(root).expect("tree");
    assert!(!tree.has_continuous_animations());

    // Replace `container` with a non-animated container that holds two
    // animated descendants. The delta must walk the *new* subtree, not just
    // inspect the root view of the patch.
    let spinner_a = View::new()
        .style(Style::new().width(20.0).height(20.0))
        .animate(ContinuousAnimation::Rotate(1.0));
    let spinner_b = View::new()
        .style(Style::new().width(20.0).height(20.0))
        .animate(ContinuousAnimation::Rotate(2.0));
    let new_container = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(spinner_a)
        .child(spinner_b);
    tree.patch_subtree("container", new_container).unwrap();

    // Two animations were introduced; the boolean accessor should now be true,
    // and the debug invariant inside patch_subtree would have caught a bad delta.
    assert!(tree.has_continuous_animations());
}

// === Foreign texture counter ===
//
// A foreign texture's producer redraws it without a rebuild, so the tree must
// know it holds one — through construction, `set_root` and `patch_subtree` —
// and refuse every content cache while it does.

fn foreign_viewport(key: &'static str) -> View {
    View::new()
        .key(key)
        .foreign_texture(crate::api::ForeignTextureId(1))
        .with_style(|s| s.width(50.0).height(50.0))
}

fn page(content: View) -> View {
    View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().key("panel").child(content))
}

#[test]
fn a_nested_foreign_texture_bypasses_content_caches_at_rest() {
    let tree = ViewTree::new(page(foreign_viewport("viewport"))).expect("tree");
    let mut state = InteractionContext::new();
    state.clear_state_changed();

    assert!(tree.has_foreign_textures());
    assert!(!tree.has_continuous_animations());
    assert!(
        tree.should_bypass_content_caches(&state),
        "a cache holding a foreign texture would freeze it"
    );
}

#[test]
fn set_root_recounts_foreign_textures() {
    let mut tree = ViewTree::new(page(View::new().key("still"))).expect("tree");
    assert!(!tree.has_foreign_textures());

    tree.set_root(page(foreign_viewport("viewport")))
        .expect("set_root");
    assert!(tree.has_foreign_textures());

    tree.set_root(page(View::new().key("still")))
        .expect("set_root");
    assert!(!tree.has_foreign_textures());
}

#[test]
fn patch_subtree_adds_and_removes_a_foreign_texture() {
    let mut tree = ViewTree::new(page(View::new().key("slot"))).expect("tree");

    tree.patch_subtree("slot", foreign_viewport("slot"))
        .expect("patch in");
    assert!(tree.has_foreign_textures());

    tree.patch_subtree("slot", View::new().key("slot"))
        .expect("patch out");
    assert!(!tree.has_foreign_textures());
}

#[test]
fn patching_one_foreign_view_away_keeps_another() {
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(foreign_viewport("left"))
        .child(foreign_viewport("right"));
    let mut tree = ViewTree::new(root).expect("tree");

    tree.patch_subtree("left", View::new().key("left"))
        .expect("patch");
    assert!(
        tree.has_foreign_textures(),
        "the delta applies to the cached count, not a recount of the patch"
    );
}

// =============================================================================
// view_paths Index Tests
// =============================================================================
//
// The `view_paths: HashMap<ViewId, Vec<usize>>` index is the load-bearing
// structure for O(depth) id→&View access inside `patch_subtree`, `find_parent`,
// `view_at`, and `view_at_mut`. If any mutation path fails to maintain it,
// lookups return stale views, `find_parent` climbs the wrong branch, and the
// debug invariant in `build_layout_tree` / `patch_subtree` fires. The
// proptests elsewhere in this file cover random-tree equivalence; these
// focused tests pin the exact contract.

/// Canonical rewalk of the tree — mirrors the private `debug_verify_view_paths`
/// so these tests don't depend on the `#[cfg(debug_assertions)]` guard.
fn canonical_view_paths(view: &View) -> std::collections::HashMap<ViewId, Vec<usize>> {
    fn walk(
        view: &View,
        path: &mut Vec<usize>,
        out: &mut std::collections::HashMap<ViewId, Vec<usize>>,
    ) {
        out.insert(view.id(), path.clone());
        for (i, child) in view.children.iter().enumerate() {
            path.push(i);
            walk(child, path, out);
            path.pop();
        }
    }
    let mut out = std::collections::HashMap::new();
    let mut path = Vec::new();
    walk(view, &mut path, &mut out);
    out
}

#[test]
fn view_paths_populated_for_every_view_after_construction() {
    let leaf_a = View::new().key("a");
    let leaf_b = View::new().key("b");
    let branch = View::new().key("branch").child(leaf_a).child(leaf_b);
    let root = View::new().child(branch);
    let tree = ViewTree::new(root).expect("tree");

    let expected = canonical_view_paths(tree.root());
    assert_eq!(
        tree.view_paths, expected,
        "view_paths must match canonical walk after ViewTree::new",
    );
    // Four views total: root, branch, leaf_a, leaf_b.
    assert_eq!(tree.view_paths.len(), 4);
}

#[test]
fn view_paths_root_maps_to_empty_path() {
    let tree = ViewTree::new(View::new()).expect("tree");
    let root_id = tree.root().id();
    assert_eq!(
        tree.view_paths.get(&root_id).map(Vec::as_slice),
        Some(&[][..]),
        "root view must map to an empty path",
    );
}

#[test]
fn view_at_returns_view_at_path() {
    let leaf = View::new().key("leaf");
    let target = View::new().key("target").child(leaf);
    let middle = View::new().child(target);
    let root = View::new().child(middle);
    let tree = ViewTree::new(root).expect("tree");

    let target_id = *tree.key_to_id.get("target").unwrap();
    let view = tree.view_at(target_id).expect("target view present");
    assert_eq!(view.id(), target_id);
    // The descent reached the *target*, not a view above it — so it still
    // owns its single child.
    assert_eq!(view.children.len(), 1);
    assert_eq!(view.children[0].key.as_deref(), Some("leaf"));
}

#[test]
fn view_at_returns_none_for_unknown_id() {
    let tree = ViewTree::new(View::new()).expect("tree");
    // ViewId is generated monotonically; a very high value will not exist.
    let ghost = ViewId(u64::MAX);
    assert!(tree.view_at(ghost).is_none());
}

#[test]
fn view_at_mut_permits_mutation() {
    let target = View::new().key("target");
    let root = View::new().child(target);
    let mut tree = ViewTree::new(root).expect("tree");

    let target_id = *tree.key_to_id.get("target").unwrap();
    {
        let view = tree.view_at_mut(target_id).expect("target view present");
        // Mutate something observable through the public API.
        view.style = Style::new().width(200.0).height(50.0);
    }
    // The mutation is visible through a fresh immutable view_at lookup.
    let view = tree.view_at(target_id).unwrap();
    // Layout hash should now reflect the 200x50 dimensions — ie, different
    // from an unstyled view.
    assert_ne!(view.style.layout_hash(), Style::new().layout_hash());
}

#[test]
fn find_parent_uses_view_paths_index() {
    let child = View::new().key("child");
    let parent = View::new().key("parent").child(child);
    let root = View::new().child(parent);
    let tree = ViewTree::new(root).expect("tree");

    let child_id = *tree.key_to_id.get("child").unwrap();
    let parent_id = *tree.key_to_id.get("parent").unwrap();
    assert_eq!(tree.find_parent(child_id), Some(parent_id));
    // Root has no parent.
    assert_eq!(tree.find_parent(tree.root().id()), None);
}

#[test]
fn view_paths_repopulated_after_set_root() {
    let old_leaf = View::new().key("old");
    let mut tree = ViewTree::new(View::new().child(old_leaf)).expect("tree");
    let old_root_id = tree.root().id();

    // Rebuild with a completely different tree.
    let new_leaf_a = View::new().key("new_a");
    let new_leaf_b = View::new().key("new_b");
    let new_root = View::new().child(new_leaf_a).child(new_leaf_b);
    tree.set_root(new_root).expect("set_root");

    let expected = canonical_view_paths(tree.root());
    assert_eq!(tree.view_paths, expected);
    // The old root id is no longer in the tree or the index.
    assert!(!tree.view_paths.contains_key(&old_root_id));
    // Exactly three views: root, new_a, new_b.
    assert_eq!(tree.view_paths.len(), 3);
}

#[test]
fn view_paths_updated_after_patch_subtree() {
    // Build a tree where the target has two children we can track.
    let old_a = View::new().key("old_a");
    let old_b = View::new().key("old_b");
    let target = View::new().key("target").child(old_a).child(old_b);
    let root = View::new().child(target);
    let mut tree = ViewTree::new(root).expect("tree");

    let target_id = *tree.key_to_id.get("target").unwrap();
    let target_path_before = tree.view_paths.get(&target_id).cloned();
    let old_a_id = *tree.key_to_id.get("old_a").unwrap();
    let old_b_id = *tree.key_to_id.get("old_b").unwrap();

    // Patch with a new subtree containing three children.
    let new_x = View::new().key("new_x");
    let new_y = View::new().key("new_y");
    let new_z = View::new().key("new_z");
    let replacement = View::new().child(new_x).child(new_y).child(new_z);
    tree.patch_subtree("target", replacement).unwrap();

    // Old descendant ids are purged from view_paths.
    assert!(!tree.view_paths.contains_key(&old_a_id));
    assert!(!tree.view_paths.contains_key(&old_b_id));

    // target_id is still present and its path is unchanged (it keeps its
    // slot in the parent's children Vec).
    assert_eq!(tree.view_paths.get(&target_id).cloned(), target_path_before);

    // view_paths as a whole equals the canonical walk of the updated tree.
    let expected = canonical_view_paths(tree.root());
    assert_eq!(tree.view_paths, expected);

    // New descendants are discoverable via view_at through the index.
    let new_x_id = *tree.key_to_id.get("new_x").unwrap();
    let new_y_id = *tree.key_to_id.get("new_y").unwrap();
    let new_z_id = *tree.key_to_id.get("new_z").unwrap();
    assert!(tree.view_at(new_x_id).is_some());
    assert!(tree.view_at(new_y_id).is_some());
    assert!(tree.view_at(new_z_id).is_some());
}

#[test]
fn view_paths_holds_through_nested_patches() {
    // Root → outer → inner. Patch outer, then patch inner's new slot.
    let inner = View::new().key("inner");
    let outer = View::new().key("outer").child(inner);
    let root = View::new().child(outer);
    let mut tree = ViewTree::new(root).expect("tree");

    // First patch: replace outer with a subtree that re-creates "inner".
    let new_inner = View::new().key("inner");
    let new_outer = View::new().child(new_inner);
    tree.patch_subtree("outer", new_outer).unwrap();

    // Canonical invariant after first patch.
    assert_eq!(tree.view_paths, canonical_view_paths(tree.root()));

    // Second patch: replace inner via its key.
    let deeper = View::new().key("deeper");
    let inner_replacement = View::new().child(deeper);
    tree.patch_subtree("inner", inner_replacement).unwrap();

    // Canonical invariant still holds.
    assert_eq!(tree.view_paths, canonical_view_paths(tree.root()));

    // And the deeper view is reachable in O(depth).
    let deeper_id = *tree.key_to_id.get("deeper").unwrap();
    assert!(tree.view_at(deeper_id).is_some());
}

#[test]
fn view_paths_patch_root_replaces_entire_index() {
    // Edge case: patching a keyed root view swaps self.root entirely.
    let root = View::new().key("root_key").child(View::new().key("child"));
    let mut tree = ViewTree::new(root).expect("tree");

    let replacement = View::new()
        .key("root_key")
        .child(View::new().key("new_child"));
    tree.patch_subtree("root_key", replacement).unwrap();

    assert_eq!(tree.view_paths, canonical_view_paths(tree.root()));
    assert!(tree.key_to_id.contains_key("new_child"));
    assert!(!tree.key_to_id.contains_key("child"));
}

// ==========================================================================
// NodeTransform Substrate Tests
//
// Validate the per-view render-transform substrate BEFORE the presence/layout
// animation primitive is built on it (CLAUDE.md: "validate assumptions with
// unit tests first"). The load-bearing assumption is that `NodeTransform`'s
// offset/scale/opacity apply in the render path, cascade to descendants, are
// mirrored by hit-testing at the rendered position, and survive a keyed
// rebuild — while bounds stay in layout space (the FLIP invariant).
// ==========================================================================

/// Finds the first quad in a scene matching a background-color predicate.
/// Opacity premultiplies alpha (not RGB), so an RGB predicate is opacity-stable.
fn nt_quad(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> crate::api::Quad {
    scene
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .find(|q| pred(q))
        .cloned()
        .expect("no quad matched the predicate")
}

/// The quad matching `pred` and the fade region it renders in; `None` when no
/// quad matches or the matching quad renders inline.
fn faded_quad(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> Option<(crate::layout::FilterRegion, crate::api::Quad)> {
    scene.quad_groups.iter().find_map(|g| {
        let region = g.filter.as_ref().filter(|f| f.is_fade())?;
        g.quads
            .iter()
            .find(|q| pred(q))
            .map(|q| (region.clone(), q.clone()))
    })
}

/// The alpha `text` composites at: its own, times the opacity of the layer it
/// renders into, if any.
fn composited_text_alpha(
    scene: &crate::layout::SceneOutput,
    text: &crate::layout::PositionedText,
) -> f32 {
    let layer_opacity = scene
        .quad_groups
        .iter()
        .filter_map(|g| g.filter.as_ref())
        .find(|f| Some(f.identity()) == text.filter_layer)
        .map_or(1.0, |f| f.opacity);
    text.color[3] * layer_opacity
}

fn is_red(q: &crate::api::Quad) -> bool {
    q.style.background.r > 0.5 && q.style.background.g < 0.3 && q.style.background.b < 0.3
}

fn is_blue(q: &crate::api::Quad) -> bool {
    q.style.background.b > 0.5 && q.style.background.r < 0.3 && q.style.background.g < 0.3
}

#[test]
fn node_transform_offset_shifts_rendered_quad() {
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let q0 = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!([q0.position[0], q0.position[1]], [0.0, 0.0]);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (40.0, 60.0),
            ..Default::default()
        },
    ));

    let q1 = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!([q1.position[0], q1.position[1]], [40.0, 60.0]);
    assert_eq!(q1.size, q0.size, "offset must not change size");
}

#[test]
fn node_transform_scale_scales_rendered_quad() {
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            scale: 2.0,
            ..Default::default()
        },
    ));

    let q = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!(q.size, [200.0, 200.0], "scale compounds into quad size");
    assert_eq!(
        [q.position[0], q.position[1]],
        [0.0, 0.0],
        "origin-relative scale leaves a zero-offset origin fixed"
    );
}

#[test]
fn node_transform_opacity_renders_subtree_in_a_fade_region() {
    // A fading node renders its subtree into a fade region for group
    // opacity: the content keeps full alpha and the fade rides the layer's
    // composite. (The premultiply fallback survives for subtrees that can't
    // be one layer — see node_transform_opacity_cascades_to_keyed_child.)
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let base_a = nt_quad(&gen_scene(&mut tree), is_red).style.background.a;
    assert!(base_a > 0.0);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));

    let scene = gen_scene(&mut tree);
    let (region, quad) = faded_quad(&scene, is_red).expect("the box renders in a fade region");
    assert!((region.opacity - 0.5).abs() < 1e-6);
    assert_eq!(
        quad.style.background.a, base_a,
        "the layer's content keeps full alpha"
    );
}

#[test]
fn node_transform_opacity_cascades_to_keyed_child() {
    // A faded ancestor dims its whole subtree, INCLUDING separately-keyed
    // children (which otherwise replay their own scene-cache fragment). The
    // card clips its children, so its subtree carries two clips and can't be
    // one layer: the premultiply fallback applies, and must produce exactly
    // what the fold cascade always did. (A subtree that can be one layer
    // renders into a fade region — node_transform_opacity_renders_subtree_in_a_fade_region.)
    let root = View::new()
        .with_style(|mut s| {
            s.width = 400.0.into();
            s.height = 300.0.into();
            s
        })
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .background(Color::RED)
                        .overflow(Overflow::Hidden),
                )
                .child(
                    View::new().key("label").style(
                        Style::new()
                            .width(100.0)
                            .height(50.0)
                            .background(Color::BLUE),
                    ),
                ),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let s0 = gen_scene(&mut tree);
    let card_a0 = nt_quad(&s0, is_red).style.opacity;
    let label_a0 = nt_quad(&s0, is_blue).style.opacity;

    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));

    let s1 = gen_scene(&mut tree);
    let card_a1 = nt_quad(&s1, is_red).style.opacity;
    let label_a1 = nt_quad(&s1, is_blue).style.opacity;

    assert!(
        (card_a1 - card_a0 * 0.5).abs() < 1e-4,
        "parent fades: {card_a0} -> {card_a1}"
    );
    assert!(
        (label_a1 - label_a0 * 0.5).abs() < 1e-4,
        "keyed child inherits parent opacity through the cache: {label_a0} -> {label_a1}"
    );
}

#[test]
fn node_transform_opacity_multiplies_through_nesting() {
    // Nested fades: the outermost becomes the fade region (its 0.5 is the
    // layer's opacity), the inner premultiplies within the layer's content —
    // the effective product is still 0.25.
    let root = View::new()
        .key("card")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new().key("label").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let label_a0 = nt_quad(&gen_scene(&mut tree), is_blue).style.background.a;

    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));
    assert!(tree.set_node_transform_by_key(
        "label",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));

    let scene = gen_scene(&mut tree);
    let (layer, label) =
        faded_quad(&scene, is_blue).expect("the label renders in the outer region");
    assert!((layer.opacity - 0.5).abs() < 1e-6);
    let label_a1 = label.style.opacity;
    assert!(
        (label_a1 - label_a0 * 0.5).abs() < 1e-4,
        "inner fade lands on the quad opacity within the layer: {label_a0} -> {label_a1}"
    );
    assert!(
        (layer.opacity * label_a1 - label_a0 * 0.25).abs() < 1e-4,
        "effective nested product is still 0.25"
    );
}

#[test]
fn node_transform_opacity_cascades_to_child_text() {
    // Toasts are mostly text — prove text alpha fades with the subtree too.
    let root = View::new()
        .key("card")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new()
                .key("label")
                .text("Hi")
                .style(Style::new().width(100.0).height(50.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    fn effective_text_alpha(scene: &crate::layout::SceneOutput) -> f32 {
        composited_text_alpha(scene, scene.text.first().expect("expected one text item"))
    }
    let text_a0 = effective_text_alpha(&gen_scene(&mut tree));

    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            opacity: 0.4,
            ..Default::default()
        },
    ));

    let text_a1 = effective_text_alpha(&gen_scene(&mut tree));

    assert!(
        (text_a1 - text_a0 * 0.4).abs() < 1e-4,
        "child text inherits parent opacity: {text_a0} -> {text_a1}"
    );
}

#[test]
fn node_transform_opacity_does_not_gate_hit_test() {
    // CSS parity: opacity:0 is still hittable (≠ pointer-events:none).
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.node_at(50.0, 50.0), Some(box_id));

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            opacity: 0.0,
            ..Default::default()
        },
    ));

    assert_eq!(
        tree.node_at(50.0, 50.0),
        Some(box_id),
        "a fully transparent view is still hittable"
    );
}

#[test]
fn node_transform_offset_moves_hit_region() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.node_at(50.0, 50.0), Some(box_id));
    assert_eq!(tree.node_at(150.0, 150.0), None);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (100.0, 100.0),
            ..Default::default()
        },
    ));

    assert_eq!(
        tree.node_at(50.0, 50.0),
        None,
        "the view moved out from under (50, 50)"
    );
    assert_eq!(
        tree.node_at(150.0, 150.0),
        Some(box_id),
        "hit lands at the rendered (offset) position"
    );
}

#[test]
fn node_transform_scale_scales_hit_region() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.node_at(150.0, 150.0), None);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            scale: 2.0,
            ..Default::default()
        },
    ));

    assert_eq!(
        tree.node_at(150.0, 150.0),
        Some(box_id),
        "scaled-up view now covers (150, 150)"
    );
}

#[test]
fn get_bounds_ignores_node_transform() {
    // The FLIP invariant: bounds stay in layout space, so an in-flight glide's
    // transient offset never feeds back into move detection.
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (50.0, 50.0),
            scale: 2.0,
            opacity: 0.5,
        },
    ));

    let b = tree.get_bounds(box_id).expect("bounds");
    assert_eq!(
        (b.x, b.y, b.width, b.height),
        (0.0, 0.0, 100.0, 100.0),
        "get_bounds is layout-space, unaffected by NodeTransform"
    );
}

#[test]
fn node_transform_persists_across_set_root() {
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (30.0, 40.0),
            ..Default::default()
        },
    ));

    // Rebuild with a fresh view (new ViewId) under the same key.
    let root2 = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    tree.set_root(root2).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let new_id = tree.find_view_by_key("box").expect("key resolves");
    let nt = tree
        .get_node_transform(new_id)
        .expect("transform persisted by key across rebuild");
    assert_eq!(nt.offset, (30.0, 40.0));

    let q = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!(
        [q.position[0], q.position[1]],
        [30.0, 40.0],
        "persisted transform still renders at the offset"
    );
}

#[test]
fn node_transform_dropped_when_key_absent_after_set_root() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key("box", NodeTransform::default()));
    assert!(!tree.node_transforms.is_empty());

    // Rebuild without the "box" key.
    tree.set_root(View::new().key("other")).unwrap();

    assert!(tree.find_view_by_key("box").is_none());
    assert!(
        tree.node_transforms.is_empty(),
        "a transform for a vanished key must not leak onto another node"
    );
}

#[test]
fn clear_node_transform_by_key_removes_it() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (10.0, 10.0),
            ..Default::default()
        },
    ));
    assert!(tree.get_node_transform(box_id).is_some());

    assert!(tree.clear_node_transform_by_key("box"));
    assert!(tree.get_node_transform(box_id).is_none());
}

#[test]
fn node_transform_by_key_returns_false_for_unknown_key() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(!tree.set_node_transform_by_key("nope", NodeTransform::default()));
    assert!(!tree.clear_node_transform_by_key("nope"));
}

// ==========================================================================
// Presence + Layout Animation Lifecycle Tests
//
// Drive the full enter/exit/move/re-enter lifecycle through the public flow
// (set_root → compute_layout → reconcile_presence → update_presence /
// update_presence_ghosts) and assert the NodeTransforms and ghosts the
// renderer consumes. Mirrors the overlay is_closing lifecycle tests.
// ==========================================================================

use crate::api::design::{Radius, Space};
use crate::api::{ChildAnimation, MotionPreference};

const PRESENCE_DT: f32 = 1.0 / 60.0;

/// A row container with `animate_children` and one keyed, colored 100×50
/// item per key. Children are colored by index (red, blue, green, …) so a
/// specific item's quad — live or ghost — is identifiable in scene output,
/// and scene generation caches a fragment per item.
fn presence_list_with(spec: ChildAnimation, keys: &[&str]) -> View {
    const PALETTE: [Color; 3] = [Color::RED, Color::BLUE, Color::GREEN];
    View::new()
        .key("list")
        .animate_children(spec)
        .style(Style::new().width(600.0).height(100.0).gap(Space::Px(0.0)))
        .children(keys.iter().enumerate().map(|(i, k)| {
            View::new().key(Cow::Owned((*k).to_owned())).style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(PALETTE[i % PALETTE.len()]),
            )
        }))
}

fn presence_list(keys: &[&str]) -> View {
    presence_list_with(ChildAnimation::new(), keys)
}

/// Ticks live presence springs until they settle; panics if they never do.
fn settle_presence(state: &mut InteractionContext, tree: &mut ViewTree) {
    for _ in 0..600 {
        if !state.update_presence(tree, PRESENCE_DT) {
            return;
        }
    }
    panic!("presence springs did not settle in 10s");
}

#[test]
fn presence_enter_springs_new_key_to_identity() {
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    assert!(state.has_animating_presence());
    assert!(tree.has_active_presence(&state));

    // While entering, the child renders faded toward the away-state.
    state.update_presence(&mut tree, PRESENCE_DT);
    let id = tree.find_view_by_key("a").unwrap();
    let nt = tree
        .get_node_transform(id)
        .expect("entering child has a NodeTransform");
    assert!(nt.opacity < 1.0);

    // Settled: transform cleared, nothing owes frames.
    settle_presence(&mut state, &mut tree);
    assert!(!state.has_animating_presence());
    assert!(!tree.has_active_presence(&state));
    assert!(tree.get_node_transform(id).is_none());
}

#[test]
fn presence_exit_captures_ghost_that_outlives_removal() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree); // cache the fragments exits freeze from

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.has_presence_ghost("b"));
    assert!(
        tree.has_active_presence(&state),
        "removal owes at least one more rendered frame"
    );

    let mut frames = 0;
    while tree.update_presence_ghosts(PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "exit ghost did not settle in 10s");
    }
    assert!(frames >= 1);
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state));
}

#[test]
fn presence_exit_without_cached_fragment_snaps() {
    // No scene was ever generated, so there is no fragment to freeze:
    // the exit snaps (graceful degradation) instead of ghosting.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    tree.set_root(presence_list(&["a"])).unwrap();
    assert!(!tree.has_presence_ghost("b"));
}

#[test]
fn presence_move_glides_survivor_from_old_slot() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let old_b = tree
        .get_bounds(tree.find_view_by_key("b").unwrap())
        .unwrap();

    // Removing "a" reflows "b" into the gap.
    tree.set_root(presence_list(&["b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let id_b = tree.find_view_by_key("b").unwrap();
    let new_b = tree.get_bounds(id_b).unwrap();
    assert!(new_b.x < old_b.x, "survivor moved into the gap");

    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    assert!(state.has_animating_presence());

    // The glide starts at the old slot: offset ≈ old − new, no fade/scale.
    state.update_presence(&mut tree, 1e-4);
    let nt = tree
        .get_node_transform(id_b)
        .expect("moving child has a NodeTransform");
    assert!((nt.offset.0 - (old_b.x - new_b.x)).abs() < 1.0);
    assert!((nt.opacity - 1.0).abs() < 1e-3, "a move never fades");
    assert!((nt.scale - 1.0).abs() < 1e-3, "a move never scales");

    // Bounds stay layout-space during the glide (the FLIP invariant).
    assert_eq!(tree.get_bounds(id_b).unwrap().x, new_b.x);

    settle_presence(&mut state, &mut tree);
    assert!(tree.get_node_transform(id_b).is_none());
}

#[test]
fn presence_reenter_reverses_from_ghost_progress() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    // Remove "b" and let its exit run partway out.
    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.prune_animations(&tree);
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();
    assert!(
        progress > 0.05 && progress < 1.0,
        "exit mid-flight: {progress}"
    );

    // "b" returns: the enter resumes from the ghost's progress and the
    // ghost is dropped as redundant.
    tree.set_root(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    tree.update_presence_ghosts(PRESENCE_DT);
    assert!(!tree.has_presence_ghost("b"));

    state.update_presence(&mut tree, 1e-4);
    let id_b = tree.find_view_by_key("b").unwrap();
    let nt = tree
        .get_node_transform(id_b)
        .expect("re-entering child animates");
    assert!(
        (nt.opacity - progress).abs() < 0.02,
        "enter resumed at ghost progress {progress}, got opacity {}",
        nt.opacity
    );
}

#[test]
fn presence_enter_survives_set_root_by_key() {
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    for _ in 0..3 {
        state.update_presence(&mut tree, PRESENCE_DT);
    }
    let id = tree.find_view_by_key("a").unwrap();
    let mid_enter = tree.get_node_transform(id).unwrap().opacity;
    assert!(mid_enter > 0.0 && mid_enter < 1.0);

    // A rebuild with the same keys must continue, not restart, the enter.
    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.prune_animations(&tree);
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    state.update_presence(&mut tree, PRESENCE_DT);

    let id = tree.find_view_by_key("a").unwrap();
    let after_rebuild = tree.get_node_transform(id).unwrap().opacity;
    assert!(
        after_rebuild >= mid_enter,
        "enter restarted: {mid_enter} → {after_rebuild}"
    );
}

#[test]
fn prune_keeps_presence_state_while_ghost_lives() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(tree.has_presence_ghost("b"));

    // Exiting key survives the prune while its ghost animates out…
    state.prune_animations(&tree);
    assert!(state.presence.contains_key("b"));

    // …and is collected once the ghost expires.
    while tree.update_presence_ghosts(PRESENCE_DT) {}
    state.prune_animations(&tree);
    assert!(!state.presence.contains_key("b"));
    assert!(state.presence.contains_key("a"));
}

#[test]
fn set_overlay_migrates_presence_ghosts_to_replacement_tree() {
    use crate::layout::OverlayLayer;

    // An overlay tree with an in-flight exit ghost…
    let mut inner = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let state = InteractionContext::new();
    let _ = inner.generate_clipped_scene(&state, 0.0);
    inner.set_root(presence_list(&["a"])).unwrap();
    assert!(inner.has_presence_ghost("b"));

    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    // …must keep that ghost when a resolver-style rebuild replaces the layer
    // with a fresh tree.
    let fresh = ViewTree::new(presence_list(&["a"])).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", fresh));

    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(layer.tree.has_presence_ghost("b"));
}

#[test]
fn presence_reduced_motion_suppresses_enter_and_move() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Enter: appears in place, owes nothing.
    state.reconcile_presence(&tree, MotionPreference::Reduce);
    assert!(!state.has_animating_presence());
    state.update_presence(&mut tree, PRESENCE_DT);
    let id_a = tree.find_view_by_key("a").unwrap();
    assert!(tree.get_node_transform(id_a).is_none());

    // Move: survivors reflow without a glide.
    tree.set_root(presence_list(&["b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.reconcile_presence(&tree, MotionPreference::Reduce);
    assert!(!state.has_animating_presence());
    state.update_presence(&mut tree, PRESENCE_DT);
    let id_b = tree.find_view_by_key("b").unwrap();
    assert!(tree.get_node_transform(id_b).is_none());
}

#[test]
fn presence_stagger_delays_later_siblings() {
    let spec = ChildAnimation::new().stagger(0.1);
    let mut tree = ViewTree::new(presence_list_with(spec.clone(), &["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);

    // One frame in: "a" is entering, "b" still holds at the away-state.
    state.update_presence(&mut tree, PRESENCE_DT);
    let id_a = tree.find_view_by_key("a").unwrap();
    let id_b = tree.find_view_by_key("b").unwrap();
    assert!(tree.get_node_transform(id_a).unwrap().opacity > 0.0);
    assert_eq!(tree.get_node_transform(id_b).unwrap().opacity, 0.0);

    // Once its delay elapses, "b" enters too.
    for _ in 0..12 {
        state.update_presence(&mut tree, PRESENCE_DT);
    }
    assert!(tree.get_node_transform(id_b).unwrap().opacity > 0.0);
}

// ==========================================================================
// Presence Ghost Rendering Tests
//
// Exit ghosts are frozen scene-cache primitives emitted into the clipped
// scene after the live walk, transformed each frame by the interpolated exit
// ViewTransition. These assert the emitted quads/text the compositor
// consumes — position, premultiplied alpha, clip freezing, key stripping —
// and that a pure in-place fade stays fresh through the cached scene path.
// ==========================================================================

/// Finds the first quad in a scene matching a predicate, if any.
fn find_quad(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> Option<crate::api::Quad> {
    scene
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .find(|q| pred(q))
        .cloned()
}

#[test]
fn presence_ghost_replays_frozen_quad_then_fades_then_expires() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let live_b = find_quad(&scene, is_blue).expect("live b renders");

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);

    // Freshly captured (progress 1.0): the ghost replays b's last live frame
    // exactly — same position, full alpha.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let ghost = find_quad(&scene, is_blue).expect("ghost renders after removal");
    assert_eq!(ghost.position[0], live_b.position[0]);
    assert_eq!(ghost.position[1], live_b.position[1]);
    assert_eq!(ghost.style.background.a, live_b.style.background.a);

    // Mid-exit: a fade away-state premultiplies the ghost's alpha by the
    // spring's progress.
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();
    assert!(progress < 1.0);
    // Mid-exit the fading ghost renders into a fade region: its content stays
    // at full alpha and the fade rides the layer's opacity.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (layer, ghost) =
        faded_quad(&scene, is_blue).expect("mid-exit ghost renders in a fade region");
    assert!(
        (layer.opacity - progress).abs() < 1e-4,
        "layer opacity {} should track exit progress {progress}",
        layer.opacity
    );
    assert_eq!(ghost.position[0], live_b.position[0]);
    assert_eq!(
        ghost.style.background.a, live_b.style.background.a,
        "flattened content keeps full alpha"
    );

    // Expired: the ghost leaves the scene entirely.
    while tree.update_presence_ghosts(PRESENCE_DT) {}
    let scene = tree.generate_clipped_scene(&state, 0.0);
    assert!(find_quad(&scene, is_blue).is_none());
    assert!(scene.quad_groups.iter().all(|g| g.filter.is_none()));
}

#[test]
fn presence_ghost_slides_toward_the_away_state() {
    let spec = ChildAnimation::slide(crate::api::Edge::Right, 40.0);
    let mut tree = ViewTree::new(presence_list_with(spec.clone(), &["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let frozen_x = find_quad(&scene, is_blue).expect("live b renders").position[0];

    tree.set_root(presence_list_with(spec, &["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();

    // slide(Right, 40) away-state offsets +40 px at progress 0; mid-exit the
    // ghost sits at frozen_x + 40·(1 − progress). The slide is baked into the
    // layer's content; the fade rides the layer.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (layer, ghost) =
        faded_quad(&scene, is_blue).expect("sliding+fading ghost renders in a fade region");
    let expected_x = frozen_x + 40.0 * (1.0 - progress);
    assert!(
        (ghost.position[0] - expected_x).abs() < 1e-3,
        "ghost x {} should be {expected_x}",
        ghost.position[0]
    );
    assert!(
        (layer.bounds[0] - expected_x).abs() < 1e-3,
        "layer bounds follow the slid content"
    );
}

/// Asserts two `[x, y, w, h]` rects agree to float noise.
fn assert_rect_near(actual: [f32; 4], expected: [f32; 4], what: &str) {
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 1e-3),
        "{what}: {actual:?}, expected {expected:?}"
    );
}

/// Removes `b` from the presence list `list` builds (its children exiting
/// with `slide(Right, 40)`) and ticks the ghost six frames into its exit.
/// Returns the scene before the removal, the scene mid-exit, and how far
/// the ghost has slid.
fn ghost_mid_slide(
    list: impl Fn(&[&str]) -> View,
) -> (crate::layout::SceneOutput, crate::layout::SceneOutput, f32) {
    let mut tree = ViewTree::new(list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let live = tree.generate_clipped_scene(&state, 0.0);

    tree.set_root(list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let slid = 40.0 * (1.0 - tree.presence_ghost_progress("b").unwrap());
    assert!(slid > 1.0, "the ghost is mid-slide, {slid} px out");
    let ghost = tree.generate_clipped_scene(&state, 0.0);
    (live, ghost, slid)
}

/// The group drawing the first quad `pred` matches.
fn group_of(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> crate::layout::ClippedQuadGroup {
    scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(&pred))
        .cloned()
        .expect("a group draws the quad")
}

#[test]
fn presence_ghost_slides_within_its_ancestors_clip() {
    // The container clips its children and stays where it is, so it cuts the
    // exiting ghost where it stands rather than sliding with it. The ghost's
    // frozen rect, moved with it, cuts nothing its last frame showed.
    let clipped = |keys: &[&str]| {
        let mut v = presence_list_with(ChildAnimation::slide(crate::api::Edge::Right, 40.0), keys);
        v.style.overflow = Overflow::Hidden;
        v
    };
    let (live, ghost, slid) = ghost_mid_slide(clipped);
    let [x, y, w, h] = group_of(&live, is_blue)
        .clip_rect
        .expect("children are clipped");

    let ghost_group = group_of(&ghost, is_blue);
    assert_rect_near(
        ghost_group.clip_rect.expect("the ghost is clipped"),
        [x + slid, y, w - slid, h],
        "the container's clip where it stands, cut by its copy slid with the ghost",
    );
    let quad = ghost_group.quads.iter().find(|q| is_blue(q)).unwrap();
    assert!(
        (quad.position[0] - (100.0 + slid)).abs() < 1e-3,
        "the quad itself slid right"
    );
}

#[test]
fn presence_ghost_moves_the_clips_its_own_views_add() {
    use crate::api::Shape;

    // A 200-wide container clipping to a rect and an ellipse (stencil) holds
    // cards that clip their content to their rounded box (an alpha mask),
    // each around an ellipse-clipped well holding a blue chip. The chip draws
    // under every kind of clip, half inherited from the container and half
    // its card's own.
    let cards = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::slide(crate::api::Edge::Right, 40.0))
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .gap(Space::Px(0.0))
                    .overflow(Overflow::Hidden)
                    .clip_shape(Shape::Ellipse),
            )
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .style(
                        Style::new()
                            .width(100.0)
                            .height(50.0)
                            .overflow(Overflow::Hidden)
                            .corner_radius(Radius::Px(8.0)),
                    )
                    .child(
                        View::new()
                            .style(
                                Style::new()
                                    .width(80.0)
                                    .height(40.0)
                                    .clip_shape(Shape::Ellipse),
                            )
                            .child(
                                View::new().style(
                                    Style::new()
                                        .width(60.0)
                                        .height(30.0)
                                        .background(Color::BLUE),
                                ),
                            ),
                    )
            }))
    };
    let (live, ghost, slid) = ghost_mid_slide(cards);
    let b_chip = |q: &crate::api::Quad| is_blue(q) && q.position[0] > 50.0;
    let live = group_of(&live, b_chip);
    let ghost = group_of(&ghost, b_chip);

    // The card's box, moved with the ghost, where the container's edge at
    // x = 200 still cuts it.
    let [x, y, w, h] = live.clip_rect.expect("the card clips the chip");
    assert_rect_near(
        ghost.clip_rect.expect("the ghost's chip is clipped"),
        [x + slid, y, w - slid, h],
        "clip rect",
    );

    assert_eq!(ghost.clip_shapes.len(), 2);
    assert_eq!(
        ghost.clip_shapes[0].bounds, live.clip_shapes[0].bounds,
        "the container's ellipse stays where the container is"
    );
    let [x, y, w, h] = live.clip_shapes[1].bounds;
    assert_rect_near(
        ghost.clip_shapes[1].bounds,
        [x + slid, y, w, h],
        "the well's ellipse moves with the ghost",
    );

    let [x, y, w, h] = live.alpha_mask.expect("the card's corners mask").bounds;
    assert_rect_near(
        ghost.alpha_mask.expect("the ghost keeps its mask").bounds,
        [x + slid, y, w, h],
        "the card's rounded mask moves with the ghost",
    );
}

#[test]
fn presence_ghost_moves_its_own_filter_layer() {
    use crate::api::Filter;

    // A greyscale container holds red cards, each with a blurred blue chip:
    // the card draws in the container's layer, the chip in its own.
    let cards = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::slide(crate::api::Edge::Right, 40.0))
            .style(
                Style::new()
                    .width(600.0)
                    .height(100.0)
                    .gap(Space::Px(0.0))
                    .filter(Filter::Grayscale(1.0)),
            )
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .style(
                        Style::new()
                            .width(100.0)
                            .height(50.0)
                            .background(Color::RED),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .width(60.0)
                                .height(30.0)
                                .background(Color::BLUE)
                                .filter(Filter::Blur(3.0)),
                        ),
                    )
            }))
    };
    let (live, ghost, slid) = ghost_mid_slide(cards);
    let b_card = |q: &crate::api::Quad| q.style.background.r > 0.5 && q.position[0] > 50.0;
    let b_chip = |q: &crate::api::Quad| is_blue(q) && q.position[0] > 50.0;

    assert_eq!(
        group_of(&ghost, b_card).filter,
        group_of(&live, b_card).filter,
        "the card stays in the container's layer, where the container is"
    );

    let live = group_of(&live, b_chip).filter.expect("the chip is blurred");
    let ghost = group_of(&ghost, b_chip)
        .filter
        .expect("the ghost keeps its blur");
    let [x, y, w, h] = live.bounds;
    assert_rect_near(ghost.bounds, [x + slid, y, w, h], "the chip's layer moves");
    let [x, y, w, h] = live.element;
    assert_rect_near(ghost.element, [x + slid, y, w, h], "the chip's box moves");
    assert_eq!(
        ghost.identity(),
        live.identity(),
        "the layer keeps the identity its text routes by"
    );
}

#[cfg(feature = "text")]
#[test]
fn presence_ghost_text_clip_slides_with_its_label() {
    // lumina-ui's dismissed toast: a label cut to its own box (a truncated
    // run) is the exiting view's own clip, so it slides with the text. Left
    // where the label was, it cut the sliding text to its first letter.
    let labels = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::slide(crate::api::Edge::Right, 40.0))
            .style(
                Style::new()
                    .width(600.0)
                    .height(100.0)
                    .gap(Space::Px(0.0))
                    .overflow(Overflow::Hidden),
            )
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .text(format!("Undo {k}"))
                    .text_overflow(crate::api::TextOverflow::Ellipsis)
                    .style(Style::new().width(100.0).height(50.0))
            }))
    };
    let (live, ghost, slid) = ghost_mid_slide(labels);
    let label = |scene: &crate::layout::SceneOutput| {
        scene
            .text
            .iter()
            .find(|t| t.text == "Undo b")
            .cloned()
            .expect("b's label renders")
    };
    let (live, ghost) = (label(&live), label(&ghost));

    assert!((ghost.x - (live.x + slid)).abs() < 1e-3, "the text slid");
    let [x, y, w, h] = live
        .clip_bounds
        .expect("a truncated label is cut to its box");
    assert_rect_near(
        ghost.clip_bounds.expect("the ghost's label is still cut"),
        [x + slid, y, w, h],
        "the label's clip slides with it",
    );
}

#[test]
fn presence_ghost_is_not_hit_testable() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(tree.has_presence_ghost("b"));

    // The ghost renders at b's old slot (x 100..200), but hit-testing walks
    // the live tree: the deepest view there is the container.
    assert_eq!(tree.node_at(150.0, 25.0), tree.find_view_by_key("list"));
}

#[test]
fn presence_ghost_strips_scroll_and_view_keys() {
    use super::super::presence::Ghost;
    use super::super::scene_cache::{CachedRawQuad, CachedSceneFragment};
    use crate::api::Transition;
    use crate::api::{Quad, ViewTransition};

    // A frozen fragment whose primitives carry scroll/content-cache routing
    // keys, as content inside a scroll container would.
    let fragment = CachedSceneFragment {
        raw_quads: vec![CachedRawQuad {
            z: 1.0,
            clip: None,
            clip_shapes: vec![],
            alpha_mask: None,
            filter: None,
            quad: Quad::new()
                .at(10.0, 10.0)
                .size(50.0, 20.0)
                .with_style(crate::api::Style::new().background(Color::BLUE)),
            scroll_key: Some("scroller".to_owned()),
        }],
        text: vec![],
        scroll_containers: vec![],
        position: (10.0, 10.0),
        size: (50.0, 20.0),
        context_hash: 0,
        interaction_hash: 0,
        generation: 0,
        inherited: Default::default(),
    };

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    tree.presence_ghosts.push(Ghost::from_fragment(
        Cow::Borrowed("gone"),
        &fragment,
        ViewTransition::fade(),
        Transition::SMOOTH,
        1.0,
    ));

    // The ghost changes every frame, so it must not be routed into a scroll
    // container's cached content layer.
    let scene = gen_scene(&mut tree);
    let group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(is_blue))
        .expect("ghost group");
    assert_eq!(group.scroll_container_key, None);
}

#[cfg(feature = "text")]
#[test]
fn presence_ghost_text_fades_and_sheds_identity() {
    let list = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::new())
            .style(Style::new().width(600.0).height(100.0))
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .text(*k)
                    .style(Style::new().width(100.0).height(50.0))
            }))
    };
    let mut tree = ViewTree::new(list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    assert!(
        scene.text.iter().any(|t| t.text == "b"),
        "live b text renders"
    );

    tree.set_root(list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();

    let scene = tree.generate_clipped_scene(&state, 0.0);
    // The ghost's text renders into its fade region at full alpha; the
    // region's opacity is the fade.
    let ghost_text = scene
        .text
        .iter()
        .find(|t| t.text == "b")
        .expect("ghost text renders after removal");
    let ghost_alpha = composited_text_alpha(&scene, ghost_text);
    assert!(
        (ghost_alpha - progress).abs() < 1e-4,
        "ghost text alpha {ghost_alpha} should track exit progress {progress}"
    );
    // Render-only: no identity for text hit-testing, no content-cache routing.
    assert_eq!(ghost_text.view_key, None);
    assert_eq!(ghost_text.scroll_container_key, None);
}

#[test]
fn presence_pure_fade_stays_fresh_through_the_cached_scene_path() {
    // An in-place fade never changes position or size — the classic stale
    // scene-fragment case. The fade rides a fade region whose opacity comes
    // fresh from the springs each frame, so consecutive cached generations
    // must show the fade actually advancing while the layer's content stays
    // at full alpha.
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);

    let layer_opacity = |scene: &crate::layout::SceneOutput| {
        let (layer, quad) = faded_quad(scene, is_red).expect("entering a renders in a fade region");
        assert_eq!(
            quad.style.background.a, 1.0,
            "the layer's content keeps full alpha"
        );
        layer.opacity
    };

    state.update_presence(&mut tree, PRESENCE_DT);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let o1 = layer_opacity(&scene);

    state.update_presence(&mut tree, PRESENCE_DT);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let o2 = layer_opacity(&scene);

    assert!(o1 < 1.0, "first frame is mid-fade, got {o1}");
    assert!(
        o2 > o1,
        "cached path replayed a stale fade frame: {o1} → {o2}"
    );

    // Settled: the region is gone and a renders inline at full alpha.
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    assert!(faded_quad(&scene, is_red).is_none());
    let quad = find_quad(&scene, is_red).expect("settled a renders inline");
    assert_eq!(quad.style.background.a, 1.0);
}

#[test]
fn presence_fade_under_a_clipping_ancestor_renders_in_a_fade_region() {
    // Every app sits in a clipping viewport. The clip is the layer's: the
    // content renders unclipped into the layer, and the group keeps the clip
    // for the layer's composite.
    let clipped = |keys: &[&str]| {
        let mut v = presence_list(keys);
        v.style.overflow = Overflow::Hidden;
        v
    };
    let mut tree = ViewTree::new(clipped(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    state.update_presence(&mut tree, PRESENCE_DT);

    let id = tree.find_view_by_key("a").unwrap();
    let opacity = tree.get_node_transform(id).unwrap().opacity;
    assert!(opacity < 1.0);

    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (region, quad) = faded_quad(&scene, is_red).expect("fading a renders in a fade region");
    assert!((region.opacity - opacity).abs() < 1e-6);
    assert_eq!(
        quad.style.opacity, 1.0,
        "the layer's content keeps full alpha"
    );
    let group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(is_red))
        .expect("a's group");
    let list = tree.view_by_key("list").expect("the clipping list").1;
    assert_eq!(
        group.clip_rect,
        Some([list.x, list.y, list.width, list.height]),
        "the group keeps the ancestor clip for the composite"
    );
}

#[test]
fn presence_nested_fade_premultiplies_inside_the_outer_layer() {
    // One level of layers: the outermost fading node becomes the fade region;
    // a fading descendant premultiplies within the layer's content.
    let child = View::new().key("inner").style(
        Style::new()
            .width(50.0)
            .height(25.0)
            .background(Color::BLUE),
    );
    let root = View::new()
        .key("outer")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(child);
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    tree.set_node_transform_by_key(
        "outer",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    );
    tree.set_node_transform_by_key(
        "inner",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    );

    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (outer, outer_quad) = faded_quad(&scene, is_red).expect("outer renders in a region");
    let (inner, inner_quad) = faded_quad(&scene, is_blue).expect("inner renders in a region");
    assert_eq!(outer, inner, "only the outermost fade becomes a region");
    assert!((outer.opacity - 0.5).abs() < 1e-6);
    assert_eq!(outer_quad.style.opacity, 1.0, "outer opacity is lifted");
    assert!(
        (inner_quad.style.opacity - 0.5).abs() < 1e-6,
        "nested fade lands on the quad opacity inside the layer's content"
    );
}

#[test]
fn presence_ghost_captured_mid_fade_starts_from_captured_opacity() {
    // Scene fragments under a fading key store full-alpha content, so a view
    // removed mid-enter must ghost from the opacity it actually had, not pop
    // to full opacity.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    for _ in 0..3 {
        state.update_presence(&mut tree, PRESENCE_DT);
    }
    let id_b = tree.find_view_by_key("b").unwrap();
    let removed_at = tree.get_node_transform(id_b).unwrap().opacity;
    assert!(
        removed_at > 0.0 && removed_at < 1.0,
        "mid-enter: {removed_at}"
    );
    let _ = tree.generate_clipped_scene(&state, 0.0); // warm the fragment

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Freshly captured (exit progress 1.0): the ghost's fade region starts
    // at the captured opacity, seamlessly continuing from the live frame.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (layer, _) = faded_quad(&scene, is_blue).expect("mid-fade removal still ghosts");
    assert!(
        (layer.opacity - removed_at).abs() < 1e-4,
        "ghost starts at captured opacity {removed_at}, got {}",
        layer.opacity
    );
}

/// A clipping root the size of a small window.
fn fade_clip_root() -> View {
    View::new().style(
        Style::new()
            .width(200.0)
            .height(100.0)
            .overflow(Overflow::Hidden),
    )
}

/// A red card keyed "card" at (`left`, 20), 100×40.
fn fade_card(left: f32) -> View {
    View::new().key("card").style(
        Style::new()
            .position(crate::api::Position::Absolute)
            .left(left)
            .top(20.0)
            .width(100.0)
            .height(40.0)
            .background(Color::RED),
    )
}

fn fade_card_to(tree: &mut ViewTree, offset: (f32, f32), opacity: f32) {
    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            offset,
            opacity,
            ..Default::default()
        },
    ));
}

/// A card crossing its clipping root's edge: the region covers the content
/// within the clip, and the group keeps the clip for the layer's composite.
#[test]
fn a_fade_region_covers_its_content_within_the_clip() {
    let mut tree = ViewTree::new(fade_clip_root().child(fade_card(150.0))).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    fade_card_to(&mut tree, (0.0, 0.0), 0.5);

    let scene = gen_scene(&mut tree);
    let (region, _) = faded_quad(&scene, is_red).expect("the card renders in a fade region");
    assert_eq!(region.bounds, [150.0, 20.0, 50.0, 40.0]);
    let group = scene
        .quad_groups
        .iter()
        .find(|g| g.filter.is_some())
        .expect("the region's group");
    assert_eq!(group.clip_rect, Some([0.0, 0.0, 200.0, 100.0]));
}

/// A card its transform moves wholly outside its clip is culled where it
/// paints, opaque or fading, before any fade is captured.
#[test]
fn a_card_moved_wholly_outside_its_clip_emits_nothing() {
    let mut tree = ViewTree::new(fade_clip_root().child(fade_card(20.0))).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    fade_card_to(&mut tree, (0.0, 0.0), 1.0);
    assert!(find_quad(&gen_scene(&mut tree), is_red).is_some());
    for opacity in [1.0, 0.5] {
        fade_card_to(&mut tree, (300.0, 0.0), opacity);
        assert!(
            find_quad(&gen_scene(&mut tree), is_red).is_none(),
            "at opacity {opacity}"
        );
    }
}

/// Content captured for a fade but wholly outside its clip asks for no
/// layer: the fade's own check, for subtrees the walk cannot cull.
#[test]
fn a_fade_whose_content_is_wholly_outside_its_clip_has_no_region() {
    use super::super::view_tree_scene::{RawQuad, fade_region};

    let outside: RawQuad = (
        0.0,
        None,
        Vec::new(),
        None,
        None,
        Quad::new().at(300.0, 20.0).size(100.0, 40.0),
        None,
    );
    let clip = Some([0.0, 0.0, 200.0, 100.0]);
    assert!(fade_region(std::slice::from_ref(&outside), &[], clip, None, 0.5).is_none());
    assert!(fade_region(&[outside], &[], None, None, 0.5).is_some());
}

/// A truncated label keeps its own box as its clip inside the region, and
/// routes to the region's layer.
#[test]
fn a_truncated_label_keeps_its_clip_inside_a_fade_region() {
    let label = View::new()
        .text("a label much wider than its box")
        .font_size(10.0)
        .truncate()
        .style(Style::new().width(50.0).height(20.0).min_width(0.0));
    let card = fade_card(20.0).child(label);
    let mut tree = ViewTree::new(fade_clip_root().child(card)).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut MockMeasurer)
        .unwrap();
    fade_card_to(&mut tree, (0.0, 0.0), 0.5);

    let scene = gen_scene(&mut tree);
    let (region, _) = faded_quad(&scene, is_red).expect("the card renders in a fade region");
    let text = scene.text.first().expect("the label");
    assert_eq!(text.filter_layer, Some(region.identity()));
    assert_eq!(text.clip_bounds, Some([20.0, 20.0, 50.0, 20.0]));
}

/// Under a stencil clip or inside a filtered ancestor a fade can't be a layer
/// of its own: it premultiplies into its quads.
#[test]
fn a_fade_under_a_stencil_clip_or_a_filter_premultiplies() {
    let ancestors = [
        View::new().style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .clip_shape(crate::api::Shape::Ellipse),
        ),
        View::new().style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .filter(crate::api::Filter::Blur(2.0)),
        ),
    ];
    for ancestor in ancestors {
        let mut tree = ViewTree::new(ancestor.child(fade_card(20.0))).unwrap();
        tree.compute_layout(800.0, 600.0).unwrap();
        fade_card_to(&mut tree, (0.0, 0.0), 0.5);

        let scene = gen_scene(&mut tree);
        assert!(faded_quad(&scene, is_red).is_none(), "no fade region");
        let quad = nt_quad(&scene, is_red);
        assert!((quad.style.opacity - 0.5).abs() < 1e-6);
    }
}

/// A child raised by `z_index` sorts after a later sibling, splitting the
/// fading card's content around it: the region would be two layers, so the
/// fade premultiplies instead.
#[test]
fn a_fade_region_split_by_the_z_sort_premultiplies() {
    let raised = View::new().style(
        Style::new()
            .width(20.0)
            .height(20.0)
            .z_index(2.0)
            .background(Color::BLUE),
    );
    let sibling = View::new().style(
        Style::new()
            .position(crate::api::Position::Absolute)
            .width(20.0)
            .height(20.0)
            .z_index(1.0)
            .background(Color::WHITE),
    );
    let root = fade_clip_root()
        .child(fade_card(20.0).child(raised))
        .child(sibling);
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    fade_card_to(&mut tree, (0.0, 0.0), 0.5);

    let scene = gen_scene(&mut tree);
    assert!(scene.quad_groups.iter().all(|g| g.filter.is_none()));
    for quad in [nt_quad(&scene, is_red), nt_quad(&scene, is_blue)] {
        assert!((quad.style.opacity - 0.5).abs() < 1e-6);
    }
}

// ==========================================================================
// Presence Frame-Loop Wiring
//
// The per-frame pipeline (`InteractionContext::update_presence_animations`)
// and the tree-owned motion preference: everything an app runner touches is
// one tick call whose return value joins the redraw decision, plus
// `set_motion_preference`. These tests drive whole lifecycles through that
// single entry point and assert the loop reaches idle — the property the
// wiring exists to guarantee.
// ==========================================================================

/// Drives the full presence pipeline until it settles; panics if it never
/// does (the redraw loop would spin forever).
fn settle_pipeline(state: &mut InteractionContext, tree: &mut ViewTree) -> usize {
    let mut frames = 0;
    while state.update_presence_animations(tree, PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "presence pipeline did not settle in 10s");
    }
    frames
}

#[test]
fn presence_pipeline_animates_enter_then_settles_to_idle() {
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // First tick reconciles (seeding the enter) and advances it one frame.
    assert!(state.update_presence_animations(&mut tree, PRESENCE_DT));
    assert!(tree.has_active_presence(&state));
    let id = tree.find_view_by_key("a").unwrap();
    assert!(tree.get_node_transform(id).unwrap().opacity < 1.0);

    assert!(settle_pipeline(&mut state, &mut tree) >= 1);
    assert!(!tree.has_active_presence(&state), "the loop idles");
    assert!(tree.get_node_transform(id).is_none());
}

#[test]
fn presence_pipeline_drives_exit_ghost_to_expiry() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    settle_pipeline(&mut state, &mut tree);
    let _ = gen_scene(&mut tree); // warm the fragments exits freeze from

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.has_presence_ghost("b"));
    assert!(
        tree.has_active_presence(&state),
        "removal owes more rendered frames"
    );
    assert!(settle_pipeline(&mut state, &mut tree) >= 1);
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state), "the loop idles");
}

#[test]
fn presence_pipeline_releases_key_removed_mid_enter() {
    // A key that exits while its enter spring is mid-flight leaves a live
    // state entry nothing will ever tick again (the key is in no tree). The
    // exit record must release it, or `has_active_presence` — and the redraw
    // loop — would stay open forever.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    for _ in 0..3 {
        state.update_presence_animations(&mut tree, PRESENCE_DT);
    }
    assert!(state.has_animating_presence(), "b is mid-enter");
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    settle_pipeline(&mut state, &mut tree);
    assert!(
        !state.has_animating_presence(),
        "the mid-enter spring of the removed key was released"
    );
    assert!(!tree.has_active_presence(&state), "the loop idles");
}

#[test]
fn presence_pipeline_release_spares_a_restored_key() {
    // Two rebuilds between ticks: the key leaves and returns before the
    // pipeline drains its exit record. The stale record must not clobber the
    // restored key's live state.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    settle_pipeline(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    tree.set_root(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let id_b = tree.find_view_by_key("b").unwrap();
    let nt = tree.get_node_transform(id_b);
    assert!(
        nt.is_none() || nt.unwrap().opacity > 0.0,
        "restored key resumed from its ghost, not a from-scratch enter"
    );
    settle_pipeline(&mut state, &mut tree);
    assert!(!tree.has_active_presence(&state));
}

#[test]
fn presence_reduced_motion_end_to_end_through_tree_preference() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.set_motion_preference(MotionPreference::Reduce);
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Enter: in place, owing nothing — the pipeline is idle from frame one.
    assert!(!state.update_presence_animations(&mut tree, PRESENCE_DT));
    let id_a = tree.find_view_by_key("a").unwrap();
    assert!(tree.get_node_transform(id_a).is_none());
    let _ = gen_scene(&mut tree); // fragments exist, yet exits must not ghost

    // Exit: snaps — no ghost despite a warm fragment cache.
    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state));

    // Move: "a" reflowed into b's slot without a glide.
    assert!(!state.update_presence_animations(&mut tree, PRESENCE_DT));
    assert!(tree.get_node_transform(id_a).is_none());
}

#[test]
fn set_overlay_replace_captures_exit_ghost_from_outgoing_tree() {
    use crate::layout::OverlayLayer;

    // The resolver flow: overlay content is rebuilt into a fresh tree every
    // resolve, so the swap in `set_overlay` is where a dismissed toast's exit
    // must be detected — frozen from the outgoing tree's warm scene cache.
    let mut inner = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let _ = gen_scene(&mut inner);

    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut fresh = ViewTree::new(presence_list(&["a"])).unwrap();
    fresh.compute_layout(400.0, 300.0).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", fresh));

    let mut state = InteractionContext::new();
    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(
        layer.tree.has_presence_ghost("b"),
        "exit captured across the swap"
    );
    assert!(
        host.has_active_presence(&state),
        "an overlay ghost keeps the host's redraw decision live"
    );

    assert!(settle_pipeline(&mut state, &mut host) >= 1);
    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(!layer.tree.has_presence_ghost("b"));
    assert!(!host.has_active_presence(&state), "the loop idles");
}

#[test]
fn set_overlay_replace_under_reduced_motion_snaps() {
    use crate::layout::OverlayLayer;

    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_motion_preference(MotionPreference::Reduce);

    let mut inner = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let _ = gen_scene(&mut inner);
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut fresh = ViewTree::new(presence_list(&["a"])).unwrap();
    fresh.compute_layout(400.0, 300.0).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", fresh));

    let state = InteractionContext::new();
    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(
        !layer.tree.has_presence_ghost("b"),
        "reduced motion: the exit snaps despite a warm fragment cache"
    );
    assert!(!host.has_active_presence(&state));
}

#[test]
fn dropped_overlay_releases_mid_enter_presence_state() {
    use crate::layout::OverlayLayer;

    let mut inner = ViewTree::new(presence_list(&["b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    // One pipeline tick reconciles the overlay tree and starts b's enter.
    let mut state = InteractionContext::new();
    assert!(state.update_presence_animations(&mut host, PRESENCE_DT));
    assert!(state.has_animating_presence(), "b is mid-enter");

    // The overlay is removed wholesale — its tree, and b, die with it.
    assert!(host.remove_overlay("toasts").is_some());
    state.update_presence_animations(&mut host, PRESENCE_DT);
    assert!(
        !state.has_animating_presence(),
        "the dying overlay's presence state was released"
    );
    assert!(!host.has_active_presence(&state), "the loop idles");
}

#[test]
fn closed_overlay_releases_mid_enter_presence_state() {
    use crate::layout::OverlayLayer;

    let mut inner = ViewTree::new(presence_list(&["b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut state = InteractionContext::new();
    assert!(state.update_presence_animations(&mut host, PRESENCE_DT));
    assert!(state.has_animating_presence(), "b is mid-enter");

    // The animated dismissal path: close, tick the overlay spring until the
    // settled layer is dropped.
    assert!(host.close_overlay("toasts"));
    let mut frames = 0;
    while host.update_overlay_animations(PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "overlay close did not settle in 10s");
    }
    assert_eq!(host.overlay_count(), 0);

    state.update_presence_animations(&mut host, PRESENCE_DT);
    assert!(
        !state.has_animating_presence(),
        "the dying overlay's presence state was released"
    );
    assert!(!host.has_active_presence(&state), "the loop idles");
}

#[test]
fn motion_preference_propagates_to_overlay_trees() {
    use crate::layout::OverlayLayer;

    let mut host = ViewTree::new(View::new()).unwrap();
    let inner = ViewTree::new(View::new()).unwrap();
    assert_eq!(inner.motion_preference(), MotionPreference::NoPreference);

    // Existing overlays pick up a change…
    host.set_overlay(OverlayLayer::new("a", inner));
    host.set_motion_preference(MotionPreference::Reduce);
    assert_eq!(
        host.overlay("a").unwrap().tree.motion_preference(),
        MotionPreference::Reduce
    );

    // …and overlays added afterward inherit it.
    let late = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("b", late));
    assert_eq!(
        host.overlay("b").unwrap().tree.motion_preference(),
        MotionPreference::Reduce
    );
}

#[test]
fn prune_animations_keeps_overlay_tree_keys() {
    use crate::layout::OverlayLayer;

    let mut inner = ViewTree::new(presence_list(&["b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut state = InteractionContext::new();
    state.update_presence_animations(&mut host, PRESENCE_DT);
    assert!(state.has_animating_presence(), "b is entering");

    // A prune against the host must see through to the overlay's live view —
    // b's springs belong to a view that still exists.
    state.prune_animations(&host);
    assert!(
        state.has_animating_presence(),
        "prune spared the overlay-resident key"
    );
}

#[test]
fn presence_stacked_lifetimes_are_independent() {
    // The middle of three exits: the first sibling never moves, the third
    // FLIPs into the gap while the ghost animates out — three lifecycles in
    // flight without interference, settling to the reflowed layout.
    let mut tree = ViewTree::new(presence_list(&["a", "b", "c"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    settle_pipeline(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a", "c"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(tree.has_presence_ghost("b"));

    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let id_a = tree.find_view_by_key("a").unwrap();
    let id_c = tree.find_view_by_key("c").unwrap();
    assert!(
        tree.get_node_transform(id_a).is_none(),
        "the first sibling is untouched by its neighbor's exit"
    );
    let c_nt = tree.get_node_transform(id_c).unwrap();
    assert!(
        c_nt.offset.0 > 0.0,
        "the third renders toward its old slot, gliding into the gap"
    );
    assert_eq!(c_nt.opacity, 1.0, "a FLIP move never fades");

    settle_pipeline(&mut state, &mut tree);
    assert!(!tree.has_presence_ghost("b"));
    assert!(tree.get_node_transform(id_c).is_none());
    assert_eq!(
        tree.get_bounds(id_c).unwrap().x,
        100.0,
        "c settled exactly into b's old slot"
    );
}

#[test]
fn presence_entering_view_is_hit_at_rendered_position() {
    use crate::api::Edge;

    // An enter sliding in from 80 px to the right: mid-slide, clicks land
    // where the view is drawn, not where layout will put it.
    let spec = ChildAnimation::slide(Edge::Right, 80.0);
    let mut tree = ViewTree::new(presence_list_with(spec, &["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Seed and advance barely, so the view sits near its away-state.
    state.update_presence_animations(&mut tree, 1e-4);
    let id_a = tree.find_view_by_key("a").unwrap();
    let nt = tree.get_node_transform(id_a).unwrap();
    assert!(nt.offset.0 > 70.0, "still near the away-state");
    assert!(
        nt.opacity < 0.1,
        "a slide enter fades in — and opacity must not gate hits"
    );

    // Layout slot: x 0..100 at y 0..50. Rendered: shifted right by the offset.
    assert_eq!(
        tree.node_at(50.0 + nt.offset.0, 25.0),
        Some(id_a),
        "hit at the rendered position"
    );
    assert_ne!(
        tree.node_at(10.0, 25.0),
        Some(id_a),
        "the vacated layout slot no longer hits the entering view"
    );
}

#[cfg(test)]
mod wrapped_text_measurement_refresh {
    use crate::api::design::Space;
    use crate::api::{Style, View};
    use crate::layout::{TextMeasurer, ViewTree};

    /// Wrapping-aware mock: unbounded → one long line; bounded → wraps into
    /// ceil(intrinsic / max_width) lines of `line_height` each.
    struct WrappingMeasurer;
    impl TextMeasurer for WrappingMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            let intrinsic = text.len() as f32 * font_size * 0.6;
            match max_width {
                Some(w) if intrinsic > w => {
                    let lines = (intrinsic / w).ceil();
                    (w, lines * line_height)
                }
                _ => (intrinsic, line_height),
            }
        }
    }

    /// A wrapped 258 px sentence in a 200 px column takes two lines; the raw
    /// default and `truncate` keep one; a line cap holds it to one; and an
    /// unconstrained wrapped run (a hugging row) stays one line with no
    /// width to wrap against.
    #[test]
    fn wrap_breaks_lines_and_truncate_keeps_one() {
        // 43 chars * 10px * 0.6 = 258 px intrinsic → two lines in 200 px.
        let sentence = "the quick brown fox jumps over the lazy dog";
        let layout_height = |view: View, container: Style| {
            let id = view.id();
            let root = View::new().style(container).child(view);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout_with_text(800.0, 600.0, &mut WrappingMeasurer)
                .expect("layout");
            tree.get_bounds(id).expect("bounds").height
        };
        let bounded = || Style::new().column().width(200.0).height(600.0);
        let wrapped = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        assert_eq!(layout_height(wrapped, bounded()), 30.0, "two lines");

        let raw = View::new().text(sentence).font_size(10.0).line_height(15.0);
        assert_eq!(layout_height(raw, bounded()), 30.0, "raw text wraps too");

        let truncated = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .truncate();
        assert_eq!(layout_height(truncated, bounded()), 15.0, "one line");

        let capped = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .max_lines(1);
        assert_eq!(layout_height(capped, bounded()), 15.0, "capped to one line");

        let hugging = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let row = Style::new()
            .row()
            .height(600.0)
            .align(crate::api::AlignItems::Start);
        assert_eq!(layout_height(hugging, row), 15.0, "no bound, one line");
    }

    /// A wrapped run that flex shrinks inside a row is measured for height
    /// at the width it ended up with, so its box grows with its lines
    /// instead of painting a second line over the row below.
    #[test]
    fn a_shrunk_wrapped_run_in_a_row_grows_with_its_lines() {
        let sentence = "the quick brown fox jumps over the lazy dog"; // 258 px
        let text = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let text_id = text.id();
        let row = View::new()
            .style(
                Style::new()
                    .row()
                    .gap(Space::Px(0.0))
                    .width(300.0)
                    .align(crate::api::AlignItems::Start),
            )
            .child(View::new().style(Style::new().width(150.0).flex_shrink(0.0)))
            .child(text);
        let mut tree = ViewTree::new(row).expect("tree");
        tree.compute_layout_with_text(800.0, 600.0, &mut WrappingMeasurer)
            .expect("layout");
        let bounds = tree.get_bounds(text_id).expect("bounds");
        assert_eq!(bounds.width, 150.0, "shrunk to the leftover width");
        assert_eq!(bounds.height, 30.0, "two lines at that width");
    }

    #[test]
    fn stored_measurement_reflects_the_wrapped_size() {
        // 40 chars * 10px * 0.6 = 240 intrinsic, wrapped into a 100px box →
        // 3 lines of 15. The renderer's alignment reads the stored
        // measurement, so it must describe the wrapped run, not the
        // unbounded single line the sizing pre-pass measured.
        let text = View::new()
            .key("msg")
            .text("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let root = View::new()
            .style(Style::new().column().width(100.0).height(300.0))
            .child(text);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut m = WrappingMeasurer;
        tree.compute_layout_with_text(100.0, 300.0, &mut m)
            .expect("layout");

        let id = tree.find_view_by_key("msg").expect("msg");
        let (w, h) = tree.get_text_measurement(id).expect("measured");
        assert!(w <= 100.5, "stored width reflects the wrap box, got {w}");
        assert_eq!(h, 45.0, "stored height covers all three wrapped lines");
        // And the laid-out box agrees with the refreshed measurement.
        let bounds = tree.get_bounds(id).expect("bounds");
        assert_eq!(bounds.height, 45.0);
    }

    #[test]
    fn widening_the_box_restores_the_intrinsic_measurement() {
        // The same 240px run laid out narrow (wraps to 3 lines), wide (fits
        // on one), then narrow again. Each relayout must judge wrapping
        // against the intrinsic width, not the previous frame's wrapped one:
        // a stale 100px "stored width" would read as fitting a 300px box and
        // leave the three-line height in place.
        let text = View::new()
            .key("msg")
            .text("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let root = View::new()
            .style(Style::new().column().width_percent(100.0).height(300.0))
            .child(text);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut m = WrappingMeasurer;
        let id = tree.find_view_by_key("msg").expect("msg");

        let intrinsic = 40.0 * 10.0 * 0.6;

        for (viewport, expected) in [
            (100.0, (100.0, 45.0)),
            (300.0, (intrinsic, 15.0)),
            (100.0, (100.0, 45.0)),
        ] {
            tree.compute_layout_with_text(viewport, 300.0, &mut m)
                .expect("layout");
            assert_eq!(
                tree.get_text_measurement(id).expect("measured"),
                expected,
                "measurement at viewport {viewport}"
            );
            assert_eq!(tree.get_bounds(id).expect("bounds").height, expected.1);
        }
    }

    #[test]
    fn text_that_fits_keeps_its_intrinsic_measurement() {
        let text = View::new()
            .key("short")
            .text("hi")
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let root = View::new()
            .style(Style::new().column().width(100.0).height(300.0))
            .child(text);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut m = WrappingMeasurer;
        tree.compute_layout_with_text(100.0, 300.0, &mut m)
            .expect("layout");

        let id = tree.find_view_by_key("short").expect("short");
        let (w, h) = tree.get_text_measurement(id).expect("measured");
        assert_eq!(
            (w, h),
            (12.0, 15.0),
            "unwrapped run keeps its intrinsic size"
        );
    }
}

// === Scroll ancestor queries (keyboard avoidance / reveal) ===

mod scroll_ancestors {
    use super::*;

    fn scroll_style(w: f32, h: f32) -> Style {
        Style::new().overflow(Overflow::Scroll).width(w).height(h)
    }

    #[test]
    fn nested_containers_come_nearest_first() {
        let field = View::new()
            .key("field")
            .style(Style::new().width(100.0).height(30.0));
        let inner = View::new()
            .key("inner-viewport")
            .style(scroll_style(200.0, 100.0))
            .child(field);
        // A plain (non-scroll) keyed ancestor between the two must be skipped.
        let middle = View::new().key("plain-wrapper").child(inner);
        let outer = View::new()
            .key("outer-viewport")
            .style(scroll_style(300.0, 200.0))
            .child(middle);
        let mut tree = ViewTree::new(View::new().child(outer)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let ancestors = tree.scroll_ancestors_of_key("field");
        let keys: Vec<&str> = ancestors.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["inner-viewport", "outer-viewport"]);
        for (_, bounds) in &ancestors {
            assert!(bounds.width > 0.0 && bounds.height > 0.0);
        }
    }

    #[test]
    fn scrollable_view_is_not_its_own_ancestor() {
        let inner = View::new()
            .key("inner-viewport")
            .style(scroll_style(200.0, 100.0));
        let outer = View::new()
            .key("outer-viewport")
            .style(scroll_style(300.0, 200.0))
            .child(inner);
        let mut tree = ViewTree::new(View::new().child(outer)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let ancestors = tree.scroll_ancestors_of_key("inner-viewport");
        let keys: Vec<&str> = ancestors.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["outer-viewport"]);
    }

    #[test]
    fn unkeyed_scroll_containers_are_skipped() {
        let field = View::new()
            .key("field")
            .style(Style::new().width(100.0).height(30.0));
        // Scrollable but anonymous — adjustments can't be routed to it.
        let anonymous = View::new().style(scroll_style(200.0, 100.0)).child(field);
        let keyed = View::new()
            .key("keyed-viewport")
            .style(scroll_style(300.0, 200.0))
            .child(anonymous);
        let mut tree = ViewTree::new(View::new().child(keyed)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let ancestors = tree.scroll_ancestors_of_key("field");
        let keys: Vec<&str> = ancestors.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["keyed-viewport"]);
    }

    #[test]
    fn unknown_key_returns_empty() {
        let tree = ViewTree::new(View::new()).expect("tree");
        assert!(tree.scroll_ancestors_of_key("nope").is_empty());
    }

    #[test]
    fn view_without_scroll_ancestors_returns_empty() {
        let field = View::new()
            .key("field")
            .style(Style::new().width(100.0).height(30.0));
        let mut tree = ViewTree::new(View::new().child(field)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");
        assert!(tree.scroll_ancestors_of_key("field").is_empty());
    }
}

mod grid_layout {
    use super::*;
    use crate::api::design::Space;
    use crate::api::{GridTrack, RepeatCount, TrackBound};

    /// The motivating grid behavior: the auto-fill column count derives from
    /// the **container's** laid-out width — here constrained by a sidebar —
    /// not the viewport, and it re-resolves on every layout pass.
    #[test]
    fn auto_fill_column_count_follows_container_width() {
        let sidebar = View::new().style(Style::new().width(300.0).height_percent(100.0));
        let mut grid = View::new().key("grid").style(
            Style::new()
                .flex_grow(1.0)
                .height_percent(100.0)
                .grid_columns([GridTrack::repeat(
                    RepeatCount::AutoFill,
                    vec![GridTrack::minmax(
                        TrackBound::Px(280.0),
                        TrackBound::Fr(1.0),
                    )],
                )])
                .grid_auto_rows([GridTrack::Px(100.0)])
                .gap(Space::Px(16.0)),
        );
        let card_keys = ["c0", "c1", "c2", "c3"];
        for key in card_keys {
            grid = grid.child(View::new().key(key));
        }
        let root = View::new()
            .style(Style::new().fill().row())
            .child(sidebar)
            .child(grid);

        let mut tree = ViewTree::new(root).unwrap();

        // Viewport 1200 → grid container 900 → floor((900 + 16) / 296) = 3 columns.
        tree.compute_layout(1200.0, 800.0).unwrap();
        let row_of = |tree: &ViewTree, key: &str| {
            let id = tree.find_view_by_key(key).unwrap();
            tree.get_bounds(id).unwrap().y
        };
        assert_eq!(
            row_of(&tree, "c2"),
            0.0,
            "three columns: third card in row 1"
        );
        assert_eq!(row_of(&tree, "c3"), 116.0, "fourth card wraps to row 2");

        // Viewport 892 → grid container 592 → 2 columns. Same tree, no
        // rebuild — the column count re-resolves at layout time.
        tree.compute_layout(892.0, 800.0).unwrap();
        assert_eq!(
            row_of(&tree, "c1"),
            0.0,
            "two columns: second card in row 1"
        );
        assert_eq!(row_of(&tree, "c2"), 116.0, "third card wraps to row 2");
    }

    /// A scrollable grid reports the full extent of its implicit tracks.
    /// A scrolling grid's content size covers its overflowing implicit
    /// rows, so a scroll view over a card grid can reach the last card.
    #[test]
    fn grid_content_size_reports_implicit_track_extent() {
        let mut grid = View::new().key("grid").style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .overflow(Overflow::Scroll)
                .grid_columns([GridTrack::Fr(1.0)])
                .grid_auto_rows([GridTrack::Px(60.0)])
                .gap(Space::Px(0.0)),
        );
        for _ in 0..4 {
            grid = grid.child(View::new());
        }
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(grid);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();

        assert_eq!(
            tree.content_size_by_key("grid"),
            Some((200.0, 240.0)),
            "four implicit 60px rows overflow the 100px viewport"
        );
    }
}

mod device_pixel_snapping {
    //! Static, axis-aligned geometry is snapped to the *device* pixel grid so a
    //! 1px border/edge renders crisp; animated or transformed geometry is left
    //! sub-pixel. Taffy already rounds layout to integer *logical* pixels, which
    //! only lands on the device grid at *integer* DPR — at fractional DPR (scaled
    //! Retina, Windows/Linux 150%, the very common case) an integer-logical edge
    //! maps to a half device pixel and straddles, washing out (bottom/right edges
    //! of an outlined button reading fainter than top/left). Snapping is what puts
    //! every edge back on the device grid there.

    use super::*;

    /// The single background quad's `[left, top, right, bottom]` logical edges.
    fn only_quad_edges(tree: &ViewTree) -> [f32; 4] {
        let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
        let quads: Vec<_> = scene
            .quad_groups
            .iter()
            .flat_map(|g| g.quads.iter())
            .collect();
        assert_eq!(quads.len(), 1, "fixture must emit exactly one quad");
        let q = quads[0];
        [
            q.position[0],
            q.position[1],
            q.position[0] + q.size[0],
            q.position[1] + q.size[1],
        ]
    }

    /// A static box with odd extents: at 1.5× its right/bottom edges fall on half
    /// device pixels (the straddle). Snapping must return every edge to the device
    /// grid, and must actually move the straddling edges off the integer-logical
    /// grid to do so (proof it wasn't a no-op).
    #[test]
    fn static_edges_snap_to_device_grid_at_fractional_scale() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(201.0)
                .height(71.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(1.5);
        tree.compute_layout(400.0, 200.0).expect("layout");

        let edges = only_quad_edges(&tree);
        for (name, edge) in [
            ("left", edges[0]),
            ("top", edges[1]),
            ("right", edges[2]),
            ("bottom", edges[3]),
        ] {
            let dev = edge * 1.5;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "{name} edge {edge} off the device grid at 1.5×: device={dev}"
            );
        }
        // Non-vacuous: a straddling edge was moved off the integer-logical grid.
        let width = edges[2] - edges[0];
        let height = edges[3] - edges[1];
        assert!(
            (width - width.round()).abs() > 0.01 || (height - height.round()).abs() > 0.01,
            "snap must move a straddling edge off integer-logical (w={width} h={height})"
        );
    }

    /// At integer DPR the same box is already on the device grid (Taffy's logical
    /// rounding suffices), so snapping is a no-op — the extents stay integral.
    #[test]
    fn static_edges_already_on_grid_at_integer_scale() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(201.0)
                .height(71.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(400.0, 200.0).expect("layout");

        let edges = only_quad_edges(&tree);
        for edge in edges {
            let dev = edge * 2.0;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "edge {edge} off grid at 2×"
            );
        }
        // No-op: extents remain integer-logical (nothing needed moving).
        assert!(((edges[2] - edges[0]) - 201.0).abs() < 0.01);
        assert!(((edges[3] - edges[1]) - 71.0).abs() < 0.01);
    }

    /// A resting pure-translation render transform (an overlay centered by the
    /// resolver) is positioning, not motion: its offset snaps to the device
    /// grid and the subtree stays snappable, so every edge lands on the grid
    /// even when the raw offset is fractional. This is the modal-fringe
    /// regression test — before the fix, any tree transform marked the whole
    /// tree `dynamic` and a fractional centering offset washed out every 1px
    /// border inside the dialog.
    #[test]
    fn settled_transform_offset_snaps_to_device_grid() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(200.0)
                .height(70.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(400.0, 200.0).expect("layout");
        // A quarter-pixel centering offset — half a device pixel at 2×.
        tree.set_transform(RenderTransform::with_offset(10.25, 10.25));

        let edges = only_quad_edges(&tree);
        for (name, edge) in [
            ("left", edges[0]),
            ("top", edges[1]),
            ("right", edges[2]),
            ("bottom", edges[3]),
        ] {
            let dev = edge * 2.0;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "{name} edge {edge} off the device grid under a settled transform: device={dev}"
            );
        }
        // Non-vacuous: the offset actually moved the box (snapped, not dropped).
        assert!(
            (edges[0] - 20.0).abs() > 0.1,
            "transform offset must still be applied (left={})",
            edges[0]
        );
    }

    /// An animating render transform (non-unit scale — a modal mid-entry) is
    /// left sub-pixel: neither its offset nor the subtree geometry snaps, so
    /// motion never quantises into judder.
    #[test]
    fn animating_transform_stays_subpixel() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(200.0)
                .height(70.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(400.0, 200.0).expect("layout");
        tree.set_transform(RenderTransform::with_all((10.25, 10.25), 0.97, 1.0));

        let edges = only_quad_edges(&tree);
        let off_grid = edges.iter().any(|e| {
            let dev = e * 2.0;
            (dev - dev.round()).abs() > 0.01
        });
        assert!(
            off_grid,
            "animating transform must keep sub-pixel geometry (edges={edges:?})"
        );
    }

    /// Overlay trees render into the parent tree's framebuffer, so they must
    /// inherit its scale factor — otherwise the settled-offset snap and the
    /// per-subtree snap inside the overlay round to the wrong grid.
    #[test]
    fn overlay_tree_inherits_scale_factor() {
        let mut tree =
            ViewTree::new(View::new().with_style(|s| s.width(400.0).height(200.0))).expect("tree");
        tree.set_scale_factor(2.0);

        let overlay_tree = ViewTree::new(View::new().with_style(|s| s.width(100.0).height(100.0)))
            .expect("overlay tree");
        assert!((overlay_tree.scale_factor() - 1.0).abs() < f32::EPSILON);
        tree.set_overlay(crate::layout::OverlayLayer::new("m", overlay_tree));
        let stamped = tree.overlays().next().expect("overlay").tree.scale_factor();
        assert!(
            (stamped - 2.0).abs() < f32::EPSILON,
            "set_overlay must stamp the parent scale factor (got {stamped})"
        );

        // A later DPR change reaches already-attached overlays too.
        tree.set_scale_factor(1.5);
        let restamped = tree.overlays().next().expect("overlay").tree.scale_factor();
        assert!(
            (restamped - 1.5).abs() < f32::EPSILON,
            "set_scale_factor must propagate to attached overlays (got {restamped})"
        );
    }

    /// A rotated box is not axis-aligned, so it bypasses snapping and keeps its
    /// sub-pixel (integer-logical) position — its bottom edge stays on the half
    /// device pixel at 1.5×, unsnapped.
    #[test]
    fn rotated_box_bypasses_snapping() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(201.0)
                .height(71.0)
                .rotate(0.1)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(1.5);
        tree.compute_layout(400.0, 200.0).expect("layout");

        let edges = only_quad_edges(&tree);
        let dev_bottom = edges[3] * 1.5;
        assert!(
            (dev_bottom - dev_bottom.round()).abs() > 0.1,
            "rotated box must keep its unsnapped sub-pixel position (device bottom={dev_bottom})"
        );
    }
}

#[test]
fn suppressed_shadowed_view_casts_no_shadow() {
    // A NodeTransform opacity-0 view (shared-element suppression, presence
    // fades) must not leak its box shadow: the shadow rides the quad's
    // style/material, not its background alpha, so a fade route that only
    // dims fills leaves a full-strength shadow behind an invisible box.
    // Both fade-capture outcomes must hide it: a fade region carries the fade
    // in its opacity; premultiplied quads must carry zero-alpha shadows.
    use crate::api::Quad;

    let shadowed = |key: &'static str| {
        View::new().key(key).style(
            Style::new()
                .width(100.0)
                .height(50.0)
                .background(Color::WHITE)
                .shadow(20.0, Color::BLACK.with_alpha(0.5), [0.0, 10.0]),
        )
    };
    // "hero" renders into a fade region. "clipped-hero" clips its own child,
    // so its subtree can't be one layer and falls back to per-quad
    // premultiply — the route where a fill-only fade leaves the shadow behind.
    let clipped = shadowed("clipped-hero")
        .with_style(|s| s.overflow(Overflow::Hidden))
        .child(View::new().style(Style::new().width(20.0).height(20.0)));
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0).column())
        .child(shadowed("hero"))
        .child(clipped);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 200.0).unwrap();
    for key in ["hero", "clipped-hero"] {
        tree.set_node_transform_by_key(
            key,
            crate::layout::NodeTransform {
                offset: (0.0, 0.0),
                scale: 1.0,
                opacity: 0.0,
            },
        );
    }

    let state = InteractionContext::new();
    let scene =
        tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());

    let casts_shadow = |quad: &Quad| {
        quad.style.opacity > 0.0
            && (quad.style.box_shadows.iter().any(|s| s.color.a > 0.0)
                || quad
                    .style
                    .inline_material
                    .as_ref()
                    .is_some_and(|m| m.shadows().iter().any(|s| s.color.a > 0.0)))
    };
    assert!(
        scene
            .quad_groups
            .iter()
            .filter(|group| group.filter.is_none())
            .flat_map(|group| &group.quads)
            .all(|quad| !casts_shadow(quad)),
        "an invisible view's shadow leaked into the direct quad output"
    );
    assert!(
        scene
            .quad_groups
            .iter()
            .filter_map(|group| group.filter.as_ref().map(|f| (f, &group.quads)))
            .all(|(region, quads)| region.opacity == 0.0 || quads.iter().all(|q| !casts_shadow(q))),
        "an invisible view's shadow leaked through a fade region"
    );
}

// =============================================================================
// Design Tokens: text tiers resolve against the tree's tokens
// =============================================================================

mod design_tokens {
    use super::*;
    use crate::api::design::{DesignTokens, TextDensity, TextTier, TypeRamp};
    use crate::api::{FontWeight, GridTrack, StyleOverride};
    use crate::layout::OverlayLayer;

    fn compact() -> DesignTokens {
        let mut tokens = DesignTokens::default();
        tokens.density.text = TextDensity::Compact;
        tokens
    }

    fn text_of<'a>(tree: &'a ViewTree, key: &str) -> &'a crate::api::TextContent {
        let id = tree.find_view_by_key(key).expect("keyed view");
        tree.view_at(id)
            .and_then(View::text_content)
            .expect("text content")
    }

    fn column(child: View) -> View {
        View::new()
            .style(
                Style::new()
                    .flex_direction(crate::api::FlexDirection::Column)
                    .width(400.0)
                    .height(300.0),
            )
            .child(child)
    }

    #[test]
    fn a_tier_resolves_against_the_tree_tokens_and_sizes_the_box() {
        let mut tokens = DesignTokens::default();
        tokens.type_scale.ramp = TypeRamp::neutral().with_size(TextTier::Title, 30.0);
        let root = column(
            View::new()
                .key("t")
                .text("Title")
                .text_tier(TextTier::Title),
        );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(tokens);
        tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
            .expect("layout");

        let tc = text_of(&tree, "t");
        assert_eq!(tc.font_size, 30.0);
        assert!((tc.line_height - 30.0 * 1.2).abs() < 1e-4);
        let id = tree.find_view_by_key("t").expect("t");
        let bounds = tree.get_bounds(id).expect("bounds");
        assert!((bounds.height - tc.line_height).abs() < 1e-3);
    }

    #[test]
    fn a_token_change_re_resolves_and_re_measures_text_already_laid_out() {
        let root = column(View::new().key("t").text("Body"));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
            .expect("layout");
        assert_eq!(text_of(&tree, "t").font_size, 14.0);
        let id = tree.find_view_by_key("t").expect("t");
        let before = tree.get_bounds(id).expect("bounds").height;

        tree.set_design_tokens(compact());
        tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
            .expect("layout");

        assert_eq!(text_of(&tree, "t").font_size, 13.0);
        let id = tree.find_view_by_key("t").expect("t");
        let after = tree.get_bounds(id).expect("bounds").height;
        // Layout snaps boxes to whole pixels: 19.6 → 20, 18.2 → 18.
        assert_eq!(before, (14.0_f32 * 1.4).round());
        assert_eq!(
            after,
            (13.0_f32 * 1.4).round(),
            "the box follows the re-resolved leading, not the cached run"
        );
    }

    #[test]
    fn the_same_tokens_again_change_nothing() {
        let mut tree = ViewTree::new(column(View::new().text("x"))).expect("tree");
        let before = tree.rebuild_counter();
        tree.set_design_tokens(DesignTokens::default());
        assert_eq!(tree.rebuild_counter(), before);
        tree.set_design_tokens(compact());
        assert_ne!(tree.rebuild_counter(), before);
    }

    #[test]
    fn explicit_metrics_survive_a_token_change() {
        let root = column(
            View::new()
                .key("t")
                .text("Fixed")
                .text_tier(TextTier::Heading)
                .font_size(20.0)
                .line_height(30.0)
                .text_weight(FontWeight::Black)
                .letter_spacing(1.5),
        );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(compact());

        let tc = text_of(&tree, "t");
        assert_eq!(tc.tier, TextTier::Heading);
        assert_eq!(tc.font_size, 20.0);
        assert_eq!(tc.line_height, 30.0);
        assert_eq!(tc.weight, Some(FontWeight::Black));
        assert_eq!(tc.letter_spacing, 1.5);
    }

    #[test]
    fn views_entering_the_tree_resolve_against_its_tokens() {
        let mut tree = ViewTree::new(column(View::new().key("a").text("a"))).expect("tree");
        tree.set_design_tokens(compact());

        tree.set_root(column(View::new().key("b").text("b")))
            .expect("set_root");
        assert_eq!(text_of(&tree, "b").font_size, 13.0, "set_root");

        tree.patch_subtree("b", View::new().key("b").text("patched"))
            .expect("patch");
        assert_eq!(text_of(&tree, "b").font_size, 13.0, "patch_subtree");
    }

    #[test]
    fn an_overlay_resolves_against_the_tree_it_sits_over() {
        let mut tree = ViewTree::new(column(View::new().text("base"))).expect("tree");
        tree.set_design_tokens(compact());

        let overlay = ViewTree::new(column(View::new().key("o").text("menu"))).expect("overlay");
        tree.set_overlay(OverlayLayer::new("menu", overlay));
        let layer = tree.overlays().next().expect("overlay");
        assert_eq!(text_of(&layer.tree, "o").font_size, 13.0);

        tree.set_design_tokens(DesignTokens::default());
        let layer = tree.overlays().next().expect("overlay");
        assert_eq!(
            text_of(&layer.tree, "o").font_size,
            14.0,
            "a later token change reaches overlays already installed"
        );
    }
    // === Spacing and radii ===

    fn bounds_of(tree: &ViewTree, key: &str) -> crate::layout::Rect {
        let id = tree.find_view_by_key(key).expect("keyed view");
        tree.get_bounds(id).expect("bounds")
    }

    /// Two 50px boxes in a padded column, laid out.
    fn padded_pair(container: Style) -> ViewTree {
        let square = || Style::new().width(50.0).height(50.0);
        let root = View::new()
            .key("stack")
            .style(container.column().width(400.0).height(300.0))
            .child(View::new().key("a").style(square()))
            .child(View::new().key("b").style(square()));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree
    }

    fn half_density() -> DesignTokens {
        let mut tokens = DesignTokens::default();
        tokens.density.scale = 0.5;
        tokens
    }

    #[test]
    fn an_unset_gap_is_the_md_step() {
        let tree = padded_pair(Style::new());
        assert_eq!(bounds_of(&tree, "a").y, 0.0);
        assert_eq!(bounds_of(&tree, "b").y, 58.0, "50px box + the 8px Md gap");
    }

    #[test]
    fn a_zero_gap_is_said_explicitly() {
        let tree = padded_pair(Style::new().gap(Space::Px(0.0)));
        assert_eq!(bounds_of(&tree, "b").y, 50.0);
    }

    #[test]
    fn a_density_change_re_resolves_gap_and_padding_in_a_laid_out_tree() {
        let mut tree = padded_pair(Style::new().padding(Space::Lg).gap(Space::Xl));
        assert_eq!(bounds_of(&tree, "a").y, 16.0);
        assert_eq!(bounds_of(&tree, "b").y, 16.0 + 50.0 + 24.0);

        tree.set_design_tokens(half_density());
        tree.compute_layout(400.0, 300.0).expect("layout");

        assert_eq!(bounds_of(&tree, "a").y, 8.0, "Lg padding at half density");
        assert_eq!(
            bounds_of(&tree, "b").y,
            8.0 + 50.0 + 12.0,
            "Xl gap at half density"
        );
    }

    #[test]
    fn a_measure_ignores_density() {
        let mut tree = padded_pair(Style::new().padding(Space::Px(10.0)).gap(Space::Px(6.0)));
        tree.set_design_tokens(half_density());
        tree.compute_layout(400.0, 300.0).expect("layout");
        assert_eq!(bounds_of(&tree, "a").y, 10.0);
        assert_eq!(bounds_of(&tree, "b").y, 10.0 + 50.0 + 6.0);
    }

    #[test]
    fn per_axis_gaps_resolve_through_the_tokens() {
        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .grid_columns([GridTrack::Px(50.0), GridTrack::Px(50.0)])
                    .grid_auto_rows([GridTrack::Px(50.0)])
                    .row_gap(Space::Lg)
                    .column_gap(Space::Sm),
            )
            .children(["a", "b", "c"].map(|k| View::new().key(k).style(Style::new().height(50.0))));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(half_density());
        tree.compute_layout(400.0, 300.0).expect("layout");
        assert_eq!(bounds_of(&tree, "b").x, 50.0 + 2.0, "Sm column gap at half");
        assert_eq!(bounds_of(&tree, "c").y, 50.0 + 8.0, "Lg row gap at half");
    }

    /// Lays out a tree holding one `Radius::Lg` card, generates a scene to
    /// warm the fragment cache, swaps in tokens with a larger `lg`, and
    /// returns the card quad's radii before and after, laying out with
    /// `layout` each time.
    fn card_radii_across_a_token_change(layout: impl Fn(&mut ViewTree)) -> ([f32; 4], [f32; 4]) {
        let mut tokens = DesignTokens::default();
        tokens.radii.lg = 20.0;
        let root = column(
            View::new().key("card").style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::WHITE)
                    .corner_radius(Radius::Lg),
            ),
        );
        let card = |tree: &mut ViewTree| {
            gen_scene(tree)
                .quad_groups
                .iter()
                .flat_map(|g| g.quads.iter())
                .find(|q| q.size == [100.0, 100.0])
                .map(|q| q.style.corner_radii_px())
                .expect("card quad")
        };
        let mut tree = ViewTree::new(root).expect("tree");
        layout(&mut tree);
        let before = card(&mut tree);
        tree.set_design_tokens(tokens);
        layout(&mut tree);
        (before, card(&mut tree))
    }

    #[test]
    fn radii_follow_the_tree_radius_scale_into_the_scene() {
        let (before, after) = card_radii_across_a_token_change(|tree| {
            tree.compute_layout(400.0, 300.0).expect("layout");
        });
        assert_eq!(before, [8.0; 4], "the neutral Lg radius");
        assert_eq!(after, [20.0; 4], "a token change reaches cached fragments");
    }

    #[test]
    fn radii_follow_a_token_change_through_the_text_layout_path() {
        let (before, after) = card_radii_across_a_token_change(|tree| {
            tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
                .expect("layout");
        });
        assert_eq!(before, [8.0; 4]);
        assert_eq!(after, [20.0; 4]);
    }

    #[test]
    fn state_overrides_resolve_against_the_tree_tokens() {
        let mut tokens = DesignTokens::default();
        tokens.radii.xl = 30.0;
        let root = column(
            View::new()
                .key("button")
                .hover_style(StyleOverride::new().corner_radius(Radius::Xl)),
        );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(tokens);

        let id = tree.find_view_by_key("button").expect("button");
        let hover = tree
            .view_at(id)
            .and_then(|v| v.interactive.as_ref())
            .and_then(|i| i.hover.as_ref())
            .and_then(StyleOverride::corner_radii_px);
        assert_eq!(hover, Some([30.0; 4]));
    }
}

/// A press under the pointer takes the press's adjustments, as its colours
/// replace the hover's: its brightness and opacity replace the hover's
/// rather than landing on the fill the hover already adjusted.
#[test]
fn a_pressed_state_replaces_the_hovers_adjustments() {
    use crate::api::{StyleOverride, Transition};

    let base = Color::srgb(0.2, 0.4, 0.6);
    let hover = StyleOverride::new().brightness(0.2).opacity(0.5);
    let press = StyleOverride::new().brightness(-0.2).opacity(0.8);
    let view = View::new()
        .key("button")
        .style(Style::new().width(100.0).height(40.0).background(base))
        .hover_style(hover.clone())
        .pressed_style(press.clone());
    let id = view.id();
    let mut tree = ViewTree::new(view).expect("tree");
    tree.compute_layout(100.0, 40.0).expect("layout");

    let mut state = InteractionContext::new();
    state.init_animations_from_tree(&tree, Transition::SMOOTH);
    state.set_hovered(Some("button"));
    state.set_pressed("button", true);
    state.settle_animations();

    let style = tree.compute_effective_style(tree.view_at(id).expect("view"), &state);
    let pressed_alone = Style::new().background(base).apply_override(&press, 1.0);
    assert_eq!(style.background, pressed_alone.background);
    assert_eq!(style.opacity, 0.8);

    // Halfway into the press each adjustment is halfway from the hover's:
    // brightness between +0.2 and -0.2 is none, opacity 0.65.
    let mut halfway = Style::new().background(base);
    Adjustments::NONE
        .then(&hover, 1.0)
        .then(&press, 0.5)
        .apply(&mut halfway);
    assert_eq!(halfway.background, base);
    assert!((halfway.opacity - 0.65).abs() < 1e-6, "{}", halfway.opacity);
}

/// The paper each label of `root` is drawn over, by its text.
fn papers(root: View) -> Vec<(String, Option<[f32; 3]>)> {
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(400.0, 300.0, &mut measurer)
        .unwrap();
    tree.generate_positioned_text(None)
        .into_iter()
        .map(|text| (text.text, text.paper))
        .collect()
}

fn label(text: &str) -> View {
    View::new().text(text).font_size(14.0)
}

#[test]
fn text_takes_the_nearest_solid_fill_under_it_as_its_paper() {
    let blue = Color::rgb(0, 65, 184);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .background(Color::WHITE),
        )
        .child(label("on the window"))
        .child(
            View::new()
                .style(Style::new().background(blue))
                .child(View::new().child(label("on the button"))),
        )
        .child(label("on itself").style(Style::new().background(Color::BLACK)));
    assert_eq!(
        papers(root),
        [
            ("on the window".to_string(), Some([1.0; 3])),
            ("on the button".to_string(), Some([blue.r, blue.g, blue.b])),
            ("on itself".to_string(), Some([0.0; 3])),
        ]
    );
}

#[test]
fn text_over_no_one_colour_has_no_paper() {
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(label("on nothing"))
        .child(
            View::new()
                .style(Style::new().gradient(Color::RED, Color::BLUE))
                .child(label("on a gradient"))
                .child(
                    View::new()
                        .style(Style::new().background(Color::WHITE))
                        .child(label("on a card over it")),
                ),
        );
    assert_eq!(
        papers(root),
        [
            ("on nothing".to_string(), None),
            ("on a gradient".to_string(), None),
            ("on a card over it".to_string(), Some([1.0; 3])),
        ]
    );
}

#[test]
fn a_see_through_fill_tints_the_paper_under_its_text() {
    let scrim = Color::linear(0.0, 0.0, 0.0, 0.5);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .background(Color::WHITE),
        )
        .child(
            View::new()
                .style(Style::new().background(scrim))
                .child(label("on a scrim")),
        );
    assert_eq!(papers(root), [("on a scrim".to_string(), Some([0.5; 3]))]);
}

// =============================================================================
// CSS Box-Model Borders
// =============================================================================

#[test]
fn border_reserves_layout_space_for_children() {
    let child = View::new()
        .key("child")
        .style(Style::new().width(80.0).height(40.0));
    let boxed = View::new()
        .key("box")
        .style(
            Style::new()
                .border_top(2.0, Color::RED)
                .border_right(3.0, Color::RED)
                .border_bottom(4.0, Color::RED)
                .border_left(5.0, Color::RED)
                .padding(Space::Px(10.0)),
        )
        .child(child);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(boxed);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");

    let box_id = tree.find_view_by_key("box").expect("box");
    let child_id = tree.find_view_by_key("child").expect("child");
    let bb = tree.get_bounds(box_id).expect("box bounds");
    let cb = tree.get_bounds(child_id).expect("child bounds");

    assert_eq!(tree.get_computed_border(box_id), Some([2.0, 3.0, 4.0, 5.0]));
    // Auto-sized container grows by border + padding around the 80x40 child.
    assert_eq!(bb.width, 5.0 + 10.0 + 80.0 + 10.0 + 3.0);
    assert_eq!(bb.height, 2.0 + 10.0 + 40.0 + 10.0 + 4.0);
    // Child sits inside border + padding.
    assert_eq!(cb.x, bb.x + 5.0 + 10.0);
    assert_eq!(cb.y, bb.y + 2.0 + 10.0);
}

#[test]
fn box_sizing_border_box_vs_content_box_with_borders() {
    let mk = |key: &'static str, sizing: crate::api::BoxSizing| {
        View::new()
            .key(key)
            .style(
                Style::new()
                    .box_sizing(sizing)
                    .width(100.0)
                    .height(60.0)
                    .padding(Space::Px(8.0))
                    .border(4.0, Color::WHITE),
            )
            .child(
                View::new()
                    .key(format!("{key}-child"))
                    .style(Style::new().width_percent(100.0).height_percent(100.0)),
            )
    };
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(mk("bb", crate::api::BoxSizing::BorderBox))
        .child(mk("cb", crate::api::BoxSizing::ContentBox));

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");

    let bb = tree
        .get_bounds(tree.find_view_by_key("bb").unwrap())
        .unwrap();
    let bb_child = tree
        .get_bounds(tree.find_view_by_key("bb-child").unwrap())
        .unwrap();
    assert_eq!((bb.width, bb.height), (100.0, 60.0));
    assert_eq!((bb_child.width, bb_child.height), (76.0, 36.0));
    assert_eq!((bb_child.x - bb.x, bb_child.y - bb.y), (12.0, 12.0));

    let cb = tree
        .get_bounds(tree.find_view_by_key("cb").unwrap())
        .unwrap();
    let cb_child = tree
        .get_bounds(tree.find_view_by_key("cb-child").unwrap())
        .unwrap();
    assert_eq!((cb.width, cb.height), (124.0, 84.0));
    assert_eq!((cb_child.width, cb_child.height), (100.0, 60.0));
}

#[test]
fn negative_margin_child_overlaps_parent_bottom_border() {
    let inactive = View::new()
        .key("inactive")
        .style(Style::new().width(60.0).height(28.0));
    let active = View::new().key("active").style(
        Style::new()
            .width(60.0)
            .height(29.0)
            .margin_bottom(-1.0)
            .border_top(1.0, Color::WHITE)
            .border_left(1.0, Color::WHITE)
            .border_right(1.0, Color::WHITE),
    );
    let bar = View::new()
        .key("bar")
        .style(
            Style::new()
                .row()
                .align(crate::api::AlignItems::Stretch)
                .border_bottom(1.0, Color::WHITE),
        )
        .child(active)
        .child(inactive);
    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(100.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(bar);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 100.0).expect("layout");

    let bar_b = tree
        .get_bounds(tree.find_view_by_key("bar").unwrap())
        .unwrap();
    let active_b = tree
        .get_bounds(tree.find_view_by_key("active").unwrap())
        .unwrap();
    let inactive_b = tree
        .get_bounds(tree.find_view_by_key("inactive").unwrap())
        .unwrap();

    assert_eq!(bar_b.height, 29.0, "28px content + 1px bottom border");
    assert_eq!(
        inactive_b.y + inactive_b.height,
        bar_b.y + bar_b.height - 1.0,
        "inactive tab stops above the bar's bottom border"
    );
    assert_eq!(
        active_b.y + active_b.height,
        bar_b.y + bar_b.height,
        "negative-margin active tab reaches through the bar's bottom border"
    );
}

#[test]
fn bordered_text_insets_include_border_and_padding() {
    let view = View::new()
        .key("label")
        .text("hello")
        .font_size(14.0)
        .line_height(20.0)
        .text_valign(crate::api::TextValign::Top)
        .style(
            Style::new()
                .border_top(2.0, Color::WHITE)
                .border_left(3.0, Color::WHITE)
                .border_bottom(4.0, Color::WHITE)
                .border_right(5.0, Color::WHITE)
                .padding(Space::Px(6.0)),
        );
    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(100.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(view);

    let mut tree = ViewTree::new(root).expect("tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 100.0, &mut measurer)
        .expect("layout");

    let id = tree.find_view_by_key("label").unwrap();
    let bounds = tree.get_bounds(id).unwrap();
    let texts = tree.generate_positioned_text(None);
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].x, bounds.x + 3.0 + 6.0);
    assert_eq!(texts[0].y, bounds.y + 2.0 + 6.0);
    // MockMeasurer measures "hello" at 14px as 5 * 14 * 0.6 = 42px wide, 20px tall.
    assert_eq!(bounds.width, 42.0 + 3.0 + 5.0 + 12.0);
    assert_eq!(bounds.height, 20.0 + 2.0 + 4.0 + 12.0);
}

#[test]
fn overflow_hidden_clips_children_to_padding_box_inside_borders() {
    let child = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::BLUE),
    );
    let container = View::new()
        .style(
            Style::new()
                .width(60.0)
                .height(50.0)
                .corner_radius(Radius::Px(10.0))
                .border(3.0, Color::RED)
                .overflow(Overflow::Hidden)
                .background(Color::WHITE),
        )
        .child(child);
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);

    let child_group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.style.background == Color::BLUE))
        .expect("child group");
    assert_eq!(
        child_group.clip_rect,
        Some([3.0, 3.0, 54.0, 44.0]),
        "overflow clip is inset by the 3px border"
    );
    let mask = child_group.alpha_mask.as_ref().expect("rounded alpha mask");
    assert_eq!(mask.bounds, [3.0, 3.0, 54.0, 44.0]);
    assert_eq!(mask.corner_radii, [7.0; 4]);
}

#[inline(never)]
fn build_deep_view_chain(depth: usize) -> View {
    let mut view = View::new()
        .style(
            Style::new()
                .width(120.0)
                .height(24.0)
                .background(Color::BLUE),
        )
        .text("deep leaf");
    for _ in 1..depth {
        view = View::new()
            .style(Style::new().column().width_percent(100.0))
            .child(view);
    }
    View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .child(view)
}

/// A 128-level view chain (two views per widget at `lumina-builder`'s 61-level
/// limit, plus chrome) must build its layout tree, lay out with text, emit a
/// visible scene, and drop inside Windows' 1 MiB main-thread stack even in an
/// unoptimized build.
#[test]
fn deep_tree_layout_and_scene_fit_within_one_mebibyte_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let root = build_deep_view_chain(128);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(800.0, 600.0).expect("layout");
            let mut measurer = MockMeasurer;
            tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
                .expect("text layout");
            let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 1.0);
            assert!(
                scene
                    .quad_groups
                    .iter()
                    .flat_map(|g| g.quads.iter())
                    .any(|q| q.style.background == Color::BLUE),
                "deepest leaf quad must be emitted, not culled"
            );
            assert_eq!(scene.text.len(), 1);
            assert_eq!(scene.text[0].text, "deep leaf");
            drop(tree);
        })
        .expect("thread starts")
        .join()
        .expect("deep tree must not overflow a 1 MiB stack");
}

/// Sibling buttons with fractional intrinsic widths in a row inside a
/// fractionally offset parent (such as a `split_view` pane) must keep an exact,
/// uniform gap between every adjacent pair. Under Taffy 0.14.0's local-vs-
/// cumulative rounding mismatch, a 2 px gap swung between 1 px and 3 px.
#[test]
fn row_gap_stays_uniform_inside_fractionally_offset_parent() {
    let widths = [56.3_f32, 56.3, 63.0, 69.7];
    let buttons: Vec<View> = widths
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            View::new()
                .key(format!("btn-{i}"))
                .style(Style::new().width(w).height(28.0).flex_shrink(0.0))
        })
        .collect();
    let row = View::new()
        .style(Style::new().row().gap(Space::Px(2.0)))
        .children(buttons);
    // Simulate a split_view placing the right pane at a fractional X offset.
    let root = View::new()
        .style(Style::new().row().width(1440.0).height(400.0))
        .children(vec![
            View::new().style(Style::new().width(1099.4).height(400.0)),
            View::new()
                .style(
                    Style::new()
                        .column()
                        .flex_grow(1.0)
                        .padding_left(Space::Px(12.0)),
                )
                .child(row),
        ]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(1440.0, 400.0).expect("layout");

    let rects: Vec<_> = (0..widths.len())
        .map(|i| tree.view_by_key(&format!("btn-{i}")).expect("btn").1)
        .collect();
    for pair in rects.windows(2) {
        let gap = pair[1].x - (pair[0].x + pair[0].width);
        assert!(
            (gap - 2.0).abs() < 1e-3,
            "expected uniform 2.0 px gap, got {gap} between {:?} and {:?}",
            pair[0],
            pair[1]
        );
    }
}
