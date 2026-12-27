//! Visual tests for analytical GPU vector paths (`Shape::Path`).
//!
//! Covers multi-contour holed fills (`NonZero` vs `EvenOdd`), SVG elliptical
//! arc parity against `Shape::Ellipse`, conserved 3x3 coverage AA on stroked
//! curved silhouettes, open/closed curved strokes with caps/joins/dashes,
//! `clip_shape(Shape::path(...))` (CSS `clip-path: path(...)`), and curved
//! Liquid Glass / backdrop blur compositing on both render paths.

use lumina::api::{Color, View};
use lumina::backend::headless::HeadlessConfig;
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{
    CapStyle, ClippedQuadGroup, ColorScheme, FillRule, GlassVariant, JoinStyle, Material,
    PathStroke, Quad, Shape, StrokePattern, Style, VectorPath, VectorPathBuilder,
};

const W: u32 = 240;
const H: u32 = 240;

fn px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 4) as usize;
    [buf[i], buf[i + 1], buf[i + 2]]
}

fn render_view(harness: &mut CompositorTestHarness, root: View, w: u32, h: u32) -> Vec<u8> {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(w as f32, h as f32).expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render")
}

/// Same-winding concentric SVG circles must fill solidly under `NonZero` and
/// punch a clean interior cutout hole under `EvenOdd`.
#[test]
#[ignore = "requires GPU backend"]
fn holed_ring_nonzero_vs_evenodd() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    // Both contours wind in the same direction (positive sweep in SVG viewbox 0..24).
    let d = "M 2 12 A 10 10 0 1 0 22 12 A 10 10 0 1 0 2 12 Z \
             M 7 12 A 5 5 0 1 0 17 12 A 5 5 0 1 0 7 12 Z";
    let builder = VectorPath::from_svg_d_in_viewbox(d, [0.0, 0.0, 24.0, 24.0]).expect("parse");
    let nz = builder.build_fill(FillRule::NonZero).expect("nonzero");
    let eo = builder.build_fill(FillRule::EvenOdd).expect("evenodd");

    let build_scene = |path: VectorPath| {
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(20.0)
                    .top(20.0)
                    .width(200.0)
                    .height(200.0)
                    .shape(Shape::path(path.clone()))
                    .background(Color::rgb(40, 180, 240))
            }))
    };

    let img_nz = render_view(&mut harness, build_scene(nz), W, H);
    let img_eo = render_view(&mut harness, build_scene(eo), W, H);
    lumina::testing::capture("vector_paths/ring_nonzero", &img_nz, W, H).expect("capture");
    lumina::testing::capture("vector_paths/ring_evenodd", &img_eo, W, H).expect("capture");

    // Center (120, 120): filled cyan under NonZero, black hole under EvenOdd.
    let center_nz = px(&img_nz, W, 120, 120);
    let center_eo = px(&img_eo, W, 120, 120);
    assert!(
        center_nz[2] > 220 && center_nz[1] > 160,
        "NonZero center should be filled cyan, got {center_nz:?}"
    );
    assert!(
        center_eo[0] < 4 && center_eo[1] < 4 && center_eo[2] < 4,
        "EvenOdd center hole should show black background, got {center_eo:?}"
    );

    // Ring wall at x = 120 - 62 = 58, y = 120: filled cyan under both rules.
    let wall_nz = px(&img_nz, W, 58, 120);
    let wall_eo = px(&img_eo, W, 58, 120);
    assert!(wall_nz[2] > 220, "NonZero wall missing: {wall_nz:?}");
    assert!(wall_eo[2] > 220, "EvenOdd wall missing: {wall_eo:?}");

    // Outside corner (24, 24): black background under both.
    assert!(px(&img_eo, W, 24, 24)[2] < 4);
}

