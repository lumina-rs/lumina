//! Integration tests for scroll container content layer caching.
//!
//! Verifies that the RTT cache correctly handles the full lifecycle:
//! - Cache miss (first render): full scene → RTT render → blit → correct output
//! - Cache hit (subsequent frames): subtree skipped → cached RTT re-acquired → blit → same output
//! - Cache invalidation (rebuild): rebuild_counter changes → full re-render
//!
//! These tests exercise the exact code path that caused the "flickering pink" bug
//! where cache-hit frames left the surface uncleared because:
//! 1. No quads were generated (subtree skipped) → no render pass → no surface clear
//! 2. scroll_keys was derived only from quad groups, missing cached containers
//!
//! The fix uses Arc<ViewTreeTarget> ownership so cache entries hold their GPU
//! texture directly — no pool indices, no per-frame re-acquisition, no stale refs.

use lumina::api::{Color, Overflow, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{Radius, Space};

/// Build a view tree that mimics lumina-ui's default scrollable layout:
/// a scroll viewport wrapping content with a solid background.
fn scrollable_app_tree() -> View {
    // Inner content: solid background covering full viewport
    let content = View::new().with_style(|s| {
        s.width_percent(100.0)
            .height_percent(100.0)
            .background(Color::srgb(0.2, 0.3, 0.4))
    });

    // Scroll content wrapper (like lumina-ui's app-scroll-content)
    let scroll_content = View::new()
        .key("app-scroll-content")
        .with_style(|s| {
            let mut s = s.width_percent(100.0);
            s.min_height = lumina::api::Dimension::Percent(100.0);
            s.flex_shrink = 0.0;
            s
        })
        .child(content);

    // Scroll viewport (like lumina-ui's app-scroll-viewport)
    View::new()
        .key("app-scroll-viewport")
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .overflow(Overflow::Scroll)
                // Opt into content-layer (RTT) caching — the feature these
                // tests exercise. Without it, no scroll_container_key is
                // assigned and the cache never engages.
                .cache_scroll_content(true)
        })
        .child(scroll_content)
}

const W: u32 = 200;
const H: u32 = 150;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.1,
    a: 1.0,
};

/// Cache miss → cache hit: both frames must produce identical pixel output.
///
/// This is the exact scenario that caused the "flickering pink" bug.
/// Frame 1 renders correctly (cache miss, full scene). Frame 2 skips the
/// scroll container subtree (cache hit). Both frames must look the same.
#[test]
#[ignore = "requires GPU backend"]
fn cache_hit_frame_matches_cache_miss_frame() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    let ui = scrollable_app_tree();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let state = InteractionContext::new();
    let rebuild_counter = 1u64;

    // Frame 1: cache miss — full scene generated
    let empty_cache = std::collections::HashSet::new();
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);

    assert!(
        !scene1.quad_groups.is_empty(),
        "Cache-miss frame should produce quad groups"
    );
    assert!(
        scene1
            .quad_groups
            .iter()
            .any(|g| g.scroll_container_key.is_some()),
        "Should have scroll container quads"
    );

    harness
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    let pixels1 = harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            rebuild_counter,
            &scene1.scroll_containers,
            true,
        )
        .expect("Frame 1 render failed");

    // Frame 2: cache hit — subtree skipped, compositor blits cached RTT
    let valid_cache: std::collections::HashSet<String> = scene1
        .scroll_containers
        .iter()
        .map(|sc| sc.key.clone())
        .collect();
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 0.0, &valid_cache);

    assert!(
        scene2
            .quad_groups
            .iter()
            .all(|g| g.scroll_container_key.is_none()),
        "Cache-hit frame should have no scroll container quads (subtree skipped)"
    );
    assert!(
        !scene2.scroll_containers.is_empty(),
        "scroll_containers should still be populated even when subtree is skipped"
    );

    harness
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let pixels2 = harness
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            rebuild_counter,
            &scene2.scroll_containers,
            true,
        )
        .expect("Frame 2 render failed");

    // Both frames must produce the same pixels
    assert_eq!(
        pixels1.len(),
        pixels2.len(),
        "Pixel buffer size mismatch between frames"
    );

    let max_diff = pixels1
        .iter()
        .zip(pixels2.iter())
        .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
        .max()
        .unwrap_or(0);

    assert!(
        max_diff <= 1,
        "Cache-hit frame differs from cache-miss frame: max channel diff = {max_diff}. \
         This likely means the surface wasn't cleared or the cached RTT wasn't blitted."
    );
}

/// Surface must be cleared even when all content is in scroll containers.
///
/// On cache-hit frames where no main-tree quads exist, the surface clear
/// must still happen. Otherwise the swapchain buffer shows undefined content.
#[test]
#[ignore = "requires GPU backend"]
fn surface_cleared_when_all_content_in_scroll_container() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    // Render with NO quads at all but a valid clear color.
    // This simulates the cache-hit case where all content was in scroll containers
    // and the subtree was fully skipped, AND no cached RTT is available to blit.
    let pixels = harness
        .render_clipped_groups_cached(&[], CLEAR, 1, &[], true)
        .expect("Empty render failed");

    // Check a pixel in the center — should be the clear color, not garbage
    let stride = W as usize * 4;
    let center_y = H as usize / 2;
    let center_x = W as usize / 2;
    let offset = center_y * stride + center_x * 4;

    let b = pixels[offset];
    let g = pixels[offset + 1];
    let r = pixels[offset + 2];
    let a = pixels[offset + 3];

    // Clear color is (0.1, 0.1, 0.1, 1.0) in linear → ~sRGB (0.35, 0.35, 0.35)
    // Allow generous tolerance for gamma conversion differences
    assert!(
        r > 20 && r < 120 && g > 20 && g < 120 && b > 20 && b < 120 && a > 200,
        "Center pixel should be close to clear color, got RGBA=({r}, {g}, {b}, {a}). \
         If pink/magenta, the surface was not cleared."
    );
}

/// Removing the last cached container frees its texture on the next frame,
/// however rarely the app rebuilds.
///
/// That frame has *no* scroll keys, so eviction cannot be gated on them: a
/// full-window texture is ~14 MB at 1440p.
#[test]
#[ignore = "requires GPU backend"]
fn removing_last_cached_container_empties_cache() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    // Frame 1: a cached scroll container populates the cache.
    let ui = scrollable_app_tree();
    let mut tree = ViewTree::new(ui).expect("Failed to create ViewTree");
    tree.compute_layout(W as f32, H as f32)
        .expect("Layout failed");
    let state = InteractionContext::new();
    let scene =
        tree.generate_clipped_scene_with_cache(&state, 0.0, &std::collections::HashSet::new());
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    harness
        .render_clipped_groups_cached(&scene.quad_groups, CLEAR, 1, &scene.scroll_containers, true)
        .expect("Frame 1 failed");
    assert!(
        !harness.compositor().content_layer_cache_is_empty(),
        "cache populated by the scroll container"
    );

    // The container is removed (one rebuild): the grace cache retains its warm
    // entry briefly for workspace switches back, then evicts it cleanly once
    // the idle grace window elapses even with zero scroll keys on those frames.
    harness
        .render_clipped_groups_cached(&[], CLEAR, 2, &[], true)
        .expect("Frame after removal failed");
    assert!(
        !harness.compositor().content_layer_cache_is_empty(),
        "grace LRU should retain a recently unmounted scroll RTT across immediate switches"
    );

    for _ in 0..305 {
        harness
            .render_clipped_groups_cached(&[], CLEAR, 2, &[], true)
            .expect("Idle frame after removal failed");
    }
    assert!(
        harness.compositor().content_layer_cache_is_empty(),
        "removing the last cached container must evict its entry once the grace window elapses"
    );
}

/// Cache invalidation: changing rebuild_counter forces a full re-render.
#[test]
#[ignore = "requires GPU backend"]
fn cache_invalidated_on_rebuild_counter_change() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    let ui = scrollable_app_tree();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let state = InteractionContext::new();

    // Frame 1: rebuild_counter = 1, cache miss
    let scene1 =
        tree.generate_clipped_scene_with_cache(&state, 0.0, &std::collections::HashSet::new());

    harness
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    let pixels1 = harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            1,
            &scene1.scroll_containers,
            true,
        )
        .expect("Frame 1 failed");

    // Frame 2: rebuild_counter = 2 (simulating a rebuild).
    // Cache entries have rendered_at_rebuild = 1, so they're stale.
    // The compositor should treat this as a cache miss and re-render.
    let scene2 = tree.generate_clipped_scene_with_cache(
        &state,
        0.0,
        &std::collections::HashSet::new(), // no valid cache at rebuild 2
    );

    harness
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let pixels2 = harness
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            2,
            &scene2.scroll_containers,
            true,
        )
        .expect("Frame 2 failed");

    // Both should produce identical output (same tree, same state)
    let max_diff = pixels1
        .iter()
        .zip(pixels2.iter())
        .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
        .max()
        .unwrap_or(0);

    assert!(
        max_diff <= 1,
        "Rebuild should produce identical output: max channel diff = {max_diff}"
    );
}

/// After resize, scroll container RTT must be recreated at the new size.
///
/// This is the exact scenario that caused the "stretching on resize" bug:
/// the content layer cache held an RTT texture at the old viewport size.
/// `compositor.resize()` must clear the cache so fresh textures are
/// allocated at the new dimensions.
#[test]
#[ignore = "requires GPU backend"]
fn content_layer_cache_cleared_on_resize() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    let ui = scrollable_app_tree();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let state = InteractionContext::new();

    // Frame 1: render at original size (populates content layer cache)
    let scene1 =
        tree.generate_clipped_scene_with_cache(&state, 0.0, &std::collections::HashSet::new());
    harness
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    let _pixels1 = harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            1,
            &scene1.scroll_containers,
            true,
        )
        .expect("Frame 1 failed");

    // Verify content layer cache is populated
    assert!(
        !harness.compositor().content_layer_cache_is_empty(),
        "Content layer cache should be populated after rendering scroll container"
    );

    // Resize compositor (this should clear the content layer cache)
    harness.resize(300, 200).expect("resize");

    // Verify content layer cache was cleared
    assert!(
        harness.compositor().content_layer_cache_is_empty(),
        "Content layer cache should be empty after resize — stale RTT textures \
         at old dimensions cause stretching when rendered with new viewport uniforms"
    );
}

