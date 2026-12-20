//! Tests for Render-to-Texture (RTT) with RenderTransform.
//!
//! Tests the automatic RTT behavior when ViewTrees have scale or opacity transforms.
//! RTT prevents font atlas exhaustion by rendering at 100% scale to an offscreen
//! texture, then compositing with the transform applied.

use crate::common::frame::{Frame, over};
use lumina::api::{Color, Quad, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{Rect, RenderTransform, ViewTree};
use lumina::{Radius, Space};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;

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
    let (quads_ut, _) = tree.generate_render_data_untransformed(None);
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
// A tree's image, composited where its transform puts it
// =============================================================================
//
// Each scene below is predicted pixel by pixel from its trees drawn directly:
// an image of a tree is the tree's content, resampled where the transform puts
// it and faded by its opacity, over whatever lies beneath.

/// `tree` drawn directly over `clear`.
fn drawn_alone(ctx: &mut HeadlessContext, tree: &ViewTree, clear: wgpu::Color) -> Frame {
    assert!(!tree.needs_rtt(), "a reference draws its tree directly");
    let pixels = ctx.render_view_tree(tree, clear).expect("render");
    Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT)
}

/// A tree's content as premultiplied linear colour and coverage, read from the
/// tree drawn alone and untransformed over black (the premultiplied colour
/// itself) and over white (that plus 1 − coverage).
struct Layer {
    /// The tree drawn over black.
    drawn: Frame,
    alpha: Vec<f32>,
    bounds: Rect,
}

impl Layer {
    fn read(ctx: &mut HeadlessContext, tree: &ViewTree) -> Self {
        let bounds = tree.cached_bounds().expect("a laid-out tree");
        assert_eq!(
            bounds,
            Rect::new(0.0, 0.0, TEST_WIDTH as f32, TEST_HEIGHT as f32),
            "the trees here fill the frame, so a layer is a frame"
        );
        let black = drawn_alone(ctx, tree, wgpu::Color::BLACK);
        let white = drawn_alone(ctx, tree, wgpu::Color::WHITE);
        Self {
            alpha: black
                .coordinates()
                .map(|(x, y)| {
                    let (under_black, under_white) = (black.linear(x, y), white.linear(x, y));
                    let lift: f32 = (0..3).map(|c| under_white[c] - under_black[c]).sum();
                    1.0 - lift / 3.0
                })
                .collect(),
            drawn: black,
            bounds,
        }
    }

    /// The layer filtered bilinearly at `(x, y)`, in pixels, as the GPU
    /// samples an image of it: in linear light, clamped at its edges.
    fn sample(&self, x: f32, y: f32) -> ([f32; 3], f32) {
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let texel = |dx: f32, dy: f32| {
            let tx = (x0 + dx).clamp(0.0, (TEST_WIDTH - 1) as f32) as u32;
            let ty = (y0 + dy).clamp(0.0, (TEST_HEIGHT - 1) as f32) as u32;
            (tx, ty)
        };
        let taps = [
            (texel(0.0, 0.0), (1.0 - fx) * (1.0 - fy)),
            (texel(1.0, 0.0), fx * (1.0 - fy)),
            (texel(0.0, 1.0), (1.0 - fx) * fy),
            (texel(1.0, 1.0), fx * fy),
        ];
        let color = [0, 1, 2].map(|c| {
            taps.iter()
                .map(|&((x, y), w)| self.drawn.linear(x, y)[c] * w)
                .sum()
        });
        let alpha = taps
            .iter()
            .map(|&((x, y), w)| self.alpha[(y * TEST_WIDTH + x) as usize] * w)
            .sum();
        (color, alpha)
    }