/// An SVG arc circle lowered to quadratic Béziers must match Lumina's native
/// analytical `Shape::Ellipse` across the full silhouette.
#[test]
#[ignore = "requires GPU backend"]
fn svg_circle_matches_analytic_ellipse() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let circle_path =
        VectorPath::from_svg_d("M 0.0 0.5 A 0.5 0.5 0 1 0 1.0 0.5 A 0.5 0.5 0 1 0 0.0 0.5 Z")
            .expect("parse")
            .build_fill(FillRule::NonZero)
            .expect("build");

    let make = |shape: Shape| {
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(40.0)
                    .top(40.0)
                    .width(160.0)
                    .height(160.0)
                    .shape(shape.clone())
                    .background(Color::WHITE)
            }))
    };

    let ellipse_img = render_view(&mut harness, make(Shape::Ellipse), W, H);
    let path_img = render_view(&mut harness, make(Shape::path(circle_path)), W, H);
    lumina::testing::capture("vector_paths/circle_ellipse_ref", &ellipse_img, W, H)
        .expect("capture");
    lumina::testing::capture("vector_paths/circle_svg_path", &path_img, W, H).expect("capture");

    // 4-piece cubic->quadratic circle matches exact radius within 0.05 px on 160 px.
    // On dark anti-aliased perimeter pixels, linear->sRGB gamma amplifies a ~0.01
    // linear coverage delta (from arc deviation + backend `fwidth` rounding across
    // Metal and Lavapipe) to ~11 sRGB levels; 16 stays tight while staying cross-GPU.
    const MAX_EDGE_SRGB_DIFF: i32 = 16;
    let mut max_diff = 0i32;
    let mut mismatched = 0usize;
    for y in 0..H {
        for x in 0..W {
            let a = px(&ellipse_img, W, x, y)[0] as i32;
            let b = px(&path_img, W, x, y)[0] as i32;
            let diff = (a - b).abs();
            max_diff = max_diff.max(diff);
            if diff > MAX_EDGE_SRGB_DIFF {
                mismatched += 1;
            }
        }
    }
    assert_eq!(
        mismatched, 0,
        "SVG arc circle diverged from Shape::Ellipse (max channel diff {max_diff}, {mismatched} pixels > {MAX_EDGE_SRGB_DIFF})"
    );
}

/// Stroking a curved filled `Shape::Path` with a border of its own fill color
/// must leave the rendered silhouette unchanged (conserved 3x3 coverage partition).
#[test]
#[ignore = "requires GPU backend"]
fn curved_path_border_preserves_silhouette() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    // Smooth cubic teardrop/heart-like silhouette.
    let d = "M 12 21 C 5 16 2 11 2 7 C 2 3.5 5 2 8 2 C 10 2 11.4 3.2 12 4.6 \
             C 12.6 3.2 14 2 16 2 C 19 2 22 3.5 22 7 C 22 11 19 16 12 21 Z";
    let heart = VectorPath::from_svg_d_in_viewbox(d, [0.0, 0.0, 24.0, 24.0])
        .expect("parse")
        .build_fill(FillRule::NonZero)
        .expect("build");

    let render_heart = |harness: &mut CompositorTestHarness, border_w: f32| {
        let p = heart.clone();
        let root = View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(View::new().with_style(move |s| {
                let s = s
                    .absolute()
                    .left(30.0)
                    .top(30.0)
                    .width(180.0)
                    .height(180.0)
                    .shape(Shape::path(p.clone()))
                    .background(Color::WHITE);
                if border_w > 0.0 {
                    s.border(border_w, Color::WHITE)
                } else {
                    s
                }
            }));
        render_view(harness, root, W, H)
    };

    let plain = render_heart(&mut harness, 0.0);
    let bordered = render_heart(&mut harness, 2.0);
    lumina::testing::capture("vector_paths/heart_plain", &plain, W, H).expect("capture");
    lumina::testing::capture("vector_paths/heart_bordered", &bordered, W, H).expect("capture");

    let mut worst = 0i32;
    for y in 0..H {
        for x in 0..W {
            let diff = (px(&plain, W, x, y)[0] as i32 - px(&bordered, W, x, y)[0] as i32).abs();
            worst = worst.max(diff);
        }
    }
    assert!(
        worst <= 2,
        "stroking curved path with its fill color shifted silhouette by {worst} levels"
    );
}