/// Scene cache auto-invalidates when layout dimensions change.
///
/// Cached scene fragments have baked-in clip rects from the old viewport.
/// `compute_layout` with new dimensions must clear them.
#[test]
fn scene_cache_cleared_on_viewport_resize() {
    use lumina::api::View;
    use lumina::layout::ViewTree;

    let view = View::new()
        .key("root")
        .with_style(|s| s.width_percent(100.0).height_percent(100.0));
    let mut tree = ViewTree::new(view).expect("tree");

    // First layout at 800x600
    tree.compute_layout(800.0, 600.0).unwrap();
    let state = InteractionContext::new();

    // Generate scene (populates cache)
    let _scene = tree.generate_clipped_scene(&state, 0.0);

    // The scene cache should have fragments
    assert!(
        !tree.scene_cache_is_empty(),
        "Scene cache should be populated after scene generation"
    );

    // Resize: compute_layout at different dimensions
    tree.compute_layout(1024.0, 768.0).unwrap();

    // Scene cache should be cleared (clip rects are stale)
    assert!(
        tree.scene_cache_is_empty(),
        "Scene cache should be cleared after viewport resize — \
         baked-in clip rects from old viewport are stale"
    );
}

/// Three consecutive frames: miss → hit → hit.
///
/// Tests the pool lifecycle across multiple cache-hit frames.
/// Each frame must re-acquire the texture from the pool.
#[test]
#[ignore = "requires GPU backend"]
fn three_frame_cache_lifecycle() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    let ui = scrollable_app_tree();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let state = InteractionContext::new();
    let rebuild_counter = 1u64;

    // Frame 1: cache miss
    let scene1 =
        tree.generate_clipped_scene_with_cache(&state, 0.0, &std::collections::HashSet::new());
    harness
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    let pixels1 = harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            rebuild_counter,
            &scene1.scroll_containers,
            true,
        )
        .expect("Frame 1 failed");

    // Build valid cache set from scene1
    let valid_cache: std::collections::HashSet<String> = scene1
        .scroll_containers
        .iter()
        .map(|sc| sc.key.clone())
        .collect();

    // Frame 2: cache hit
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 0.0, &valid_cache);
    harness
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let pixels2 = harness
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            rebuild_counter,
            &scene2.scroll_containers,
            true,
        )
        .expect("Frame 2 failed");

    // Frame 3: cache hit again (tests that re-acquire works across multiple hits)
    let scene3 = tree.generate_clipped_scene_with_cache(&state, 0.0, &valid_cache);
    harness
        .compositor_mut()
        .queue_positioned_text(scene3.text.to_vec());
    let pixels3 = harness
        .render_clipped_groups_cached(
            &scene3.quad_groups,
            CLEAR,
            rebuild_counter,
            &scene3.scroll_containers,
            true,
        )
        .expect("Frame 3 failed");

    // All three frames must match
    for (frame_num, pixels) in [(2, &pixels2), (3, &pixels3)] {
        let max_diff = pixels1
            .iter()
            .zip(pixels.iter())
            .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
            .max()
            .unwrap_or(0);

        assert!(
            max_diff <= 1,
            "Frame {frame_num} differs from frame 1: max channel diff = {max_diff}"
        );
    }
}

/// **Master invariant** (the plan's "visually invisible" constraint): a
/// blit-scrolled frame at an integer offset delta must be pixel-identical to
/// a fresh render at the same offset.
///
/// Frame A1 renders at offset 0 and caches; frame A2 scrolls to an integer
/// offset within coverage — zero fresh quad groups, the compositor serves it
/// purely by moving the blit source window. An independent harness renders
/// the same tree fresh at that offset. Any divergence — wrong source window,
/// wrong coverage math, texel misalignment — fails byte equality.
fn striped_tree() -> ViewTree {
    let palette = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.2, 0.8, 0.3),
        Color::srgb(0.2, 0.4, 0.9),
        Color::srgb(0.9, 0.8, 0.1),
        Color::srgb(0.7, 0.2, 0.8),
        Color::srgb(0.1, 0.8, 0.8),
    ];
    let items: Vec<View> = (0..12)
        .map(|i| {
            // Every row carries text: glyphs exercise the atlas, the text
            // pass's uniforms, and the per-instance clip test — the paths
            // where cache regressions actually hid. Quad-only fixtures
            // proved nothing about them.
            View::new()
                .key(format!("row-{i}"))
                .text(format!("Row {i}"))
                .font_size(14.0)
                .with_style(|s| {
                    s.width_percent(100.0)
                        .height(25.0)
                        .background(palette[i % palette.len()])
                        .text_color(Color::WHITE)
                })
        })
        .collect();
    let scroller = View::new()
        .key("scroller")
        .with_style(|s| {
            s.width(150.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .children(items);
    let root = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

#[test]
#[ignore = "requires GPU backend"]
fn blit_scrolled_frame_matches_fresh_render() {
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();

    // Harness A: cache at offset 0, then serve offset -40 from the blit.
    let mut harness_a =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness A");
    let mut tree_a = striped_tree();
    let scene1 = tree_a.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    assert!(
        !scene1.text.is_empty(),
        "fixture must produce text — equivalence can't catch a path that drops \
         glyphs on both sides, so the fixture guards its own coverage"
    );
    harness_a
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    harness_a
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            1,
            &scene1.scroll_containers,
            true,
        )
        .expect("frame A1");

    tree_a.set_scroll_offset_by_key("scroller", 0.0, -40.0);
    let cached = harness_a
        .compositor()
        .valid_content_layer_keys_for_frame(&tree_a, 1.0, 1);
    assert!(
        cached.contains("scroller"),
        "an integer scroll within coverage must be served from the cache"
    );
    let scene2 = tree_a.generate_clipped_scene_with_cache(&state, 1.0, &cached);
    assert!(
        scene2
            .quad_groups
            .iter()
            .all(|g| g.scroll_container_key.is_none()),
        "blit-served frame must produce zero fresh quad groups"
    );
    harness_a
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let blit_pixels = harness_a
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            1,
            &scene2.scroll_containers,
            true,
        )
        .expect("frame A2 (blit-scrolled)");

    // Harness B: fresh render at offset -40, nothing cached.
    let mut harness_b =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness B");
    let mut tree_b = striped_tree();
    tree_b.set_scroll_offset_by_key("scroller", 0.0, -40.0);
    let scene_fresh = tree_b.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness_b
        .compositor_mut()
        .queue_positioned_text(scene_fresh.text.to_vec());
    let fresh_pixels = harness_b
        .render_clipped_groups_cached(
            &scene_fresh.quad_groups,
            CLEAR,
            1,
            &scene_fresh.scroll_containers,
            true,
        )
        .expect("fresh render at offset -40");

    let max_diff = blit_pixels
        .iter()
        .zip(fresh_pixels.iter())
        .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
        .max()
        .unwrap_or(0);
    assert_eq!(
        max_diff, 0,
        "master invariant: blit-scrolled frame must be pixel-identical to a fresh render"
    );
}

/// Settle exactness (decision 7): a fling resting at a *fractional* offset
/// re-renders once at the exact rest offset — the frame must match an
/// independent fresh render at that offset byte for byte. (In motion the
/// blit serves snapped windows; only rest demands exactness.)
#[test]
#[ignore = "requires GPU backend"]
fn fractional_rest_frame_matches_fresh_render() {
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();

    // Harness A: cache at 0, blit-serve some motion, rest at -62.5.
    let mut harness_a =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness A");
    let mut tree_a = striped_tree();
    let scene1 = tree_a.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness_a
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    harness_a
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            1,
            &scene1.scroll_containers,
            true,
        )
        .expect("frame A1");

    // In motion (interpolating toward -62.5): served by the blit.
    tree_a.set_scroll_offset_by_key("scroller", 0.0, -62.5);
    let cached = harness_a
        .compositor()
        .valid_content_layer_keys_for_frame(&tree_a, 1.0, 1);
    // First-ever offset set snaps prev == current, so this already counts as
    // rest: the fractional delta must force a re-render (not be served).
    assert!(
        !cached.contains("scroller"),
        "a fractional resting delta must not be served by the snapped blit"
    );
    let scene2 = tree_a.generate_clipped_scene_with_cache(&state, 1.0, &cached);
    assert!(
        scene2
            .quad_groups
            .iter()
            .any(|g| g.scroll_container_key.is_some()),
        "settle frame re-renders the container"
    );
    harness_a
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let settled_pixels = harness_a
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            1,
            &scene2.scroll_containers,
            true,
        )
        .expect("frame A2 (settle re-render)");

    // And the frame after: served from the re-centred cache, identically.
    let cached = harness_a
        .compositor()
        .valid_content_layer_keys_for_frame(&tree_a, 1.0, 1);
    assert!(
        cached.contains("scroller"),
        "re-centred cache serves the rest"
    );
    let scene3 = tree_a.generate_clipped_scene_with_cache(&state, 1.0, &cached);
    harness_a
        .compositor_mut()
        .queue_positioned_text(scene3.text.to_vec());
    let cached_pixels = harness_a
        .render_clipped_groups_cached(
            &scene3.quad_groups,
            CLEAR,
            1,
            &scene3.scroll_containers,
            true,
        )
        .expect("frame A3 (cache-served rest)");

    // Harness B: independent fresh render at -62.5.
    let mut harness_b =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness B");
    let mut tree_b = striped_tree();
    tree_b.set_scroll_offset_by_key("scroller", 0.0, -62.5);
    let scene_fresh = tree_b.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness_b
        .compositor_mut()
        .queue_positioned_text(scene_fresh.text.to_vec());
    let fresh_pixels = harness_b
        .render_clipped_groups_cached(
            &scene_fresh.quad_groups,
            CLEAR,
            1,
            &scene_fresh.scroll_containers,
            true,
        )
        .expect("fresh render at -62.5");

    for (name, pixels) in [
        ("settle frame", &settled_pixels),
        ("cache-served rest", &cached_pixels),
    ] {
        let max_diff = pixels
            .iter()
            .zip(fresh_pixels.iter())
            .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert_eq!(
            max_diff, 0,
            "{name} must be pixel-identical to the fresh render at the rest offset"
        );
    }
}

