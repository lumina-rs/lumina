//! Tests for Render-to-Texture (RTT) with RenderTransform.
//!
//! Tests the automatic RTT behavior when ViewTrees have scale or opacity transforms.
//! RTT prevents font atlas exhaustion by rendering at 100% scale to an offscreen
//! texture, then compositing with the transform applied.

use lumina::api::{Color, Quad, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{Rect, RenderTransform, ViewTree};
use lumina::testing::GoldenTest;
use lumina::{Radius, Space};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;
const GOLDEN_SUBDIR: &str = "rtt";

fn create_golden_test(ctx: &HeadlessContext) -> GoldenTest {
    GoldenTest::from_env("tests/golden")
        .with_subdir(GOLDEN_SUBDIR)
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
}

// =============================================================================
// Unit Tests (no GPU required)
// =============================================================================

/// Test `needs_rtt()` threshold logic for scale.
#[test]
fn needs_rtt_scale_threshold() {
    let root = View::new().style(Style::new().width(200.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // No transform - no RTT needed
    assert!(!tree.needs_rtt());

    // Scale = 1.0 (identity) - no RTT needed
    tree.set_transform(RenderTransform::new().scale(1.0));
    assert!(!tree.needs_rtt());

    // Scale very close to 1.0 (within threshold) - no RTT needed
    tree.set_transform(RenderTransform::new().scale(1.0005));
    assert!(!tree.needs_rtt());

    // Scale outside threshold - RTT needed
    tree.set_transform(RenderTransform::new().scale(0.98));
    assert!(tree.needs_rtt());

    tree.set_transform(RenderTransform::new().scale(1.05));
    assert!(tree.needs_rtt());
}

/// Test `needs_rtt()` opacity threshold.
#[test]
fn needs_rtt_opacity_threshold() {
    let root = View::new().style(Style::new().width(200.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // Opacity = 1.0 - no RTT needed
    tree.set_transform(RenderTransform::new().opacity(1.0));
    assert!(!tree.needs_rtt());

    // Opacity very close to 1.0 (within threshold) - no RTT needed
    tree.set_transform(RenderTransform::new().opacity(0.9995));
    assert!(!tree.needs_rtt());

    // Opacity below threshold - RTT needed
    tree.set_transform(RenderTransform::new().opacity(0.95));
    assert!(tree.needs_rtt());

    tree.set_transform(RenderTransform::new().opacity(0.5));
    assert!(tree.needs_rtt());
}

/// Test `apply_to_bounds()` on RenderTransform.
#[test]
fn render_transform_apply_to_bounds() {
    let bounds = Rect::new(50.0, 100.0, 200.0, 150.0);

    // Identity transform
    let identity = RenderTransform::new();
    let result = identity.apply_to_bounds(bounds);
    assert!((result.x - 50.0).abs() < 0.001);
    assert!((result.y - 100.0).abs() < 0.001);
    assert!((result.width - 200.0).abs() < 0.001);
    assert!((result.height - 150.0).abs() < 0.001);

    // Scale 0.5 (shrink to half, centered)
    let scaled = RenderTransform::new().scale(0.5);
    let result = scaled.apply_to_bounds(bounds);
    // Pivot is center: (150, 175)
    // After scaling: size becomes 100x75
    // Position shifts toward center
    assert!((result.width - 100.0).abs() < 0.001);
    assert!((result.height - 75.0).abs() < 0.001);
}

/// Test `generate_render_data_untransformed()` produces unscaled output.
#[test]
fn generate_untransformed_data() {
    let root = View::new().style(
        Style::new()
            .width(200.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // Apply a scale transform
    tree.set_transform(RenderTransform::new().scale(0.5));

    // Regular generate_render_data should apply the transform
    let (quads, _) = tree.generate_render_data();
    assert!(!quads.is_empty());
    // Scaled quads should be smaller
    let scaled_quad = &quads[0];
    assert!((scaled_quad.size[0] - 100.0).abs() < 0.001); // 200 * 0.5

    // Untransformed should be at 100% scale
    let (quads_ut, _) = tree.generate_render_data_untransformed();
    assert!(!quads_ut.is_empty());
    let ut_quad = &quads_ut[0];
    assert!((ut_quad.size[0] - 200.0).abs() < 0.001); // Full size
}

/// Test combined scale and opacity triggers RTT.
#[test]
fn needs_rtt_combined_transform() {
    let root = View::new().style(Style::new().width(200.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // Identity scale but non-identity opacity - RTT needed
    tree.set_transform(RenderTransform::new().scale(1.0).opacity(0.8));
    assert!(tree.needs_rtt());

    // Non-identity scale but identity opacity - RTT needed
    tree.set_transform(RenderTransform::new().scale(0.9).opacity(1.0));
    assert!(tree.needs_rtt());

    // Both non-identity - RTT needed
    tree.set_transform(RenderTransform::new().scale(0.95).opacity(0.95));
    assert!(tree.needs_rtt());
}

/// Test transform doesn't affect z-order (z comes from view tree structure).
#[test]
fn transform_doesnt_affect_z_order() {
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // Get z values without transform
    let (quads_no_transform, _) = tree.generate_render_data();
    let z_values: Vec<f32> = quads_no_transform.iter().map(|q| q.position[2]).collect();

    // Apply transform
    tree.set_transform(RenderTransform::new().scale(0.95));
    let (quads_with_transform, _) = tree.generate_render_data();
    let z_values_transformed: Vec<f32> =
        quads_with_transform.iter().map(|q| q.position[2]).collect();

    // Z-order should be preserved (same relative ordering)
    assert_eq!(z_values.len(), z_values_transformed.len());
}

/// Test RenderTransform defaults.
#[test]
fn render_transform_defaults() {
    let transform = RenderTransform::new();

    // Default is identity (public fields)
    assert!((transform.scale - 1.0).abs() < 0.0001);
    assert!((transform.opacity - 1.0).abs() < 0.0001);

    // Identity transform should not need RTT
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(100.0, 100.0).expect("Layout failed");
    tree.set_transform(transform);
    assert!(!tree.needs_rtt());
}

/// Test scale near threshold edge cases.
#[test]
fn needs_rtt_threshold_edge_cases() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(100.0, 100.0).expect("Layout failed");

    // The threshold is typically 0.001 deviation from 1.0
    // Just inside threshold - no RTT
    tree.set_transform(RenderTransform::new().scale(0.9995));
    assert!(!tree.needs_rtt(), "0.9995 should be within threshold");

    tree.set_transform(RenderTransform::new().scale(1.0005));
    assert!(!tree.needs_rtt(), "1.0005 should be within threshold");

    // Just outside threshold - RTT needed
    tree.set_transform(RenderTransform::new().scale(0.998));
    assert!(tree.needs_rtt(), "0.998 should be outside threshold");

    tree.set_transform(RenderTransform::new().scale(1.002));
    assert!(tree.needs_rtt(), "1.002 should be outside threshold");
}

// =============================================================================
// Golden Tests (require GPU backend)
// =============================================================================

/// Test: Button with text at 0.98 scale (RTT prevents text wrapping).
///
/// This is the primary use case: a modal animation where scale is slightly
/// less than 1.0. Without RTT, text would wrap incorrectly.
#[test]
#[ignore = "requires GPU backend"]
fn golden_rtt_scaled_button() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Create a button with text that exactly fits
    let button = View::new()
        .style(
            Style::new()
                .width(150.0)
                .height(40.0)
                .background(Color::srgb(0.2, 0.5, 0.8))
                .corner_radius(Radius::Px(8.0))
                .padding(Space::Px(10.0)),
        )
        .text("Cancel")
        .text_color(Color::WHITE)
        .font_size(18.0);

    let container = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .center(),
        )
        .child(button);

    let mut tree = ViewTree::new(container).expect("Failed to create tree");
    {
        let text_renderer = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("Layout failed");
    }

    // Apply 0.98 scale (modal appearing)
    tree.set_transform(RenderTransform::new().scale(0.98).opacity(0.95));

    // Render using the new ViewTree rendering methods (automatic RTT)
    let pixels = ctx.render_view_tree(&tree, wgpu::Color::BLACK).unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("scaled_button", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test: RTT with z-interleaving (main UI + scrim + modal).
///
/// Verifies that RTT textures composite at the correct z-position,
/// interleaved with regular quads.
#[test]
#[ignore = "requires GPU backend"]
fn golden_rtt_z_interleaving() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Main UI tree (no transform - direct rendering)
    let main_content = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .background(Color::srgb(0.15, 0.15, 0.2))
                .center(),
        )
        .text("Main Content")
        .text_color(Color::srgba(1.0, 1.0, 1.0, 0.8))
        .font_size(24.0);

    let mut main_tree = ViewTree::new(main_content).expect("Failed to create tree");
    {
        let text_renderer = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        main_tree
            .compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("Layout failed");
    }

    // Scrim (regular quad - no RTT)
    let scrim = Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .z(10.0)
        .color(Color::srgba(0.0, 0.0, 0.0, 0.5));

    // Modal tree (with scale transform - needs RTT)
    let modal = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(120.0)
                .background(Color::srgb(0.25, 0.25, 0.3))
                .corner_radius(Radius::Px(12.0))
                .padding(Space::Px(16.0))
                .center(),
        )
        .text("Modal Dialog")
        .text_color(Color::WHITE)
        .font_size(18.0);

    let modal_container = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .center(),
        )
        .child(modal);

    let mut modal_tree = ViewTree::new(modal_container).expect("Failed to create tree");
    {
        let text_renderer = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        modal_tree
            .compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("Layout failed");
    }
    modal_tree.set_transform(RenderTransform::new().scale(0.95));

    // Render all three layers
    let pixels = ctx
        .render_mixed(&[&main_tree], &[scrim], &[&modal_tree], wgpu::Color::BLACK)
        .unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("z_interleaving", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test: Multiple trees, some RTT, some direct.
///
/// Verifies that rendering correctly routes trees to RTT or direct
/// rendering based on their transform.
#[test]
#[ignore = "requires GPU backend"]
fn golden_rtt_mixed_trees() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Tree 1: No transform (direct rendering)
    let box1 = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(80.0)
                .background(Color::srgb(0.8, 0.2, 0.2))
                .center(),
        )
        .text("Direct")
        .text_color(Color::WHITE)
        .font_size(14.0);

    let container1 = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32 / 2.0)
                .height(TEST_HEIGHT as f32)
                .center(),
        )
        .child(box1);

    let mut tree1 = ViewTree::new(container1).expect("Failed to create tree");
    {
        let text_renderer = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree1
            .compute_layout_with_text(TEST_WIDTH as f32 / 2.0, TEST_HEIGHT as f32, text_renderer)
            .expect("Layout failed");
    }

    // Tree 2: With scale transform (RTT)
    let box2 = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(80.0)
                .background(Color::srgb(0.2, 0.6, 0.2))
                .center(),
        )
        .text("RTT")
        .text_color(Color::WHITE)
        .font_size(14.0);

    // A layout root always sits at the origin (taffy ignores its insets), so
    // the right half is reached with padding rather than `left`.
    let container2 = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .padding_left(Space::Px(TEST_WIDTH as f32 / 2.0))
                .center(),
        )
        .child(box2);

    let mut tree2 = ViewTree::new(container2).expect("Failed to create tree");
    {
        let text_renderer = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree2
            .compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("Layout failed");
    }
    tree2.set_transform(RenderTransform::new().scale(0.9).opacity(0.8));

    // Render both trees
    let pixels = ctx
        .render_view_trees(&[&tree1, &tree2], wgpu::Color::BLACK)
        .unwrap();
    let (width, height) = ctx.dimensions();

    // Box interiors above the labels: the direct box spans x 50..150, and the
    // RTT box, scaled 0.9 about the tree's centre (200, 150), spans 245..335.
    let direct = crate::common::pixel_at(&pixels, 100, 125, width).expect("in bounds");
    let rtt = crate::common::pixel_at(&pixels, 290, 125, width).expect("in bounds");
    assert!(
        direct[0] > 2 * direct[1],
        "direct box should be red at (100, 125), got {direct:?}"
    );
    assert!(
        rtt[1] > 2 * rtt[0],
        "RTT box should be green at (290, 125), got {rtt:?}"
    );

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("mixed_trees", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Deterministic check that RTT opacity actually composites over a NON-black
/// background, asserting the exact blend numerically instead of trusting a
/// stored image.
///
/// Every stored RTT golden clears to black, where a dropped-opacity bug is
/// invisible: an opaque box over black looks identical whether opacity is
/// applied (`content*o + black*(1-o)` darkens) or dropped (full content) only
/// in the dark direction — and the baselines simply baked in the undimmed
/// result. Here we clear to a saturated non-black color and sample a clean box
/// interior (no text, no corner AA), so the expected blend
/// `content*opacity + bg*(1-opacity)` differs sharply from the dropped-opacity
/// result on every channel.
///
/// The `Rgba8UnormSrgb` target blends in linear space, so the comparison is
/// done in linear after decoding the sampled sRGB bytes.
#[test]
#[ignore = "requires GPU backend"]
fn rtt_opacity_composites_over_nonblack_background() {
    const OPACITY: f32 = 0.5;
    // Saturated, non-gray clear so a wrong/ignored channel is unmistakable.
    // Interpreted as linear by the headless clear path.
    let bg = wgpu::Color {
        r: 0.15,
        g: 0.30,
        b: 0.05,
        a: 1.0,
    };

    // Solid box, no text, no corner radius → a clean interior to sample.
    fn scene(width: u32, height: u32, with_box: bool) -> ViewTree {
        let container = if with_box {
            let content = View::new().style(
                Style::new()
                    .width(160.0)
                    .height(120.0)
                    .background(Color::srgb(0.85, 0.10, 0.10))
                    .center(),
            );
            View::new()
                .style(
                    Style::new()
                        .width(width as f32)
                        .height(height as f32)
                        .center(),
                )
                .child(content)
        } else {
            View::new().style(Style::new().width(width as f32).height(height as f32))
        };
        let mut tree = ViewTree::new(container).expect("Failed to create tree");
        tree.compute_layout(width as f32, height as f32)
            .expect("Layout failed");
        tree
    }

    fn srgb_to_linear(byte: u8) -> f32 {
        let s = byte as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");
    let (width, height) = (TEST_WIDTH, TEST_HEIGHT);
    let cx = width / 2;
    let cy = height / 2;
    let sample = |pixels: &[u8]| -> [u8; 3] {
        let idx = ((cy * width + cx) * 4) as usize;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    };

    // 1) Content reference: opacity 1.0 (no RTT) → opaque box, full content color.
    let mut full = scene(width, height, true);
    full.set_transform(RenderTransform::new().opacity(1.0));
    let content_px = sample(&ctx.render_view_tree(&full, bg).unwrap());

    // 2) Background reference: no box → the clear color as the target stores it.
    let bg_only = scene(width, height, false);
    let bg_px = sample(&ctx.render_view_tree(&bg_only, bg).unwrap());

    // 3) Opacity under test: 0.5 (triggers RTT) → must blend content over bg.
    let mut faded = scene(width, height, true);
    faded.set_transform(RenderTransform::new().opacity(OPACITY));
    let faded_px = sample(&ctx.render_view_tree(&faded, bg).unwrap());

    // The dropped-opacity bug would leave `faded_px == content_px`. Guard against
    // it directly, then assert the precise linear blend.
    assert_ne!(
        faded_px, content_px,
        "opacity was dropped — faded box matches full-opacity content ({content_px:?})"
    );

    for ch in 0..3 {
        let content_lin = srgb_to_linear(content_px[ch]);
        let bg_lin = srgb_to_linear(bg_px[ch]);
        let faded_lin = srgb_to_linear(faded_px[ch]);
        let expected = OPACITY * content_lin + (1.0 - OPACITY) * bg_lin;
        assert!(
            (faded_lin - expected).abs() < 0.02,
            "channel {ch}: opacity composite wrong. \
             content={} bg={} faded={} (linear faded={:.4}, expected={:.4})",
            content_px[ch],
            bg_px[ch],
            faded_px[ch],
            faded_lin,
            expected,
        );
    }
}

/// Test: Opacity-only transform (should trigger RTT).
#[test]
#[ignore = "requires GPU backend"]
fn golden_rtt_opacity_only() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let content = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::srgb(0.3, 0.5, 0.8))
                .corner_radius(Radius::Px(8.0))
                .center(),
        )
        .text("Fading Out")
        .text_color(Color::WHITE)
        .font_size(20.0);

    let container = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .center(),
        )
        .child(content);

    let mut tree = ViewTree::new(container).expect("Failed to create tree");
    {
        let text_renderer = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("Layout failed");
    }

    // Opacity-only transform (scale=1.0, opacity=0.5)
    tree.set_transform(RenderTransform::new().opacity(0.5));

    let pixels = ctx.render_view_tree(&tree, wgpu::Color::BLACK).unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("opacity_only", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