/// Dashed cubic Bézier strokes must alternate dash and gap along physical arc
/// length and shift cleanly with `StrokePattern::with_offset`.
#[test]
#[ignore = "requires GPU backend"]
fn curved_dashed_stroke_shifts_with_offset() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let curve = VectorPath::cubic_curve(
        (0.05, 0.5),
        (0.35, 0.15),
        (0.65, 0.85),
        (0.95, 0.5),
        PathStroke::new(8.0).cap(CapStyle::Round),
    )
    .expect("curve");

    let render_dash = |harness: &mut CompositorTestHarness, offset: f32| {
        let p = curve.clone();
        let root = View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(10.0)
                    .top(10.0)
                    .width(220.0)
                    .height(220.0)
                    .shape(Shape::path(p.clone()))
                    .background(Color::rgb(255, 200, 40))
                    .stroke_pattern(StrokePattern::dashed(18.0, 18.0).with_offset(offset))
            }));
        render_view(harness, root, W, H)
    };

    let phase0 = render_dash(&mut harness, 0.0);
    let phase18 = render_dash(&mut harness, 18.0);
    lumina::testing::capture("vector_paths/dashed_curve_phase0", &phase0, W, H).expect("capture");
    lumina::testing::capture("vector_paths/dashed_curve_phase18", &phase18, W, H).expect("capture");

    // Count lit pixels in each phase and pixels that flipped between dash and gap.
    let mut lit0 = 0usize;
    let mut lit18 = 0usize;
    let mut flipped = 0usize;
    for y in 0..H {
        for x in 0..W {
            let a = px(&phase0, W, x, y)[0] > 180;
            let b = px(&phase18, W, x, y)[0] > 180;
            if a {
                lit0 += 1;
            }
            if b {
                lit18 += 1;
            }
            if a != b {
                flipped += 1;
            }
        }
    }
    assert!(lit0 > 400, "phase 0 drew too few dash pixels ({lit0})");
    assert!(lit18 > 400, "phase 18 drew too few dash pixels ({lit18})");
    assert!(
        flipped > 600,
        "offset by half period should invert dashes and gaps (only {flipped} pixels changed)"
    );
}

/// `Style::clip_shape(Shape::path(...))` (CSS `clip-path: path(...)`) must clip
/// child views to curved and holed contours.
#[test]
#[ignore = "requires GPU backend"]
fn clip_path_curved_holed_clips_children() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let d = "M 2 12 A 10 10 0 1 0 22 12 A 10 10 0 1 0 2 12 Z \
             M 7 12 A 5 5 0 1 0 17 12 A 5 5 0 1 0 7 12 Z";
    let ring = VectorPath::from_svg_d_in_viewbox(d, [0.0, 0.0, 24.0, 24.0])
        .expect("parse")
        .build_fill(FillRule::EvenOdd)
        .expect("build");

    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(
            View::new()
                .with_style(move |s| {
                    s.absolute()
                        .left(20.0)
                        .top(20.0)
                        .width(200.0)
                        .height(200.0)
                        .clip_shape(Shape::path(ring.clone()))
                })
                .child(View::new().with_style(|s| {
                    s.width(200.0)
                        .height(200.0)
                        .background(Color::rgb(230, 70, 90))
                })),
        );

    let img = render_view(&mut harness, root, W, H);
    lumina::testing::capture("vector_paths/clip_path_ring", &img, W, H).expect("capture");

    // Ring wall shows the clipped red child; center hole and outer corner stay black.
    let wall = px(&img, W, 58, 120);
    let hole = px(&img, W, 120, 120);
    let corner = px(&img, W, 24, 24);
    assert!(
        wall[0] > 200,
        "ring wall should show clipped red child, got {wall:?}"
    );
    assert!(
        hole[0] < 4,
        "inner cutout should be clipped out, got {hole:?}"
    );
    assert!(
        corner[0] < 4,
        "outer corner should be clipped out, got {corner:?}"
    );
}

