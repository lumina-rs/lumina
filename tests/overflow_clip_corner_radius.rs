//! Tests for overflow:hidden + corner_radius clipping.
//!
//! Verifies that children of a container with `overflow: Hidden` and non-zero
//! `corner_radii` are clipped to the parent's rounded rectangle boundary.
//!
//! The headless path (`render_clipped_view_tree`) is known to work correctly.
//! The live path (`generate_clipped_scene_with_cache` → `render_clipped_quads`)
//! has a bug where stencil-clipped children disappear entirely.

use lumina::api::{AlignItems, Color, JustifyContent, Overflow, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;

const W: u32 = 200;
const H: u32 = 100;
const BG: wgpu::Color = wgpu::Color::BLACK;

/// Build a container with overflow:hidden + corner_radius, containing a red child
/// that fills it entirely. The child should be clipped to the rounded rect.
fn rounded_clip_container() -> View {
    let child = View::new().with_style(|s| {
        s.width_percent(100.0)
            .height_percent(100.0)
            .background(Color::RED)
    });

    View::new()
        .with_style(|s| {
            s.width(180.0)
                .height(80.0)
                .overflow(Overflow::Hidden)
                .corner_radius(16.0)
        })
        .child(child)
}

/// Wraps the test content in a full-viewport container for layout.
fn test_scene() -> View {
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .center()
                .background(Color::BLACK)
        })
        .child(rounded_clip_container())
}

// =============================================================================
// Headless path: render_clipped_view_tree (known working)
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn overflow_hidden_corner_radius_clips_child_headless() {
    let config = HeadlessConfig::new(W, H);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let ui = test_scene();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");

    // The container is centered: at (10, 10) with size 180x80 in a 200x100 viewport.
    // The child fills the container with red. Corners should be clipped (black).
    // Interior should be red.

    let pixel_at = |x: u32, y: u32| -> (u8, u8, u8, u8) {
        let idx = ((y * W + x) * 4) as usize;
        (
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        )
    };

    // Center of the container should be red
    let (r, g, b, _) = pixel_at(W / 2, H / 2);
    assert!(
        r > 200 && g < 50 && b < 50,
        "Center should be red (child visible), got ({r}, {g}, {b})"
    );

    // Top-left corner of the container (inside the radius) should be black (clipped)
    // The container is at ~(10, 10). The corner radius is 16.
    // Pixel at (11, 11) is well inside the clipped corner area.
    let (r, g, b, _) = pixel_at(11, 11);
    assert!(
        r < 50 && g < 50 && b < 50,
        "Top-left corner should be black (clipped by rounded rect), got ({r}, {g}, {b})"
    );

    // Top-right corner should also be black
    let (r, g, b, _) = pixel_at(188, 11);
    assert!(
        r < 50 && g < 50 && b < 50,
        "Top-right corner should be black (clipped), got ({r}, {g}, {b})"
    );

    // A point just inside the container (past the corner radius) should be red
    // At x=30, y=50 — well inside the rounded rect
    let (r, g, b, _) = pixel_at(30, 50);
    assert!(
        r > 200 && g < 50 && b < 50,
        "Interior point should be red, got ({r}, {g}, {b})"
    );
}

// =============================================================================
// Scene generation: verify groups have correct alpha mask (not stencil)
// =============================================================================