/// Scrolling across the coverage boundary: every frame of the sweep — the
/// blit-served ones, the boundary frame where the re-render kicks in, and
/// the ones after — must be pixel-identical to an independent fresh render
/// at the same offset. "Seamless" is enforceable: byte equality, per frame.
#[test]
#[ignore = "requires GPU backend"]
fn scroll_across_coverage_boundary_matches_fresh_render_every_frame() {
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("cached harness");
    let mut tree = striped_tree();

    // Initial render at 0: canonical (0,0), coverage half a viewport (50 px) below.
    let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    harness
        .render_clipped_groups_cached(&scene.quad_groups, CLEAR, 1, &scene.scroll_containers, true)
        .expect("initial frame");

    // Sweep downward in integer steps across the coverage boundary at 150:
    // -20/-40 are blit-served within [0,150), -60 crosses (window [60,160)
    // exceeds covered [0,150)) and re-renders at a new canonical covering
    // [10,210), and -80/-100 are served from the re-centred coverage.
    let mut rerenders = 0;
    for offset in [-20.0f32, -40.0, -60.0, -80.0, -100.0] {
        tree.tick_scroll_offsets();
        tree.set_scroll_offset_by_key("scroller", 0.0, offset);
        let cached = harness
            .compositor()
            .valid_content_layer_keys_for_frame(&tree, 1.0, 1);
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &cached);
        if scene
            .quad_groups
            .iter()
            .any(|g| g.scroll_container_key.is_some())
        {
            rerenders += 1;
        }
        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        let pixels = harness
            .render_clipped_groups_cached(
                &scene.quad_groups,
                CLEAR,
                1,
                &scene.scroll_containers,
                true,
            )
            .expect("swept frame");

        // Independent fresh render at the same offset.
        let mut fresh_harness =
            pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("fresh harness");
        let mut fresh_tree = striped_tree();
        fresh_tree.set_scroll_offset_by_key("scroller", 0.0, offset);
        let fresh_scene = fresh_tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        fresh_harness
            .compositor_mut()
            .queue_positioned_text(fresh_scene.text.to_vec());
        let fresh_pixels = fresh_harness
            .render_clipped_groups_cached(
                &fresh_scene.quad_groups,
                CLEAR,
                1,
                &fresh_scene.scroll_containers,
                true,
            )
            .expect("fresh frame");

        let max_diff = pixels
            .iter()
            .zip(fresh_pixels.iter())
            .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert_eq!(
            max_diff, 0,
            "frame at offset {offset} must be pixel-identical to a fresh render"
        );
    }
    assert_eq!(
        rerenders, 1,
        "exactly the boundary-crossing frame re-renders; the rest are blits"
    );
}

/// Cached-vs-uncached equivalence for stencil-clipped content (slice 4.1):
/// a `clip_shape` group inside a cached scroll container must render into
/// the RTT through the same write-then-test stencil passes the uncached
/// path uses — previously it rendered *nowhere* (silent content loss).
/// Integer offsets and texel-aligned textures make the path resample-free,
/// so the comparison is exact.
///
/// The triangle is 120 × 50 so that no pixel centre lies on a slanted edge.
/// The stencil is a binary inside/outside test, so a centre exactly on an
/// edge falls to whichever side the last bit of its interpolated position
/// says, and the window pass and the container-sized RTT pass need not agree
/// on that bit. At 120 × 60 the edges run at 45° through a centre in every
/// row. At 120 × 50 an edge passes `x + 0.5 = 1.2 · (y + 0.5)`, that is
/// `5(2x + 1) = 6(2y + 1)`, odd against even: no centre is on it, and the
/// nearest is 0.064 px away.
#[test]
#[ignore = "requires GPU backend"]
fn stencil_content_matches_uncached_render() {
    use lumina::api::{Shape, TriangleDirection};

    fn tree_with(cache: bool) -> ViewTree {
        // A triangle-clipped box holding a full-bleed background: without
        // stencil support the box is either missing (content dropped) or
        // square (clip ignored) — both diverge from the uncached render.
        let clipped = View::new()
            .key("clipped")
            .with_style(|s| {
                s.width(120.0)
                    .height(50.0)
                    .clip_shape(Shape::triangle(TriangleDirection::Down))
            })
            .child(View::new().with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::srgb(0.9, 0.3, 0.1))
            }));
        let filler = View::new().with_style(|s| {
            s.width(150.0)
                .height(80.0)
                .background(Color::srgb(0.2, 0.5, 0.8))
        });
        let scroller = View::new()
            .key("scroller")
            .with_style(move |s| {
                s.width(150.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(cache)
            })
            .child(filler)
            .child(clipped);
        let root = View::new()
            .with_style(|s| s.width_percent(100.0).height_percent(100.0))
            .child(scroller);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        tree
    }

    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();
    // Scroll down 60 so the clipped box, below the 80 px filler, is in view.
    let render = |cache: bool| -> Vec<u8> {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
        let mut tree = tree_with(cache);
        tree.set_scroll_offset_by_key("scroller", 0.0, -60.0);
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        harness
            .render_clipped_groups_cached(
                &scene.quad_groups,
                CLEAR,
                1,
                &scene.scroll_containers,
                true,
            )
            .expect("render")
    };

    let cached = render(true);
    let uncached = render(false);
    lumina::testing::compare_renders(
        "stencil_content_in_a_cached_container",
        &uncached,
        &cached,
        W,
        H,
        lumina::testing::Fuzz::EXACT,
    )
    .expect("stencil-clipped content in a cached container draws as it does uncached");
}

/// Cached-vs-uncached equivalence for alpha-masked content (slice 4.2): a
/// rounded clip (`overflow: hidden` + corner radius auto-promotes to an
/// alpha mask) inside a cached scroll container must render through the
/// full SDF mask path — previously it degraded to a square clip.
#[test]
#[ignore = "requires GPU backend"]
fn alpha_mask_content_matches_uncached_render() {
    fn tree_with(cache: bool) -> ViewTree {
        // A rounded box whose child fills it edge-to-edge: without the mask
        // path the corners render square and diverge from the uncached path.
        let rounded = View::new()
            .key("rounded")
            .with_style(|s| {
                s.width(120.0)
                    .height(60.0)
                    .corner_radius(Radius::Px(24.0))
                    .overflow(lumina::api::Overflow::Hidden)
            })
            .child(View::new().with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::srgb(0.9, 0.4, 0.1))
            }));
        let filler = View::new()
            .text("Filler text")
            .font_size(14.0)
            .with_style(|s| {
                s.width(150.0)
                    .height(80.0)
                    .background(Color::srgb(0.2, 0.5, 0.8))
                    .text_color(Color::WHITE)
            });
        let scroller = View::new()
            .key("scroller")
            .with_style(move |s| {
                s.width(150.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(cache)
            })
            .child(filler)
            .child(rounded);
        let root = View::new()
            .with_style(|s| s.width_percent(100.0).height_percent(100.0))
            .child(scroller);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        tree
    }

    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();
    let render = |cache: bool| -> Vec<u8> {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
        let mut tree = tree_with(cache);
        tree.set_scroll_offset_by_key("scroller", 0.0, -60.0);
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        harness
            .render_clipped_groups_cached(
                &scene.quad_groups,
                CLEAR,
                1,
                &scene.scroll_containers,
                true,
            )
            .expect("render")
    };

    let cached = render(true);
    let uncached = render(false);
    // Same tolerance structure as the stencil equivalence: exact everywhere
    // except ±1 fringe quantization through the RTT roundtrip and a handful
    // of mask-edge pixels where half-ulp NDC differences shift the SDF
    // threshold.
    let edge_flips = cached
        .iter()
        .zip(uncached.iter())
        .enumerate()
        .filter(|(_, (a, b))| (**a as i32 - **b as i32).unsigned_abs() > 1)
        .map(|(i, _)| i / 4)
        .collect::<std::collections::HashSet<_>>();
    assert!(
        edge_flips.len() <= 16,
        "alpha-masked content inside a cached container diverges from the uncached \
         render beyond fringe quantization: {} pixels differ by more than 1",
        edge_flips.len()
    );
}

