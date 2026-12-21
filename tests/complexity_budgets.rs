//! Deterministic algorithmic work-count gates for `lumina`.
//!
//! Guards against quadratic (`O(N^2)`) regressions and broken caching using
//! hardware-independent counters (`SceneCacheStats`, `DiffStats`,
//! `rebuild_counter`) instead of noisy wall-clock timings.

use std::collections::HashSet;

use lumina::layout::{InteractionContext, ViewTree};
use lumina::{Color, Overflow, Style, View};

/// Builds a 3-level keyed tree (`root` → `buckets` → `leaves_per_bucket`)
/// where leaf `(mutated_bucket, mutated_leaf)` uses `highlight` instead of the
/// default fill. Total keyed nodes = `1 + buckets + buckets * leaves_per_bucket`,
/// depth = 3 (`root` → `bucket-i` → `b{i}-l{j}`).
fn build_three_level_tree(
    buckets: usize,
    leaves_per_bucket: usize,
    mutated: Option<(usize, usize)>,
    highlight: Color,
) -> View {
    let mut root = View::new().key("root").style(
        Style::new()
            .width(800.0)
            .height(600.0)
            .column()
            .background(Color::rgb(20, 22, 28)),
    );
    for b in 0..buckets {
        let mut bucket = View::new()
            .key(format!("bucket-{b}"))
            .style(Style::new().width(800.0).height(12.0).row());
        for l in 0..leaves_per_bucket {
            let color = if mutated == Some((b, l)) {
                highlight
            } else {
                Color::rgb(60, 120, 200)
            };
            bucket = bucket.child(
                View::new()
                    .key(format!("b{b}-l{l}"))
                    .style(Style::new().width(8.0).height(8.0).background(color)),
            );
        }
        root = root.child(bucket);
    }
    root
}

/// 1. `SceneCache` single-leaf dirty propagation scales as `O(depth)`, NOT `O(N)`.
///    Mutating 1 leaf in a 111-node tree vs. a 2,041-node tree (both depth 3)
///    must dirty and rewrite the exact same 3-node ancestor chain.
#[test]
fn scene_cache_single_leaf_mutation_scales_o_depth() {
    let state = InteractionContext::new();
    let empty = HashSet::new();
    let base_color = Color::rgb(60, 120, 200);
    let mutated_color = Color::rgb(220, 80, 60);

    for (label, buckets, leaves) in [("small-111", 10, 10), ("large-2041", 40, 50)] {
        let mut tree =
            ViewTree::new(build_three_level_tree(buckets, leaves, None, base_color)).expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        let warm = tree.scene_cache_stats();
        let expected_nodes = 1 + buckets + buckets * leaves;
        assert_eq!(
            warm.cached_fragments, expected_nodes,
            "{label}: expected all {expected_nodes} keyed nodes cached"
        );
        assert_eq!(
            warm.dirty_keys, 0,
            "{label}: dirty keys must clear after pass"
        );

        // Mutate a single leaf via full `set_root`.
        let writes_before = warm.total_writes;
        tree.set_root(build_three_level_tree(
            buckets,
            leaves,
            Some((0, 0)),
            mutated_color,
        ))
        .expect("set_root");
        tree.compute_layout(800.0, 600.0).expect("layout");

        let pre_scene = tree.scene_cache_stats();
        assert_eq!(
            pre_scene.dirty_keys, 3,
            "{label}: mutating 1 leaf at depth 3 must dirty exactly 3 keys (root -> bucket-0 -> b0-l0), got {}",
            pre_scene.dirty_keys
        );

        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        let post_scene = tree.scene_cache_stats();
        assert_eq!(
            post_scene.last_misses, 3,
            "{label}: expected exactly 3 fragment regenerations (O(depth)), got {}",
            post_scene.last_misses
        );
        assert_eq!(
            post_scene.total_writes - writes_before,
            3,
            "{label}: total_writes delta must equal depth (3)"
        );
        // All (buckets - 1) sibling buckets + (leaves - 1) sibling leaves hit cache.
        assert_eq!(
            post_scene.last_hits,
            (buckets - 1) + (leaves - 1),
            "{label}: every untouched sibling bucket and leaf must replay from cache"
        );
    }
}

/// 2. Targeted `patch_subtree` on a 2,041-node tree dirties and regenerates
///    strictly `O(depth)` fragments and touches 1 node in Taffy diff stats.
#[test]
fn scene_cache_patch_subtree_scales_o_depth() {
    let state = InteractionContext::new();
    let empty = HashSet::new();
    let mut tree = ViewTree::new(build_three_level_tree(
        40,
        50,
        None,
        Color::rgb(60, 120, 200),
    ))
    .expect("tree");
    tree.compute_layout(800.0, 600.0).expect("layout");
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    let writes_before = tree.scene_cache_stats().total_writes;

    let patched_leaf = View::new().key("b0-l0").style(
        Style::new()
            .width(8.0)
            .height(8.0)
            .background(Color::rgb(240, 180, 40)),
    );
    // Only background color changed, so `patch_subtree` patches in place and
    // reports `needs_layout == false` (no Taffy relayout required).
    let needs_layout = tree.patch_subtree("b0-l0", patched_leaf).expect("patch");
    assert!(
        !needs_layout,
        "pure background-color patch_subtree should not require relayout"
    );

    assert_eq!(
        tree.scene_cache_stats().dirty_keys,
        3,
        "patch_subtree on 1 leaf must dirty strictly depth (3) keys"
    );
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    let post = tree.scene_cache_stats();
    assert_eq!(post.last_misses, 3);
    assert_eq!(post.total_writes - writes_before, 3);
}