#[test]
fn overflow_hidden_corner_radius_generates_alpha_mask_groups() {
    let ui = test_scene();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    // Test the uncached scene generation path (same producer the headless
    // overlay/transition compositing uses for immutably-borrowed trees).
    let interaction = lumina::layout::InteractionContext::new();
    let groups_headless = tree
        .generate_clipped_scene_uncached(&interaction, 0.0)
        .quad_groups;

    let mask_groups: Vec<_> = groups_headless
        .iter()
        .filter(|g| g.alpha_mask.is_some())
        .collect();

    assert!(
        !mask_groups.is_empty(),
        "Headless path: overflow:hidden + corner_radius should produce alpha mask groups"
    );

    // The mask group should contain the child quad (red)
    let child_group = &mask_groups[0];
    assert!(
        !child_group.quads.is_empty(),
        "Alpha mask group should contain child quads"
    );
    let mask = child_group.alpha_mask.as_ref().unwrap();
    assert_eq!(
        mask.corner_radii,
        [16.0, 16.0, 16.0, 16.0],
        "Alpha mask should have 16px corner radii"
    );
    assert_eq!(
        mask.feather, 0.0,
        "Auto-promoted mask should use 0.0 feather"
    );

    // Should NOT have stencil clips (auto-promotion goes to alpha mask now)
    assert!(
        child_group.clip_shapes.is_empty(),
        "Auto-promoted overflow:hidden should not produce stencil clips"
    );

    // The mask group should also have a clip_rect (from overflow:hidden)
    assert!(
        child_group.clip_rect.is_some(),
        "overflow:hidden + corner_radius group should have BOTH clip_rect AND alpha_mask"
    );

    // Test the live generation path (generate_clipped_scene_with_cache)
    let cached_keys = std::collections::HashSet::new();
    let scene = tree.generate_clipped_scene_with_cache(&interaction, 0.0, &cached_keys);

    let mask_groups_live: Vec<_> = scene
        .quad_groups
        .iter()
        .filter(|g| g.alpha_mask.is_some())
        .collect();

    assert!(
        !mask_groups_live.is_empty(),
        "Live path: overflow:hidden + corner_radius should produce alpha mask groups"
    );

    // Compare: both paths should produce equivalent mask groups
    assert_eq!(
        mask_groups.len(),
        mask_groups_live.len(),
        "Both paths should produce the same number of alpha mask groups"
    );

    let headless_group = &mask_groups[0];
    let live_group = &mask_groups_live[0];

    assert_eq!(
        headless_group.clip_rect, live_group.clip_rect,
        "clip_rect should match between paths"
    );

    let headless_mask = headless_group.alpha_mask.as_ref().unwrap();
    let live_mask = live_group.alpha_mask.as_ref().unwrap();

    assert_eq!(
        headless_mask.bounds, live_mask.bounds,
        "alpha_mask bounds should match"
    );
    assert_eq!(
        headless_mask.corner_radii, live_mask.corner_radii,
        "alpha_mask corner_radii should match"
    );
    assert_eq!(
        headless_group.quads.len(),
        live_group.quads.len(),
        "quad count should match between paths"
    );
}

// =============================================================================
// Test at scale 2.0 — reproduces the live Retina renderer conditions
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn overflow_hidden_corner_radius_at_scale_2() {
    // Physical size is 2x logical to simulate Retina
    let phys_w = W * 2;
    let phys_h = H * 2;

    // Create headless context at 2x physical size
    let config = HeadlessConfig::new(phys_w, phys_h);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Set scale factor to 2.0 on the compositor (simulating Retina)
    ctx.compositor_mut().set_scale_factor(2.0);

    // Generate groups at LOGICAL size (same as the live path)
    let ui = test_scene();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let interaction = lumina::layout::InteractionContext::new();
    let cached_keys = std::collections::HashSet::new();
    let scene = tree.generate_clipped_scene_with_cache(&interaction, 0.0, &cached_keys);

    // Feed groups into render_clipped_quads (the path both headless & live use)
    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let target_view = ctx.render_target().view.clone();

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Scale 2x test"),
    });

    ctx.compositor_mut()
        .render_clipped_quads(
            &mut encoder,
            &target_view,
            &scene.quad_groups,
            Some(Color::BLACK),
            0.0,
            None,
            0,
            &scene.scroll_containers,
            &[],
            false,
        )
        .expect("render_clipped_quads at scale 2.0");

    queue.submit(std::iter::once(encoder.finish()));
    let pixels = ctx.read_pixels().expect("read_pixels");

    // At 2x scale, the container is at physical (20, 20) with size 360x160.
    // Center of the physical viewport should be red.
    let pixel_at = |x: u32, y: u32| -> (u8, u8, u8, u8) {
        let idx = ((y * phys_w + x) * 4) as usize;
        (
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        )
    };

    // Center of the physical viewport (logical center scaled by 2)
    let (r, g, b, _) = pixel_at(phys_w / 2, phys_h / 2);
    assert!(
        r > 200 && g < 50 && b < 50,
        "Center should be red at scale 2.0, got ({r}, {g}, {b}). \
         If black, the stencil is rejecting all pixels (the live renderer bug)."
    );

    // Interior point (logical 30, 50 → physical 60, 100)
    let (r, g, b, _) = pixel_at(60, 100);
    assert!(
        r > 200 && g < 50 && b < 50,
        "Interior should be red at scale 2.0, got ({r}, {g}, {b})"
    );
}

// =============================================================================
// Realistic: number-input-like structure (container + border + child buttons)
// =============================================================================

