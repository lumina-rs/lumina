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

/// Removing the last cached container must free its textures within the
/// staleness window.
///
/// Eviction used to be gated on this frame's scroll keys — but the frame
/// after the last container is removed has *no* scroll keys, so its
/// full-window textures (~14 MB each at 1440p) stayed alive until a resize.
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

    // The container is removed (a rebuild): frames now carry no scroll
    // containers at all. Once the rebuild counter moves past the staleness
    // window, the entry — and its GPU texture — must be gone.
    harness
        .render_clipped_groups_cached(&[], CLEAR, 62, &[], true)
        .expect("Frame after removal failed");
    assert!(
        harness.compositor().content_layer_cache_is_empty(),
        "removing the last cached container must evict its entry \
         within the staleness window"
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
    harness.resize(300, 200);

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
            // uniform slots, and the per-instance clip test — the paths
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

    // Initial render at 0: canonical (0,0), coverage one viewport below.
    let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    harness
        .render_clipped_groups_cached(&scene.quad_groups, CLEAR, 1, &scene.scroll_containers, true)
        .expect("initial frame");

    // Sweep downward in integer steps across the coverage boundary at 200:
    // -40/-80 are blit-served, -120 crosses (window [120,220) exceeds
    // covered [0,200)) and re-renders at a new canonical, -160/-200 are
    // served from the re-centred coverage.
    let mut rerenders = 0;
    for offset in [-40.0f32, -80.0, -120.0, -160.0, -200.0] {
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
                    .height(60.0)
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
    // Scroll down 60 so the clipped box (rows 80..140 of content) is in view.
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
    // Two bounded, explained divergences remain; everything else is exact:
    //
    // * ±1 per channel on antialiased fringes — the RTT roundtrip quantizes
    //   premultiplied coverage to u8 before the blit un-premultiplies, so a
    //   fringe pixel can land one step off the direct blend.
    // * A handful of whole-pixel flips exactly on the clip shape's edge —
    //   the stencil is a binary write/discard, and half-ulp NDC differences
    //   between the window pass and the container-sized RTT pass can flip
    //   pixels sitting on the threshold.
    let edge_flips = cached
        .iter()
        .zip(uncached.iter())
        .enumerate()
        .filter(|(_, (a, b))| (**a as i32 - **b as i32).unsigned_abs() > 1)
        .map(|(i, _)| i / 4)
        .collect::<std::collections::HashSet<_>>();
    assert!(
        edge_flips.len() <= 8,
        "stencil-clipped content inside a cached container diverges from the uncached \
         render beyond fringe quantization: {} pixels differ by more than 1",
        edge_flips.len()
    );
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
///
/// Blur inside a cached container is container-local: its source is the
/// container's own RTT, not the window scene. The stripes are in-container
/// content rendered before the card, so both paths blur the same pixels.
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
    use lumina::TextOverflow;
    use lumina::api::{Quad, Style, View};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::compositor::VibrantTextConfig;
    use lumina::layout::{ClippedQuadGroup, PositionedText, ScrollContainerInfo};

    let config = HeadlessConfig::new(W, H).with_text().software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("headless context with text");

    // Vibrant text routed to the cached container.
    let text = PositionedText {
        view_id: View::new().id(),
        text: "VIBRANT".to_string(),
        x: 10.0,
        y: 30.0,
        z_index: 1.0,
        width: 130.0,
        height: 30.0,
        font_size: 22.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: Some(VibrantTextConfig::default()),
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: Some("scroller".to_string()),
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    };
    ctx.compositor_mut().queue_positioned_text(vec![text]);

    // A dark opaque backdrop quad inside the container, so the vibrant
    // shader adapts toward the primary (white) color.
    let backdrop_quad = Quad {
        position: [0.0, 0.0, 0.0],
        size: [150.0, 100.0],
        style: Style::new().background(Color::srgb(0.05, 0.05, 0.1)),
        render_layer: Default::default(),
        camera: None,
    };
    let groups = vec![ClippedQuadGroup {
        clip_rect: Some([0.0, 0.0, 150.0, 100.0]),
        quads: vec![backdrop_quad],
        scroll_container_key: Some("scroller".to_string()),
        ..Default::default()
    }];
    let infos = vec![ScrollContainerInfo {
        key: "scroller".to_string(),
        bounds: [0.0, 0.0, 150.0, 100.0],
        clip: [0.0, 0.0, 150.0, 100.0],
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
    }];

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
            &[],
            true,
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
/// (slice B.3). Uncached, the vibrant pass samples the blitted scene;
/// cached, it samples a copy of the container's own content. Over an
/// opaque in-container fill both see the same pixels, so the adapted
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
    let render = |cache: bool| -> Vec<u8> {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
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

    let cached = render(true);
    let uncached = render(false);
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

    // Beyond the ±1 fringe quantization, the only divergence sits on the
    // band boundary row: the vibrant shader's backdrop sample is bilinear,
    // and the container copy and the blitted scene copy place that edge at
    // slightly different sub-texel positions, so glyph pixels straddling it
    // adapt a few levels apart. Bounded in magnitude and confined to that
    // row — a real defect (a missing pipeline, a wrong source) moves whole
    // glyphs by far more.
    let mut max_diff = 0;
    let mut bbox = [usize::MAX, usize::MAX, 0, 0];
    let edge_flips = cached
        .iter()
        .zip(uncached.iter())
        .enumerate()
        .filter(|(_, (a, b))| (**a as i32 - **b as i32).unsigned_abs() > 1)
        .map(|(i, (a, b))| {
            max_diff = max_diff.max((*a as i32 - *b as i32).unsigned_abs());
            let (x, y) = ((i / 4) % W as usize, (i / 4) / W as usize);
            bbox = [
                bbox[0].min(x),
                bbox[1].min(y),
                bbox[2].max(x),
                bbox[3].max(y),
            ];
            i / 4
        })
        .collect::<std::collections::HashSet<_>>();
    assert!(
        edge_flips.len() <= 48 && max_diff <= 4,
        "vibrant text inside a cached container diverges from the uncached render \
         beyond fringe quantization: {} pixels differ by more than 1 (max {max_diff}, \
         within x {}..={} y {}..={})",
        edge_flips.len(),
        bbox[0],
        bbox[2],
        bbox[1],
        bbox[3]
    );
}

/// Regression: many cached containers re-rendering in ONE frame (the
/// inspector-populates-then-rebuild pattern in lumina-builder) used to
/// exhaust the SDF pipeline's 16 frame-uniform slots. The slot counter
/// wrapped, later writes clobbered earlier passes' viewports — buffer
/// writes are immediate, passes deferred — and the affected passes
/// rendered hugely zoomed at other containers' offsets. Twenty fresh
/// containers cost 21 slot writes (main + one per container RTT), past
/// the old budget; the frame must still match the uncached render.
#[test]
#[ignore = "requires GPU backend"]
fn many_containers_rerendering_in_one_frame_dont_clobber_uniform_slots() {
    fn tree_with(cache: bool) -> ViewTree {
        let mut root = View::new().with_style(|s| s.width_percent(100.0).height_percent(100.0));
        for i in 0..20 {
            let rounded = View::new()
                .key(format!("rounded-{i}"))
                .with_style(|s| {
                    s.width(40.0)
                        .height(20.0)
                        .corner_radius(Radius::Px(8.0))
                        .overflow(lumina::api::Overflow::Hidden)
                })
                .child(View::new().with_style(move |s| {
                    s.width_percent(100.0)
                        .height_percent(100.0)
                        .background(Color::srgb(0.1 * i as f32, 0.6, 0.4))
                }));
            let filler = View::new()
                .text(format!("C{i}"))
                .font_size(10.0)
                .with_style(move |s| {
                    s.width(45.0)
                        .height(60.0)
                        .background(Color::srgb(0.8, 0.1 * i as f32, 0.3))
                        .text_color(Color::WHITE)
                });
            let scroller = View::new()
                .key(format!("scroller-{i}"))
                .with_style(move |s| {
                    s.width(45.0)
                        .height(30.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(cache)
                })
                .child(filler)
                .child(rounded);
            root = root.child(scroller);
        }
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
    let edge_flips = cached
        .iter()
        .zip(uncached.iter())
        .enumerate()
        .filter(|(_, (a, b))| (**a as i32 - **b as i32).unsigned_abs() > 1)
        .map(|(i, _)| i / 4)
        .collect::<std::collections::HashSet<_>>();
    assert!(
        edge_flips.len() <= 64,
        "a frame that re-renders many cached containers diverged from the uncached \
         render: {} pixels differ by more than 1 — frame-uniform slots clobbered?",
        edge_flips.len()
    );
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
    use lumina::TextOverflow;
    use lumina::api::{Quad, Style, View};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::layout::{ClippedQuadGroup, PositionedText, ScrollContainerInfo};

    let config = HeadlessConfig::new(W, H).with_text().software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("headless context with text");

    let make_text = |scroll_key: Option<String>| PositionedText {
        view_id: View::new().id(),
        text: "HELLO PANELS".to_string(),
        x: 165.0,
        y: 55.0,
        z_index: 1.0,
        width: 130.0,
        height: 30.0,
        font_size: 22.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: Some([160.0, 30.0, 150.0, 100.0]),
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: scroll_key,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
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
        let quad = Quad {
            position: [160.0, 30.0, 0.0],
            size: [150.0, 100.0],
            style: Style::new().background(Color::srgb(0.05, 0.05, 0.1)),
            render_layer: Default::default(),
            camera: None,
        };
        let groups = vec![ClippedQuadGroup {
            clip_rect: Some([160.0, 30.0, 150.0, 100.0]),
            quads: vec![quad],
            scroll_container_key: scroll_key.clone(),
            ..Default::default()
        }];
        let infos: Vec<ScrollContainerInfo> = scroll_key
            .iter()
            .map(|k| ScrollContainerInfo {
                key: k.clone(),
                bounds: [160.0, 30.0, 150.0, 100.0],
                clip: [160.0, 30.0, 150.0, 100.0],
                offset: (0.0, 0.0),
                overscan: [0.0; 4],
                z: 0.0,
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
                &[],
                true,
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