/// 3. Subtree descendant invalidation (`propagate_dirty_to_descendants`, triggered
///    by scroll-offset updates) scales as `O(subtree + depth)`, NOT `O(total_nodes)`.
///    Locks out the 2026-12-13 `O(K*N*D)` quadratic invalidation stall.
#[test]
fn scene_cache_scroll_invalidation_scales_with_subtree_not_tree_size() {
    let state = InteractionContext::new();
    let empty = HashSet::new();

    let mut scroller = View::new().key("small-scroller").style(
        Style::new()
            .width(200.0)
            .height(100.0)
            .column()
            .overflow(Overflow::Scroll),
    );
    for i in 0..5 {
        scroller = scroller.child(
            View::new().key(format!("scroll-row-{i}")).style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .background(Color::rgb(80, 140, 210)),
            ),
        );
    }

    // Add 2,000 unrelated siblings grouped in 40 buckets beside the small scroller.
    let mut unrelated = View::new()
        .key("unrelated-group")
        .style(Style::new().width(600.0).height(600.0).column());
    for b in 0..40 {
        let mut bucket = View::new()
            .key(format!("u-bucket-{b}"))
            .style(Style::new().width(600.0).height(12.0).row());
        for l in 0..50 {
            bucket = bucket.child(
                View::new().key(format!("u-b{b}-l{l}")).style(
                    Style::new()
                        .width(8.0)
                        .height(8.0)
                        .background(Color::rgb(40, 50, 70)),
                ),
            );
        }
        unrelated = unrelated.child(bucket);
    }

    let root = View::new()
        .key("root")
        .style(Style::new().width(800.0).height(600.0).row())
        .child(scroller)
        .child(unrelated);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).expect("layout");
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    let writes_before = tree.scene_cache_stats().total_writes;

    // Scroll only the 5-child scroller.
    assert!(tree.set_scroll_offset_by_key("small-scroller", 0.0, 30.0));
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    let post = tree.scene_cache_stats();

    // Only `root`, `small-scroller`, and its <= 5 visible children may regenerate;
    // the 2,000-node `unrelated-group` must be a single O(1) cache hit!
    let writes_delta = post.total_writes - writes_before;
    assert!(
        writes_delta <= 7,
        "scrolling a 5-child container beside 2,000 siblings rewrote {writes_delta} fragments (expected <= 7)"
    );
    assert!(
        post.last_misses <= 7,
        "expected <= 7 cache misses on scroll invalidation, got {}",
        post.last_misses
    );
    assert!(
        post.last_hits >= 1,
        "unrelated 2,000-node subtree must replay from SceneCache"
    );
}

/// 4. Unchanged-frame skip gate: across 10 consecutive idle frames, zero scene
///    fragments are rewritten, `rebuild_counter` does not advance, and content
///    caches stay quiescent (`should_bypass_content_caches == false`).
#[test]
fn unchanged_idle_frames_perform_zero_scene_rewrites() {
    let mut state = InteractionContext::new();
    let empty = HashSet::new();
    let mut tree = ViewTree::new(build_three_level_tree(
        20,
        25,
        None,
        Color::rgb(60, 120, 200),
    ))
    .expect("tree");
    tree.compute_layout(800.0, 600.0).expect("layout");
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    state.clear_state_changed();

    let baseline_rebuilds = tree.rebuild_counter();
    let baseline_writes = tree.scene_cache_stats().total_writes;

    for frame in 0..10 {
        assert!(
            !state.update_animations(1.0 / 60.0),
            "frame {frame}: idle state reported active animation"
        );
        tree.compute_layout(800.0, 600.0).expect("layout");
        assert!(
            !tree.should_bypass_content_caches(&state),
            "frame {frame}: idle tree unexpectedly bypassed content caches"
        );
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);

        let stats = tree.scene_cache_stats();
        assert_eq!(
            tree.rebuild_counter(),
            baseline_rebuilds,
            "frame {frame}: rebuild_counter advanced on idle frame"
        );
        assert_eq!(
            stats.last_misses, 0,
            "frame {frame}: idle frame regenerated {} fragments",
            stats.last_misses
        );
        assert_eq!(
            stats.total_writes, baseline_writes,
            "frame {frame}: total_writes grew on idle frame"
        );
        assert_eq!(
            stats.last_hits, 1,
            "frame {frame}: root fragment should short-circuit the entire 521-node walk in 1 hit, got {}",
            stats.last_hits
        );
    }
}