/// Mimics the lumina-ui number input structure:
/// Container (overflow:hidden, corner_radius, border, background)
///   ├── Left button (green background)
///   ├── Value area (flex-grow, transparent bg)
///   └── Right button (blue background)
fn number_input_like() -> View {
    let left_btn = View::new().with_style(|s| {
        s.width(40.0)
            .height_percent(100.0)
            .background(Color::GREEN)
            .justify(JustifyContent::Center)
            .align(AlignItems::Center)
    });

    let value_area = View::new().with_style(|s| {
        s.flex_grow(1.0)
            .height_percent(100.0)
            .background(Color::srgb(0.15, 0.15, 0.2))
    });

    let right_btn = View::new().with_style(|s| {
        s.width(40.0)
            .height_percent(100.0)
            .background(Color::BLUE)
            .justify(JustifyContent::Center)
            .align(AlignItems::Center)
    });

    View::new()
        .with_style(|s| {
            s.width(180.0)
                .height(40.0)
                .row()
                .align(AlignItems::Center)
                .overflow(Overflow::Hidden)
                .background(Color::srgb(0.1, 0.1, 0.15))
                .border(1.0, Color::srgb(0.3, 0.3, 0.35))
                .corner_radius(8.0)
        })
        .children(vec![left_btn, value_area, right_btn])
}

#[test]
#[ignore = "requires GPU backend"]
fn number_input_buttons_visible_headless() {
    let w = 200u32;
    let h = 60u32;

    let config = HeadlessConfig::new(w, h);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let ui = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .center()
                .background(Color::BLACK)
        })
        .child(number_input_like());

    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(w as f32, h as f32).unwrap();

    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");

    let pixel_at = |x: u32, y: u32| -> (u8, u8, u8, u8) {
        let idx = ((y * w + x) * 4) as usize;
        (
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        )
    };

    // Container is centered: at (10, 10) with size 180x40
    // Left button: 40px wide green, starting at x=10+1(border)=11, so sample at (25, 30)
    let (r, g, b, _) = pixel_at(25, 30);
    assert!(
        g > 100,
        "Left button should be green (visible through stencil), got ({r}, {g}, {b})"
    );

    // Right button: 40px wide blue, ending at x=190-1=189, so sample at (175, 30)
    let (r, g, b, _) = pixel_at(175, 30);
    assert!(
        b > 100,
        "Right button should be blue (visible through stencil), got ({r}, {g}, {b})"
    );

    // Value area: dark background in the middle
    let (r, g, b, _) = pixel_at(100, 30);
    // Should be the dark value area background, not black (clipped)
    assert!(
        r > 10 || g > 10 || b > 10,
        "Value area should be visible (dark bg, not pure black), got ({r}, {g}, {b})"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn number_input_buttons_visible_at_scale_2() {
    let w = 200u32;
    let h = 60u32;
    let phys_w = w * 2;
    let phys_h = h * 2;

    let config = HeadlessConfig::new(phys_w, phys_h);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    ctx.compositor_mut().set_scale_factor(2.0);

    let ui = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .center()
                .background(Color::BLACK)
        })
        .child(number_input_like());

    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(w as f32, h as f32).unwrap();

    let interaction = lumina::layout::InteractionContext::new();
    let cached_keys = std::collections::HashSet::new();
    let scene = tree.generate_clipped_scene_with_cache(&interaction, 0.0, &cached_keys);

    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let target_view = ctx.render_target().view.clone();

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Number input scale 2x"),
    });

    ctx.compositor_mut()
        .render_clipped_quads(
            &mut encoder,
            &target_view,
            &scene.quad_groups,
            Some(Color::BLACK),
            0.0,
            None,
            0,
            &scene.scroll_containers,
            &[],
            false,
        )
        .expect("render_clipped_quads");

    queue.submit(std::iter::once(encoder.finish()));
    let pixels = ctx.read_pixels().expect("read_pixels");

    let pixel_at = |x: u32, y: u32| -> (u8, u8, u8, u8) {
        let idx = ((y * phys_w + x) * 4) as usize;
        (
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        )
    };

    // At 2x scale, logical (25, 30) → physical (50, 60)
    let (r, g, b, _) = pixel_at(50, 60);
    assert!(
        g > 100,
        "Left button should be green at scale 2.0, got ({r}, {g}, {b}). \
         If black, the stencil is rejecting all pixels."
    );

    // At 2x scale, logical (175, 30) → physical (350, 60)
    let (r, g, b, _) = pixel_at(350, 60);
    assert!(
        b > 100,
        "Right button should be blue at scale 2.0, got ({r}, {g}, {b})"
    );
}