    /// The range pixel `(x, y)` stores, lowest and highest per channel, with
    /// the layer drawn as one image by `transform` over `under`, or `None`
    /// within a pixel of the image's edge, where the image quad's own coverage
    /// is partial. The image is the tree's bounds scaled about their centre,
    /// then moved by the offset. A range because the GPU places its sample to
    /// [`SUBTEXEL`]: the composite is bilinear between texel centres, so over
    /// that box it takes its extremes on [`subtexel_extremes`] of each axis.
    fn composite(
        &self,
        transform: RenderTransform,
        under: [f32; 3],
        (x, y): (u32, u32),
    ) -> Option<([f32; 3], [f32; 3])> {
        assert!(
            transform.pivot.is_none(),
            "the scenes scale about the centre"
        );
        let bounds = self.bounds;
        let (cx, cy) = (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
        let scale = transform.scale;
        let dest = Rect::new(
            cx + (bounds.x - cx) * scale + transform.offset.0,
            cy + (bounds.y - cy) * scale + transform.offset.1,
            bounds.width * scale,
            bounds.height * scale,
        );
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let margin = |low: f32, extent: f32, at: f32| (at - low).min(low + extent - at);
        let inset = margin(dest.x, dest.width, px).min(margin(dest.y, dest.height, py));
        if inset < -1.0 {
            return Some((under, under));
        }
        if inset < 1.0 {
            return None;
        }
        let (u, v) = (
            (px - dest.x) / dest.width * self.bounds.width,
            (py - dest.y) / dest.height * self.bounds.height,
        );
        let opacity = transform.opacity;
        let mut range = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for su in subtexel_extremes(u) {
            for sv in subtexel_extremes(v) {
                let (color, alpha) = self.sample(su, sv);
                for c in 0..3 {
                    let stored = under[c] * (1.0 - alpha * opacity) + color[c] * opacity;
                    range.0[c] = range.0[c].min(stored);
                    range.1[c] = range.1[c].max(stored);
                }
            }
        }
        Some(range)
    }
}

/// How far, in texels, the GPU's bilinear filter may sample from where a
/// prediction does: hardware keeps a sample's position within its texel to
/// eight bits of fraction, rounding or truncating by vendor.
const SUBTEXEL: f32 = 1.0 / 256.0;

/// The positions along one axis among which a bilinear filter takes its
/// extremes over `at ± SUBTEXEL`: the two ends, and the texel centre between
/// them, where its slope turns (or an end again, when none lies between).
fn subtexel_extremes(at: f32) -> [f32; 3] {
    let centre = (at - 0.5).round() + 0.5;
    [
        at - SUBTEXEL,
        centre.clamp(at - SUBTEXEL, at + SUBTEXEL),
        at + SUBTEXEL,
    ]
}

/// Pixels of white ink — every channel past 200 — in `frame`. On these
/// scenes' dark and saturated fills only their labels are white, so a frame
/// predicted from a reference with none would check no text.
fn white_ink(frame: &Frame) -> usize {
    frame
        .coordinates()
        .filter(|&(x, y)| frame.at(x, y)[..3].iter().all(|&c| c > 200))
        .count()
}

/// A headless context with text, the size of the frame.
fn text_context() -> HeadlessContext {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext")
}

/// `root` laid out at `width` × [`TEST_HEIGHT`] with `ctx`'s text renderer.
fn laid_out(ctx: &mut HeadlessContext, root: View, width: f32) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    let text_renderer = ctx
        .compositor_mut()
        .text_renderer_mut()
        .expect("text renderer");
    tree.compute_layout_with_text(width, TEST_HEIGHT as f32, text_renderer)
        .expect("Layout failed");
    tree
}

/// A full-frame container centring `child`.
fn centring(child: View) -> View {
    View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .center(),
        )
        .child(child)
}

/// Levels a frame may stray from its predicted range: a level of rounding in
/// the reference the prediction reads and one in the image's own 8-bit target.
/// Where the GPU's filter places its samples is in the range itself.
const IMAGE_TOLERANCE: u8 = 2;

