use super::*;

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
    // Viewport 100 tall, content 600, factor 0.5 → each vertical margin
    // wants 50px but is clamped to the content that exists on that side.
    // The horizontal axis can't scroll → zero coverage.
    let margin = 100.0 * crate::compositor::content_layer::DEFAULT_OVERSCAN_FACTOR;

    // Top of the list: nothing above, a full margin below.
    let mut tree = overscan_tree();
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, 0.0, 0.0, margin]);

    // Mid-list: full margins both ways.
    let mut tree = overscan_tree();
    tree.set_scroll_offset_by_key("scroller", 0.0, -250.0);
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, margin, 0.0, margin]);

    // Bottom of the list (offset -500 shows rows [500, 600)): a full margin
    // above, nothing below.
    let mut tree = overscan_tree();
    tree.set_scroll_offset_by_key("scroller", 0.0, -500.0);
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, margin, 0.0, 0.0]);

    // Near the top (offset -30): only 30px of content exists above.
    let mut tree = overscan_tree();
    tree.set_scroll_offset_by_key("scroller", 0.0, -30.0);
    let info = scroller_info(&mut tree);
    assert_eq!(info.overscan, [0.0, 30.0, 0.0, margin]);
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
    let margin = 100.0 * crate::compositor::content_layer::DEFAULT_OVERSCAN_FACTOR;
    let group_clip = scene
        .quad_groups
        .iter()
        .find(|g| g.scroll_container_key.as_deref() == Some("scroller"))
        .and_then(|g| g.clip_rect)
        .expect("scroll group has a clip");
    assert_eq!(group_clip, [0.0, 0.0, 200.0, 100.0 + margin]);

    // The info's blit window stays the visible viewport.
    let info = scene
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "scroller")
        .unwrap();
    assert_eq!(info.clip, [0.0, 0.0, 200.0, 100.0]);
    assert_eq!(info.overscan, [0.0, 0.0, 0.0, margin]);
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

#[test]
fn nested_cached_scroll_clip_tracks_outer_viewport_when_walked_and_skipped() {
    use std::collections::HashSet;

    // Outer viewport: y=50..250 (height=200), overscan extends up to 200px beyond.
    // Inner viewport sits inside a bordered Overflow::Hidden wrapper at y=170..290
    // (straddling outer's bottom at y=250 initially).
    let inner = View::new()
        .key("inner")
        .style(
            Style::new()
                .width(160.0)
                .height(118.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(600.0)
                    .background(Color::BLUE),
            ),
        );
    let inner_wrap = View::new()
        .key("inner-wrap")
        .style(
            Style::new()
                .width(162.0)
                .height(120.0)
                .column()
                .border(1.0, Color::WHITE)
                .overflow(Overflow::Hidden),
        )
        .child(inner);
    let top_spacer = View::new().style(Style::new().width(200.0).height(120.0));
    let bottom_spacer = View::new().style(Style::new().width(200.0).height(400.0));
    let outer = View::new()
        .key("outer")
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(vec![top_spacer, inner_wrap, bottom_spacer]);
    let header = View::new().style(Style::new().width(200.0).height(50.0));
    let root = View::new()
        .style(Style::new().width(200.0).height(300.0).column())
        .children(vec![header, outer]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 300.0).unwrap();
    let state = InteractionContext::new();
    let both_cached: HashSet<String> = ["outer", "inner"].into_iter().map(String::from).collect();

    // 1. Initially straddling outer's bottom edge (y=170..290 vs outer y=50..250):
    //    inner clip must stop at y=250 (height=79 after 1px top border), never bleed to 290.
    let walked = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    let skipped = tree.generate_clipped_scene_with_cache(&state, 1.0, &both_cached);
    let w_inner = walked
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("walked inner");
    let s_inner = skipped
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("skipped inner");
    assert_eq!(w_inner.clip, [1.0, 171.0, 160.0, 79.0]);
    assert_eq!(s_inner.clip, w_inner.clip);

    // 2. Scroll outer down 160px so inner straddles outer's top edge (y=10..130 vs outer y=50..250):
    //    inner clip must start at y=50, never bleed into the header above y=50.
    tree.set_scroll_offset_by_key("outer", 0.0, -160.0);
    let walked = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    let skipped = tree.generate_clipped_scene_with_cache(&state, 1.0, &both_cached);
    let w_inner = walked
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("walked inner");
    let s_inner = skipped
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("skipped inner");
    assert_eq!(w_inner.clip, [1.0, 50.0, 160.0, 79.0]);
    assert_eq!(s_inner.clip, w_inner.clip);

    // 3. Scroll outer down 280px so inner is completely above outer's viewport (y=-110..10),
    //    still within outer's 200px top overscan: walked inner clip must collapse to height 0.
    tree.set_scroll_offset_by_key("outer", 0.0, -280.0);
    let walked = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    if let Some(w_inner) = walked.scroll_containers.iter().find(|sc| sc.key == "inner") {
        assert_eq!(
            w_inner.clip[3], 0.0,
            "off-viewport nested scroll container inside outer overscan must have empty clip, got {:?}",
            w_inner.clip
        );
    }
}

