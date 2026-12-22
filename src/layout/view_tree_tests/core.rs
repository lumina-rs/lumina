use super::*;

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

#[test]
fn filter_records_explicit_ancestor_clip_and_inlines_descendant_scroll_cache() {
    use crate::api::design::Radius;
    use crate::api::{Color, Filter, Overflow, Style, View};
    use crate::layout::FilterAncestorClip;

    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(200.0)
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .width(240.0)
                        .height(160.0)
                        .background(Color::WHITE)
                        .corner_radius(Radius::Px(16.0))
                        .overflow(Overflow::Hidden)
                        .filter(Filter::Grayscale(1.0)),
                )
                .child(
                    View::new()
                        .key("inner-scroller")
                        .style(
                            Style::new()
                                .width(200.0)
                                .height(100.0)
                                .overflow(Overflow::Scroll)
                                .cache_scroll_content(true),
                        )
                        .child(
                            View::new()
                                .style(
                                    Style::new()
                                        .width(180.0)
                                        .height(60.0)
                                        .background(Color::rgb(220, 60, 60)),
                                )
                                .child(View::new().text("Inside scroll")),
                        ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 200.0).unwrap();
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 1.0);

    let filtered: Vec<_> = scene
        .quad_groups
        .iter()
        .filter(|g| g.filter.is_some())
        .collect();
    assert!(
        filtered.len() >= 2,
        "filtered container with inner rounded mask + inner scroll clip produces multiple member groups"
    );
    let region = filtered[0].filter.as_ref().unwrap();
    assert_eq!(
        region.ancestor_clip,
        FilterAncestorClip::Explicit {
            clip_rect: Some([0.0, 0.0, 300.0, 200.0]),
            alpha_mask: None,
        },
        "ancestor_clip captures the outer clipping parent, not the filtered node's own inner clip"
    );
    assert!(
        filtered
            .iter()
            .all(|g| g.filter.as_ref().map(|f| f.identity()) == Some(region.identity())),
        "all member groups share the same FilterRegion identity"
    );
    assert!(
        filtered.iter().all(|g| g.scroll_container_key.is_none()),
        "descendant cache_scroll_content must stay inline inside the filter layer RTT"
    );
    assert!(
        scene.scroll_containers.is_empty(),
        "descendant scroll container inside a filter must not register a separate scroll RTT"
    );
    let label = scene
        .text
        .iter()
        .find(|t| t.text == "Inside scroll")
        .expect("filtered text emitted");
    assert_eq!(label.filter_layer, Some(region.identity()));
    assert_eq!(label.scroll_container_key, None);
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
    assert!(!main_quad.style.is_outline_only());

    // The outline is a clone of the element: same box, marked outline-only,
    // carrying the band's width and colour. The band itself is painted by the
    // shader outside the element's SDF, so the quad is not grown.
    assert_eq!(outline_quad.size, main_quad.size);
    assert_eq!(outline_quad.position[..2], main_quad.position[..2]);
    assert!(outline_quad.style.is_outline_only());
    assert_eq!(outline_quad.style.outline_width_val(), 2.0);
    assert_eq!(outline_quad.style.outline_color_val(), Color::BLUE);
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
    assert!(outline_quad.style.is_outline_only());
    assert_eq!(outline_quad.style.corner_radii_px(), [8.0; 4]);
    assert_eq!(outline_quad.style.outline_offset_val(), 4.0);
    assert_eq!(outline_quad.style.outline_width_val(), 2.0);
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
    assert!(quads[0].style.is_outline_only());
    assert_eq!(quads[0].style.background.alpha(), 0.0);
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
            .find(|q| !q.style.is_outline_only())
            .expect("main quad");
        assert_eq!(
            main.style.border_edges()[3],
            Some((2.0, Color::WHITE)),
            "{walk}: left border stays on the main quad"
        );
    }
}