/// Cached-vs-uncached equivalence for backdrop blur inside an alpha-masked
/// group inside a cached scroll container: a frosted chip inside a rounded
/// card inside a cached list must keep its blur. The blur must visibly
/// change pixels, so the chip sits over striped in-container content — a
/// flat background blurs to itself and proves nothing.
#[test]
#[ignore = "requires GPU backend"]
fn backdrop_blur_inside_alpha_mask_matches_uncached_render() {
    fn tree_with(cache: bool) -> ViewTree {
        // Vertical stripes filling the whole scrollable content.
        let mut stripes =
            View::new().with_style(|s| s.width(150.0).height(160.0).row().gap(Space::Px(0.0)));
        for i in 0..10 {
            let color = if i % 2 == 0 {
                Color::srgb(0.95, 0.85, 0.2)
            } else {
                Color::srgb(0.1, 0.2, 0.7)
            };
            stripes = stripes.child(
                View::new().with_style(move |s| s.width(15.0).height(160.0).background(color)),
            );
        }
        // A rounded card (auto-promoted alpha mask) laid over the stripes,
        // holding a backdrop-blur chip inset from the card's edges.
        let chip = View::new().key("chip").with_style(|s| {
            s.absolute()
                .top(12.0)
                .left(20.0)
                .width(80.0)
                .height(36.0)
                .corner_radius(Radius::Px(8.0))
                .background(Color::srgba(1.0, 1.0, 1.0, 0.15))
                .backdrop(6.0)
        });
        let card = View::new()
            .key("card")
            .with_style(|s| {
                s.absolute()
                    .top(80.0)
                    .left(15.0)
                    .width(120.0)
                    .height(60.0)
                    .corner_radius(Radius::Px(24.0))
                    .overflow(lumina::api::Overflow::Hidden)
            })
            .child(chip);
        let content = View::new()
            .with_style(|s| s.width(150.0).height(160.0))
            .child(stripes)
            .child(card);
        let scroller = View::new()
            .key("scroller")
            .with_style(move |s| {
                s.width(150.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(cache)
            })
            .child(content);
        let root = View::new()
            .with_style(|s| s.width_percent(100.0).height_percent(100.0))
            .child(scroller);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        tree
    }

    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();
    let render = |cache: bool| -> Vec<u8> {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
        let mut tree = tree_with(cache);
        tree.set_scroll_offset_by_key("scroller", 0.0, -60.0);
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        harness
            .render_clipped_groups_cached(
                &scene.quad_groups,
                CLEAR,
                1,
                &scene.scroll_containers,
                true,
            )
            .expect("render")
    };

    let cached = render(true);
    let uncached = render(false);

    // The blur must actually do something in the uncached reference: a
    // stripe edge inside the chip must be softened relative to the same
    // edge outside the card. Stripe columns are 15 wide; sample the pixel
    // pair straddling the x=30 boundary at the chip's vertical center
    // (window y = 80 - 60 + 12 + 18 = 50) and at a row above the card.
    let px = |img: &[u8], x: usize, y: usize| -> [i32; 3] {
        let o = (y * W as usize + x) * 4;
        [img[o] as i32, img[o + 1] as i32, img[o + 2] as i32]
    };
    let contrast = |img: &[u8], y: usize| -> i32 {
        let a = px(img, 44, y);
        let b = px(img, 45, y);
        (0..3).map(|c| (a[c] - b[c]).abs()).sum()
    };
    let sharp = contrast(&uncached, 5);
    let blurred = contrast(&uncached, 50);
    assert!(
        blurred * 2 < sharp,
        "the reference render must blur the stripes under the chip \
         (edge contrast {blurred} under the chip vs {sharp} outside)"
    );

    // Same tolerance structure as the alpha-mask equivalence: exact
    // everywhere except ±1 fringe quantization through the RTT roundtrip and
    // a handful of mask-edge pixels where half-ulp NDC differences shift the
    // SDF threshold.
    let edge_flips = cached
        .iter()
        .zip(uncached.iter())
        .enumerate()
        .filter(|(_, (a, b))| (**a as i32 - **b as i32).unsigned_abs() > 1)
        .map(|(i, _)| i / 4)
        .collect::<std::collections::HashSet<_>>();
    assert!(
        edge_flips.len() <= 16,
        "backdrop blur inside an alpha-masked group inside a cached container diverges \
         from the uncached render beyond fringe quantization: {} pixels differ by more \
         than 1",
        edge_flips.len()
    );
}

/// Vibrant text inside a cached scroll container must render into the RTT
/// (slice 4.3) — previously it was accumulated and then dropped
/// (`let _ = vg;`), disappearing entirely. The vibrant pass samples a copy
/// of the container's own content, so on this dark backdrop the config's
/// primary (white) color must appear inside the container window.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_renders_inside_cached_container() {
    use lumina::api::{Quad, Style, View};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::compositor::VibrantTextConfig;
    use lumina::layout::{ClippedQuadGroup, PositionedText, ScrollContainerInfo};

    let config = HeadlessConfig::new(W, H).with_text().software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("headless context with text");

    // Vibrant text routed to the cached container.
    let mut text = PositionedText::default();
    text.view_id = View::new().id();
    text.text = "VIBRANT".to_string();
    text.x = 10.0;
    text.y = 30.0;
    text.z_index = 1.0;
    text.width = 130.0;
    text.height = 30.0;
    text.font_size = 22.0;
    text.line_height = 1.2;
    text.vibrant = Some(VibrantTextConfig::default());
    text.scroll_container_key = Some(std::sync::Arc::from("scroller"));
    ctx.compositor_mut().queue_positioned_text(vec![text]);

    // A dark opaque backdrop quad inside the container, so the vibrant
    // shader adapts toward the primary (white) color.
    let backdrop_quad = Quad::new()
        .at(0.0, 0.0)
        .size(150.0, 100.0)
        .with_style(Style::new().background(Color::srgb(0.05, 0.05, 0.1)));
    let mut group = ClippedQuadGroup::default();
    group.clip_rect = Some([0.0, 0.0, 150.0, 100.0]);
    group.quads = vec![backdrop_quad];
    group.scroll_container_key = Some(std::sync::Arc::from("scroller"));
    let groups = vec![group];
    let mut info = ScrollContainerInfo::default();
    info.key = "scroller".to_string();
    info.bounds = [0.0, 0.0, 150.0, 100.0];
    info.clip = [0.0, 0.0, 150.0, 100.0];
    let infos = vec![info];

    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let target_view = ctx.render_target().view.clone();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("vibrant scroll test"),
    });
    ctx.compositor_mut()
        .render_clipped_quads(
            &mut encoder,
            &target_view,
            &groups,
            Some(Color::srgb(0.3, 0.3, 0.3)),
            0.0,
            None,
            1,
            &infos,
            &[],
            true,
            None,
        )
        .expect("render");
    queue.submit(std::iter::once(encoder.finish()));
    let pixels = ctx.read_pixels().expect("read pixels");

    // Count bright (near-white) pixels inside the container window — the
    // vibrant glyphs. Zero means the text was dropped again.
    let stride = (W * 4) as usize;
    let mut bright = 0usize;
    for y in 0..100usize {
        for x in 0..150usize {
            let o = y * stride + x * 4;
            if pixels[o] > 200 && pixels[o + 1] > 200 && pixels[o + 2] > 200 {
                bright += 1;
            }
        }
    }
    assert!(
        bright > 20,
        "vibrant text inside a cached scroll container must render into the RTT; \
         found only {bright} bright pixels"
    );
}

/// Cached-vs-uncached equivalence for vibrant text in a scroll container
/// (slice B.3). Uncached, the vibrant pass samples a copy of the frame;
/// cached, a copy of the container's own content, a texture of another size.
/// Over an opaque in-container fill both see the same pixels, so the adapted
/// glyphs must match.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_matches_uncached_render() {
    fn tree_with(cache: bool) -> ViewTree {
        let dark = View::new().with_style(|s| {
            s.width(150.0)
                .height(60.0)
                .background(Color::srgb(0.08, 0.08, 0.12))
        });
        let light = View::new().with_style(|s| {
            s.width(150.0)
                .height(60.0)
                .background(Color::srgb(0.92, 0.92, 0.88))
        });
        let label = View::new()
            .with_style(|s| s.absolute().left(10.0).top(40.0).width(130.0).height(40.0))
            .text("ADAPT")
            .font_size(24.0)
            .text_vibrant_auto();
        // The two fills must meet: the premise is an opaque fill under
        // every glyph.
        let content = View::new()
            .with_style(|s| s.width(150.0).height(120.0).column().gap(Space::Px(0.0)))
            .child(dark)
            .child(light)
            .child(label);
        let scroller = View::new()
            .key("scroller")
            .with_style(move |s| {
                s.width(150.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(cache)
            })
            .child(content);
        let root = View::new()
            .with_style(|s| s.width_percent(100.0).height_percent(100.0))
            .child(scroller);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        tree
    }

    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let mut render = |cache: bool| -> Vec<u8> {
        let mut tree = tree_with(cache);
        tree.set_scroll_offset_by_key("scroller", 0.0, -20.0);
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        harness
            .render_clipped_groups_cached(
                &scene.quad_groups,
                CLEAR,
                1,
                &scene.scroll_containers,
                true,
            )
            .expect("render")
    };

    // The frame's copy comes first, so the container's, smaller, lands in
    // the corner of a backdrop the frame's size.
    let uncached = render(false);
    let cached = render(true);
    // The reference must actually adapt: light glyph pixels over the dark
    // band (window rows 0..40 after the scroll) and dark ones over the light
    // band (rows 40..100), inside the label's box. "Dark" is the default
    // secondary color, 0.1 linear, which encodes to 89 in sRGB.
    let luma = |img: &[u8], x: usize, y: usize| -> u32 {
        let o = (y * W as usize + x) * 4;
        (img[o] as u32 + img[o + 1] as u32 + img[o + 2] as u32) / 3
    };
    let (mut light_on_dark, mut dark_on_light) = (0, 0);
    for y in 20..60 {
        for x in 10..140 {
            let l = luma(&uncached, x, y);
            if y < 40 && l > 180 {
                light_on_dark += 1;
            }
            if y >= 40 && l < 128 {
                dark_on_light += 1;
            }
        }
    }
    assert!(
        light_on_dark > 20 && dark_on_light > 20,
        "the reference render must adapt the label across the bands \
         ({light_on_dark} light-over-dark, {dark_on_light} dark-over-light pixels)"
    );

    // Both copies of the backdrop land texel for texel, so the adapted glyphs
    // are the same bytes.
    lumina::testing::compare_renders(
        "vibrant_text_in_a_cached_container",
        &uncached,
        &cached,
        W,
        H,
        lumina::testing::Fuzz::EXACT,
    )
    .expect("vibrant text in a cached container draws as it does uncached");
}