#[test]
fn three_level_nested_cached_scroll_collects_innermost_when_ancestors_skipped() {
    use std::collections::HashSet;

    let inner = View::new()
        .key("inner")
        .style(
            Style::new()
                .width(120.0)
                .height(80.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(120.0)
                    .height(400.0)
                    .background(Color::BLUE),
            ),
        );
    let middle = View::new()
        .key("middle")
        .style(
            Style::new()
                .width(160.0)
                .height(60.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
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
        .child(middle);
    let root = View::new()
        .style(Style::new().width(200.0).height(100.0))
        .child(outer);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    let state = InteractionContext::new();

    let all_cached: HashSet<String> = ["outer", "middle", "inner"]
        .into_iter()
        .map(String::from)
        .collect();
    let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &all_cached);
    let innermost = scene
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("3-level nested cached scroll container must be collected when outer+middle skip");
    assert_eq!(innermost.clip, [0.0, 0.0, 120.0, 60.0]);
}

#[test]
fn scene_cache_never_stores_partial_fragment_when_descendant_scroll_skipped() {
    use std::collections::HashSet;

    let inner = View::new()
        .key("inner")
        .style(
            Style::new()
                .width(160.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(400.0)
                    .background(Color::GREEN),
            ),
        );
    let wrapper = View::new()
        .key("wrapper")
        .style(
            Style::new()
                .width(180.0)
                .height(120.0)
                .background(Color::RED),
        )
        .child(inner);
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(wrapper);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();
    let state = InteractionContext::new();

    // Frame 1: `wrapper` walks while `inner` is served from RTT (`cached_scroll_keys`).
    let inner_cached: HashSet<String> = std::iter::once("inner".to_string()).collect();
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &inner_cached);

    // Frame 2: `cached_scroll_keys` is empty (e.g. global bypass) without dirtying `wrapper`.
    // `wrapper` must NOT replay an incomplete fragment missing `inner`'s quads.
    let full_scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    let inner_quads: usize = full_scene
        .quad_groups
        .iter()
        .filter(|g| g.scroll_container_key.as_deref() == Some("inner"))
        .map(|g| g.quads.len())
        .sum();
    assert_eq!(
        inner_quads, 1,
        "inner scroll content must not vanish after a prior frame cached its ancestor while inner skipped"
    );
}

#[test]
fn scene_cache_replay_misses_when_descendant_scroll_alpha_advances() {
    use std::collections::HashSet;

    let inner = View::new()
        .key("inner")
        .style(
            Style::new()
                .width(160.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(400.0)
                    .background(Color::BLUE),
            ),
        );
    let wrapper = View::new()
        .key("wrapper")
        .style(Style::new().width(180.0).height(120.0))
        .child(inner);
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(wrapper);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();
    let state = InteractionContext::new();

    // Seed an existing scroll entry at -10, then start interpolation to -50.
    tree.set_scroll_offset_by_key("inner", 0.0, -10.0);
    tree.tick_scroll_offsets();
    tree.set_scroll_offset_current_by_key("inner", 0.0, -50.0);

    // Sub-tick render frame 1 at alpha=0.25 (populates `wrapper`'s SceneCache fragment
    // with `inner` at offset -20 and clears dirty keys).
    let scene_a = tree.generate_clipped_scene_with_cache(&state, 0.25, &HashSet::new());
    let off_a = scene_a
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("inner at 0.25")
        .offset;
    assert!((off_a.1 - (-20.0)).abs() < 1e-3);

    // Sub-tick render frame 2 at alpha=0.75 before the next physics tick:
    // `inner` is now in `cached_scroll_keys` (so `stale_scrolled` won't dirty `wrapper`),
    // yet `wrapper` must not replay the stale -20 offset from alpha=0.25.
    let inner_cached: HashSet<String> = std::iter::once("inner".to_string()).collect();
    let scene_b = tree.generate_clipped_scene_with_cache(&state, 0.75, &inner_cached);
    let off_b = scene_b
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "inner")
        .expect("inner at 0.75")
        .offset;
    assert!(
        (off_b.1 - (-40.0)).abs() < 1e-3,
        "expected interpolated offset -40.0 at alpha=0.75, got {:?}",
        off_b
    );
}

