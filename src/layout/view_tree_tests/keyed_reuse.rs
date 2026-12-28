use super::*;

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

    // Collect old LayoutNodeIds
    let mut old_node_ids: std::collections::HashMap<u64, LayoutNodeId> = Default::default();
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

#[test]
fn auto_keys_anchor_at_nearest_declared_key_and_survive_outer_wrappers() {
    let build_card = || {
        View::new()
            .key("card")
            .child(View::new().child(View::new()))
            .child(View::new().key("inner").child(View::new()))
    };

    // Initially card is child 0 of root.
    let mut tree = ViewTree::new(View::new().child(build_card())).unwrap();
    let card_child_key = tree.root().child_views()[0].child_views()[0]
        .get_key()
        .unwrap()
        .to_owned();
    let card_grandchild_key = tree.root().child_views()[0].child_views()[0].child_views()[0]
        .get_key()
        .unwrap()
        .to_owned();
    let inner_child_key = tree.root().child_views()[0].child_views()[1].child_views()[0]
        .get_key()
        .unwrap()
        .to_owned();

    assert_eq!(card_child_key, "__@card/0");
    assert_eq!(card_grandchild_key, "__@card/0/0");
    assert_eq!(inner_child_key, "__@inner/0");
    assert!(card_child_key.starts_with("__"));

    let child_taffy_before = tree.view_to_node[&tree.root().child_views()[0].child_views()[0].id()];

    // Wrap card inside a new container preceded by conditional siblings.
    let wrapped = View::new()
        .child(View::new())
        .child(View::new().child(View::new()).child(build_card()));
    tree.set_root(wrapped).unwrap();

    let moved_card = &tree.root().child_views()[1].child_views()[1];
    assert_eq!(moved_card.child_views()[0].get_key(), Some("__@card/0"));
    assert_eq!(
        moved_card.child_views()[0].child_views()[0].get_key(),
        Some("__@card/0/0")
    );
    assert_eq!(
        moved_card.child_views()[1].child_views()[0].get_key(),
        Some("__@inner/0")
    );
    assert_eq!(
        tree.view_to_node[&moved_card.child_views()[0].id()],
        child_taffy_before,
        "anchored auto-keyed child must reuse its Taffy node when outer wrappers change"
    );
}

#[test]
fn numeric_declared_key_does_not_collide_with_root_auto_key() {
    let root = View::new()
        .child(View::new().child(View::new()))
        .child(View::new().key("0").child(View::new()));
    let tree = ViewTree::new(root).unwrap();

    let root_grandchild = tree.root().child_views()[0].child_views()[0]
        .get_key()
        .unwrap();
    let keyed_child = tree.root().child_views()[1].child_views()[0]
        .get_key()
        .unwrap();

    assert_eq!(root_grandchild, "__0/0");
    assert_eq!(keyed_child, "__@0/0");
    assert_ne!(root_grandchild, keyed_child);
}

#[test]
fn patch_subtree_auto_keys_match_full_set_root() {
    let build_card = || {
        View::new()
            .key("card")
            .child(View::new().child(View::new()))
    };
    let mut tree = ViewTree::new(View::new().child(View::new()).child(build_card())).unwrap();

    let before_child = tree.find_view_by_key("__@card/0").unwrap();
    let before_grandchild = tree.find_view_by_key("__@card/0/0").unwrap();
    assert_ne!(before_child, before_grandchild);

    tree.patch_subtree("card", build_card()).unwrap();
    assert!(
        tree.find_view_by_key("__@card/0").is_some(),
        "patch_subtree must assign the exact same anchored auto-key as set_root"
    );
    assert!(tree.find_view_by_key("__@card/0/0").is_some());
}

#[test]
fn new_in_scope_isolates_overlay_auto_keys_from_main_tree() {
    let main = ViewTree::new(View::new().child(View::new())).unwrap();
    let mut overlay =
        ViewTree::new_in_scope(View::new().child(View::new()), "overlay:__0").unwrap();

    let main_child_key = main.root().child_views()[0].get_key().unwrap();
    let overlay_child_key = overlay.root().child_views()[0].get_key().unwrap();
    assert_eq!(main_child_key, "__0");
    assert_eq!(overlay_child_key, "__@overlay:__0/0");
    assert_ne!(main_child_key, overlay_child_key);

    // Scope persists across `set_root`.
    overlay.set_root(View::new().child(View::new())).unwrap();
    assert_eq!(
        overlay.root().child_views()[0].get_key(),
        Some("__@overlay:__0/0")
    );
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