/// A button with text under scale 0.98 and opacity 0.95, the start of a
/// modal's entrance, draws as one image of the tree at full layout size: the
/// label is laid out and rasterized once, so it cannot rewrap, and the image
/// is scaled about the tree's centre and faded.
#[test]
#[ignore = "requires GPU backend"]
fn a_scaled_trees_image_is_its_content_resampled_and_faded() {
    let mut ctx = text_context();
    let button = View::new()
        .style(
            Style::new()
                .width(150.0)
                .height(40.0)
                .background(Color::rgb(51, 128, 204))
                .corner_radius(Radius::Px(8.0))
                .padding(Space::Px(10.0)),
        )
        .text("Cancel")
        .text_color(Color::WHITE)
        .font_size(18.0);
    let mut tree = laid_out(&mut ctx, centring(button), TEST_WIDTH as f32);
    let layer = Layer::read(&mut ctx, &tree);
    assert!(white_ink(&layer.drawn) > 20, "the button shows its label");

    let transform = RenderTransform::new().scale(0.98).opacity(0.95);
    tree.set_transform(transform);
    let pixels = ctx.render_view_tree(&tree, wgpu::Color::BLACK).unwrap();
    let frame = Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT);
    frame.capture("rtt/scaled_button");
    frame.assert_stores_between(IMAGE_TOLERANCE, "the button's image", |x, y| {
        layer.composite(transform, [0.0; 3], (x, y))
    });
}

/// An image composites at its tree's z among the frame's other quads: the
/// main UI at z 0, a half-black scrim over it at z 10, and the modal's image
/// at the modal tree's z 20, above both.
#[test]
#[ignore = "requires GPU backend"]
fn a_trees_image_composites_at_the_trees_z() {
    let mut ctx = text_context();
    let main_content = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .background(Color::rgb(38, 38, 51))
                .center(),
        )
        .text("Main Content")
        .text_color(Color::srgba(1.0, 1.0, 1.0, 0.8))
        .font_size(24.0);
    let main_tree = laid_out(&mut ctx, main_content, TEST_WIDTH as f32);
    let scrim = Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .z(10.0)
        .color(Color::srgba(0.0, 0.0, 0.0, 0.5));
    let scrims = [scrim];
    let modal = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(120.0)
                .background(Color::rgb(64, 64, 77))
                .corner_radius(Radius::Px(12.0))
                .padding(Space::Px(16.0))
                .center(),
        )
        .text("Modal Dialog")
        .text_color(Color::WHITE)
        .font_size(18.0);
    let mut modal_tree = laid_out(
        &mut ctx,
        centring(modal).with_style(|s| s.z_index(20.0)),
        TEST_WIDTH as f32,
    );

    let main = drawn_alone(&mut ctx, &main_tree, wgpu::Color::BLACK);
    let layer = Layer::read(&mut ctx, &modal_tree);
    assert!(white_ink(&main) > 20, "the main UI shows its text");
    assert!(white_ink(&layer.drawn) > 20, "the modal shows its text");
    let transform = RenderTransform::new().scale(0.95);
    modal_tree.set_transform(transform);
    let pixels = ctx
        .frame(wgpu::Color::BLACK)
        .view_tree(&main_tree)
        .quads(&scrims)
        .view_tree(&modal_tree)
        .render()
        .unwrap();
    let frame = Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT);
    frame.capture("rtt/z_interleaving");

    let expected = |x, y| {
        let dimmed = over(main.linear(x, y), [0.0; 3], 0.5);
        layer.composite(transform, dimmed, (x, y))
    };
    frame.assert_stores_between(
        IMAGE_TOLERANCE,
        "the modal's image over the scrim over the main UI",
        expected,
    );
}