/// Switching an ancestor's `Style::text_color` (e.g. `app_root` flipping between
/// dark and light themes) must immediately update clean keyed descendant labels
/// that inherit text color, even inside material-backed panels whose `paper` is
/// `None` in both themes.
#[test]
fn scene_cache_invalidates_keyed_label_when_ancestor_text_color_changes() {
    use crate::Material;

    let build_tree = |root_text_color: Color, border_color: Color| {
        let card = View::new()
            .key("card")
            .style(
                Style::new().width(240.0).height(80.0).with_material(
                    Material::new()
                        .corner_smoothing(0.6)
                        .border(1.0, border_color),
                ),
            )
            .child(
                View::new()
                    .key("card-label")
                    .style(Style::new().width(200.0).height(24.0))
                    .text("Primary label"),
            );
        View::new()
            .key("app-root")
            .style(
                Style::new()
                    .width(300.0)
                    .height(120.0)
                    .text_color(root_text_color),
            )
            .child(card)
    };

    let mut tree = ViewTree::new(build_tree(Color::WHITE, Color::srgb(0.2, 0.2, 0.2)))
        .expect("build dark tree");
    tree.compute_layout(300.0, 120.0).unwrap();
    let state = InteractionContext::new();

    // Frame 1 (dark mode): populates SceneCache for `card-label` with WHITE text
    // and `paper == None` (due to `card`'s inline material).
    let dark_scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    let dark_label = dark_scene
        .text
        .iter()
        .find(|t| t.text == "Primary label")
        .expect("dark label emitted");
    assert_eq!(dark_label.color, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(dark_label.paper, None);

    // Frame 2 (light mode): `app-root`'s inherited `text_color` flips to BLACK,
    // `card`'s border changes, and `card-label` itself has identical style/text.
    tree.set_root(build_tree(Color::BLACK, Color::srgb(0.8, 0.8, 0.8)))
        .expect("switch to light tree");
    tree.compute_layout(300.0, 120.0).unwrap();

    let light_scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    let light_label = light_scene
        .text
        .iter()
        .find(|t| t.text == "Primary label")
        .expect("light label emitted");
    assert_eq!(
        light_label.color,
        [0.0, 0.0, 0.0, 1.0],
        "clean keyed label must not replay stale inherited text color after theme switch"
    );
}

/// A nested `scroll_view`'s scrollbar chrome marked `exclude_from_scroll_cache(true)`
/// must:
/// 1. Render in the main pass (`scroll_container_key == None`) clipped to `outer`'s
///    live visible viewport, on both fresh and cached-skip walks of `outer`.
/// 2. Track `outer`'s live scroll offset and `inner-thumb`'s scroll offset while
///    `outer` and `inner` are both skipped via `cached_scroll_keys`.
/// 3. Never mark `outer` non-quiescent on `NodeTransform` fades or hover interactions,
///    and never advance `outer`'s `content_epoch` on out-of-flow `patch_subtree`.
#[test]
fn exclude_from_scroll_cache_decouples_nested_scrollbar_from_outer_cache() {
    use crate::api::Position;
    use crate::layout::NodeTransform;

    let make_bars = |with_bar: bool| {
        let mut bars = View::new().key("inner-bars").style(
            Style::new()
                .position(Position::Absolute)
                .top(0.0)
                .left(0.0)
                .right(0.0)
                .bottom(0.0)
                .exclude_from_scroll_cache(true),
        );
        if with_bar {
            let thumb_holder = View::new()
                .key("inner-thumb-holder")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .right(2.0)
                        .top(2.0)
                        .width(6.0)
                        .height(30.0),
                )
                .child(
                    View::new().key("inner-thumb-quad").style(
                        Style::new()
                            .width_percent(100.0)
                            .height_percent(100.0)
                            .background(Color::srgb(0.8, 0.85, 0.95)),
                    ),
                );
            let bar = View::new()
                .key("inner-bar")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .right(0.0)
                        .top(0.0)
                        .width(10.0)
                        .height(100.0)
                        .z_index(10.0),
                )
                .child(thumb_holder);
            bars = bars.child(bar);
        }
        bars
    };

    let inner = View::new()
        .key("inner")
        .style(
            Style::new()
                .width(180.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().key("inner-content").style(
                Style::new()
                    .width(180.0)
                    .height(500.0)
                    .background(Color::srgb(0.1, 0.2, 0.3)),
            ),
        );

    let inner_wrap = View::new()
        .key("inner-wrap")
        .style(
            Style::new()
                .position(Position::Relative)
                .width(180.0)
                .height(100.0)
                .overflow(Overflow::Hidden),
        )
        .children(vec![inner, make_bars(true)]);

    let outer = View::new()
        .key("outer")
        .style(
            Style::new()
                .width(200.0)
                .height(160.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new()
                .key("outer-body")
                .style(Style::new().width(200.0).height(400.0).column())
                .children(vec![
                    View::new().key("outer-spacer").style(
                        Style::new()
                            .width(200.0)
                            .height(40.0)
                            .background(Color::srgb(0.2, 0.2, 0.2)),
                    ),
                    inner_wrap,
                ]),
        );

    let root = View::new()
        .key("root")
        .style(Style::new().width(200.0).height(160.0))
        .child(outer);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 160.0).unwrap();
    let mut state = InteractionContext::new();

    // Ancestry check: excluded chrome does not bake into `outer`, while normal
    // content like `outer-spacer` does.
    assert!(tree.key_bakes_into_scroll_container("outer-spacer", "outer"));
    assert!(!tree.key_bakes_into_scroll_container("inner-bars", "outer"));
    assert!(!tree.key_bakes_into_scroll_container("inner-bar", "outer"));
    assert!(!tree.key_bakes_into_scroll_container("inner-thumb-holder", "outer"));

    // Frame 1 (fresh walk): thumb renders in main pass (`scroll_container_key == None`)
    // at z = 10.0, y = 40 (spacer) + 2 (top) = 42, clipped to outer [0, 0, 200, 160].
    let fresh = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    fn find_thumb(
        scene: &crate::layout::SceneOutput,
    ) -> (Option<[f32; 4]>, Option<f32>, crate::api::Quad) {
        scene
            .quad_groups
            .iter()
            .filter(|g| g.scroll_container_key.is_none())
            .flat_map(|g| {
                let fade_op = g.filter.as_ref().map(|f| f.opacity);
                g.quads
                    .iter()
                    .map(move |q| (g.clip_rect, fade_op, q.clone()))
            })
            .find(|(_, _, q)| (q.position[2] - 10.0).abs() < 1e-3 && (q.size[0] - 6.0).abs() < 1e-3)
            .expect("main-pass scrollbar thumb emitted")
    }
    let (fresh_clip, _, fresh_thumb) = find_thumb(&fresh);
    assert!((fresh_thumb.position[1] - 42.0).abs() < 1e-3);
    assert_eq!(fresh_clip, Some([0.0, 40.0, 180.0, 100.0]));

    // Frame 2: inner scrolls + thumb shifts by +25px + bar fades to 0.6 + hover on bar.
    // `outer` must remain quiescent!
    tree.set_scroll_offset_by_key("inner", 0.0, -80.0);
    tree.set_scroll_offset_by_key("inner-thumb-holder", 0.0, 25.0);
    assert!(tree.set_node_transform_by_key(
        "inner-bar",
        NodeTransform {
            opacity: 0.6,
            ..NodeTransform::default()
        }
    ));
    state.set_hovered(Some("inner-bar"));

    let quiescence = tree.content_cache_quiescence(&state);
    assert!(
        tree.is_scroll_container_quiescent("outer", &quiescence, &state),
        "inner scrollbar fade/hover must not mark outer cached scroll container non-quiescent"
    );

    // Frame 2 scene with BOTH `outer` and `inner` skipped via `cached_scroll_keys`:
    // thumb still emits in main pass at y = 42 + 25 = 67 with alpha ~0.6, and both
    // ScrollContainerInfos are collected.
    let both_cached: HashSet<String> = ["outer", "inner"].into_iter().map(String::from).collect();
    let skipped = tree.generate_clipped_scene_with_cache(&state, 1.0, &both_cached);
    assert!(skipped.scroll_containers.iter().any(|sc| sc.key == "outer"));
    assert!(skipped.scroll_containers.iter().any(|sc| sc.key == "inner"));
    let (_, skipped_layer_op, skipped_thumb) = find_thumb(&skipped);
    assert!(
        (skipped_thumb.position[1] - 67.0).abs() < 1e-3,
        "thumb should shift +25px while outer is skipped, got {}",
        skipped_thumb.position[1]
    );
    let effective_opacity = skipped_thumb.style.opacity * skipped_layer_op.unwrap_or(1.0);
    assert!(
        (effective_opacity - 0.6).abs() < 1e-3,
        "bar NodeTransform opacity should apply while outer is skipped, got {effective_opacity} (quad={}, layer={skipped_layer_op:?})",
        skipped_thumb.style.opacity
    );

    // Frame 3: `outer` scrolls by -20px while still cached; thumb tracks outer scroll
    // cleanly to y = 67 - 20 = 47.
    tree.set_scroll_offset_by_key("outer", 0.0, -20.0);
    let scrolled_outer = tree.generate_clipped_scene_with_cache(&state, 1.0, &both_cached);
    let (_, _, outer_moved_thumb) = find_thumb(&scrolled_outer);
    assert!(
        (outer_moved_thumb.position[1] - 47.0).abs() < 1e-3,
        "thumb must track outer scroll offset while outer is skipped, got {}",
        outer_moved_thumb.position[1]
    );

    // Frame 4: out-of-flow `patch_subtree` on `inner-bars` (hiding/showing bar)
    // must NOT advance `outer`'s content epoch.
    let outer_epoch_before = tree.content_epoch_for_key("outer");
    tree.patch_subtree("inner-bars", make_bars(false))
        .expect("patch inner-bars hidden");
    assert_eq!(
        tree.content_epoch_for_key("outer"),
        outer_epoch_before,
        "patching excluded absolute scrollbar overlay must not invalidate outer content epoch"
    );
    tree.patch_subtree("inner-bars", make_bars(true))
        .expect("patch inner-bars shown");
    assert_eq!(
        tree.content_epoch_for_key("outer"),
        outer_epoch_before,
        "re-showing excluded absolute scrollbar overlay must not invalidate outer content epoch"
    );
}

