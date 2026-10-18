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
//! pin that on the actual pixels (each would fail on the old product formula),
//! the reported button scenario included, and hand their scenes to review
//! (`lumina::testing::capture`).

use crate::common::area::{ESTIMATOR_ERROR, covered};
use crate::common::frame::{Frame, linear_rgb, srgb_byte};
use lumina::Radius;
use lumina::api::{Color, View, srgb_u8_to_linear};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::sdf::sd_rounded_box;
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
/// A 1px border must cover its true area at a rounded corner.
///
/// A single-sample box filter of the signed distance is exact for a straight
/// edge but over-counts a convex curved one, so it pinched the border and let
/// the fill encroach at rounded corners — the corner read thin and washed at
/// ~219 while the axis-aligned sides stayed saturated. Guards the 1px case the
/// 2px `..._perimeter` test can't: a 2px stroke saturates even with the pinch.
///
/// The target is the true area, not parity with the straight edge. Where the
/// arc runs at 45 degrees the 1px stroke crosses the pixel diagonally, so its
/// band `|x + y| < 1/sqrt(2)` leaves two corner triangles of the unit pixel
/// uncovered: area = 1 - 2 * (1 - 0.7071)^2 / 2 = 0.914, which is sRGB byte 245.
/// A grid-aligned straight edge covers the whole pixel and reads 255. Demanding
/// the two match would be demanding 9% more ink than the geometry has — the
/// previous 8x point-sampled estimator did round it up to 255, having landed all
/// eight of its samples inside the band.
#[test]
#[ignore = "requires GPU backend"]
fn thin_border_corner_covers_its_true_area() {
    // 1px white border, large radius so the top-left arc has a clean 45-degree
    // run. Corner center = (left+R, top+R) = (70,70); the 45-degree outer point
    // is at (70 - R/sqrt2, 70 - R/sqrt2) ~= (41.7, 41.7).
    let r = 40.0f32;
    let rect = View::new().with_style(move |s| {
        s.absolute()
            .top(30.0)
            .left(30.0)
            .width(140.0)
            .height(140.0)
            .corner_radius(Radius::Px(r))
            .background(Color::BLACK)
            .border(1.0, Color::WHITE)
    });
    let root = View::new()
        .with_style(|s| s.width(200.0).height(200.0))
        .child(rect);
    let px = render_pixels(200, 200, root);
    let w = 200usize;

    // Peak opacity, not column sum: the band's *integral* is conserved either
    // way, so column-sum is blind to the pinch. What the eye reads as
    // "thin/washed" is the peak dropping below saturation at the 45-degree corner.
    let peak = |x0: usize, x1: usize, y0: usize, y1: usize| -> u8 {
        let mut m = 0u8;
        for y in y0..y1 {
            for x in x0..x1 {
                m = m.max(px[(y * w + x) * 4]);
            }
        }
        m
    };
    let edge = peak(98, 103, 26, 40); // mid top straight edge, band ~y=30
    let corner = peak(38, 46, 38, 46); // 45-degree arc point ~(42,42)

    assert!(
        edge >= 250,
        "straight edge of a 1px border must saturate; got {edge}"
    );
    assert!(
        (241..=249).contains(&corner),
        "1px border corner must cover its true diagonal area (0.914 -> byte 245); \
         edge={edge} corner={corner} (a single-sample box filter pinches it to ~219)"
    );
}