/// Text inside a cached scroll container must render into the RTT and
/// survive the blit — the builder regression where every panel's text
/// vanished while main-pass (canvas) text rendered fine. The container
/// sits away from the window origin and the text carries a real
/// window-space `clip_bounds`, the two conditions that exposed it: the
/// text shaders clipped texture-local fragments against window-space
/// rects, discarding every glyph.
#[test]
#[ignore = "requires GPU backend"]
fn text_renders_inside_cached_container() {
    use lumina::api::{Quad, Style, View};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::layout::{ClippedQuadGroup, PositionedText, ScrollContainerInfo};

    let config = HeadlessConfig::new(W, H).with_text().software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("headless context with text");

    let make_text = |scroll_key: Option<String>| {
        let mut item = PositionedText::default();
        item.view_id = View::new().id();
        item.text = "HELLO PANELS".to_string();
        item.x = 165.0;
        item.y = 55.0;
        item.z_index = 1.0;
        item.width = 130.0;
        item.height = 30.0;
        item.font_size = 22.0;
        item.line_height = 1.2;
        item.clip_bounds = Some([160.0, 30.0, 150.0, 100.0]);
        item.scroll_container_key = scroll_key.map(std::sync::Arc::from);
        item
    };

    let bright_pixels = |pixels: &[u8]| -> usize {
        let stride = (W * 4) as usize;
        let mut n = 0;
        for y in 30..130usize {
            for x in 160..200usize {
                let o = y * stride + x * 4;
                if pixels[o] > 180 && pixels[o + 1] > 180 && pixels[o + 2] > 180 {
                    n += 1;
                }
            }
        }
        n
    };

    let mut render = |scroll_key: Option<String>| -> Vec<u8> {
        ctx.compositor_mut()
            .queue_positioned_text(vec![make_text(scroll_key.clone())]);
        let quad = Quad::new()
            .at(160.0, 30.0)
            .size(150.0, 100.0)
            .with_style(Style::new().background(Color::srgb(0.05, 0.05, 0.1)));
        let mut group = ClippedQuadGroup::default();
        group.clip_rect = Some([160.0, 30.0, 150.0, 100.0]);
        group.quads = vec![quad];
        group.scroll_container_key = scroll_key.as_deref().map(std::sync::Arc::from);
        let groups = vec![group];
        let infos: Vec<ScrollContainerInfo> = scroll_key
            .iter()
            .map(|k| {
                let mut info = ScrollContainerInfo::default();
                info.key = k.clone();
                info.bounds = [160.0, 30.0, 150.0, 100.0];
                info.clip = [160.0, 30.0, 150.0, 100.0];
                info
            })
            .collect();
        let device = ctx.device().clone();
        let queue = ctx.queue().clone();
        let target_view = ctx.render_target().view.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("text scroll test"),
        });
        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &target_view,
                &groups,
                Some(Color::srgb(0.3, 0.3, 0.3)),
                0.0,
                None,
                1,
                &infos,
                &[],
                true,
                None,
            )
            .expect("render");
        queue.submit(std::iter::once(encoder.finish()));
        ctx.read_pixels().expect("read pixels")
    };

    // Reference: same text through the main (non-scroll) path.
    let main_path = bright_pixels(&render(None));
    assert!(
        main_path > 20,
        "sanity: main-path text renders ({main_path} px)"
    );

    // Under test: routed to the cached container's RTT.
    let cached_path = bright_pixels(&render(Some("scroller".to_string())));
    assert!(
        cached_path > 20,
        "text inside a cached scroll container must render \
         (main path: {main_path} bright px, cached path: {cached_path})"
    );
}

/// A backdrop-bearing scroll container never validates in `ContentLayerCache`,
/// and its non-validating cache entry prevents any outer cached scroll
/// container from skipping it on later frames — while an unrelated sibling
/// scroll container without backdrops still caches normally.
#[test]
#[ignore = "requires GPU backend"]
fn backdrop_scroll_container_bypasses_cache_and_blocks_ancestor_skip() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");

    // Inner scroll container holds a glass card; outer wraps inner; sibling
    // sits beside outer with plain content only.
    let glass_card = View::new().key("glass").with_style(|s| {
        s.width(80.0)
            .height(40.0)
            .background(Color::srgba(1.0, 1.0, 1.0, 0.15))
            .backdrop(6.0)
    });
    let inner = View::new()
        .key("inner")
        .with_style(|s| {
            s.width(100.0)
                .height(60.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .child(glass_card);
    let outer = View::new()
        .key("outer")
        .with_style(|s| {
            s.width(120.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .child(View::new().with_style(|s| {
            s.width(120.0)
                .height(20.0)
                .background(Color::rgb(220, 60, 40))
        }))
        .child(inner);
    let sibling = View::new()
        .key("sibling")
        .with_style(|s| {
            s.width(60.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .child(View::new().with_style(|s| {
            s.width(60.0)
                .height(100.0)
                .background(Color::rgb(40, 120, 220))
        }));
    let root = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0).row())
        .child(outer)
        .child(sibling);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();

    // Frame 1 (quiescent): render everything.
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            1,
            &scene1.scroll_containers,
            true,
        )
        .expect("frame 1");

    // Validity for frame 2: `inner` has a backdrop so it never validates; the
    // nesting rule therefore keeps `outer` invalid too so `inner` is walked
    // again; `sibling` has no backdrop and caches normally.
    let valid = harness
        .compositor()
        .valid_content_layer_keys_for_frame(&tree, 1.0, 1);
    assert!(
        !valid.contains("inner"),
        "backdrop-bearing scroll container must not validate in ContentLayerCache"
    );
    assert!(
        !valid.contains("outer"),
        "ancestor of a backdrop-bearing scroll container must not skip its subtree"
    );
    assert!(
        valid.contains("sibling"),
        "unrelated scroll container without backdrops must still validate"
    );

    // Frame 2 using `valid`: `sibling` is skipped/served from RTT while
    // `outer` and `inner` re-walk and render identically to frame 1.
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 1.0, &valid);
    assert!(
        scene2
            .quad_groups
            .iter()
            .any(|g| g.scroll_container_key.as_deref() == Some("inner")),
        "inner backdrop container must still be walked on frame 2"
    );
    assert!(
        !scene2
            .quad_groups
            .iter()
            .any(|g| g.scroll_container_key.as_deref() == Some("sibling")),
        "sibling non-backdrop container must be served from cache on frame 2"
    );
    let frame2 = harness
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            1,
            &scene2.scroll_containers,
            true,
        )
        .expect("frame 2");
    assert_eq!(frame2.len(), (W * H * 4) as usize);
}

/// Two routes, one picture (and 2× offscreen-target invariant): a cached scroll
/// container offset from `(0, 0)` holding a capsule-clipped blurred highlight
/// (the Aqua gel button shape) and blurred text must match the uncached direct
/// render at both 1× and 2× scale, on both cache-miss and cache-hit frames.
#[test]
#[ignore = "requires GPU backend"]
fn cached_scroll_container_filter_blur_and_text_match_direct_render_at_1x_and_2x() {
    use lumina::Gradient;
    use lumina::api::{Filter, Position};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};

    let build_scene = |cache_content: bool| {
        // Capsule button with a blurred bottom highlight clipped by the pill's
        // rounded overflow (alpha mask) — the Aqua gel button structure.
        let glow = View::new().with_style(|s| {
            s.position(Position::Absolute)
                .left(12.0)
                .right(12.0)
                .bottom(4.0)
                .height(12.0)
                .corner_radius(Radius::Px(12.0))
                .inline_gradient(
                    Gradient::linear(90.0)
                        .stop(Color::rgba(255, 255, 255, 80), 0.0)
                        .stop(Color::rgba(255, 255, 255, 210), 1.0)
                        .build(),
                )
                .filter(Filter::Blur(2.0))
        });
        let pill = View::new()
            .with_style(|s| {
                s.width(120.0)
                    .height(36.0)
                    .corner_radius(Radius::Px(18.0))
                    .overflow(Overflow::Hidden)
                    .background(Color::rgb(20, 95, 195))
            })
            .child(glow);

        let blurred_label = View::new()
            .text("Soft Text")
            .font_size(16.0)
            .text_color(Color::WHITE)
            .with_style(|s| {
                s.padding(Space::Px(6.0))
                    .background(Color::rgb(45, 70, 110))
                    .corner_radius(Radius::Px(6.0))
                    .filter(Filter::Blur(1.5))
            });

        let scroll_content = View::new()
            .key("filter-scroll-content")
            .with_style(|s| {
                s.width_percent(100.0)
                    .column()
                    .gap(Space::Px(12.0))
                    .padding(Space::Px(10.0))
                    .background(Color::rgb(28, 32, 42))
            })
            .child(pill)
            .child(blurred_label)
            .child(View::new().with_style(|s| s.width(80.0).height(120.0)));

        let viewport = View::new()
            .key("filter-scroll-viewport")
            .with_style(|s| {
                s.width(160.0)
                    .height(110.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(cache_content)
            })
            .child(scroll_content);

        // Offset the scroll container from (0, 0) so `ClippedSurface::Layer`
        // has a non-zero physical origin.
        View::new()
            .with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .padding_edges(
                        Space::Px(18.0),
                        Space::Px(16.0),
                        Space::Px(16.0),
                        Space::Px(24.0),
                    )
                    .background(Color::rgb(16, 18, 24))
            })
            .child(viewport)
    };

    for scale in [1.0f32, 2.0] {
        let pw = (W as f32 * scale) as u32;
        let ph = (H as f32 * scale) as u32;
        let make_ctx = || {
            let config = HeadlessConfig::new(pw, ph).with_text();
            let mut ctx =
                pollster::block_on(HeadlessContext::new(config)).expect("headless context");
            ctx.compositor_mut().set_scale_factor(scale);
            ctx
        };

        let render_route = |cache_content: bool, scroll_y: f32| {
            let mut ctx = make_ctx();
            let mut tree = ViewTree::new(build_scene(cache_content)).expect("tree");
            tree.set_scale_factor(scale);
            let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
            tree.compute_layout_with_text(W as f32, H as f32, measurer)
                .expect("layout");
            if scroll_y != 0.0 {
                tree.set_scroll_offset_by_key("filter-scroll-viewport", 0.0, scroll_y);
            }
            let frame1 = ctx
                .render_clipped_view_tree(&tree, CLEAR)
                .expect("frame 1 render");
            assert!(
                ctx.last_fidelity_report().is_complete(),
                "scroll filter frame 1 dropped content: {}",
                ctx.last_fidelity_report()
            );
            let frame2 = ctx
                .render_clipped_view_tree(&tree, CLEAR)
                .expect("frame 2 render");
            assert!(
                ctx.last_fidelity_report().is_complete(),
                "scroll filter frame 2 dropped content: {}",
                ctx.last_fidelity_report()
            );
            (frame1, frame2)
        };

        for scroll_y in [0.0f32, -16.0] {
            let (direct, _) = render_route(false, scroll_y);
            let (cached_miss, cached_hit) = render_route(true, scroll_y);

            crate::common::assert_renders_agree(
                &format!("cached_scroll_filter_miss_{scale}x_y{scroll_y}"),
                ("direct", &direct),
                ("cached_miss", &cached_miss),
                (pw, ph),
                1,
                "target/test_output/content_layer_cache",
            );
            crate::common::assert_renders_agree(
                &format!("cached_scroll_filter_hit_{scale}x_y{scroll_y}"),
                ("direct", &direct),
                ("cached_hit", &cached_hit),
                (pw, ph),
                1,
                "target/test_output/content_layer_cache",
            );
        }
    }
}

/// Regression: when a cached scroll container transitions from populated
/// content (frame 1) to empty content (0 quads, 0 text on frame 2 after a
/// rebuild), the compositor must evict its stale RTT rather than blitting the
/// previous rebuild's pixels into the now-empty viewport.
#[test]
#[ignore = "requires GPU backend"]
fn cached_scroll_container_emptying_drops_stale_rtt_instead_of_blitting() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};

    const W: u32 = 300;
    const H: u32 = 240;
    let clear = wgpu::Color {
        r: 0.1,
        g: 0.1,
        b: 0.12,
        a: 1.0,
    };

    let make_ctx = || {
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
            .expect("headless context")
    };
    let mut ctx = make_ctx();

    let build = |with_item: bool| {
        let mut scroller = View::new().key("shared-scroll-viewport").with_style(|s| {
            s.width(240.0)
                .height(180.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        });
        if with_item {
            scroller = scroller.child(View::new().key("item").with_style(|s| {
                s.width(200.0)
                    .height(120.0)
                    .background(Color::rgb(240, 40, 40))
            }));
        }
        View::new()
            .with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .padding(Space::Px(20.0))
            })
            .child(scroller)
    };

    let mut tree = ViewTree::new(build(true)).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout 1");
    let frame_populated = ctx
        .render_clipped_view_tree(&tree, clear)
        .expect("render populated");

    // Sanity check: the red item actually rendered inside the scroll viewport.
    let center_populated =
        crate::common::pixel_at(&frame_populated, W, 100, 80).expect("in-bounds pixel");
    assert!(
        center_populated[0] > 200 && center_populated[1] < 80,
        "sanity: populated scroll view must draw the red item, got {center_populated:?}"
    );

    // Rebuild with empty scroll content under the same key.
    tree.set_root(build(false)).expect("set_root empty");
    tree.compute_layout(W as f32, H as f32).expect("layout 2");
    let frame_empty = ctx
        .render_clipped_view_tree(&tree, clear)
        .expect("render empty");
    let frame_empty_idle = ctx
        .render_clipped_view_tree(&tree, clear)
        .expect("render empty idle");

    // Reference: fresh empty tree with no prior cache.
    let mut fresh_ctx = make_ctx();
    let mut fresh_tree = ViewTree::new(build(false)).expect("fresh tree");
    fresh_tree
        .compute_layout(W as f32, H as f32)
        .expect("fresh layout");
    let expected_empty = fresh_ctx
        .render_clipped_view_tree(&fresh_tree, clear)
        .expect("render fresh empty");

    crate::common::assert_renders_agree(
        "cached_scroll_container_emptied_drops_stale_rtt",
        ("expected_empty", &expected_empty),
        ("after_emptying", &frame_empty),
        (W, H),
        0,
        "target/test_output/content_layer_cache",
    );
    crate::common::assert_renders_agree(
        "cached_scroll_container_emptied_idle_stays_clean",
        ("expected_empty", &expected_empty),
        ("after_emptying_idle", &frame_empty_idle),
        (W, H),
        0,
        "target/test_output/content_layer_cache",
    );
}