#[test]
fn double_rebuild_before_render_evicts_stale_scene_fragment() {
    let make = |color: Color| {
        View::new()
            .key("root")
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("card")
                    .style(Style::new().width(200.0).height(100.0).background(color)),
            )
    };

    let mut tree = ViewTree::new(make(Color::RED)).expect("tree");
    tree.compute_layout(200.0, 100.0).expect("layout 1");
    let frame1 = gen_scene(&mut tree);
    assert_eq!(frame1.quad_groups[0].quads[0].style.background, Color::RED);

    // Two rebuilds with the new content before any scene generation runs:
    // the second `begin_rebuild` clears `dirty_keys`, so the stale RED fragment
    // must already have been evicted when rebuild #1 dirtied it.
    tree.set_root(make(Color::BLUE)).expect("set_root 1");
    tree.set_root(make(Color::BLUE)).expect("set_root 2");
    tree.compute_layout(200.0, 100.0).expect("layout 2");
    let frame2 = gen_scene(&mut tree);
    assert_eq!(
        frame2.quad_groups[0].quads[0].style.background,
        Color::BLUE,
        "stale fragment from before the first rebuild must never replay after a second rebuild"
    );
}

#[test]
fn scene_cache_never_stores_partial_fragment_when_replayed_child_skips_scroll() {
    use std::collections::HashSet;

    let make_layers = |bg: Color| {
        View::new()
            .key("layers")
            .style(Style::new().width(180.0).height(60.0).background(bg))
    };

    let palette_scroll = View::new()
        .key("palette-scroll")
        .style(
            Style::new()
                .width(180.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(
            View::new().text("Widget").font_size(14.0).style(
                Style::new()
                    .width(180.0)
                    .height(240.0)
                    .background(Color::GREEN),
            ),
        );
    let palette = View::new()
        .key("palette")
        .style(Style::new().width(180.0).height(100.0))
        .child(palette_scroll);
    let left_sidebar = View::new()
        .key("left-sidebar")
        .style(Style::new().width(180.0).height(160.0).column())
        .child(make_layers(Color::RED))
        .child(palette);
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(left_sidebar);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).expect("layout 1");
    let state = InteractionContext::new();

    // Frame 1: full walk warms complete SceneCache fragments for `left-sidebar`,
    // `palette`, and `palette-scroll`.
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());

    // Frame 2: sibling `layers` patches (dirtying `left-sidebar` while `palette`
    // stays clean), and `palette-scroll` is served from ContentLayerCache.
    // `palette` replays from SceneCache and omits `palette-scroll`'s quads/text;
    // `left-sidebar` must NOT cache a partial fragment missing `palette-scroll`.
    tree.patch_subtree("layers", make_layers(Color::BLUE))
        .expect("patch layers");
    tree.compute_layout(200.0, 200.0).expect("layout 2");
    let palette_cached: HashSet<String> = std::iter::once("palette-scroll".to_string()).collect();
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &palette_cached);

    // Frame 3: global cache bypass (`cached_scroll_keys` empty, e.g. an unrelated
    // Inspector size animation) while `left-sidebar` is clean. `palette-scroll`
    // must emit both its quad and its text.
    let full_scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    let palette_quads: usize = full_scene
        .quad_groups
        .iter()
        .filter(|g| g.scroll_container_key.as_deref() == Some("palette-scroll"))
        .map(|g| g.quads.len())
        .sum();
    let palette_text: usize = full_scene
        .text
        .iter()
        .filter(|t| t.scroll_container_key.as_deref() == Some("palette-scroll"))
        .count();
    assert_eq!(
        palette_quads, 1,
        "palette scroll quads must not vanish when an ancestor walked while a replayed child skipped a cached scroll container"
    );
    assert_eq!(
        palette_text, 1,
        "palette scroll text must not vanish when an ancestor walked while a replayed child skipped a cached scroll container"
    );
}