/// A bordered shape whose fill and border share one opaque colour must render as
/// one solid silhouette — no seam where the annulus meets the fill.
///
/// The border coverage supersamples the SDF at offsets built from `dpdx/dpdy` of
/// the fragment position. Those derivatives are written above the interior-fill
/// elision but were read only below it, so the backend evaluated them at the
/// read: inside a 2x2 quad straddling the elision threshold, where the elided
/// lanes have already returned and their registers are dead. The garbage offsets
/// dropped the fill's coverage to ~0.74 for one row just inside the stroke — a
/// faint ring around every thin-bordered element.
///
/// It only fires when the threshold `-(aa*2 + aa_iso*2 + reach + border_width)`
/// falls *inside* a quad rather than between two, so the parity of the shape's
/// position decides it: at `top = 30` widths 1 and 3 rang and 2 was clean; at
/// `top = 31` exactly the reverse. Both parities are covered here.
#[test]
#[ignore = "requires GPU backend"]
fn bordered_fill_has_no_interior_seam() {
    for top in [30.0f32, 31.0] {
        for bw in [1.0f32, 2.0, 3.0] {
            let rect = View::new().with_style(move |s| {
                s.absolute()
                    .top(top)
                    .left(30.0)
                    .width(140.0)
                    .height(140.0)
                    .corner_radius(Radius::Px(40.0))
                    .background(Color::WHITE)
                    .border(bw, Color::WHITE)
            });
            let root = View::new()
                .with_style(|s| s.width(200.0).height(200.0))
                .child(rect);
            let px = render_pixels(200, 200, root);

            // Down the middle of the top edge, from the first covered row to well
            // past the elision threshold. Every row is interior to a white-on-white
            // shape, so every row must be white.
            let start = top as u32;
            let dark = peak_luma(&px, 200, 100, 101, start, start + 10);
            let min = (start..start + 10)
                .map(|y| px[((y * 200 + 100) * 4) as usize])
                .min()
                .unwrap_or(0);
            assert_eq!(
                (dark, min),
                (255, 255),
                "white fill under a white {bw}px border at top={top} must be solid; \
                 darkest row byte {min} (a dead-lane derivative rings it at ~188)"
            );
        }
    }
}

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
            .corner_radius(Radius::Px(8.0))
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

/// A bordered box laid out at whole-pixel coordinates.
struct Outlined {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    radius: f32,
    border: f32,
    fill: Color,
    stroke: Color,
}

impl Outlined {
    fn view(&self) -> View {
        let (left, top, width, height) = (self.left, self.top, self.width, self.height);
        let (radius, border, fill, stroke) = (self.radius, self.border, self.fill, self.stroke);
        View::new().with_style(move |s| {
            s.absolute()
                .top(top)
                .left(left)
                .width(width)
                .height(height)
                .corner_radius(Radius::Px(radius))
                .background(fill)
                .border(border, stroke)
        })
    }

    /// Signed distance from the frame point `p` to the box's outer edge,
    /// negative inside; the border's inner edge lies `border` further in.
    fn distance(&self, p: [f32; 2]) -> f32 {
        let half = [self.width / 2.0, self.height / 2.0];
        let centre = [self.left + half[0], self.top + half[1]];
        sd_rounded_box([p[0] - centre[0], p[1] - centre[1]], half, [self.radius; 4])
    }

    /// The fractions of pixel `(x, y)` the border and the fill cover. Pixels
    /// clear of both edges are covered all or nothing.
    fn coverage(&self, x: u32, y: u32) -> (f32, f32) {
        let centre = self.distance([x as f32 + 0.5, y as f32 + 0.5]);
        if centre > 1.0 {
            return (0.0, 0.0);
        }
        if centre < -self.border - 1.0 {
            return (0.0, 1.0);
        }
        if centre < -1.0 && centre > -self.border + 1.0 {
            return (1.0, 0.0);
        }
        let fill = covered(x, y, |p| self.distance(p) < -self.border);
        let shape = covered(x, y, |p| self.distance(p) < 0.0);
        (shape - fill, fill)
    }
}

