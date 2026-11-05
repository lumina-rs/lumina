//! Tests for overflow:hidden + corner_radius clipping.
//!
//! Verifies that children of a container with `overflow: Hidden` and non-zero
//! `corner_radii` are clipped to the parent's rounded rectangle boundary,
//! through both the headless path (`render_clipped_view_tree`) and the live
//! path (`generate_clipped_scene_with_cache` → `render_clipped_quads`),
//! including at scale 2.0 (the Retina renderer conditions where the live
//! path once rejected every stencil-clipped pixel).
//!
//! The fixtures carry text so the glyph route through the clip groups is
//! exercised alongside the quads — quad-only fixtures let two builder
//! regressions ship while this suite stayed green.

use lumina::Radius;
use lumina::api::{AlignItems, Color, JustifyContent, Overflow, TextAlign, TextValign, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;

const W: u32 = 200;
const H: u32 = 100;
const BG: wgpu::Color = wgpu::Color::BLACK;

/// Build a container with overflow:hidden + corner_radius, containing a red
/// child that fills it entirely plus a text label. The child should be
/// clipped to the rounded rect; the label rides through the same clip group
/// as the quads. Its position (container-local 60,48) keeps the glyphs away
/// from every pixel the tests sample for quad colors.
fn rounded_clip_container() -> View {
    let child = View::new().with_style(|s| {
        s.width_percent(100.0)
            .height_percent(100.0)
            .background(Color::RED)
    });

    let label = View::new().text("Clip").font_size(16.0).with_style(|s| {
        s.absolute()
            .top(48.0)
            .left(60.0)
            .width(80.0)
            .height(24.0)
            .text_color(Color::WHITE)
    });

    View::new()
        .with_style(|s| {
            s.width(180.0)
                .height(80.0)
                .overflow(Overflow::Hidden)
                .corner_radius(Radius::Px(16.0))
        })
        .child(child)
        .child(label)
}

/// Counts pixels whose channels are all above 200 — white glyph ink; the
/// fixtures' quads (red/green/blue fills, gray border) never reach that.
fn white_pixel_count(pixels: &[u8]) -> usize {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count()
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
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let ui = test_scene();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    lumina::testing::capture("overflow_clip_corner_radius/clips_child", &pixels, W, H)
        .expect("capture");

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

    // The label must ride through the clip group with the quads.
    let glyphs = white_pixel_count(&pixels);
    assert!(
        glyphs > 20,
        "text inside the clipped container must render: {glyphs} white pixels"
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
    let config = HeadlessConfig::new(phys_w, phys_h).with_text();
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

    // Fixture self-guard: the pixel assertions below can't tell "no text in
    // the scene" apart from "text dropped by the renderer".
    assert!(
        !scene.text.is_empty(),
        "fixture must produce text through scene generation"
    );
    ctx.compositor_mut()
        .queue_positioned_text(scene.text.to_vec());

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
    lumina::testing::capture(
        "overflow_clip_corner_radius/clips_child_2x",
        &pixels,
        phys_w,
        phys_h,
    )
    .expect("capture");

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

    // The label must survive the clip group at scale 2.0 as well.
    let glyphs = white_pixel_count(&pixels);
    assert!(
        glyphs > 20,
        "text inside the clipped container must render at scale 2.0: {glyphs} white pixels"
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

    // The value text rides through the same clip group as the button quads.
    // White on the dark value background; the color-sample assertions only
    // check floors ("not pure black") there, so glyphs can't disturb them.
    let value_area = View::new()
        .text("42")
        .font_size(18.0)
        .text_align(TextAlign::Center)
        .text_valign(TextValign::Center)
        .with_style(|s| {
            s.flex_grow(1.0)
                .height_percent(100.0)
                .background(Color::srgb(0.15, 0.15, 0.2))
                .text_color(Color::WHITE)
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
                .corner_radius(Radius::Px(8.0))
        })
        .children(vec![left_btn, value_area, right_btn])
}

#[test]
#[ignore = "requires GPU backend"]
fn number_input_buttons_visible_headless() {
    let w = 200u32;
    let h = 60u32;

    let config = HeadlessConfig::new(w, h).with_text();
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
    lumina::testing::capture("overflow_clip_corner_radius/number_input", &pixels, w, h)
        .expect("capture");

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

    // The value text must ride through the clip group with the quads.
    let glyphs = white_pixel_count(&pixels);
    assert!(
        glyphs > 10,
        "value text inside the clipped input must render: {glyphs} white pixels"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn number_input_buttons_visible_at_scale_2() {
    let w = 200u32;
    let h = 60u32;
    let phys_w = w * 2;
    let phys_h = h * 2;

    let config = HeadlessConfig::new(phys_w, phys_h).with_text();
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

    // Fixture self-guard: the pixel assertions below can't tell "no text in
    // the scene" apart from "text dropped by the renderer".
    assert!(
        !scene.text.is_empty(),
        "fixture must produce text through scene generation"
    );
    ctx.compositor_mut()
        .queue_positioned_text(scene.text.to_vec());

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
    lumina::testing::capture(
        "overflow_clip_corner_radius/number_input_2x",
        &pixels,
        phys_w,
        phys_h,
    )
    .expect("capture");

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

    // The value text must survive the clip group at scale 2.0 as well.
    let glyphs = white_pixel_count(&pixels);
    assert!(
        glyphs > 10,
        "value text inside the clipped input must render at scale 2.0: {glyphs} white pixels"
    );
}

// =============================================================================
// A rounded clip copies its content 1:1
// =============================================================================
//
// A rounded `overflow: hidden` renders its content offscreen and composites it
// through the rounded mask. The offscreen copy must not resample: away from
// the corners, the content shows exactly as a square clip shows it. One-pixel
// stripes make any resampling plain — stretched over a larger texture and
// sampled back, alternate pixels blend toward grey.

const PANEL: [f32; 4] = [40.0, 20.0, 120.0, 100.0];
const PANEL_RADIUS: f32 = 16.0;
const STRIPED_W: u32 = 200;
const STRIPED_H: u32 = 140;

/// One-pixel white stripes on black filling a `PANEL`-sized clip: vertical
/// ones in the top half, horizontal ones in the bottom.
fn striped_panel(radius: f32) -> View {
    let [_, _, w, h] = PANEL;
    let stripe = |x: f32, y: f32, sw: f32, sh: f32| {
        View::new().with_style(move |s| {
            s.absolute()
                .left(x)
                .top(y)
                .width(sw)
                .height(sh)
                .background(Color::WHITE)
        })
    };
    let mut panel = View::new().with_style(move |s| {
        s.width(w)
            .height(h)
            .background(Color::BLACK)
            .corner_radius(Radius::Px(radius))
            .overflow(Overflow::Hidden)
    });
    for column in (0..w as u32).step_by(2) {
        panel = panel.child(stripe(column as f32, 0.0, 1.0, h / 2.0));
    }
    for row in (h as u32 / 2..h as u32).step_by(2) {
        panel = panel.child(stripe(0.0, row as f32, w, 1.0));
    }
    panel
}

/// The striped panel at `PANEL`'s origin, inside a scroll container that
/// caches its content in a layer of its own when `cached`.
fn striped_scene(radius: f32, cached: bool) -> ViewTree {
    let [x, y, w, h] = PANEL;
    let scroller = View::new().key("scroller").with_style(move |s| {
        s.absolute()
            .left(x)
            .top(y)
            .width(w)
            .height(h)
            .overflow(Overflow::Scroll)
            .cache_scroll_content(cached)
    });
    let root = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0))
        .child(scroller.child(striped_panel(radius)));
    let mut tree = ViewTree::new(root).expect("striped tree");
    tree.compute_layout(STRIPED_W as f32, STRIPED_H as f32)
        .expect("striped layout");
    tree
}

/// Renders the striped scene and hands it to review, named by the clip's
/// shape, whether its scroller is cached, and the scale.
fn render_striped(radius: f32, cached: bool, scale: f32) -> Vec<u8> {
    let physical = |logical: u32| (logical as f32 * scale) as u32;
    let mut harness = pollster::block_on(lumina::testing::CompositorTestHarness::new_with_text(
        physical(STRIPED_W),
        physical(STRIPED_H),
    ))
    .expect("harness");
    harness.compositor_mut().set_scale_factor(scale);
    let mut tree = striped_scene(radius, cached);
    let scene = tree.generate_clipped_scene_with_cache(
        &lumina::layout::InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    let pixels = harness
        .render_clipped_groups_cached(&scene.quad_groups, BG, 1, &scene.scroll_containers, true)
        .expect("render");
    let shape = if radius > 0.0 { "rounded" } else { "square" };
    let layer = if cached { "cached" } else { "inline" };
    lumina::testing::capture(
        &format!("overflow_clip_corner_radius/striped_{shape}_{layer}_{scale}x"),
        &pixels,
        physical(STRIPED_W),
        physical(STRIPED_H),
    )
    .expect("capture");
    pixels
}

/// Asserts the rounded panel's interior — clear of the corners — matches the
/// square one's pixel for pixel.
fn assert_rounded_clip_copies_1_to_1(cached: bool, scale: f32) {
    let rounded = render_striped(PANEL_RADIUS, cached, scale);
    let square = render_striped(0.0, cached, scale);
    let [x, y, w, h] = PANEL.map(|v| v * scale);
    let inset = PANEL_RADIUS * scale;
    let width = (STRIPED_W as f32 * scale) as usize;
    let mut worst = (0u8, (0, 0));
    for py in (y + inset) as usize..(y + h - inset) as usize {
        for px in (x + inset) as usize..(x + w - inset) as usize {
            let i = (py * width + px) * 4;
            let diff = (0..3)
                .map(|c| rounded[i + c].abs_diff(square[i + c]))
                .max()
                .unwrap_or(0);
            if diff > worst.0 {
                worst = (diff, (px, py));
            }
        }
    }
    assert!(
        worst.0 <= 1,
        "rounded clip resamples its content (cached: {cached}, scale {scale}): \
         {} levels off the square clip at {:?}",
        worst.0,
        worst.1
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_clip_copies_its_content_1_to_1() {
    assert_rounded_clip_copies_1_to_1(false, 1.0);
    assert_rounded_clip_copies_1_to_1(false, 2.0);
}

#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_clip_in_a_cached_layer_copies_its_content_1_to_1() {
    assert_rounded_clip_copies_1_to_1(true, 1.0);
    assert_rounded_clip_copies_1_to_1(true, 2.0);
}

/// A rounded clip hanging off the window's top-left: its mask is the
/// container's own rounded rect, wherever the window cuts it. The card spans
/// (-30, -40) to (90, 80), so the window's corner falls inside its straight
/// sides, and the one corner that shows, bottom-right, is rounded.
#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_clip_past_the_windows_edge_keeps_its_own_corners() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("context");
    let card = View::new()
        .with_style(|s| {
            s.absolute()
                .left(-30.0)
                .top(-40.0)
                .width(120.0)
                .height(120.0)
                .corner_radius(Radius::Px(20.0))
                .overflow(Overflow::Hidden)
        })
        .child(View::new().with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .background(Color::RED)
        }));
    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(card);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    lumina::testing::capture(
        "overflow_clip_corner_radius/past_the_windows_edge",
        &pixels,
        W,
        H,
    )
    .expect("capture");
    let red = |x: u32, y: u32| pixels[((y * W + x) * 4) as usize] > 200;

    assert!(
        red(1, 1),
        "the window's corner is inside the card's straight sides"
    );
    assert!(
        red(88, 1),
        "so is the window's top edge, up to the card's right side"
    );
    assert!(red(30, 70), "inside the card");
    assert!(!red(89, 79), "the bottom-right corner is rounded off");
}

/// The same card in a cached scroller, scrolled so it starts 40 px above the
/// scroller's top: it renders into the scroller's texture, whose space starts
/// above the window, and its mask is still its own rounded rect.
#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_clip_scrolled_past_a_cached_scrollers_top_keeps_its_own_corners() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("context");
    let card = View::new()
        .with_style(|s| {
            s.width(120.0)
                .height(120.0)
                .flex_shrink(0.0)
                .corner_radius(Radius::Px(20.0))
                .overflow(Overflow::Hidden)
        })
        .child(View::new().with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .background(Color::RED)
        }));
    let spacer = View::new().with_style(|s| s.width(10.0).height(400.0).flex_shrink(0.0));
    let scroller = View::new()
        .key("list")
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .children(vec![card, spacer]);
    let mut tree = ViewTree::new(scroller).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree.set_scroll_offset_by_key("list", 0.0, -40.0);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    lumina::testing::capture(
        "overflow_clip_corner_radius/scrolled_past_a_cached_scrollers_top",
        &pixels,
        W,
        H,
    )
    .expect("capture");
    let red = |x: u32, y: u32| pixels[((y * W + x) * 4) as usize] > 200;

    assert!(
        red(1, 1),
        "the scroller's top crosses the card's straight sides"
    );
    assert!(red(60, 40), "inside the card");
    assert!(
        !red(119, 79),
        "the bottom-right corner, 80 px down, is rounded off"
    );
    assert!(!red(1, 79), "and so is the bottom-left");
}