#[test]
fn scene_cache_replay_prelowers_pure_quads_and_matches_fresh_lowering() {
    let build = |spacer_h: f32| {
        View::new()
            .key("root")
            .style(Style::new().width(300.0).height(300.0).column())
            .child(
                View::new().key("spacer").style(
                    Style::new()
                        .width(300.0)
                        .height(spacer_h)
                        .background(Color::RED),
                ),
            )
            .child(
                View::new()
                    .key("card")
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(80.0)
                            .background(Color::BLUE)
                            .corner_radius(Radius::Px(8.0)),
                    )
                    .child(
                        View::new().key("badge").style(
                            Style::new()
                                .width(60.0)
                                .height(24.0)
                                .background(Color::GREEN)
                                .shadow(6.0, Color::BLACK, [0.0, 2.0]),
                        ),
                    ),
            )
    };

    let mut tree = ViewTree::new(build(20.0)).expect("tree");
    tree.compute_layout(300.0, 300.0).expect("layout 1");
    let state = InteractionContext::new();

    // Frame 1 warms SceneCache for `card` (pure) and `badge` (shadowed).
    let _ = tree.generate_clipped_scene(&state, 1.0);

    // Frame 2 repaints `spacer` at the same height (20 px) so `root` re-walks
    // while `card` stays clean at the same position and replays from SceneCache,
    // populating `group.prelowered` for the pure `card` quad and leaving `None`
    // for the shadowed `badge` quad.
    tree.patch_subtree(
        "spacer",
        View::new().key("spacer").style(
            Style::new()
                .width(300.0)
                .height(20.0)
                .background(Color::WHITE),
        ),
    )
    .expect("patch spacer");
    tree.compute_layout(300.0, 300.0).expect("layout 2");

    let scene = tree.generate_clipped_scene(&state, 1.0);
    let mut found_card_prelowered = false;
    let mut found_badge_unlowered = false;
    for group in &scene.quad_groups {
        if !group.prelowered.is_empty() {
            assert_eq!(group.prelowered.len(), group.quads.len());
            for (quad, pre) in group.quads.iter().zip(&group.prelowered) {
                if quad.size == [200.0, 80.0] {
                    let inst = pre.expect("replayed pure card quad must be pre-lowered");
                    assert_eq!(inst, quad.to_instance_for_test());
                    assert!((inst.position[1] - 20.0).abs() < 0.01);
                    found_card_prelowered = true;
                } else if quad.size == [60.0, 24.0] {
                    assert!(
                        pre.is_none(),
                        "shadowed badge quad requires material registry lowering"
                    );
                    found_badge_unlowered = true;
                }
            }
        }
    }
    assert!(found_card_prelowered, "expected pre-lowered card quad");
    assert!(found_badge_unlowered, "expected un-prelowered badge quad");
}