/// On the flat path, later frame calls occlude an earlier tree's text even when
/// every quad, scrim, and transformed modal sits at equal z = 0.
#[test]
#[ignore = "requires GPU backend"]
fn equal_z_later_tree_and_scrim_occlude_earlier_tree_text() {
    let mut ctx = text_context();
    let main_view = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .background(Color::rgb(20, 20, 40))
                .center(),
        )
        .text("Main Content")
        .text_color(Color::WHITE)
        .font_size(28.0);
    let main_tree = laid_out(&mut ctx, main_view, TEST_WIDTH as f32);

    // Sanity check: main_tree rendered alone has bright white glyph ink.
    let alone = drawn_alone(&mut ctx, &main_tree, wgpu::Color::BLACK);
    assert!(
        white_ink(&alone) > 40,
        "main tree must draw visible white text"
    );

    // Case 1: opaque red scrim + transformed blue modal, ALL at z = 0.
    let opaque_red = [Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .z(0.0)
        .color(Color::rgb(180, 20, 20))];
    let modal_view = View::new().style(
        Style::new()
            .width(120.0)
            .height(80.0)
            .background(Color::rgb(20, 40, 180))
            .center(),
    );
    let mut modal_tree = laid_out(&mut ctx, centring(modal_view), TEST_WIDTH as f32);
    modal_tree.set_transform(RenderTransform::new().scale(0.9));

    let pixels = ctx
        .frame(wgpu::Color::BLACK)
        .view_tree(&main_tree)
        .quads(&opaque_red)
        .view_tree(&modal_tree)
        .render()
        .expect("equal-z layered render");
    let frame = Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT);

    // Zero white text pixels from main_tree may leak through the red scrim or blue modal.
    assert_eq!(
        white_ink(&frame),
        0,
        "earlier tree's text at z=0 must not leak above later equal-z scrim or RTT modal"
    );
    // Center pixel is the blue modal; corner pixel is the red scrim.
    let center = frame.at(TEST_WIDTH / 2, TEST_HEIGHT / 2);
    assert!(
        center[2] > 150 && center[0] < 40,
        "expected blue modal at center, got {center:?}"
    );
    let corner = frame.at(10, 10);
    assert!(
        corner[0] > 150 && corner[2] < 40,
        "expected red scrim at corner, got {corner:?}"
    );

    // Case 2: untransformed second tree with an opaque green box at z = 0 over main_tree.
    let cover_view = View::new().style(
        Style::new()
            .width(TEST_WIDTH as f32)
            .height(TEST_HEIGHT as f32)
            .background(Color::rgb(20, 160, 40)),
    );
    let cover_tree = laid_out(&mut ctx, cover_view, TEST_WIDTH as f32);
    let pixels2 = ctx
        .frame(wgpu::Color::BLACK)
        .view_tree(&main_tree)
        .view_tree(&cover_tree)
        .render()
        .expect("equal-z two-tree render");
    let frame2 = Frame::new(pixels2, TEST_WIDTH, TEST_HEIGHT);
    assert_eq!(
        white_ink(&frame2),
        0,
        "earlier tree's text at z=0 must not leak above later equal-z ViewTree quads"
    );
}

/// In one frame an untransformed tree draws directly and a scale 0.9,
/// opacity 0.8 tree draws as an image, each in place.
#[test]
#[ignore = "requires GPU backend"]
fn trees_with_and_without_a_transform_share_a_frame() {
    let mut ctx = text_context();
    let labelled_box = |color: Color, label: &str| {
        View::new()
            .style(
                Style::new()
                    .width(100.0)
                    .height(80.0)
                    .background(color)
                    .center(),
            )
            .text(label)
            .text_color(Color::WHITE)
            .font_size(14.0)
    };
    let direct_root = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32 / 2.0)
                .height(TEST_HEIGHT as f32)
                .center(),
        )
        .child(labelled_box(Color::rgb(204, 51, 51), "Direct"));
    let direct = laid_out(&mut ctx, direct_root, TEST_WIDTH as f32 / 2.0);

    // A layout root always sits at the origin (taffy ignores its insets), so
    // the right half is reached with padding rather than `left`.
    let imaged_root = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .padding_left(Space::Px(TEST_WIDTH as f32 / 2.0))
                .center(),
        )
        .child(labelled_box(Color::rgb(51, 153, 51), "RTT"));
    let mut imaged = laid_out(&mut ctx, imaged_root, TEST_WIDTH as f32);

    let under = drawn_alone(&mut ctx, &direct, wgpu::Color::BLACK);
    let layer = Layer::read(&mut ctx, &imaged);
    assert!(white_ink(&under) > 20, "the direct box shows its label");
    assert!(
        white_ink(&layer.drawn) > 20,
        "the imaged box shows its label"
    );
    let transform = RenderTransform::new().scale(0.9).opacity(0.8);
    imaged.set_transform(transform);
    let pixels = ctx
        .frame(wgpu::Color::BLACK)
        .view_tree(&direct)
        .view_tree(&imaged)
        .render()
        .unwrap();
    let frame = Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT);
    frame.capture("rtt/mixed_trees");

    let expected = |x, y| layer.composite(transform, under.linear(x, y), (x, y));
    frame.assert_stores_between(IMAGE_TOLERANCE, "a direct tree beside an image", expected);
}

