//! Border stroke coverage: a border must show its true colour at full opacity
//! and render uniformly all the way around the perimeter.
//!
//! The border is an annulus between the shape's outer edge (`dist == 0`) and
//! its inner edge (`dist == -border_width`). The old compositing multiplied two
//! independent anti-aliased edges — `outer_coverage * inner_coverage` — which
//! for a thin stroke (width at or below the ~1px AA footprint) left *both*
//! factors below 1.0 at the band centre, so the stroke never reached full
//! opacity and its peak swung with each side's sub-pixel phase. On an
//! accent-coloured 1px border that read as washed-out grey straight edges with
//! a saturated colour "fringe" at the rounded corners (the two-device-pixel
//! case an ordinary 1px CSS border becomes on a HiDPI display).
//!
//! The fix composites the annulus as a *conserved partition* of the shape's
//! coverage using an analytic one-pixel box filter, so a grid-aligned stroke
//! covers a whole pixel and the corners match the straight edges. These tests
//! pin that: a behavioural assertion on the actual pixels (would fail on the
//! old product formula) and a golden of the reported button scenario.

use lumina::api::{Color, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

/// Renders `root` and returns the raw RGBA pixels (no golden comparison).
fn render_pixels(width: u32, height: u32, root: View) -> Vec<u8> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(width, height)).expect("create harness");
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render")
}

/// Brightest border byte (all channels equal for a white stroke over black) in
/// the inclusive pixel box `[x0,x1) x [y0,y1)`.
fn peak_luma(px: &[u8], w: u32, x0: u32, x1: u32, y0: u32, y1: u32) -> u8 {
    let mut peak = 0u8;
    for y in y0..y1 {
        for x in x0..x1 {
            let o = (y * w + x) as usize * 4;
            peak = peak.max(px[o]);
        }
    }
    peak
}

/// A 2px white stroke — the two device pixels a 1px CSS border occupies at 2x —
/// on a rounded rect placed at integer coordinates, over black. With the
/// conserved-partition compositing every grid-aligned edge pixel is fully
/// covered (byte 255); the straight edges and the rounded corners agree.
///
/// The old `outer * inner` product capped a grid-aligned 2px stroke at 0.844
/// coverage — sRGB byte ~237 — so both the absolute-saturation and the
/// corner-vs-edge uniformity assertions below would fail on it.
#[test]
#[ignore = "requires GPU backend"]
fn border_saturates_and_is_uniform_around_perimeter() {
    // Rect: left=20 top=20 w=120 h=60 radius=8, 2px white border, dark fill.
    let rect = View::new().with_style(|s| {
        s.absolute()
            .top(20.0)
            .left(20.0)
            .width(120.0)
            .height(60.0)
            .corner_radius(8.0)
            .background(Color::srgb(0.10, 0.12, 0.20))
            .border(2.0, Color::WHITE)
    });
    let root = View::new()
        .with_style(|s| s.width(160.0).height(100.0))
        .child(rect);

    let px = render_pixels(160, 100, root);
    let w = 160;

    // Mid top edge (x well inside the straight run 28..112) — the two border
    // rows y=20,21 sit at dist -0.5 and -1.5, both fully inside the 2px band.
    let top_peak = peak_luma(&px, w, 74, 86, 20, 22);
    // Mid left edge.
    let left_peak = peak_luma(&px, w, 20, 22, 48, 54);
    // Top-left rounded corner: the whole quadrant box that holds the outer arc.
    let corner_peak = peak_luma(&px, w, 20, 28, 20, 28);

    // Absolute saturation: a grid-aligned 2px stroke reaches full opacity.
    // The old product formula tops out near byte 237 here.
    assert!(
        top_peak >= 250 && left_peak >= 250 && corner_peak >= 250,
        "border must render at full opacity; got top={top_peak} left={left_peak} corner={corner_peak}"
    );

    // Uniformity: the corner is no more saturated than the straight edges — the
    // "fringe" was exactly this gap. Byte-level tolerance is generous; the old
    // formula's edge/corner gap was ~18 bytes.
    let lo = top_peak.min(left_peak).min(corner_peak);
    let hi = top_peak.max(left_peak).max(corner_peak);
    assert!(
        hi - lo <= 5,
        "border saturation must be uniform around the perimeter; \
         top={top_peak} left={left_peak} corner={corner_peak} (spread {})",
        hi - lo
    );
}

