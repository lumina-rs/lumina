//! Tests for RTT modal rendering bug.
//!
//! Replicates the lumina-ui overlay demo scenario:
//! - Background UI content
//! - Scrim overlay (animated opacity)
//! - Modal dialog with RenderTransform: offset + scale (0.98→1.0) + opacity (0→1)
//!
//! The modal animation starts at (scale=0.98, opacity=0) and ends at (scale=1.0, opacity=1).
//! RTT is forced for the entire animation to avoid visual glitches.

use lumina::api::{Color, Quad, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{RenderTransform, ViewTree};
use lumina::testing::GoldenTest;

const TEST_WIDTH: u32 = 800;
const TEST_HEIGHT: u32 = 600;
const GOLDEN_DIR: &str = "tests/golden/rtt_modal";

fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

fn create_golden_test() -> GoldenTest {
    GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(2)
        .with_create_if_missing(should_update_golden())
}

// =============================================================================
// UI Building (matching lumina-ui overlay demo)
// =============================================================================

/// Creates the main background UI content.
fn create_main_ui() -> View {
    let card_bg = Color::from_rgba(0.2, 0.2, 0.22, 1.0);
    let text_primary = Color::WHITE;
    let text_secondary = Color::from_rgba(0.7, 0.7, 0.7, 1.0);

    // Title
    let title = View::new()
        .style(Style::new().height(40.0))
        .text("Overlay System Demo")
        .font_size(28.0)
        .text_color(text_primary);

    let subtitle = View::new()
        .style(Style::new().height(24.0))
        .text("Press M to open a modal dialog")
        .font_size(14.0)
        .text_color(text_secondary);

    // Background card
    let bg_card = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(150.0)
                .background(card_bg)
                .corner_radius(12.0)
                .padding(24.0)
                .gap(8.0)
                .column(),
        )
        .child(
            View::new()
                .style(Style::new().height(24.0))
                .text("Background Content")
                .font_size(18.0)
                .text_color(text_primary),
        )
        .child(
            View::new()
                .style(Style::new().height(20.0))
                .text("This content will be dimmed when the modal opens.")
                .font_size(13.0)
                .text_color(text_secondary),
        );

    // Three small cards
    let small_card = |label: &str| {
        View::new()
            .style(
                Style::new()
                    .width(120.0)
                    .height(80.0)
                    .background(card_bg)
                    .corner_radius(12.0)
                    .center(),
            )
            .text(label)
            .font_size(16.0)
            .text_color(text_primary)
            .text_centered()
    };

    let cards_row = View::new()
        .style(Style::new().gap(16.0).row())
        .child(small_card("Card 1"))
        .child(small_card("Card 2"))
        .child(small_card("Card 3"));

    // Main layout
    View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .padding(32.0)
                .gap(24.0)
                .column(),
        )
        .child(title)
        .child(subtitle)
        .child(bg_card)
        .child(cards_row)
}

/// Creates the modal content (matching lumina-ui overlay demo).
fn create_modal_content() -> View {
    let card_bg = Color::from_rgba(0.2, 0.2, 0.22, 1.0);
    let text_primary = Color::WHITE;
    let text_secondary = Color::from_rgba(0.7, 0.7, 0.7, 1.0);
    let danger_bg = Color::from_rgba(0.8, 0.2, 0.2, 1.0);
    let surface_bg = Color::from_rgba(0.25, 0.25, 0.28, 1.0);

    let title = View::new()
        .style(Style::new().height(28.0))
        .text("Confirm Action")
        .font_size(20.0)
        .text_color(text_primary);

    let message = View::new()
        .style(Style::new().height(40.0))
        .text("Are you sure you want to proceed?\nThis action cannot be undone.")
        .font_size(14.0)
        .text_color(text_secondary);

    let cancel_btn = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .background(surface_bg)
                .corner_radius(8.0)
                .center(),
        )
        .text("Cancel")
        .font_size(14.0)
        .text_color(text_primary)
        .text_centered();

    let delete_btn = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(8.0, 16.0, 8.0, 16.0)
                .background(danger_bg)
                .corner_radius(8.0)
                .center(),
        )
        .text("Delete")
        .font_size(14.0)
        .text_color(Color::WHITE)
        .text_centered();

    let buttons = View::new()
        .style(Style::new().gap(12.0).row())
        .child(cancel_btn)
        .child(delete_btn);

    // Modal container with shadow
    // z_index=1000 ensures modal renders above scrim (z=999) and main UI (z=0)
    View::new()
        .style(
            Style::new()
                .width(340.0)
                .background(card_bg)
                .corner_radius(12.0)
                .padding(24.0)
                .gap(12.0)
                .column()
                .z_index(1000.0)
                .shadow(16.0, Color::BLACK.with_alpha(0.3), [0.0, 8.0]),
        )
        .child(title)
        .child(message)
        .child(buttons)
}

/// Helper: compute modal transform for a given animation progress.
/// Progress 0.0 = just opened (scale=0.98, opacity=0)
/// Progress 1.0 = fully open (scale=1.0, opacity=1.0)
///
/// Note: force_rtt is NOT set manually - set_transform() automatically
/// enables it when scale != 1.0 or opacity < 1.0, and locks it for the
/// duration of the animation.
fn modal_transform(progress: f32, viewport_width: f32, viewport_height: f32, modal_width: f32, modal_height: f32) -> RenderTransform {
    let scale = 0.98 + (0.02 * progress);
    let opacity = progress;

    // Center the modal in the viewport
    let center_x = (viewport_width - modal_width) / 2.0;
    let center_y = (viewport_height - modal_height) / 2.0;

    RenderTransform::new()
        .offset(center_x, center_y)
        .scale(scale)
        .opacity(opacity)
}

