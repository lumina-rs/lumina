//! Golden coverage for `View::raster_image`: encoded bytes on a view, decoded
//! and uploaded by the headless image resolve pass, rendered through the
//! ViewTree scene path.
//!
//! The fixture is a small synthetic PNG (a red-to-blue gradient with a white
//! disc, a green block, and a dark band along the bottom), shown in a box of
//! its own aspect ratio so every `image_fit` mode agrees on the result.

use lumina::api::{Color, FlexDirection, ImageFit, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;
use lumina::testing::GoldenTest;
use lumina::{Radius, Space};

const W: u32 = 240;
const H: u32 = 160;
const FIXTURE_PNG: &[u8] = include_bytes!("../fixtures/images/gradient_shapes.png");

#[test]
#[ignore = "requires GPU backend"]
fn raster_image_decoded_png() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // 96×64 source in a 192×128 box: a 2× magnification with the fixture's
    // own 3:2 aspect, inset from the edges so the clear color frames it.
    let root = View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .padding(Space::Px(16.0))
                .background(Color::rgb(24, 26, 32))
        })
        .child(
            View::new()
                .raster_image(FIXTURE_PNG)
                .with_style(|s| s.width(192.0).height(128.0).corner_radius(Radius::Px(12.0))),
        );
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(W as f32, H as f32)
        .expect("Layout failed");
    ctx.resolve_images(&mut tree, 1.0);

    let pixels = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render_view_tree failed");

    let golden = GoldenTest::from_env("tests/golden")
        .with_subdir("raster_image")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info());
    let result = golden
        .compare("decoded_png", &pixels, W, H)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "raster image golden mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// One box of `fit` showing the fixture over a gray fill, so the bars that
/// `Contain` and `ScaleDown` leave read as the view's own background.
fn fit_box(fit: ImageFit, w: f32, h: f32) -> View {
    View::new()
        .raster_image(FIXTURE_PNG)
        .image_fit(fit)
        .with_style(move |s| s.width(w).height(h).background(Color::rgb(90, 94, 104)))
}

/// A row of the four fit modes at one box size.
fn fit_row(w: f32, h: f32) -> View {
    let mut row = View::new().with_style(|s| s.gap(Space::Px(12.0)));
    for fit in [
        ImageFit::Cover,
        ImageFit::Contain,
        ImageFit::Fill,
        ImageFit::ScaleDown,
    ] {
        row = row.child(fit_box(fit, w, h));
    }
    row
}

