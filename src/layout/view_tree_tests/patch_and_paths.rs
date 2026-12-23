use super::*;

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
        scale: 1.0,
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