/// Golden of the reported scenario: an accent-amber (`#E2BA5A`) outlined button
/// on the near-white chrome background, plus 1px/2px/3px white strokes on black
/// as a coverage ramp. Pins the corners rendering the border's true colour
/// rather than a desaturated fringe.
#[test]
#[ignore = "requires GPU backend"]
fn golden_thin_border_coverage() {
    let amber = Color::hex(0xE2BA5A);
    let chrome = Color::hex(0xFAF7F2);

    // The outlined "Open Project…" idiom: transparent fill, 1px amber border.
    let outlined = View::new().with_style(|s| {
        s.absolute()
            .top(20.0)
            .left(20.0)
            .width(200.0)
            .height(44.0)
            .corner_radius(8.0)
            .background(chrome)
            .border(1.0, amber)
    });

    // A 2px amber border — the HiDPI weight of the same 1px CSS border.
    let outlined_2x = View::new().with_style(|s| {
        s.absolute()
            .top(76.0)
            .left(20.0)
            .width(200.0)
            .height(44.0)
            .corner_radius(8.0)
            .background(chrome)
            .border(2.0, amber)
    });

    // White-on-black coverage ramp: 1 / 2 / 3 px strokes, so a regression in
    // stroke opacity is obvious against the black field.
    let mk_ramp = |left: f32, bw: f32| {
        View::new().with_style(move |s| {
            s.absolute()
                .top(140.0)
                .left(left)
                .width(56.0)
                .height(40.0)
                .corner_radius(10.0)
                .background(Color::srgb(0.06, 0.06, 0.08))
                .border(bw, Color::WHITE)
        })
    };

    let root = View::new()
        .with_style(|s| s.width(240.0).height(200.0).background(chrome))
        .child(outlined)
        .child(outlined_2x)
        .child(mk_ramp(20.0, 1.0))
        .child(mk_ramp(92.0, 2.0))
        .child(mk_ramp(164.0, 3.0));

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(240, 200)).expect("create harness");
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(240.0, 200.0).expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    let result = harness
        .render_clipped_groups_and_compare(
            "border_coverage/thin_border_coverage",
            &scene.quad_groups,
            wgpu::Color::BLACK,
        )
        .expect("render");

    assert!(
        result.matches,
        "thin_border_coverage regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );
}

/// The modal-fringe regression: a settled overlay whose centering offset is
/// fractional must still render crisp, uniform 1px borders.
///
/// The resolver centers a dialog at `(vw - w) / 2`, applied as a whole-tree
/// render transform. Before the fix, (a) any tree transform marked the whole
/// tree `dynamic`, gating off device-pixel snapping inside every overlay, so
/// the fractional offset pushed each border off the pixel grid into a washed,
/// per-edge-uneven fringe; and (b) partial-coverage pixels through the RTT
/// composites were darkened by a premultiplied-source/straight-alpha blend
/// mismatch. With the fix the settled offset snaps to the device grid, so
/// every border edge holds a row at the border's true colour, identical on
/// all four sides.
#[test]
#[cfg(feature = "text")]
#[ignore = "requires GPU backend"]
fn settled_overlay_fractional_offset_border_saturates() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::layout::{OverlayLayer, RenderTransform};

    const W: u32 = 300;
    const H: u32 = 220;
    let fill = Color::hex(0xF0EEEA);
    let border = Color::hex(0xD8D5CF);

    let boxed = View::new().with_style(move |s| {
        s.absolute()
            .left(20.0)
            .top(20.0)
            .width(200.0)
            .height(60.0)
            .corner_radius(6.0)
            .background(fill)
            .border(1.0, border)
    });
    let card = View::new()
        .with_style(|s| {
            s.width(260.0)
                .height(180.0)
                .corner_radius(12.0)
                .background(Color::WHITE)
        })
        .child(boxed);

    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
        .expect("context");

    let root = View::new().with_style(|s| {
        s.width(W as f32)
            .height(H as f32)
            .background(Color::srgb(0.05, 0.05, 0.05))
    });
    let mut tree = ViewTree::new(root).expect("root tree");
    tree.compute_layout(W as f32, H as f32)
        .expect("root layout");

    let mut overlay_tree = ViewTree::new(card).expect("overlay tree");
    overlay_tree
        .compute_layout(W as f32, H as f32)
        .expect("overlay layout");
    // The half-pixel centering offset that produced the fringe.
    overlay_tree.set_transform(RenderTransform::with_offset(20.5, 20.5));
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).initial_progress(1.0));

    let px = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");

    // Offset 20.5 snaps to 21 at scale 1.0: box border rows/cols land exactly at
    // device coordinates 41 (top), 100 (bottom), 41 (left), 240 (right).
    // On each edge, the darkest byte in a small window crossing the border must
    // BE the border colour: washed-out (no saturated row, min too high) and
    // premult-darkened (min too low) both fail.
    let min_luma = |x0: u32, x1: u32, y0: u32, y1: u32| -> u8 {
        let mut min = 255u8;
        for y in y0..y1 {
            for x in x0..x1 {
                let o = ((y * W + x) * 4) as usize;
                let l = ((px[o] as u16 + px[o + 1] as u16 + px[o + 2] as u16) / 3) as u8;
                min = min.min(l);
            }
        }
        min
    };
    // #D8D5CF has luma ~212; allow sRGB/rounding slack.
    let expect = |name: &str, got: u8| {
        assert!(
            (206..=218).contains(&got),
            "{name} border must saturate at the border colour (~212): darkest byte {got}"
        );
    };
    expect("top", min_luma(80, 200, 39, 44));
    expect("bottom", min_luma(80, 200, 98, 103));
    expect("left", min_luma(39, 44, 60, 80));
    expect("right", min_luma(238, 243, 60, 80));

    // Golden: pins the whole settled-overlay render (card corners, border,
    // dark surround) against regression.
    let golden = lumina::testing::GoldenTest::new("tests/golden")
        .with_tolerance(2)
        .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok());
    let result = golden
        .compare("border_coverage/overlay_settled_offset", &px, W, H)
        .expect("golden compare");
    assert!(
        result.matches,
        "overlay_settled_offset regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );
}