#[test]
fn scene_cache_invalidates_keyed_child_when_ancestor_typography_changes() {
    let build = |font_size: f32| {
        View::new()
            .key("root")
            .style(Style::new().width(240.0).height(80.0).font_size(font_size))
            .child(
                View::new()
                    .key("label")
                    .style(Style::new().width(200.0).height(40.0))
                    .text("Status"),
            )
    };

    let mut tree = ViewTree::new(build(12.0)).expect("tree");
    tree.compute_layout(240.0, 80.0).expect("layout 1");
    let state = InteractionContext::new();
    let scene1 = tree.generate_clipped_scene(&state, 1.0);
    assert_eq!(scene1.text.len(), 1);
    assert!((scene1.text[0].font_size - 12.0).abs() < 1e-4);

    // Change only the ancestor's inherited font_size; keyed child stays identical.
    tree.set_root(build(18.0)).expect("set_root");
    tree.compute_layout(240.0, 80.0).expect("layout 2");
    let scene2 = tree.generate_clipped_scene(&state, 1.0);
    assert_eq!(scene2.text.len(), 1);
    assert!(
        (scene2.text[0].font_size - 18.0).abs() < 1e-4,
        "cached child must re-emit at 18px after ancestor typography change, got {}",
        scene2.text[0].font_size
    );
}

