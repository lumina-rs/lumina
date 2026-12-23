use super::*;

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
            close(bg.linear_r(), hover_bg.linear_r())
                && close(bg.linear_g(), hover_bg.linear_g())
                && close(bg.linear_b(), hover_bg.linear_b())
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
fn text_measurement_cache_retains_across_unmount_and_evicts_past_limit() {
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

    // Mount workspace mode A with 3 keyed text views.
    let mode_a = || {
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .child(View::new().key("a-1").text("Alpha").font_size(14.0))
            .child(View::new().key("a-2").text("Beta").font_size(14.0))
            .child(View::new().key("a-3").text("Gamma").font_size(14.0))
    };

    let mut tree = ViewTree::new(mode_a()).expect("failed to create tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.text_measurement_cache.len(), 3);

    // Switch to workspace mode B — mode A's entries stay warm in the retained budget.
    let mode_b = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().key("b-1").text("Delta").font_size(14.0));
    tree.set_root(mode_b).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.text_measurement_cache.len(), 4);

    // Switch back to mode A: all 3 runs hit the retained cache with 0 measurements.
    measurer.count.store(0, Ordering::Relaxed);
    tree.set_root(mode_a()).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(
        measurer.count.load(Ordering::Relaxed),
        0,
        "switching back to a recently unmounted subtree must reuse warm text measurements"
    );

    // Drive inactive entries past TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES
    // across two rebuilds and verify oldest inactive entries are evicted.
    let cap = crate::layout::view_tree::TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES;
    let mut big_old = View::new().style(Style::new().width(800.0).height(600.0));
    for i in 0..cap + 64 {
        big_old = big_old.child(
            View::new()
                .key(format!("old-{i}"))
                .text(format!("Item {i}"))
                .font_size(14.0),
        );
    }
    tree.set_root(big_old).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.text_measurement_cache.len() >= cap + 64,
        "active views are never evicted even past the inactive retention cap"
    );

    // Replace with a single new active view: inactive entries are trimmed to `cap`
    // and the oldest keys ("a-1", "b-1") are evicted before newer "old-*" entries.
    let final_root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(View::new().key("fresh").text("Fresh").font_size(14.0));
    tree.set_root(final_root).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(
        tree.text_measurement_cache.len(),
        1 + cap,
        "inactive entries must be bounded to TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES"
    );
    assert!(
        !tree.text_measurement_cache.contains_key("b-1"),
        "oldest inactive entry should be evicted first"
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
        scale: 1.0,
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