/// Regression for Builder's disappearing Widgets panel:
/// when a shared keyed ancestor (`left-sidebar`) walks fresh because sibling
/// `layers` patched or scrolled while `palette` replays from `SceneCache` and
/// skips `palette-scroll` (valid in `ContentLayerCache`), the ancestor must not
/// cache a partial fragment missing `palette-scroll`'s quads. Otherwise, the
/// next non-quiescent frame (`cached_keys = {}`, `quiescent = false`) replays
/// zero quads for `palette-scroll`, evicts its RTT target, and leaves the
/// panel blank until hovered.
#[test]
#[ignore = "requires GPU backend"]
fn sibling_scroll_with_cached_palette_never_blanks_on_non_quiescent_frame() {
    let make_layers = |bg: Color| {
        View::new()
            .key("layers")
            .with_style(move |s| s.width(180.0).height(60.0).background(bg))
    };
    let palette_scroll = View::new()
        .key("palette-scroll")
        .with_style(|s| {
            s.width(180.0)
                .height(80.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .child(View::new().with_style(|s| {
            s.width(180.0)
                .height(260.0)
                .background(Color::rgb(30, 210, 80))
        }));
    let palette = View::new()
        .key("palette")
        .with_style(|s| s.width(180.0).height(80.0))
        .child(palette_scroll);
    let left_sidebar = View::new()
        .key("left-sidebar")
        .with_style(|s| s.width(180.0).height(140.0).column())
        .child(make_layers(Color::rgb(200, 60, 60)))
        .child(palette);
    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(left_sidebar);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout 1");
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");

    // Frame 1: warm both SceneCache and ContentLayerCache on a quiescent frame.
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    let pixels1 = harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            scene1.rebuild_counter,
            &scene1.scroll_containers,
            true,
        )
        .expect("frame 1");
    let px1 = crate::common::pixel_at(&pixels1, 90, 100, W).expect("palette pixel");
    assert!(
        px1[1] > 180 && px1[0] < 80,
        "sanity: palette green item must render on frame 1, got {px1:?}"
    );

    // Frame 2: sibling `layers` patches (dirtying `left-sidebar` while `palette`
    // stays clean and `palette-scroll`'s RTT stays valid).
    tree.patch_subtree("layers", make_layers(Color::rgb(60, 90, 220)))
        .expect("patch layers");
    tree.compute_layout(W as f32, H as f32).expect("layout 2");
    let cached2 =
        harness
            .compositor()
            .valid_content_layer_keys_for_frame(&tree, 1.0, tree.rebuild_counter());
    assert!(
        cached2.contains("palette-scroll"),
        "palette-scroll should stay cached when sibling layers patches"
    );
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 1.0, &cached2);
    harness
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let _ = harness
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            scene2.rebuild_counter,
            &scene2.scroll_containers,
            true,
        )
        .expect("frame 2");

    // Frame 3: global cache bypass (e.g. an unrelated Inspector disclosure
    // group starts animating -> `cached_keys = {}`, `quiescent = false`) while
    // `left-sidebar` is clean.
    let scene3 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness
        .compositor_mut()
        .queue_positioned_text(scene3.text.to_vec());
    let pixels3 = harness
        .render_clipped_groups_cached(
            &scene3.quad_groups,
            CLEAR,
            scene3.rebuild_counter,
            &scene3.scroll_containers,
            false,
        )
        .expect("frame 3");
    let px3 = crate::common::pixel_at(&pixels3, 90, 100, W).expect("palette pixel");
    assert!(
        px3[1] > 180 && px3[0] < 80,
        "palette must not blank on a non-quiescent frame after sibling update, got {px3:?}"
    );

    // Frame 4: back to quiescent idle frame — palette must still be visible.
    let cached4 =
        harness
            .compositor()
            .valid_content_layer_keys_for_frame(&tree, 1.0, tree.rebuild_counter());
    let scene4 = tree.generate_clipped_scene_with_cache(&state, 1.0, &cached4);
    harness
        .compositor_mut()
        .queue_positioned_text(scene4.text.to_vec());
    let pixels4 = harness
        .render_clipped_groups_cached(
            &scene4.quad_groups,
            CLEAR,
            scene4.rebuild_counter,
            &scene4.scroll_containers,
            true,
        )
        .expect("frame 4");
    let px4 = crate::common::pixel_at(&pixels4, 90, 100, W).expect("palette pixel");
    assert!(
        px4[1] > 180 && px4[0] < 80,
        "palette must remain visible after returning to quiescent idle, got {px4:?}"
    );
}

