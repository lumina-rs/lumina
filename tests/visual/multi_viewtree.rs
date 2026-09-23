//! Golden image tests for multi-ViewTree rendering.
//!
//! These tests verify the z-index accumulation and layered rendering
//! when using multiple ViewTrees (modals, tooltips, overlays).

use lumina::api::{Color, Quad, Style, View};
use lumina::backend::buffers::QuadInstance;
use lumina::layout::ViewTree;
use lumina::testing::CompositorTestHarness;
use lumina::{Radius, Space};

/// Test with raw QuadInstance to verify rendering order works
#[test]
#[ignore = "requires GPU backend"]
fn golden_raw_instance_layering() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(300, 200)).expect("Failed to create harness");

    // Same layout as z_index_inheritance but using QuadInstance directly
    let quads = [
        // BG
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(300.0, 200.0)
            .color(BG),
        // Red (should be covered by blue)
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(200.0, 100.0)
            .color(Color::RED),
        // Blue (should be on top of red)
        QuadInstance::new()
            .at(75.0, 60.0)
            .size(150.0, 80.0)
            .color(Color::BLUE),
        // White (should be on top of blue)
        QuadInstance::new()
            .at(100.0, 80.0)
            .size(100.0, 40.0)
            .color(Color::WHITE),
    ];

    let result = harness
        .render_and_compare(
            "multi_viewtree/raw_instance_layering",
            &quads,
            wgpu::Color {
                r: BG.r as f64,
                g: BG.g as f64,
                b: BG.b as f64,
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

/// Test with raw QuadInstance WITH z-values to check if z affects rendering
#[test]
#[ignore = "requires GPU backend"]
fn golden_raw_instance_with_z() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(300, 200)).expect("Failed to create harness");

    // Same as above but with z values matching what ViewTree generates
    let mut q0 = QuadInstance::new()
        .at(0.0, 0.0)
        .size(300.0, 200.0)
        .color(BG);
    q0.position[2] = 0.0;

    let mut q1 = QuadInstance::new()
        .at(50.0, 50.0)
        .size(200.0, 100.0)
        .color(Color::RED);
    q1.position[2] = 0.0;

    let mut q2 = QuadInstance::new()
        .at(75.0, 60.0)
        .size(150.0, 80.0)
        .color(Color::BLUE);
    q2.position[2] = 0.5; // Small z (within [0,1] clip range)

    let mut q3 = QuadInstance::new()
        .at(100.0, 80.0)
        .size(100.0, 40.0)
        .color(Color::WHITE);
    q3.position[2] = 0.5; // Small z (within [0,1] clip range)

    let quads = [q0, q1, q2, q3];

    let result = harness
        .render_and_compare(
            "multi_viewtree/raw_instance_with_z",
            &quads,
            wgpu::Color {
                r: BG.r as f64,
                g: BG.g as f64,
                b: BG.b as f64,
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

/// Unit test (no GPU needed) to verify z-index values are accumulated correctly.
#[test]
fn test_z_index_accumulation_values() {
    // Create a parent with z_index and children without
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0).background(BG))
        .child(
            // Low-z element
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .absolute()
                    .top(50.0)
                    .left(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            // High-z container with children
            View::new()
                .style(
                    Style::new()
                        .width(150.0)
                        .height(80.0)
                        .absolute()
                        .top(60.0)
                        .left(75.0)
                        .z_index(100.0)
                        .background(Color::BLUE),
                )
                .child(
                    // Child with no z_index - should inherit z=100 from parent
                    View::new().style(
                        Style::new()
                            .width(100.0)
                            .height(40.0)
                            .absolute()
                            .top(20.0)
                            .left(25.0)
                            .background(Color::WHITE),
                    ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(300.0, 200.0).expect("Layout failed");

    let quads = tree.generate_quads();

    // Debug: print all quads
    for (i, q) in quads.iter().enumerate() {
        println!(
            "Quad {}: pos=({:.1}, {:.1}, z={:.1}), size=({:.1}, {:.1}), color={:?}",
            i,
            q.position[0],
            q.position[1],
            q.position[2],
            q.size[0],
            q.size[1],
            q.style.background
        );
    }

    // We expect 4 quads: BG, Red, Blue, White
    assert_eq!(quads.len(), 4, "Expected 4 quads");

    // After sorting (which generate_quads does internally):
    // - BG at z=0 (root)
    // - Red at z=0 (no explicit z_index)
    // - Blue at z=100 (explicit z_index=100)
    // - White at z=100 (inherited from Blue parent)

    // Find quads by color to verify z-values
    let bg_quad = quads
        .iter()
        .find(|q| q.style.background == BG)
        .expect("BG not found");
    let red_quad = quads
        .iter()
        .find(|q| q.style.background == Color::RED)
        .expect("Red not found");
    let blue_quad = quads
        .iter()
        .find(|q| q.style.background == Color::BLUE)
        .expect("Blue not found");
    let white_quad = quads
        .iter()
        .find(|q| q.style.background == Color::WHITE)
        .expect("White not found");

    assert_eq!(bg_quad.position[2], 0.0, "BG should be at z=0");
    assert_eq!(red_quad.position[2], 0.0, "Red should be at z=0");
    assert_eq!(blue_quad.position[2], 100.0, "Blue should be at z=100");
    assert_eq!(
        white_quad.position[2], 100.0,
        "White child should inherit z=100 from Blue parent"
    );
}

const BG: Color = Color::rgb(20, 20, 31);
const CARD: Color = Color::rgb(36, 36, 46);
const TEXT_COLOR: Color = Color::rgb(242, 242, 247);
const ACCENT: Color = Color::rgb(89, 140, 242);
const MODAL_BG: Color = Color::rgb(41, 41, 51);
const SCRIM: Color = Color::rgba(0, 0, 0, 153);

/// Build a simple main UI with a button
fn build_main_ui(w: f32, h: f32) -> View {
    View::new()
        .style(Style::new().width(w).height(h).background(BG).center())
        .child(
            View::new()
                .style(
                    Style::new()
                        .width(200.0)
                        .height(50.0)
                        .background(CARD)
                        .corner_radius(Radius::Px(8.0))
                        .center(),
                )
                .child(
                    View::new().style(Style::new().width(80.0).height(20.0).background(TEXT_COLOR)),
                ),
        )
}

/// Build a modal dialog with z_index to render above scrim
fn build_modal(w: f32, h: f32) -> View {
    // Dialog box with explicit z_index
    let dialog = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(120.0)
                .z_index(1000.0) // This should be inherited by children
                .background(MODAL_BG)
                .corner_radius(Radius::Px(16.0))
                .column()
                .center()
                .gap(Space::Px(16.0))
                .padding(Space::Px(16.0)),
        )
        // Modal title area
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(20.0)
                    .background(TEXT_COLOR),
            ),
        )
        // Action button
        .child(
            View::new().style(
                Style::new()
                    .width(80.0)
                    .height(32.0)
                    .background(ACCENT)
                    .corner_radius(Radius::Px(6.0)),
            ),
        );

    // Root container centers the dialog
    View::new()
        .style(Style::new().width(w).height(h).center())
        .child(dialog)
}

/// Test that modal renders above scrim with correct z-ordering.
///
/// This verifies:
/// 1. Main UI renders at z=0
/// 2. Scrim renders at z=500 (semi-transparent overlay)
/// 3. Modal content renders at z=1000+ (above scrim)
/// 4. Child elements inherit parent z-index (buttons inside modal)
#[test]
#[ignore = "requires GPU backend"]
fn golden_modal_above_scrim() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let (w, h) = (400.0, 300.0);

    // Create main UI tree
    let mut main_tree = ViewTree::new(build_main_ui(w, h)).expect("Failed to create main tree");
    main_tree.compute_layout(w, h).expect("Layout failed");

    // Create modal tree
    let mut modal_tree = ViewTree::new(build_modal(w, h)).expect("Failed to create modal tree");
    modal_tree.compute_layout(w, h).expect("Layout failed");

    // Get quads from both trees
    let main_quads = main_tree.generate_quads();
    let modal_quads = modal_tree.generate_quads();

    // Create scrim quad between layers
    let scrim = Quad::new()
        .at(0.0, 0.0)
        .z(500.0)
        .size(w, h)
        .background(SCRIM);

    // Combine all quads: main (z=0), scrim (z=500), modal (z=1000+)
    let mut all_quads = main_quads;
    all_quads.push(scrim);
    all_quads.extend(modal_quads);

    // Sort by z-index for correct layering
    all_quads.sort_by(|a, b| {
        a.position[2]
            .partial_cmp(&b.position[2])
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let result = harness
        .render_quads_and_compare(
            "multi_viewtree/modal_above_scrim",
            &all_quads,
            wgpu::Color {
                r: BG.r as f64,
                g: BG.g as f64,
                b: BG.b as f64,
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

/// Test that z-index accumulates from parent to child.
///
/// A dialog at z=1000 with children that have no explicit z_index
/// should have all children render at z=1000 (inherited).
#[test]
#[ignore = "requires GPU backend"]
fn golden_z_index_inheritance() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(300, 200)).expect("Failed to create harness");

    // Create a parent with z_index and children without
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0).background(BG))
        .child(
            // Low-z element (should be covered by high-z element)
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .absolute()
                    .top(50.0)
                    .left(50.0)
                    .background(Color::RED),
            ),
        )
        .child(
            // High-z container with children
            View::new()
                .style(
                    Style::new()
                        .width(150.0)
                        .height(80.0)
                        .absolute()
                        .top(60.0)
                        .left(75.0)
                        .z_index(100.0)
                        .background(Color::BLUE),
                )
                .child(
                    // Child with no z_index - should inherit z=100 from parent
                    View::new().style(
                        Style::new()
                            .width(100.0)
                            .height(40.0)
                            .absolute()
                            .top(20.0)
                            .left(25.0)
                            .background(Color::WHITE),
                    ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(300.0, 200.0).expect("Layout failed");

    let quads = tree.generate_quads();

    let result = harness
        .render_quads_and_compare(
            "multi_viewtree/z_index_inheritance",
            &quads,
            wgpu::Color {
                r: BG.r as f64,
                g: BG.g as f64,
                b: BG.b as f64,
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