/// An accent-amber (`#E2BA5A`) outlined button on the near-white chrome
/// background, at 1 px and at 2 px (the HiDPI weight of the same CSS border),
/// and 1, 2 and 3 px white strokes around a dark fill. Every pixel shows the
/// border by the area of it the border covers, straight edges and corners
/// alike: a grid-aligned straight stroke at its full colour, a corner by the
/// area of the arc's band in it, never a desaturated fringe or a washed-out
/// edge.
#[test]
#[ignore = "requires GPU backend"]
fn thin_borders_cover_their_true_area() {
    let amber = Color::hex(0xE2BA5A);
    let chrome = Color::hex(0xFAF7F2);
    let dark = Color::rgb(15, 15, 20);
    let button = |top: f32, border: f32| Outlined {
        left: 20.0,
        top,
        width: 200.0,
        height: 44.0,
        radius: 8.0,
        border,
        fill: chrome,
        stroke: amber,
    };
    let ramp = |left: f32, border: f32| Outlined {
        left,
        top: 140.0,
        width: 56.0,
        height: 40.0,
        radius: 10.0,
        border,
        fill: dark,
        stroke: Color::WHITE,
    };
    let boxes = [
        button(20.0, 1.0),
        button(76.0, 2.0),
        ramp(20.0, 1.0),
        ramp(92.0, 2.0),
        ramp(164.0, 3.0),
    ];

    let root = boxes.iter().fold(
        View::new().with_style(move |s| s.width(240.0).height(200.0).background(chrome)),
        |root, outlined| root.child(outlined.view()),
    );
    let frame = Frame::new(render_pixels(240, 200, root), 240, 200);
    frame.capture("border_coverage/thin_border_coverage");

    // Each box composites its border and fill, by the area of the pixel each
    // covers, over what lies beneath (the boxes do not overlap). A pixel may
    // stray from that by a level of rounding plus the estimator's error over
    // the span of colours mixed in it.
    let mut worst: Option<(f32, u32, u32, usize, f32, f32)> = None;
    for (x, y) in frame.coordinates() {
        let mut want = linear_rgb(chrome);
        let mut colours = vec![want];
        for outlined in &boxes {
            let (ring, fill) = outlined.coverage(x, y);
            if ring + fill == 0.0 {
                continue;
            }
            let (stroke, inside) = (linear_rgb(outlined.stroke), linear_rgb(outlined.fill));
            want = [0, 1, 2]
                .map(|c| want[c] * (1.0 - ring - fill) + stroke[c] * ring + inside[c] * fill);
            colours.extend([stroke, inside]);
        }
        let got = frame.linear(x, y);
        for c in 0..3 {
            let (low, high) = colours.iter().fold((f32::MAX, f32::MIN), |(l, h), col| {
                (l.min(col[c]), h.max(col[c]))
            });
            let allowed = ESTIMATOR_ERROR * (high - low) + level_at(want[c]);
            let excess = (got[c] - want[c]).abs() - allowed;
            if excess > 0.0 && worst.is_none_or(|w| excess > w.0) {
                worst = Some((excess, x, y, c, got[c], want[c]));
            }
        }
    }
    if let Some((excess, x, y, c, got, want)) = worst {
        panic!(
            "every pixel shows a border by the area it covers: worst ({x}, {y}) channel {c} \
             stores {got:.4} where {want:.4} belongs, {excess:.4} past the estimator's error"
        );
    }
}

/// The linear-light step of one level at the byte that stores `linear`.
fn level_at(linear: f32) -> f32 {
    let byte = srgb_byte(linear);
    (srgb_u8_to_linear(byte.saturating_add(1)) - srgb_u8_to_linear(byte.saturating_sub(1))) / 2.0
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
            .corner_radius(Radius::Px(6.0))
            .background(fill)
            .border(1.0, border)
    });
    let card = View::new()
        .with_style(|s| {
            s.width(260.0)
                .height(180.0)
                .corner_radius(Radius::Px(12.0))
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

    let frame = Frame::new(px, W, H);
    frame.capture("border_coverage/overlay_settled_offset");

    // Away from the borders, the card at its snapped (21, 21), the box's fill
    // and the surround hold their colours.
    let rect = |left: f32, top: f32, width: f32, height: f32, radius: f32| {
        move |x: u32, y: u32| {
            let p = [
                x as f32 + 0.5 - (left + width / 2.0),
                y as f32 + 0.5 - (top + height / 2.0),
            ];
            sd_rounded_box(p, [width / 2.0, height / 2.0], [radius; 4])
        }
    };
    let card_edge = rect(21.0, 21.0, 260.0, 180.0, 12.0);
    let box_edge = rect(41.0, 41.0, 200.0, 60.0, 6.0);
    let clear = |d: f32| d.abs() > 0.75;
    frame.assert_stores(1, "the settled overlay's card, box and surround", |x, y| {
        let (card, boxed) = (card_edge(x, y), box_edge(x, y));
        if !clear(card) || !clear(boxed) || !clear(boxed + 1.0) {
            return None;
        }
        Some(if card > 0.0 {
            linear_rgb(Color::srgb(0.05, 0.05, 0.05))
        } else if boxed > 0.0 {
            [1.0; 3]
        } else {
            linear_rgb(fill)
        })
    });
}