/// The 96×64 fixture under every `ImageFit`, in boxes narrower than the image
/// (100×100: cover crops the sides, contain letterboxes, scale-down shows it
/// at natural size) and wider than it (160×64: cover crops top and bottom,
/// contain pillarboxes, scale-down equals contain at exactly 1×).
#[test]
#[ignore = "requires GPU backend"]
fn raster_image_fit_modes() {
    const FIT_W: u32 = 700;
    const FIT_H: u32 = 200;
    let config = HeadlessConfig::new(FIT_W, FIT_H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let root = View::new()
        .with_style(|s| {
            s.width(FIT_W as f32)
                .height(FIT_H as f32)
                .flex_direction(FlexDirection::Column)
                .padding(Space::Px(12.0))
                .gap(Space::Px(12.0))
                .background(Color::rgb(24, 26, 32))
        })
        .child(fit_row(100.0, 100.0))
        .child(fit_row(160.0, 64.0));
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(FIT_W as f32, FIT_H as f32)
        .expect("Layout failed");
    ctx.resolve_images(&mut tree, 1.0);

    let pixels = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render_view_tree failed");

    let golden = GoldenTest::from_env("tests/golden")
        .with_subdir("raster_image")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info());
    let result = golden
        .compare("fit_modes", &pixels, FIT_W, FIT_H)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "image fit golden mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// A raster image at half opacity through every channel that can fade it,
/// beside the same image unfaded: `Style::opacity`, `subtree_opacity`, a
/// `NodeTransform` inside a clipped parent (the per-quad arm) and one on an
/// unclipped keyed view (the flattened-layer arm). Opacity is an instance
/// field the shader applies after the texture mix, so the four faded discs
/// must agree with each other and differ from the unfaded one; the fixture
/// sits on blue, where a half-faded white disc reads as lavender.
#[test]
#[ignore = "requires GPU backend"]
fn raster_image_fades_under_every_opacity_channel() {
    use lumina::{NodeTransform, Overflow};

    const FADE_W: u32 = 560;
    const FADE_H: u32 = 88;
    const BOX_W: f32 = 96.0;
    const PAD: f32 = 12.0;
    const GAP: f32 = 12.0;

    let config = HeadlessConfig::new(FADE_W, FADE_H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let image = || {
        View::new()
            .raster_image(FIXTURE_PNG)
            .with_style(|s| s.width(BOX_W).height(64.0))
    };
    let root = View::new()
        .with_style(|s| {
            s.width(FADE_W as f32)
                .height(FADE_H as f32)
                .padding(Space::Px(PAD))
                .gap(Space::Px(GAP))
                .background(Color::rgb(0, 0, 255))
        })
        .child(image())
        .child(image().with_style(|s| s.opacity(0.5)))
        .child(image().with_style(|s| s.subtree_opacity(0.5)))
        .child(
            View::new()
                .with_style(|s| s.width(BOX_W).height(64.0).overflow(Overflow::Hidden))
                .child(image().key("clipped")),
        )
        .child(image().key("flattened"));
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(FADE_W as f32, FADE_H as f32)
        .expect("Layout failed");
    ctx.resolve_images(&mut tree, 1.0);
    for key in ["clipped", "flattened"] {
        assert!(tree.set_node_transform_by_key(
            key,
            NodeTransform {
                opacity: 0.5,
                ..NodeTransform::default()
            },
        ));
    }

    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render_clipped_view_tree failed");

    // Two probes per box: the fixture's white disc and its green block. A
    // box that lost its texture is one flat colour, and at the disc a
    // half-faded flat white is indistinguishable from a half-faded white
    // disc — the block is what tells the image apart from its fill.
    let probe = |i: usize, dx: u32, dy: u32| {
        let x = (PAD + i as f32 * (BOX_W + GAP)) as u32 + dx;
        let y = PAD as u32 + dy;
        let idx = ((y * FADE_W + x) * 4) as usize;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    };
    let disc = |i: usize| probe(i, 28, 32);
    let block = |i: usize| probe(i, 74, 32);
    let full = disc(0);
    assert!(
        full.iter().all(|&c| c > 240),
        "unfaded disc should be white, got {full:?}"
    );
    let full_block = block(0);
    assert!(
        full_block[1] > 150 && full_block[0] < 120 && full_block[2] < 120,
        "unfaded block should be green, got {full_block:?}"
    );
    let faded: Vec<([u8; 3], [u8; 3])> = (1..5).map(|i| (disc(i), block(i))).collect();
    for (i, (d, b)) in faded.iter().enumerate() {
        assert!(
            d[0] < 215 && d[0] > 150 && d[2] > 240,
            "box {} should be a half-faded disc over blue, got {d:?}",
            i + 1
        );
        assert!(
            b[1] > 100 && b[0] < 60 && b[2] > 150,
            "box {} should be a half-faded green block over blue, got {b:?}",
            i + 1
        );
        let same = |a: &[u8; 3], b: &[u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 3);
        assert!(
            same(d, &faded[0].0) && same(b, &faded[0].1),
            "every opacity channel fades the image the same: {faded:?}"
        );
    }

    let golden = GoldenTest::from_env("tests/golden")
        .with_subdir("raster_image")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info());
    let result = golden
        .compare("opacity_channels", &pixels, FADE_W, FADE_H)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "image opacity golden mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// A template icon fades through `Style::opacity` exactly like a raster
/// image: the template branch multiplies the tint's alpha by the stencil, and
/// the instance opacity applies once after it, so a tinted icon at 0.5 is
/// half the tint over the backdrop, not a quarter.
#[test]
#[ignore = "requires GPU backend"]
#[cfg(feature = "svg")]
fn template_image_fades_under_opacity() {
    const ICON_W: u32 = 160;
    const ICON_H: u32 = 72;
    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
        <rect width='16' height='16' fill='#ffffff'/></svg>";

    let config = HeadlessConfig::new(ICON_W, ICON_H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let icon = |opacity: f32| {
        View::new().svg_image(SVG, true).with_style(move |s| {
            s.width(48.0)
                .height(48.0)
                .background(Color::rgb(255, 0, 0))
                .opacity(opacity)
        })
    };
    let root = View::new()
        .with_style(|s| {
            s.width(ICON_W as f32)
                .height(ICON_H as f32)
                .padding(Space::Px(12.0))
                .gap(Space::Px(12.0))
                .background(Color::rgb(0, 0, 255))
        })
        .child(icon(1.0))
        .child(icon(0.5));
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(ICON_W as f32, ICON_H as f32)
        .expect("Layout failed");
    ctx.resolve_images(&mut tree, 1.0);

    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render_clipped_view_tree failed");

    let at = |x: u32, y: u32| {
        let idx = ((y * ICON_W + x) * 4) as usize;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    };
    let full = at(36, 36);
    assert!(
        full[0] > 240 && full[2] < 15,
        "unfaded icon should be the pure tint, got {full:?}"
    );
    let half = at(96, 36);
    assert!(
        half[0] > 150 && half[0] < 215 && half[2] > 150 && half[2] < 215,
        "half-faded icon should be half tint over blue, got {half:?}"
    );

    let golden = GoldenTest::from_env("tests/golden")
        .with_subdir("raster_image")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info());
    let result = golden
        .compare("template_opacity", &pixels, ICON_W, ICON_H)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "template opacity golden mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
