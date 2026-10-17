//! Multi-ViewTree rendering: z-index accumulation and the layering of
//! several trees (modals, tooltips, overlays) in one frame.
//!
//! Every scene here is opaque rectangles and a scrim, so each frame is
//! predicted whole: the layers painted on the CPU in the order their z puts
//! them (`common::zorder`). The scenes go to review
//! (`lumina::testing::capture`).

use crate::common::frame::Frame;
use crate::common::zorder::{Layer, Scene};
use lumina::api::{Color, Quad, Style, View};
use lumina::backend::buffers::QuadInstance;
use lumina::layout::ViewTree;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{Radius, Space};

const W: u32 = 300;
const H: u32 = 200;

fn harness(width: u32, height: u32) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(width, height)).expect("Failed to create harness")
}

fn clear() -> wgpu::Color {
    wgpu::Color {
        r: BG.r as f64,
        g: BG.g as f64,
        b: BG.b as f64,
        a: 1.0,
    }
}

/// The layering scene's rectangles, bottom to top: the background, red,
/// blue over the red, white over the blue.
const LAYERS: [([f32; 4], Color); 4] = [
    ([0.0, 0.0, 300.0, 200.0], BG),
    ([50.0, 50.0, 200.0, 100.0], Color::RED),
    ([75.0, 60.0, 150.0, 80.0], Color::BLUE),
    ([100.0, 80.0, 100.0, 40.0], Color::WHITE),
];

/// [`LAYERS`] as raw instances, each at the z `z` gives it.
fn layering_instances(z: [f32; 4]) -> Vec<QuadInstance> {
    LAYERS
        .iter()
        .zip(z)
        .map(|(&([x, y, width, height], color), z)| {
            let mut quad = QuadInstance::new()
                .at(x, y)
                .size(width, height)
                .color(color);
            quad.position[2] = z;
            quad
        })
        .collect()
}

/// [`LAYERS`] drawn as raw instances with no z, in submission order.
fn layering_reference() -> Vec<u8> {
    harness(W, H)
        .render_simple(&layering_instances([0.0; 4]), clear())
        .expect("Render failed")
}

/// Raw instances with no z paint in submission order: each rectangle covers
/// the ones before it, edge to edge on whole pixels.
#[test]
#[ignore = "requires GPU backend"]
fn raw_instances_paint_in_submission_order() {
    let frame = Frame::new(layering_reference(), W, H);
    frame.capture("multi_viewtree/raw_instance_layering");
    let scene = Scene::new(
        [BG.r, BG.g, BG.b],
        LAYERS
            .iter()
            .map(|&(rect, color)| Layer::quad(rect, 0.0, 0.0, color))
            .collect(),
    );
    frame.assert_stores(0, "the layering scene", |x, y| scene.at(x, y));
}

/// Small explicit z values on raw instances (0 for the lower two, 0.5 for
/// the upper two, within a depth range of [0, 1]) leave the painter order
/// as it is: the frame is the one drawn with no z.
#[test]
#[ignore = "requires GPU backend"]
fn small_z_values_keep_submission_order() {
    let pixels = harness(W, H)
        .render_simple(&layering_instances([0.0, 0.0, 0.5, 0.5]), clear())
        .expect("Render failed");
    Frame::new(pixels.clone(), W, H).capture("multi_viewtree/raw_instance_with_z");
    compare_renders(
        "multi_viewtree/raw_instance_with_z",
        &layering_reference(),
        &pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("small z values keep the painter order");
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

/// A main UI: a card holding a bar, in the top-left corner where the modal
/// leaves it in view.
fn build_main_ui(w: f32, h: f32) -> View {
    View::new()
        .style(
            Style::new()
                .width(w)
                .height(h)
                .background(BG)
                .padding(Space::Px(24.0)),
        )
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

/// A modal tree over a scrim over a main tree, all in one list of quads that
/// puts the scrim last, so only z orders them: the main UI at z 0 is dimmed
/// by the z 500 scrim, and the dialog at z 1000, with the children that
/// inherit its z, draws above it undimmed.
#[test]
#[ignore = "requires GPU backend"]
fn modal_draws_above_its_scrim() {
    let (w, h) = (400.0, 300.0);
    let mut main_tree = ViewTree::new(build_main_ui(w, h)).expect("Failed to create main tree");
    main_tree.compute_layout(w, h).expect("Layout failed");
    let mut modal_tree = ViewTree::new(build_modal(w, h)).expect("Failed to create modal tree");
    modal_tree.compute_layout(w, h).expect("Layout failed");
    let main = main_tree.generate_quads();
    let modal = modal_tree.generate_quads();
    let scrim = Quad::new()
        .at(0.0, 0.0)
        .z(500.0)
        .size(w, h)
        .background(SCRIM);

    let rect = |quads: &[Quad], color: Color| {
        let quad = quads
            .iter()
            .find(|quad| quad.style.background == color)
            .expect("the fixture draws this colour");
        [
            quad.position[0],
            quad.position[1],
            quad.size[0],
            quad.size[1],
        ]
    };
    let (card, dialog) = (rect(&main, CARD), rect(&modal, MODAL_BG));
    assert!(
        card[0] + card[2] <= dialog[0] || card[1] + card[3] <= dialog[1],
        "the main card {card:?} must stay clear of the dialog {dialog:?}, or the dialog hides it"
    );

    let all: Vec<Quad> = main
        .iter()
        .chain(&modal)
        .cloned()
        .chain([scrim.clone()])
        .collect();
    let pixels = harness(400, 300)
        .render_quads(&all, clear())
        .expect("Render failed");
    let frame = Frame::new(pixels, 400, 300);
    frame.capture("multi_viewtree/modal_above_scrim");

    // `Style` keeps its corner radii to itself; these are the fixture's.
    let radius = |color: Color| match color {
        CARD => 8.0,
        MODAL_BG => 16.0,
        ACCENT => 6.0,
        _ => 0.0,
    };
    let layer = |quad: &Quad, z: f32| {
        let rect = [
            quad.position[0],
            quad.position[1],
            quad.size[0],
            quad.size[1],
        ];
        Layer::quad(
            rect,
            radius(quad.style.background),
            z,
            quad.style.background,
        )
    };
    let layers = main
        .iter()
        .map(|quad| layer(quad, 0.0))
        .chain([layer(&scrim, 500.0)])
        .chain(modal.iter().map(|quad| layer(quad, 1000.0)))
        .collect();
    let scene = Scene::new([BG.r, BG.g, BG.b], layers);
    frame.assert_stores(1, "the modal over its scrim", |x, y| scene.at(x, y));
}

/// A child with no z-index inherits its z 100 parent's z, so after
/// `generate_quads` sorts by z it still draws above the z 0 red sibling: the
/// tree draws the layering scene's frame. A child left at z 0 would sort
/// beneath its parent and vanish.
#[test]
#[ignore = "requires GPU backend"]
fn children_inherit_their_parents_z() {
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0).background(BG))
        .child(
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
    let pixels = harness(W, H)
        .render_quads(&tree.generate_quads(), clear())
        .expect("Render failed");
    Frame::new(pixels.clone(), W, H).capture("multi_viewtree/z_index_inheritance");
    compare_renders(
        "multi_viewtree/z_index_inheritance",
        &layering_reference(),
        &pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("the tree draws the layering scene");
}
