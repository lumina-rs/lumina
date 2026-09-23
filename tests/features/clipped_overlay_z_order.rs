//! Tests for overlay z-ordering in the clipped rendering path.
//!
//! Verifies that `render_clipped_view_tree` correctly renders overlays
//! so that overlay backgrounds occlude main-tree text (the fix for the
//! clipped pipeline z-order bug).

use lumina::api::{AlignItems, Color, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{Backdrop, OverlayLayer, ViewTree};
use lumina::{Radius, Space};

const W: u32 = 400;
const H: u32 = 300;
const BG: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.15,
    a: 1.0,
};

/// Build a main tree with white text labels filling the viewport.
fn main_tree_with_text() -> View {
    let mut rows = Vec::new();
    for row in 0..6 {
        rows.push(
            View::new()
                .text(format!("Row {row} text content"))
                .font_size(16.0)
                .text_color(Color::WHITE)
                .with_style(|s| s.padding(Space::Px(8.0))),
        );
    }
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.1, 0.1, 0.15))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(4.0))
                .center()
        })
        .children(rows)
}

/// Build an overlay with an opaque card.
fn overlay_card() -> View {
    View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0).center())
        .child(
            View::new()
                .with_style(|s| {
                    s.background(Color::srgb(0.3, 0.3, 0.9))
                        .corner_radius(Radius::Px(8.0))
                        .padding(Space::Px(24.0))
                        .column()
                        .gap(Space::Px(8.0))
                        .align(AlignItems::Center)
                })
                .child(
                    View::new()
                        .text("Overlay Card")
                        .font_size(20.0)
                        .text_color(Color::WHITE),
                ),
        )
}

// =============================================================================
// Test: Single overlay occludes main-tree text
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn clipped_overlay_occludes_main_text() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let ui = main_tree_with_text();
    let mut tree = ViewTree::new(ui).expect("tree");

    // Add a modal overlay with full opacity
    let overlay_view = overlay_card();
    let overlay_tree = ViewTree::new(overlay_view).expect("overlay tree");
    let mut layer = OverlayLayer::new("test-modal", overlay_tree).as_modal(0.8);
    layer.animation_progress = 1.0;
    tree.set_overlay(layer);

    // Layout
    {
        let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
        tree.compute_layout_with_text(W as f32, H as f32, measurer)
            .expect("layout");
    }

    // Render using the CLIPPED path
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");

    // The overlay card is blue (0.3, 0.3, 0.9) centered on the viewport.
    // The scrim is 80% black over the background.
    // Main-tree white text should NOT be visible in the card area.

    // Sample the center of the viewport (should be inside the blue card)
    let center_x = W / 2;
    let center_y = H / 2;
    let idx = ((center_y * W + center_x) * 4) as usize;
    let r = pixels[idx];
    let g = pixels[idx + 1];
    let b = pixels[idx + 2];

    // The card is blue — blue channel should dominate
    assert!(
        b > 150 && b > r && b > g,
        "Center pixel should be blue (card), got ({r}, {g}, {b}). \
         If white, main-tree text is bleeding through the overlay."
    );

    // Sample a point outside the card (should be scrimmed background, NOT bright white)
    let edge_x = 20u32;
    let edge_y = 20u32;
    let edge_idx = ((edge_y * W + edge_x) * 4) as usize;
    let er = pixels[edge_idx];
    let eg = pixels[edge_idx + 1];
    let eb = pixels[edge_idx + 2];

    // Scrimmed background: very dark. If white text is visible, it's wrong.
    assert!(
        er < 100 && eg < 100 && eb < 100,
        "Edge pixel should be dark (scrim), got ({er}, {eg}, {eb}). \
         Text may be rendering on top of scrim."
    );
}

// =============================================================================
// Test: Multiple stacked overlays — each occludes the previous
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn clipped_stacked_overlays_occlude_correctly() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let ui = main_tree_with_text();
    let mut tree = ViewTree::new(ui).expect("tree");

    // Overlay 0: red card
    let overlay0_view = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0).center())
        .child(
            View::new()
                .with_style(|s| {
                    s.background(Color::srgb(0.9, 0.2, 0.2))
                        .width(300.0)
                        .height(200.0)
                        .center()
                })
                .child(
                    View::new()
                        .text("First Overlay")
                        .font_size(16.0)
                        .text_color(Color::WHITE),
                ),
        );
    let overlay0_tree = ViewTree::new(overlay0_view).expect("overlay0 tree");
    let mut layer0 = OverlayLayer::new("overlay-0", overlay0_tree).backdrop(Backdrop::dim(0.5));
    layer0.animation_progress = 1.0;
    tree.set_overlay(layer0);

    // Overlay 1: green card (should occlude overlay 0's text)
    let overlay1_view = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0).center())
        .child(
            View::new()
                .with_style(|s| {
                    s.background(Color::srgb(0.2, 0.9, 0.2))
                        .width(200.0)
                        .height(120.0)
                        .center()
                })
                .child(
                    View::new()
                        .text("Second Overlay")
                        .font_size(16.0)
                        .text_color(Color::BLACK),
                ),
        );
    let overlay1_tree = ViewTree::new(overlay1_view).expect("overlay1 tree");
    let mut layer1 = OverlayLayer::new("overlay-1", overlay1_tree).backdrop(Backdrop::dim(0.3));
    layer1.animation_progress = 1.0;
    tree.set_overlay(layer1);

    {
        let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
        tree.compute_layout_with_text(W as f32, H as f32, measurer)
            .expect("layout");
    }

    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");

    // Center should be green (overlay 1 card)
    let cx = W / 2;
    let cy = H / 2;
    let idx = ((cy * W + cx) * 4) as usize;
    let r = pixels[idx];
    let g = pixels[idx + 1];
    let b = pixels[idx + 2];

    assert!(
        g > 150 && g > r && g > b,
        "Center pixel should be green (overlay 1), got ({r}, {g}, {b}). \
         Overlay 0's text or main text may be bleeding through."
    );
}

// =============================================================================
// Test: No overlay — clipped path renders text correctly
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn clipped_no_overlay_text_renders() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let ui = main_tree_with_text();
    let mut tree = ViewTree::new(ui).expect("tree");

    {
        let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
        tree.compute_layout_with_text(W as f32, H as f32, measurer)
            .expect("layout");
    }

    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");

    // Should have visible white text pixels
    let white_pixels = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();

    assert!(
        white_pixels > 100,
        "Expected visible white text, found only {white_pixels} white pixels"
    );
}