/// Scrolling a cached container across its overscan boundary triggers the
/// sibling DMA overlap copy + newly-exposed strip render. The resulting pixels
/// must match a fresh uncached render at the same offset pixel-for-pixel.
#[test]
#[ignore = "requires GPU backend"]
fn overscan_crossing_strip_copy_matches_full_render() {
    let build_list = || {
        let mut content = View::new().key("strip-content").with_style(|s| {
            s.width_percent(100.0)
                .flex_direction(lumina::api::FlexDirection::Column)
                .gap(Space::Px(4.0))
        });
        for i in 0..40u32 {
            let r = ((i * 37) % 200) as f32 / 255.0 + 0.15;
            let g = ((i * 73) % 200) as f32 / 255.0 + 0.15;
            let b = ((i * 113) % 200) as f32 / 255.0 + 0.15;
            content = content.child(
                View::new()
                    .key(format!("row-{i}"))
                    .with_style(|s| {
                        s.width_percent(100.0)
                            .height(26.0)
                            .background(Color::srgb(r, g, b))
                            .corner_radius(Radius::Px(4.0))
                    })
                    .text(format!("Row {i:02} content"))
                    .font_size(12.0)
                    .text_color(Color::WHITE),
            );
        }
        View::new()
            .key("strip-scroller")
            .with_style(|s| {
                s.width(W as f32)
                    .height(H as f32)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
            })
            .child(content)
    };

    let mut cached_harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("cached harness");
    let mut tree = ViewTree::new(build_list()).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();
    let scroller_id = tree
        .find_view_by_key("strip-scroller")
        .expect("scroller id");
    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();

    // Frame 1: initial quiescent render at offset 0 (overscan covers [0..300]).
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    cached_harness
        .compositor_mut()
        .queue_positioned_text(scene1.text.to_vec());
    let _ = cached_harness
        .render_clipped_groups_cached(
            &scene1.quad_groups,
            CLEAR,
            scene1.rebuild_counter,
            &scene1.scroll_containers,
            true,
        )
        .expect("frame 1");

    // Frame 2: scroll down past the 150px overscan margin (offset -200) —
    // triggers sibling DMA overlap copy + newly exposed bottom strip render.
    tree.set_scroll_offset(scroller_id, 0.0, -200.0);
    let cached2 = cached_harness
        .compositor()
        .valid_content_layer_keys_for_frame(&tree, 1.0, tree.rebuild_counter());
    assert!(
        !cached2.contains("strip-scroller"),
        "offset -200 must cross the 150px overscan boundary"
    );
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 1.0, &cached2);
    cached_harness
        .compositor_mut()
        .queue_positioned_text(scene2.text.to_vec());
    let strip_pixels = cached_harness
        .render_clipped_groups_cached(
            &scene2.quad_groups,
            CLEAR,
            scene2.rebuild_counter,
            &scene2.scroll_containers,
            true,
        )
        .expect("frame 2 strip copy");

    // Reference: fresh compositor rendering directly at offset -200 with no prior cache.
    let mut fresh_harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("fresh harness");
    let fresh_scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    fresh_harness
        .compositor_mut()
        .queue_positioned_text(fresh_scene.text.to_vec());
    let fresh_pixels = fresh_harness
        .render_clipped_groups_cached(
            &fresh_scene.quad_groups,
            CLEAR,
            fresh_scene.rebuild_counter,
            &fresh_scene.scroll_containers,
            true,
        )
        .expect("fresh reference");

    assert_eq!(
        strip_pixels, fresh_pixels,
        "overscan crossing strip copy must match a full fresh render pixel-for-pixel"
    );

    // Frame 3: scroll further down across a second overscan boundary (offset -420),
    // exercising the recycled sibling ping-pong target as well.
    tree.set_scroll_offset(scroller_id, 0.0, -420.0);
    let cached3 = cached_harness
        .compositor()
        .valid_content_layer_keys_for_frame(&tree, 1.0, tree.rebuild_counter());
    let scene3 = tree.generate_clipped_scene_with_cache(&state, 1.0, &cached3);
    cached_harness
        .compositor_mut()
        .queue_positioned_text(scene3.text.to_vec());
    let strip_pixels_2 = cached_harness
        .render_clipped_groups_cached(
            &scene3.quad_groups,
            CLEAR,
            scene3.rebuild_counter,
            &scene3.scroll_containers,
            true,
        )
        .expect("frame 3 second strip copy");

    let mut fresh_harness_2 =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("fresh harness 2");
    let fresh_scene_2 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    fresh_harness_2
        .compositor_mut()
        .queue_positioned_text(fresh_scene_2.text.to_vec());
    let fresh_pixels_2 = fresh_harness_2
        .render_clipped_groups_cached(
            &fresh_scene_2.quad_groups,
            CLEAR,
            fresh_scene_2.rebuild_counter,
            &fresh_scene_2.scroll_containers,
            true,
        )
        .expect("fresh reference 2");

    assert_eq!(
        strip_pixels_2, fresh_pixels_2,
        "second overscan crossing (recycled ping-pong target) must match full render pixel-for-pixel"
    );
}

/// An owned texture updated in place via `TextureManager::update` or
/// `update_region` (without rebuilding the `ViewTree`) must invalidate the
/// `ContentLayerCache` for the scroll container that samples it, so the scroll
/// RTT re-renders with the new pixels instead of freezing on the stale texture.
#[test]
#[ignore = "requires GPU backend"]
fn in_place_texture_updates_invalidate_cached_scroll_container() {
    use lumina::api::Style;
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::{Overflow, TextureManager};

    const W: u32 = 240;
    const H: u32 = 160;
    const CLEAR: Color = Color::BLACK;

    let mut ctx =
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H))).expect("headless ctx");
    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let layout = ctx
        .texture_bind_group_layout()
        .expect("texture layout")
        .clone();
    let target_view = ctx.render_target().view.clone();

    let solid = |r: u8, g: u8, b: u8| -> Vec<u8> {
        let mut buf = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            buf.extend_from_slice(&[r, g, b, 255]);
        }
        buf
    };

    let mut textures = TextureManager::new(&device);
    let tex_id = textures
        .load_rgba(&device, &queue, &layout, 16, 16, &solid(255, 0, 0), None)
        .expect("load red texture");

    let root = View::new()
        .style(Style::new().width(W as f32).height(H as f32))
        .child(
            View::new()
                .key("tex-scroll")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(120.0)
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true)
                        .column(),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(100.0)
                            .height(100.0)
                            .flex_shrink(0.0)
                            .texture(tex_id, 1.0),
                    ),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(100.0)
                            .height(200.0)
                            .flex_shrink(0.0)
                            .background(Color::rgb(40, 40, 40)),
                    ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let state = InteractionContext::new();

    let render_cached = |ctx: &mut HeadlessContext,
                         tree: &mut ViewTree,
                         textures: &TextureManager|
     -> (bool, Vec<u8>) {
        let valid =
            ctx.compositor()
                .valid_content_layer_keys_for_frame(tree, 1.0, tree.rebuild_counter());
        let hit = valid.contains("tex-scroll");
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &valid);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("texture stamp scroll cache test"),
        });
        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &target_view,
                &scene.quad_groups,
                Some(CLEAR),
                0.0,
                Some(textures),
                scene.rebuild_counter,
                &scene.scroll_containers,
                &[],
                true,
                None,
            )
            .expect("render");
        queue.submit(std::iter::once(encoder.finish()));
        let pixels = ctx.read_pixels().expect("read pixels");
        (hit, pixels)
    };

    // Frame 1: cold cache — renders red texture into the scroll RTT.
    let (hit1, px1) = render_cached(&mut ctx, &mut tree, &textures);
    assert!(!hit1, "frame 1 should populate cache");
    let sample1 = crate::common::pixel_at(&px1, 50, 50, W).expect("sample1");
    assert!(
        sample1[0] > 220 && sample1[1] < 20 && sample1[2] < 20,
        "frame 1 must show red texture, got {sample1:?}"
    );

    // Frame 2: unchanged texture — must serve from ContentLayerCache.
    let (hit2, px2) = render_cached(&mut ctx, &mut tree, &textures);
    assert!(hit2, "steady frame with unchanged texture must hit cache");
    assert_eq!(px1, px2);

    // Frame 3: in-place `TextureManager::update` to green with NO ViewTree rebuild.
    textures
        .update(&queue, tex_id, &solid(0, 255, 0))
        .expect("in-place update");
    let (hit3, px3) = render_cached(&mut ctx, &mut tree, &textures);
    assert!(
        !hit3,
        "in-place TextureManager::update must invalidate ContentLayerCache"
    );
    let sample3 = crate::common::pixel_at(&px3, 50, 50, W).expect("sample3");
    assert!(
        sample3[0] < 20 && sample3[1] > 220 && sample3[2] < 20,
        "frame 3 must show updated green texture, got {sample3:?}"
    );

    // Frame 4: steady again after re-render — hits cache again.
    let (hit4, _) = render_cached(&mut ctx, &mut tree, &textures);
    assert!(
        hit4,
        "steady frame after texture update must hit cache again"
    );

    // Frame 5: in-place `TextureManager::update_region` to blue.
    textures
        .update_region(&queue, tex_id, 0, 0, 16, 16, &solid(0, 0, 255))
        .expect("in-place update_region");
    let (hit5, px5) = render_cached(&mut ctx, &mut tree, &textures);
    assert!(
        !hit5,
        "in-place TextureManager::update_region must invalidate ContentLayerCache"
    );
    let sample5 = crate::common::pixel_at(&px5, 50, 50, W).expect("sample5");
    assert!(
        sample5[0] < 20 && sample5[1] < 20 && sample5[2] > 220,
        "frame 5 must show updated blue texture, got {sample5:?}"
    );
}