/// Deterministic check that RTT opacity actually composites over a NON-black
/// background, asserting the exact blend numerically.
///
/// Over black, opacity only darkens (`content*o + black*(1-o)`), so a blend
/// that ignored the ground would pass there. Here we clear to a saturated
/// non-black color and sample a clean box interior (no text, no corner AA),
/// so the expected blend `content*opacity + bg*(1-opacity)` differs sharply
/// from the dropped-opacity result on every channel.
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

/// An opacity-only transform draws the tree as one image, so the card and its
/// text fade together: the text is laid over the card first, then the two
/// over the ground at half strength.
#[test]
#[ignore = "requires GPU backend"]
fn an_opacity_only_transform_fades_the_tree_as_one_image() {
    let mut ctx = text_context();
    let card = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::rgb(77, 128, 204))
                .corner_radius(Radius::Px(8.0))
                .center(),
        )
        .text("Fading Out")
        .text_color(Color::WHITE)
        .font_size(20.0);
    let mut tree = laid_out(&mut ctx, centring(card), TEST_WIDTH as f32);
    let layer = Layer::read(&mut ctx, &tree);
    assert!(white_ink(&layer.drawn) > 20, "the card shows its label");

    let transform = RenderTransform::new().opacity(0.5);
    tree.set_transform(transform);
    assert!(
        tree.needs_rtt(),
        "an opacity below 1 draws the tree as an image"
    );
    let pixels = ctx.render_view_tree(&tree, CLEAR).unwrap();
    let frame = Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT);
    frame.capture("rtt/opacity_only");

    let ground = [CLEAR.r, CLEAR.g, CLEAR.b].map(|c| c as f32);
    frame.assert_stores_between(IMAGE_TOLERANCE, "the card faded as one image", |x, y| {
        layer.composite(transform, ground, (x, y))
    });
}

/// Vibrant text in a tree drawn as one image adapts and fades with the rest of
/// the tree, as it draws without the image. The image is the context's first
/// vibrant draw, so it brings up the vibrant pipeline itself, and the frame's
/// own vibrant buffer holds nothing it could read instead of its glyphs.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_fades_with_its_trees_image() {
    let mut ctx = text_context();
    let card = || {
        View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::rgb(38, 38, 51))
                    .corner_radius(Radius::Px(8.0))
                    .center(),
            )
            .text("Adapting")
            .text_vibrant_auto()
            .font_size(20.0)
    };
    let mut tree = laid_out(&mut ctx, centring(card()), TEST_WIDTH as f32);
    let transform = RenderTransform::new().opacity(0.5);
    tree.set_transform(transform);
    let frame = Frame::new(
        ctx.render_view_tree(&tree, CLEAR).expect("render"),
        TEST_WIDTH,
        TEST_HEIGHT,
    );
    frame.capture("rtt/vibrant_text");

    let reference = laid_out(&mut ctx, centring(card()), TEST_WIDTH as f32);
    let layer = Layer::read(&mut ctx, &reference);
    assert!(
        white_ink(&layer.drawn) > 20,
        "over the dark card the label draws in its light colour"
    );
    let ground = [CLEAR.r, CLEAR.g, CLEAR.b].map(|c| c as f32);
    frame.assert_stores_between(
        IMAGE_TOLERANCE,
        "the vibrant label faded with its card",
        |x, y| layer.composite(transform, ground, (x, y)),
    );
}