/// A curved `Shape::Path` backdrop region (`Material::glass`) must composite on
/// both the auto-backdrop and clipped render paths (`material.wgsl` parity).
#[test]
#[ignore = "requires GPU backend"]
fn curved_path_backdrop_glass_composites_both_paths() {
    let bw = 300u32;
    let bh = 180u32;
    let mut harness = pollster::block_on(CompositorTestHarness::with_config(HeadlessConfig::new(
        bw, bh,
    )))
    .expect("harness");

    // Curved arched pill built with cubic Béziers.
    let mut b = VectorPathBuilder::new();
    b.move_to(0.1, 0.85)
        .cubic_to(0.1, 0.05, 0.9, 0.05, 0.9, 0.85)
        .close();
    let arch = b.build_fill(FillRule::NonZero).expect("arch");

    let build_quads = || {
        let mut quads = vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(bw as f32, bh as f32)
                .color(Color::hex(0x1E3A8A)),
        ];
        for i in 0..6 {
            quads.push(
                Quad::new()
                    .at(i as f32 * 50.0, 0.0)
                    .size(25.0, bh as f32)
                    .color(Color::hex(0xE0742A)),
            );
        }
        quads.push(
            Quad::new()
                .at(70.0, 20.0)
                .z(1.0)
                .size(160.0, 140.0)
                .with_style(
                    Style::new()
                        .shape(Shape::path(arch.clone()))
                        .background(Color::TRANSPARENT)
                        .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
                ),
        );
        quads
    };

    let auto = harness
        .render_auto_backdrop(&build_quads(), wgpu::Color::BLACK, 0.0)
        .expect("auto");
    let mut group = ClippedQuadGroup::default();
    group.quads = build_quads();
    let clipped = harness
        .render_clipped_groups(&[group], wgpu::Color::BLACK)
        .expect("clipped");
    lumina::testing::capture("vector_paths/glass_arch_auto", &auto, bw, bh).expect("capture");
    lumina::testing::capture("vector_paths/glass_arch_clipped", &clipped, bw, bh).expect("capture");

    // Inside the arch over an orange bar (x=158, y=100): dark glass dims/blurs the orange bar.
    let inside_auto = px(&auto, bw, 158, 100);
    let inside_clipped = px(&clipped, bw, 158, 100);
    // Outside the arch (top-left of quad at x=75, y=28, over blue background): untouched blue.
    let outside_clipped = px(&clipped, bw, 75, 28);

    assert!(
        inside_auto[0] < 180,
        "glass arch interior (auto) should dim orange bar, got {inside_auto:?}"
    );
    assert!(
        inside_clipped[0] < 180,
        "glass arch interior (clipped) should dim orange bar, got {inside_clipped:?}"
    );
    for c in 0..3 {
        let diff = (inside_auto[c] as i32 - inside_clipped[c] as i32).abs();
        assert!(
            diff <= 6,
            "auto vs clipped curved glass disagreed on channel {c}: auto={inside_auto:?}, clipped={inside_clipped:?}"
        );
    }
    assert!(
        outside_clipped[2] > 110 && outside_clipped[0] < 50,
        "outside curved arch should show untouched blue background, got {outside_clipped:?}"
    );
}

/// Sharp mitered join between two quadratic Bézier segments renders cleanly at
/// the join apex with square open end caps.
#[test]
#[ignore = "requires GPU backend"]
fn mitered_quad_bezier_join_renders_apex() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    let mut sb = VectorPathBuilder::new();
    sb.move_to(0.15, 0.8)
        .quad_to(0.3, 0.2, 0.5, 0.35)
        .quad_to(0.7, 0.2, 0.85, 0.8);
    let corner_stroke = sb
        .build_stroke(
            PathStroke::new(6.0)
                .cap(CapStyle::Square)
                .join(JoinStyle::Miter),
        )
        .expect("corner stroke");
    let stroke_img = render_view(
        &mut harness,
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(20.0)
                    .top(20.0)
                    .width(200.0)
                    .height(200.0)
                    .shape(Shape::path(corner_stroke.clone()))
                    .background(Color::rgb(120, 230, 150))
            })),
        W,
        H,
    );
    lumina::testing::capture("vector_paths/miter_quad_stroke", &stroke_img, W, H).expect("capture");
    let apex = px(&stroke_img, W, 120, 90);
    assert!(
        apex[1] > 180,
        "mitered quad join apex should be painted green, got {apex:?}"
    );
}