/// Removing an `animate_children` control with `ViewTransition::identity()`
/// enter/exit (such as `segmented_control` or `tabs`) inside a cached
/// `Overflow::Scroll` container and replacing that row with a transparent
/// container must leave zero stale pixels on the very next frame — neither
/// from an identity exit ghost nor from stale scroll RTT pixels.
#[test]
#[ignore = "requires GPU backend"]
fn removing_identity_presence_control_in_cached_scroll_leaves_no_stale_pixels() {
    use lumina::api::{ChildAnimation, Position, Style, ViewTransition};
    use lumina::{HeadlessConfig, HeadlessContext};

    const DT: f32 = 1.0 / 60.0;
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("headless context");
    let mut state = InteractionContext::new();

    let build_segmented_body = || {
        let identity = ViewTransition::identity();
        View::new()
            .key("inspector-content")
            .style(Style::new().column().width(W as f32).height(300.0))
            .child(View::new().style(Style::new().width(W as f32).height(40.0)))
            .child(
                View::new()
                    .key("quick-presets")
                    .style(
                        Style::new()
                            .row()
                            .width(180.0)
                            .height(32.0)
                            .background(Color::rgb(200, 30, 30)),
                    )
                    .animate_children(
                        ChildAnimation::new()
                            .enter(identity.clone())
                            .exit(identity)
                            .layout(false),
                    )
                    .child(
                        View::new()
                            .key("quick-presets::indicator")
                            .style(
                                Style::new()
                                    .position(Position::Absolute)
                                    .left(2.0)
                                    .top(2.0)
                                    .width(56.0)
                                    .height(28.0)
                                    .background(Color::rgb(240, 40, 40)),
                            )
                            .animate_layout(true),
                    )
                    .child(
                        View::new().key("quick-presets-0").style(
                            Style::new()
                                .width(60.0)
                                .height(32.0)
                                .background(Color::rgb(220, 20, 20)),
                        ),
                    )
                    .child(
                        View::new().key("quick-presets-1").style(
                            Style::new()
                                .width(60.0)
                                .height(32.0)
                                .background(Color::rgb(220, 20, 20)),
                        ),
                    )
                    .child(
                        View::new().key("quick-presets-2").style(
                            Style::new()
                                .width(60.0)
                                .height(32.0)
                                .background(Color::rgb(220, 20, 20)),
                        ),
                    ),
            )
    };

    let build_transparent_replacement = || {
        View::new()
            .key("inspector-content")
            .style(Style::new().column().width(W as f32).height(300.0))
            .child(View::new().style(Style::new().width(W as f32).height(40.0)))
            .child(
                // Transparent row at the exact same y = 40..72 band, with only a small
                // right-aligned button so x = 20..120 has zero opaque coverage.
                View::new()
                    .key("transparent-row")
                    .style(Style::new().row().width(180.0).height(32.0))
                    .child(View::new().style(Style::new().width(140.0).height(32.0)))
                    .child(
                        View::new().style(
                            Style::new()
                                .width(32.0)
                                .height(32.0)
                                .background(Color::rgb(40, 180, 80)),
                        ),
                    ),
            )
    };

    let wrap_scroll = |body: View| {
        View::new()
            .key("inspector-scroll")
            .style(
                Style::new()
                    .width(W as f32)
                    .height(H as f32)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(body)
    };

    let mut tree = ViewTree::new(wrap_scroll(build_segmented_body())).expect("tree");
    let render_frame = |ctx: &mut HeadlessContext,
                        tree: &mut ViewTree,
                        state: &mut InteractionContext|
     -> (bool, Vec<u8>) {
        tree.compute_layout(W as f32, H as f32).expect("layout");
        state.update_presence_animations(tree, DT);
        let quiescent = !tree.should_bypass_content_caches(state);
        let valid = if quiescent {
            ctx.compositor()
                .valid_content_layer_keys_for_frame(tree, 1.0, tree.rebuild_counter())
        } else {
            std::collections::HashSet::new()
        };
        let hit = valid.contains("inspector-scroll");
        let scene = tree.generate_clipped_scene_with_cache(state, 1.0, &valid);
        let device = ctx.device().clone();
        let queue = ctx.queue().clone();
        let target_view = ctx.render_target().view.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("identity presence scroll cache test"),
        });
        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &target_view,
                &scene.quad_groups,
                Some(Color::rgb(26, 26, 26)),
                0.0,
                None,
                scene.rebuild_counter,
                &scene.scroll_containers,
                &[],
                quiescent,
                None,
            )
            .expect("render");
        queue.submit(std::iter::once(encoder.finish()));
        let pixels = ctx.read_pixels().expect("read pixels");
        assert!(
            ctx.last_fidelity_report().is_complete(),
            "unexpected fidelity drop: {:?}",
            ctx.last_fidelity_report()
        );
        (hit, pixels)
    };

    // Frame 1: renders the red segmented control and marks the cache quiescent
    // immediately (identity enter must not hold has_active_presence open).
    let (hit1, px1) = render_frame(&mut ctx, &mut tree, &mut state);
    assert!(!hit1, "frame 1 populates cache");
    assert!(
        !tree.has_active_presence(&state),
        "identity enter must not keep presence active"
    );
    let red_px = crate::common::pixel_at(&px1, 60, 56, W).expect("red_px");
    assert!(
        red_px[0] > 180 && red_px[1] < 60 && red_px[2] < 60,
        "frame 1 must show red segmented control at (60, 56), got {red_px:?}"
    );

    // Frame 2: steady frame immediately hits ContentLayerCache.
    let (hit2, _) = render_frame(&mut ctx, &mut tree, &mut state);
    assert!(
        hit2,
        "frame 2 must hit ContentLayerCache immediately after identity-enter mount"
    );

    // Frame 3: patch_subtree removes segmented control and puts a transparent row in
    // its place. The very next frame must show clean CLEAR pixels at (60, 56).
    tree.patch_subtree("inspector-content", build_transparent_replacement())
        .expect("patch_subtree");
    let (hit3, px3) = render_frame(&mut ctx, &mut tree, &mut state);
    assert!(!hit3, "rebuilt scroll content must re-render");
    assert!(
        !tree.has_active_presence(&state),
        "identity exit must not leave presence ghosts active"
    );
    let bg_px = crate::common::pixel_at(&px3, 60, 56, W).expect("bg_px");
    let expected_clear = crate::common::pixel_at(&px3, 10, 10, W).expect("expected_clear");
    assert_eq!(
        bg_px, expected_clear,
        "vacated segmented_control area behind transparent row must match clear background, got {bg_px:?} vs {expected_clear:?}"
    );
    let green_px = crate::common::pixel_at(&px3, 156, 56, W).expect("green_px");
    assert!(
        green_px[1] > 140 && green_px[0] < 80,
        "replacement row's right-aligned button must render at (156, 56), got {green_px:?}"
    );
}

/// A cached scroll container that drops or degrades content during its RTT
/// render (`Degraded::Glyph` past `MAX_RASTER_PX_PER_EM` and
/// `Dropped::NestedFilter` from the scene walk) must replay those counts into
/// the frame's `FidelityReport` on subsequent cache-hit blit frames.
#[test]
#[ignore = "requires GPU backend"]
fn cached_scroll_container_replays_fidelity_report_on_blit_hit() {
    use lumina::api::{Filter, Style};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::{Degraded, Dropped};

    const FW: u32 = 256;
    const FH: u32 = 256;

    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(FW, FH).with_text().bundled_fonts_only(),
    ))
    .expect("headless context");

    let inner_filtered = View::new().style(
        Style::new()
            .width(40.0)
            .height(40.0)
            .background(Color::rgb(200, 80, 80))
            .filter(Filter::Blur(2.0)),
    );
    let outer_filtered = View::new()
        .style(
            Style::new()
                .width(80.0)
                .height(80.0)
                .background(Color::rgb(80, 120, 200))
                .filter(Filter::Blur(2.0)),
        )
        .child(inner_filtered);

    let giant_text = View::new()
        .style(Style::new().width(200.0).height(120.0))
        .text("A")
        .font_size(lumina::text::MAX_RASTER_PX_PER_EM + 64.0)
        .text_color(Color::WHITE);

    let scroller = View::new()
        .key("fidelity-scroller")
        .style(
            Style::new()
                .width(FW as f32)
                .height(FH as f32)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(outer_filtered)
        .child(giant_text);

    let mut tree = ViewTree::new(scroller).expect("tree");
    tree.compute_layout(FW as f32, FH as f32).expect("layout");
    let state = InteractionContext::new();

    let render_once = |ctx: &mut HeadlessContext,
                       tree: &mut ViewTree|
     -> (bool, lumina::FidelityReport) {
        let valid =
            ctx.compositor()
                .valid_content_layer_keys_for_frame(tree, 1.0, tree.rebuild_counter());
        let hit = valid.contains("fidelity-scroller");
        let scene = tree.generate_clipped_scene_with_cache(&state, 0.0, &valid);
        ctx.compositor_mut().clear_text_queue();
        ctx.compositor_mut().queue_positioned_text(scene.text);
        let device = ctx.device().clone();
        let queue = ctx.queue().clone();
        let target_view = ctx.render_target().view.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("cached_scroll_fidelity"),
        });
        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &target_view,
                &scene.quad_groups,
                Some(Color::BLACK),
                0.0,
                None,
                scene.rebuild_counter,
                &scene.scroll_containers,
                &[],
                true,
                None,
            )
            .expect("render");
        queue.submit(std::iter::once(encoder.finish()));
        let report = ctx.compositor_mut().take_fidelity_report();
        (hit, report)
    };

    let (hit1, report1) = render_once(&mut ctx, &mut tree);
    assert!(!hit1, "frame 1 must render the scroll RTT (cache miss)");
    assert_eq!(
        report1.degraded(Degraded::Glyph),
        1,
        "frame 1 must report 1 degraded large glyph: {report1}"
    );

    let (hit2, report2) = render_once(&mut ctx, &mut tree);
    assert!(hit2, "frame 2 must serve the cached scroll RTT (blit hit)");
    assert_eq!(
        report2.degraded(Degraded::Glyph),
        1,
        "frame 2 blit hit must replay Degraded::Glyph: {report2}"
    );
    assert_eq!(
        report2.dropped(Dropped::NestedFilter),
        1,
        "frame 2 blit hit must replay Dropped::NestedFilter: {report2}"
    );
}