#[test]
fn scene_cache_invalidates_keyed_child_when_ancestor_z_index_changes() {
    let build = |window_z: f32| {
        View::new()
            .key("desktop")
            .style(Style::new().width(400.0).height(300.0))
            .child(
                View::new()
                    .key("window")
                    .style(
                        Style::new()
                            .position(crate::api::Position::Absolute)
                            .left(20.0)
                            .top(20.0)
                            .width(200.0)
                            .height(160.0)
                            .z_index(window_z)
                            .column(),
                    )
                    .child(
                        View::new()
                            .key("window-body")
                            .style(
                                Style::new()
                                    .width(200.0)
                                    .height(120.0)
                                    .z_index(1.0)
                                    .background(Color::BLUE),
                            )
                            .text("Viewport"),
                    ),
            )
    };

    let mut tree = ViewTree::new(build(40.0)).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout 1");
    let state = InteractionContext::new();
    let scene1 = tree.generate_clipped_scene(&state, 1.0);
    assert_eq!(scene1.quad_groups.len(), 1);
    assert_eq!(scene1.quad_groups[0].quads.len(), 1);
    assert!((scene1.quad_groups[0].quads[0].position[2] - 41.0).abs() < 1e-4);
    assert_eq!(scene1.text.len(), 1);
    assert!((scene1.text[0].z_index - 41.0).abs() < 1e-4);

    // Demote only the ancestor window's z_index; `window-body` stays identical.
    tree.set_root(build(20.0)).expect("set_root");
    tree.compute_layout(400.0, 300.0).expect("layout 2");
    let scene2 = tree.generate_clipped_scene(&state, 1.0);
    assert_eq!(scene2.quad_groups.len(), 1);
    assert_eq!(scene2.quad_groups[0].quads.len(), 1);
    assert!(
        (scene2.quad_groups[0].quads[0].position[2] - 21.0).abs() < 1e-4,
        "cached child quad must re-emit at z=21 after ancestor demotion, got {}",
        scene2.quad_groups[0].quads[0].position[2]
    );
    if let Some(Some(lowered)) = scene2.quad_groups[0].prelowered.first() {
        assert!(
            (lowered.position[2] - 21.0).abs() < 1e-4,
            "prelowered quad instance must also update to z=21, got {}",
            lowered.position[2]
        );
    }
    assert_eq!(scene2.text.len(), 1);
    assert!(
        (scene2.text[0].z_index - 21.0).abs() < 1e-4,
        "cached child text must re-emit at z=21 after ancestor demotion, got {}",
        scene2.text[0].z_index
    );
}