// =============================================================================
// Golden Tests
// =============================================================================

/// Test: Modal at animation progress 0.5 (mid-animation).
///
/// This is the primary test - replicating the scenario where the bug appears.
/// At progress=0.5: scale=0.99, opacity=0.5
#[test]
#[ignore = "requires GPU backend"]
fn golden_modal_mid_animation() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Build main UI
    let main_view = create_main_ui();
    let mut main_tree = ViewTree::new(main_view).expect("Failed to create main tree");
    {
        let text_renderer = ctx.compositor_mut().text_renderer_mut()
            .expect("text renderer");
        main_tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("main layout failed");
    }

    // Build modal
    let modal_view = create_modal_content();
    let mut modal_tree = ViewTree::new(modal_view).expect("Failed to create modal tree");
    {
        let text_renderer = ctx.compositor_mut().text_renderer_mut()
            .expect("text renderer");
        modal_tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("modal layout failed");
    }

    // Get modal bounds for positioning
    let modal_bounds = modal_tree.cached_bounds().expect("modal bounds");
    eprintln!("Modal bounds: {:?}", modal_bounds);

    // Set modal transform at 50% animation progress
    let progress = 0.5;
    let transform = modal_transform(
        progress,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        modal_bounds.width,
        modal_bounds.height,
    );
    eprintln!("Transform: offset=({}, {}), scale={}, opacity={}",
              transform.offset.0, transform.offset.1, transform.scale, transform.opacity);
    modal_tree.set_transform(transform);

    // Create scrim quad (50% opacity for mid-animation)
    let scrim = Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .z_index(999.0)  // Between main UI and modal
        .color(Color::BLACK.with_alpha(0.5 * progress));

    // Render using Frame API path: main UI, then modal (z-order via tree order + scrim z)
    // This matches how overlay_demo.rs uses frame().add_animated_view_tree()
    let pixels = ctx.render_frame_api_path(
        &[&main_tree, &modal_tree],  // trees in render order
        &[scrim],                     // extra quads (scrim between layers)
        wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.1,
            a: 1.0,
        },
    );
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("modal_mid_animation", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test: Modal fully open (progress=1.0).
#[test]
#[ignore = "requires GPU backend"]
fn golden_modal_fully_open() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Build main UI
    let main_view = create_main_ui();
    let mut main_tree = ViewTree::new(main_view).expect("Failed to create main tree");
    {
        let text_renderer = ctx.compositor_mut().text_renderer_mut()
            .expect("text renderer");
        main_tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("main layout failed");
    }

    // Build modal
    let modal_view = create_modal_content();
    let mut modal_tree = ViewTree::new(modal_view).expect("Failed to create modal tree");
    {
        let text_renderer = ctx.compositor_mut().text_renderer_mut()
            .expect("text renderer");
        modal_tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("modal layout failed");
    }

    // Get modal bounds for positioning
    let modal_bounds = modal_tree.cached_bounds().expect("modal bounds");

    // Set modal transform at 100% (fully open)
    let progress = 1.0;
    let transform = modal_transform(
        progress,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        modal_bounds.width,
        modal_bounds.height,
    );
    modal_tree.set_transform(transform);

    // Create scrim quad (full opacity)
    let scrim = Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .z_index(999.0)
        .color(Color::BLACK.with_alpha(0.5));

    // Render using Frame API path
    let pixels = ctx.render_frame_api_path(
        &[&main_tree, &modal_tree],
        &[scrim],
        wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.1,
            a: 1.0,
        },
    );
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("modal_fully_open", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test: Modal at animation start (progress=0.0 but slightly visible for testing).
#[test]
#[ignore = "requires GPU backend"]
fn golden_modal_animation_start() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Build main UI
    let main_view = create_main_ui();
    let mut main_tree = ViewTree::new(main_view).expect("Failed to create main tree");
    {
        let text_renderer = ctx.compositor_mut().text_renderer_mut()
            .expect("text renderer");
        main_tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("main layout failed");
    }

    // Build modal
    let modal_view = create_modal_content();
    let mut modal_tree = ViewTree::new(modal_view).expect("Failed to create modal tree");
    {
        let text_renderer = ctx.compositor_mut().text_renderer_mut()
            .expect("text renderer");
        modal_tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, text_renderer)
            .expect("modal layout failed");
    }

    let modal_bounds = modal_tree.cached_bounds().expect("modal bounds");

    // Set modal transform at 10% (barely visible)
    let progress = 0.1;
    let transform = modal_transform(
        progress,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        modal_bounds.width,
        modal_bounds.height,
    );
    modal_tree.set_transform(transform);

    let scrim = Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .z_index(999.0)
        .color(Color::BLACK.with_alpha(0.5 * progress));

    // Render using Frame API path
    let pixels = ctx.render_frame_api_path(
        &[&main_tree, &modal_tree],
        &[scrim],
        wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.1,
            a: 1.0,
        },
    );
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("modal_animation_start", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