/// A text's shadow and outline in a tree drawn as one image fade with the rest
/// of the tree, as they draw without the image.
#[test]
#[ignore = "requires GPU backend"]
fn styled_text_fades_with_its_trees_image() {
    let mut ctx = text_context();
    let card = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::rgb(77, 128, 204))
                .corner_radius(Radius::Px(8.0))
                .center(),
        )
        .text("Styled")
        .text_color(Color::WHITE)
        .text_shadow(Color::rgb(102, 0, 0), [3.0, 3.0])
        .text_outline(Color::rgb(0, 51, 0), 2.0)
        .font_size(28.0);
    let mut tree = laid_out(&mut ctx, centring(card), TEST_WIDTH as f32);
    let layer = Layer::read(&mut ctx, &tree);

    // The frame's own styled glyphs, drawn last, are another label's, so an
    // image that read them instead of its own would show it.
    let other = View::new()
        .style(Style::new().width(200.0).height(100.0).center())
        .text("Elsewhere")
        .text_color(Color::WHITE)
        .text_shadow(Color::rgb(102, 0, 0), [3.0, 3.0])
        .font_size(28.0);
    let other = laid_out(&mut ctx, centring(other), TEST_WIDTH as f32);
    ctx.render_view_tree(&other, CLEAR).expect("render");

    let transform = RenderTransform::new().opacity(0.5);
    tree.set_transform(transform);
    let frame = Frame::new(
        ctx.render_view_tree(&tree, CLEAR).expect("render"),
        TEST_WIDTH,
        TEST_HEIGHT,
    );
    frame.capture("rtt/styled_text");

    let ground = [CLEAR.r, CLEAR.g, CLEAR.b].map(|c| c as f32);
    frame.assert_stores_between(
        IMAGE_TOLERANCE,
        "the styled label faded with its card",
        |x, y| layer.composite(transform, ground, (x, y)),
    );
}

// =============================================================================
// An image of the tree is the tree
// =============================================================================
//
// A transform that leaves size and opacity alone but forces the tree into one
// image must draw exactly what the tree draws directly — on every render
// path, at every display scale, in either blend space. Each rendering below
// differs only in that.

const IMAGE_WIDTH: f32 = 200.0;
const IMAGE_HEIGHT: f32 = 100.0;

/// Four solid quadrants, a rounded half-transparent white bar across them,
/// and labels: opaque fills, translucent antialiased edges, and glyphs plain,
/// styled (shadow, outline, letter spacing), vibrant and scalable, each over
/// a quadrant so what lies behind it is the tree's own.
fn image_fixture(ctx: &mut HeadlessContext) -> ViewTree {
    let cell = |color: Color| {
        View::new().style(
            Style::new()
                .width(IMAGE_WIDTH / 2.0)
                .height(IMAGE_HEIGHT / 2.0)
                .background(color),
        )
    };
    let row = |left: Color, right: Color| {
        View::new()
            .style(Style::new().row().gap(Space::Px(0.0)))
            .child(cell(left))
            .child(cell(right))
    };
    let root = View::new()
        .style(
            Style::new()
                .column()
                .width(IMAGE_WIDTH)
                .height(IMAGE_HEIGHT)
                .gap(Space::Px(0.0)),
        )
        .child(row(Color::RED, Color::GREEN))
        .child(row(Color::BLUE, Color::WHITE))
        .child(
            View::new().style(
                Style::new()
                    .absolute()
                    .left(20.0)
                    .top(40.0)
                    .width(160.0)
                    .height(20.0)
                    .corner_radius(Radius::Px(10.0))
                    .background(Color::rgba(255, 255, 255, 128)),
            ),
        )
        .child(
            View::new().text("Image").style(
                Style::new()
                    .absolute()
                    .left(120.0)
                    .top(66.0)
                    .text_color(Color::BLACK),
            ),
        )
        .child(
            View::new()
                .text("Styled")
                .text_color(Color::WHITE)
                .text_shadow(Color::rgb(0, 0, 102), [2.0, 2.0])
                .text_outline(Color::BLACK, 1.0)
                .letter_spacing(1.5)
                .style(Style::new().absolute().left(10.0).top(6.0)),
        )
        .child(
            View::new()
                .text("Vibrant")
                .text_vibrant_auto()
                .style(Style::new().absolute().left(10.0).top(66.0)),
        )
        .child(
            View::new()
                .text("Scalable")
                .text_scalable()
                .text_color(Color::BLACK)
                .style(Style::new().absolute().left(110.0).top(6.0)),
        );
    fixture_layout(ctx, root)
}

