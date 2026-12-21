//! Deterministic heap-allocation budget gates for `lumina` hot paths.
//!
//! Uses `dhat::Alloc` (zero `unsafe` in this crate) inside a dedicated
//! integration-test binary with a single sequential test entry point so no
//! sibling test threads can pollute global allocator counts—even under plain
//! `cargo test --tests` without `--test-threads=1`.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashSet;
use std::hint::black_box;
use std::time::Duration;

use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::spring_step;
use lumina::{Color, Style, Transition, View};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn measure_allocs(f: impl FnOnce()) -> (u64, u64) {
    let before = dhat::HeapStats::get();
    f();
    let after = dhat::HeapStats::get();
    (
        after.total_blocks.saturating_sub(before.total_blocks),
        after.total_bytes.saturating_sub(before.total_bytes),
    )
}

fn build_keyed_grid(buckets: usize, leaves_per_bucket: usize) -> View {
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
            .style(Style::new().width(800.0).height(20.0).row());
        for l in 0..leaves_per_bucket {
            bucket = bucket.child(
                View::new().key(format!("b{b}-l{l}")).style(
                    Style::new()
                        .width(10.0)
                        .height(10.0)
                        .background(Color::rgb(60, 120, 200)),
                ),
            );
        }
        root = root.child(bucket);
    }
    root
}

#[test]
fn lumina_steady_state_allocation_budgets() {
    let _profiler = dhat::Profiler::builder().testing().build();

    // -------------------------------------------------------------------------
    // 1. `spring_step` (1,000 steps): strictly 0 heap allocations.
    //    Closed-form scalar math must never touch the heap.
    // -------------------------------------------------------------------------
    let transition = Transition::spring(Duration::from_millis(300), 0.0);
    let _ = black_box(spring_step(0.0, 0.0, 400.0, transition, 1.0 / 240.0));
    let (spring_blocks, spring_bytes) = measure_allocs(|| {
        let mut pos = 0.0_f32;
        let mut vel = 0.0_f32;
        for _ in 0..1_000 {
            (pos, vel) = spring_step(pos, vel, 400.0, transition, 1.0 / 240.0);
        }
        black_box((pos, vel));
    });
    eprintln!("alloc_budgets: spring_step(1000) -> {spring_blocks} blocks, {spring_bytes} bytes");
    assert_eq!(
        spring_blocks, 0,
        "spring_step must perform 0 heap allocations, got {spring_blocks} ({spring_bytes} B)"
    );

    // -------------------------------------------------------------------------
    // 2. Steady-state `ViewTree::node_at` hit-test (100 probes on 500-node tree):
    //    strictly 0 heap allocations.
    // -------------------------------------------------------------------------
    let mut tree = ViewTree::new(build_keyed_grid(25, 20)).expect("tree");
    tree.compute_layout(800.0, 600.0).expect("layout");
    let _ = black_box(tree.node_at(55.0, 105.0));

    let (hit_blocks, hit_bytes) = measure_allocs(|| {
        let mut hits = 0usize;
        for i in 0..100 {
            let x = ((i * 37) % 780) as f32 + 5.0;
            let y = ((i * 53) % 480) as f32 + 5.0;
            if tree.node_at(x, y).is_some() {
                hits += 1;
            }
        }
        black_box(hits);
    });
    eprintln!(
        "alloc_budgets: ViewTree::node_at(100x on 526 nodes) -> {hit_blocks} blocks, {hit_bytes} bytes"
    );
    assert_eq!(
        hit_blocks, 0,
        "steady-state ViewTree::node_at must perform 0 heap allocations, got {hit_blocks} ({hit_bytes} B)"
    );

    // -------------------------------------------------------------------------
    // 3. Idle `InteractionContext::update_animations` (100 ticks):
    //    strictly 0 heap allocations.
    // -------------------------------------------------------------------------
    let mut state = InteractionContext::new();
    let _ = black_box(state.update_animations(1.0 / 60.0));
    let (anim_blocks, anim_bytes) = measure_allocs(|| {
        for _ in 0..100 {
            black_box(state.update_animations(1.0 / 60.0));
        }
    });
    eprintln!(
        "alloc_budgets: idle InteractionContext::update_animations(100x) -> {anim_blocks} blocks, {anim_bytes} bytes"
    );
    assert_eq!(
        anim_blocks, 0,
        "idle update_animations must perform 0 heap allocations, got {anim_blocks} ({anim_bytes} B)"
    );

    // -------------------------------------------------------------------------
    // 4. Unchanged-frame `SceneCache` hit (`generate_clipped_scene_with_cache`):
    //    compare 50-node tree vs 500-node tree on a warm cache hit.
    //    Allocation count must stay O(1) independent of node count (no per-node
    //    allocations when replaying the root cached fragment).
    // -------------------------------------------------------------------------
    let empty_cached = HashSet::new();
    let mut small_tree = ViewTree::new(build_keyed_grid(5, 10)).expect("small tree");
    small_tree.compute_layout(800.0, 600.0).expect("layout");
    // Warm both trees across 2 frames so caches and internal maps settle.
    let _ = black_box(small_tree.generate_clipped_scene_with_cache(&state, 1.0, &empty_cached));
    let _ = black_box(tree.generate_clipped_scene_with_cache(&state, 1.0, &empty_cached));

    let (small_scene_blocks, small_scene_bytes) = measure_allocs(|| {
        let out = small_tree.generate_clipped_scene_with_cache(&state, 1.0, &empty_cached);
        black_box(out);
    });
    let (large_scene_blocks, large_scene_bytes) = measure_allocs(|| {
        let out = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty_cached);
        black_box(out);
    });
    eprintln!(
        "alloc_budgets: warm SceneCache hit -> small(56 nodes): {small_scene_blocks} blocks ({small_scene_bytes} B), large(526 nodes): {large_scene_blocks} blocks ({large_scene_bytes} B)"
    );
    // Warm root-fragment replay pre-sizes `raw_quads` and each contiguous
    // `ClippedQuadGroup` run, so allocation count is strictly invariant across
    // 10x tree growth (measured: 7 blocks for both 56-node and 526-node trees).
    // Ceiling: 10 blocks (measured 7 + 3 headroom for internal map/buffer growth).
    assert_eq!(
        large_scene_blocks, small_scene_blocks,
        "warm SceneCache hit allocation count must be strictly O(1) across 10x tree growth: small={small_scene_blocks}, large={large_scene_blocks}"
    );
    assert!(
        large_scene_blocks <= 10,
        "warm SceneCache hit exceeded strict O(1) block ceiling (10): got {large_scene_blocks} ({large_scene_bytes} B)"
    );
}
