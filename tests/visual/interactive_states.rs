//! Golden image tests for focus ring rendering.
//!
//! These tests verify the focus ring (outline) feature which is rendered by Lumina.
//! Other interactive states (hover, pressed, selected, disabled) just apply user-defined
//! style overrides and don't need visual regression testing.

use lumina::api::{Color, Style, StyleOverride, Transition, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

/// Creates a simple button view with focus ring style for testing.
fn create_test_button(key: &'static str, base_color: Color, focus_color: Color) -> View {
    View::new()
        .key(key)
        .style(
            Style::new()
                .width(120.0)
                .height(40.0)
                .background(base_color)
                .corner_radius(8.0),
        )
        .focused_style(StyleOverride::new().outline(3.0, focus_color))
        .transition(Transition::INSTANT) // Use instant for deterministic tests
}

/// Test that a focused view with focus_visible renders a focus ring.
#[test]
#[ignore = "requires GPU backend"]
fn golden_focus_ring_visible() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 100))
        .expect("Failed to create harness");

    let button = create_test_button(
        "test-button",
        Color::from_linear_rgb(0.2, 0.4, 0.8), // Blue
        Color::from_linear_rgb(0.4, 0.7, 1.0), // Light blue focus ring
    );

    let mut tree = ViewTree::new(
        View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::from_linear_rgb(0.1, 0.1, 0.15))
                    .center(),
            )
            .child(button),
    )
    .expect("Failed to create ViewTree");

    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // Set focus with visible ring (keyboard focus)
    let mut ctx = InteractionContext::new();
    ctx.set_focused(Some("test-button"));
    ctx.set_focus_visible(true);

    for _ in 0..5 {
        ctx.update_animations(1.0 / 60.0);
    }

    let quads = tree.generate_animated_quads(&ctx);

    let result = harness
        .render_quads_and_compare(
            "interactive/focus_ring_visible",
            &quads,
            wgpu::Color {
                r: 0.1,
                g: 0.1,
                b: 0.15,
                a: 1.0,
            },
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test that focus ring is NOT rendered when focus_visible is false (mouse focus).
#[test]
#[ignore = "requires GPU backend"]
fn golden_focus_ring_hidden() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 100))
        .expect("Failed to create harness");

    let button = create_test_button(
        "test-button",
        Color::from_linear_rgb(0.2, 0.4, 0.8),
        Color::from_linear_rgb(0.4, 0.7, 1.0),
    );

    let mut tree = ViewTree::new(
        View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::from_linear_rgb(0.1, 0.1, 0.15))
                    .center(),
            )
            .child(button),
    )
    .expect("Failed to create ViewTree");

    tree.compute_layout(200.0, 100.0).expect("Layout failed");

    // Set focus but WITHOUT visible ring (mouse focus)
    let mut ctx = InteractionContext::new();
    ctx.set_focused(Some("test-button"));
    ctx.set_focus_visible(false);

    for _ in 0..5 {
        ctx.update_animations(1.0 / 60.0);
    }

    let quads = tree.generate_animated_quads(&ctx);

    let result = harness
        .render_quads_and_compare(
            "interactive/focus_ring_hidden",
            &quads,
            wgpu::Color {
                r: 0.1,
                g: 0.1,
                b: 0.15,
                a: 1.0,
            },
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