/// `root` laid out at the fixture's size with its text measured by `ctx`'s
/// renderer, so each label's box holds its lines.
fn fixture_layout(ctx: &mut HeadlessContext, root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("fixture tree");
    let text_renderer = ctx
        .compositor_mut()
        .text_renderer_mut()
        .expect("text renderer");
    tree.compute_layout_with_text(IMAGE_WIDTH, IMAGE_HEIGHT, text_renderer)
        .expect("fixture layout");
    tree
}

/// The fixture drawn as one image whose transform changes nothing else.
fn image_of_fixture(ctx: &mut HeadlessContext) -> ViewTree {
    let mut tree = image_fixture(ctx);
    tree.set_transform(RenderTransform::new().force_rtt(true));
    assert!(tree.needs_rtt());
    tree
}

/// A context at `scale` whose logical size fits the fixture.
fn context_at(scale: f32, format: Option<wgpu::TextureFormat>) -> HeadlessContext {
    let physical = |logical: f32| (logical * scale).ceil() as u32;
    let mut config = HeadlessConfig::new(physical(IMAGE_WIDTH), physical(IMAGE_HEIGHT)).with_text();
    if let Some(format) = format {
        config = config.format(format);
    }
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");
    ctx.compositor_mut().set_scale_factor(scale);
    ctx
}

/// The largest per-channel difference between two renders, and where it is.
fn largest_difference(a: &[u8], b: &[u8], width: u32) -> (u8, (u32, u32)) {
    assert_eq!(a.len(), b.len(), "renders of one size");
    a.iter()
        .zip(b)
        .enumerate()
        .map(|(i, (x, y))| (x.abs_diff(*y), i / 4))
        .max_by_key(|(diff, _)| *diff)
        .map(|(diff, pixel)| (diff, (pixel as u32 % width, pixel as u32 / width)))
        .unwrap_or((0, (0, 0)))
}

fn assert_same_render(what: &str, direct: &[u8], image: &[u8], width: u32) {
    let (diff, at) = largest_difference(direct, image, width);
    assert!(
        diff <= 2,
        "{what}: the tree's image differs from the tree by {diff} levels at {at:?}"
    );
}

const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.2,
    g: 0.2,
    b: 0.25,
    a: 1.0,
};

#[test]
#[ignore = "requires GPU backend"]
fn a_trees_image_draws_the_tree_on_the_flat_path_at_every_scale() {
    for scale in [1.0, 1.5, 2.0] {
        let mut ctx = context_at(scale, None);
        let width = ctx.dimensions().0;
        let (fixture, image_tree) = (image_fixture(&mut ctx), image_of_fixture(&mut ctx));
        let direct = ctx
            .frame(CLEAR)
            .animated_view_tree(&fixture)
            .render()
            .expect("direct");
        let image = ctx
            .frame(CLEAR)
            .animated_view_tree(&image_tree)
            .render()
            .expect("image");
        assert_same_render(&format!("frame path at {scale}x"), &direct, &image, width);

        let direct = ctx.render_view_tree(&fixture, CLEAR).expect("direct");
        let image = ctx.render_view_tree(&image_tree, CLEAR).expect("image");
        assert_same_render(&format!("mixed path at {scale}x"), &direct, &image, width);
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn a_trees_image_draws_the_tree_on_a_clipped_frame_at_every_scale() {
    let backdrop = || {
        let mut tree =
            ViewTree::new(View::new().style(Style::new().width(IMAGE_WIDTH).height(IMAGE_HEIGHT)))
                .expect("backdrop tree");
        tree.compute_layout(IMAGE_WIDTH, IMAGE_HEIGHT)
            .expect("backdrop layout");
        tree
    };
    for scale in [1.0, 1.5, 2.0] {
        let mut ctx = context_at(scale, None);
        let width = ctx.dimensions().0;
        let (fixture, image_tree) = (image_fixture(&mut ctx), image_of_fixture(&mut ctx));
        let direct = ctx
            .frame(CLEAR)
            .animated_clipped_view_tree(&backdrop(), 0.0)
            .view_tree(&fixture)
            .render()
            .expect("direct");
        let image = ctx
            .frame(CLEAR)
            .animated_clipped_view_tree(&backdrop(), 0.0)
            .view_tree(&image_tree)
            .render()
            .expect("image");
        assert_same_render(
            &format!("clipped frame at {scale}x"),
            &direct,
            &image,
            width,
        );
    }
}

/// Quadrants under a scalable label with a blurred shadow, an outline and
/// letter spacing, and a plain scalable one.
#[cfg(feature = "text-sdf")]
fn scalable_image_fixture(ctx: &mut HeadlessContext) -> ViewTree {
    let cell = |color: Color| {
        View::new().style(
            Style::new()
                .width(IMAGE_WIDTH / 2.0)
                .height(IMAGE_HEIGHT / 2.0)
                .background(color),
        )
    };
    let row = |left: Color, right: Color| {
        View::new()
            .style(Style::new().row().gap(Space::Px(0.0)))
            .child(cell(left))
            .child(cell(right))
    };
    let root = View::new()
        .style(
            Style::new()
                .column()
                .width(IMAGE_WIDTH)
                .height(IMAGE_HEIGHT)
                .gap(Space::Px(0.0)),
        )
        .child(row(Color::RED, Color::GREEN))
        .child(row(Color::BLUE, Color::WHITE))
        .child(
            View::new()
                .text("Styled")
                .text_scalable()
                .text_color(Color::WHITE)
                .text_blur_shadow(Color::rgb(0, 0, 102), [2.0, 2.0], 3.0)
                .text_outline(Color::BLACK, 1.5)
                .letter_spacing(1.5)
                .font_size(24.0)
                .style(Style::new().absolute().left(10.0).top(6.0)),
        )
        .child(
            View::new()
                .text("Plain")
                .text_scalable()
                .text_color(Color::BLACK)
                .font_size(20.0)
                .style(Style::new().absolute().left(110.0).top(66.0)),
        );
    fixture_layout(ctx, root)
}

/// A tree drawn as one image draws its scalable text, styled and plain, as
/// the tree draws it directly: the image's SDF lane builds the same layered
/// glyphs as the clipped frame's, at every display scale.
#[cfg(feature = "text-sdf")]
#[test]
#[ignore = "requires GPU backend"]
fn a_trees_image_draws_its_scalable_text_at_every_scale() {
    let backdrop = || {
        let mut tree =
            ViewTree::new(View::new().style(Style::new().width(IMAGE_WIDTH).height(IMAGE_HEIGHT)))
                .expect("backdrop tree");
        tree.compute_layout(IMAGE_WIDTH, IMAGE_HEIGHT)
            .expect("backdrop layout");
        tree
    };
    for scale in [1.0, 1.5, 2.0] {
        let mut ctx = context_at(scale, None);
        let width = ctx.dimensions().0;
        let fixture = scalable_image_fixture(&mut ctx);
        let mut image_tree = scalable_image_fixture(&mut ctx);
        image_tree.set_transform(RenderTransform::new().force_rtt(true));
        let direct = ctx
            .frame(CLEAR)
            .animated_clipped_view_tree(&backdrop(), 0.0)
            .view_tree(&fixture)
            .render()
            .expect("direct");
        let image = ctx
            .frame(CLEAR)
            .animated_clipped_view_tree(&backdrop(), 0.0)
            .view_tree(&image_tree)
            .render()
            .expect("image");
        if scale == 2.0 {
            Frame::new(image.clone(), width, ctx.dimensions().1).capture("rtt/scalable_text");
        }
        assert_same_render(
            &format!("scalable text at {scale}x"),
            &direct,
            &image,
            width,
        );
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn a_trees_image_draws_the_tree_on_a_raw_target() {
    for scale in [1.0, 2.0] {
        let mut ctx = context_at(scale, Some(wgpu::TextureFormat::Rgba8Unorm));
        let width = ctx.dimensions().0;
        let (fixture, image_tree) = (image_fixture(&mut ctx), image_of_fixture(&mut ctx));
        let direct = ctx
            .frame(CLEAR)
            .animated_view_tree(&fixture)
            .render()
            .expect("direct");
        let image = ctx
            .frame(CLEAR)
            .animated_view_tree(&image_tree)
            .render()
            .expect("image");
        assert_same_render(&format!("raw target at {scale}x"), &direct, &image, width);
    }
}
