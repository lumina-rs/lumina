//! Backdrop blur on the clipped path (`render_clipped_quads`), the path a
//! `ViewTree` renders through.
//!
//! The same glass panel over the same checkerboard is drawn through each arm
//! of the clipped path — a plain group, a stencil clip, an alpha mask, an
//! overlay, a scroll container, consecutive groups, a second stratum — and
//! checked against a route known to draw that picture: the auto-backdrop
//! path, or the panel in a plain group. Wherever the glass does not reach,
//! the frame must be the bare checkerboard. The sibling `clipped_backdrop_*`
//! modules share this module's scene.

use crate::common::frame::Frame;
use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::math::sdf::sd_rounded_box;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, GlassVariant};

pub(crate) const W: u32 = 400;
pub(crate) const H: u32 = 300;

/// The checkerboard's cell, in px. Clear glass blurs hard enough to all but
/// erase a 40 px period (the panel read as flat grey over 20 px cells); a
/// 160 px period keeps three quarters of its contrast through the frost, so
/// the frost shows which cells lie under it, and a frost sampled from the
/// wrong place, or from nothing, shows too.
const CELL: f32 = 80.0;

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing: the coverage estimator is exact past 0.64 px, and the rest is
/// room for the GPU's distance to differ from the CPU's.
pub(crate) const CLEAR_OF_EDGE: f32 = 0.75;

/// A rounded rect: drawn from these numbers and measured with the CPU
/// distance field, so the two cannot disagree on where it is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rounded {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) radius: f32,
}

impl Rounded {
    /// Signed distance from pixel `(x, y)`'s centre to the edge, negative inside.
    pub(crate) fn distance(self, x: u32, y: u32) -> f32 {
        let p = [
            x as f32 + 0.5 - (self.x + self.width / 2.0),
            y as f32 + 0.5 - (self.y + self.height / 2.0),
        ];
        sd_rounded_box(p, [self.width / 2.0, self.height / 2.0], [self.radius; 4])
    }

    pub(crate) fn bounds(self) -> [f32; 4] {
        [self.x, self.y, self.width, self.height]
    }
}

/// The glass panel most scenes here draw.
pub(crate) const PANEL: Rounded = Rounded {
    x: 60.0,
    y: 30.0,
    width: 280.0,
    height: 240.0,
    radius: 40.0,
};

/// A `W × H` black-and-white checkerboard of `CELL` px cells, at z 0.
pub(crate) fn checkerboard() -> Vec<Quad> {
    let mut quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(W as f32, H as f32)
            .color(Color::WHITE),
    ];
    let (cols, rows) = (
        (W as f32 / CELL).ceil() as u32,
        (H as f32 / CELL).ceil() as u32,
    );
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                quads.push(
                    Quad::new()
                        .at(c as f32 * CELL, r as f32 * CELL)
                        .z(0.0)
                        .size(CELL, CELL)
                        .color(Color::BLACK),
                );
            }
        }
    }
    quads
}

/// A Clear glass panel over `shape`, at z 1.
pub(crate) fn glass(shape: Rounded) -> Quad {
    Quad::new()
        .at(shape.x, shape.y)
        .z(1.0)
        .size(shape.width, shape.height)
        .corner_radius(shape.radius)
        .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light))
}

/// An unclipped group in the main tree.
pub(crate) fn group(quads: Vec<Quad>) -> ClippedQuadGroup {
    ClippedQuadGroup {
        quads,
        ..Default::default()
    }
}

pub(crate) fn harness() -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness")
}

/// `groups` through the clipped path over a black clear.
pub(crate) fn render(harness: &mut CompositorTestHarness, groups: &[ClippedQuadGroup]) -> Frame {
    let pixels = harness
        .render_clipped_groups(groups, wgpu::Color::BLACK)
        .expect("clipped render");
    Frame::new(pixels, W, H)
}

/// The checkerboard alone: what every pixel the glass does not reach shows.
pub(crate) fn bare(harness: &mut CompositorTestHarness) -> Frame {
    render(harness, &[group(checkerboard())])
}

/// Asserts that every pixel `selected` picks stores the same bytes in
/// `frame` and `reference`, and that it picks enough of them to mean
/// something.
pub(crate) fn assert_same_where(
    frame: &Frame,
    reference: &Frame,
    selected: impl Fn(u32, u32) -> bool,
    what: &str,
) {
    assert_close_where(frame, reference, selected, 0, what);
}

/// Asserts that every pixel `selected` picks differs between `frame` and
/// `reference` by at most `tolerance` levels per channel.
pub(crate) fn assert_close_where(
    frame: &Frame,
    reference: &Frame,
    selected: impl Fn(u32, u32) -> bool,
    tolerance: u8,
    what: &str,
) {
    let mut checked = 0usize;
    let mut wrong = Vec::new();
    for (x, y) in frame.coordinates().filter(|&(x, y)| selected(x, y)) {
        checked += 1;
        let (got, want) = (frame.at(x, y), reference.at(x, y));
        if got.iter().zip(want).any(|(a, b)| a.abs_diff(b) > tolerance) {
            wrong.push((x, y, got, want));
        }
    }
    assert!(
        checked > 1000,
        "{what}: only {checked} pixels selected; the scene leaves too little to check"
    );
    if let Some(&(x, y, got, want)) = wrong.first() {
        panic!(
            "{what}: {} of {checked} pixels differ by more than {tolerance} levels, first \
             ({x}, {y}) reads {got:?} where {want:?} belongs",
            wrong.len()
        );
    }
}

/// The largest step, in levels, between two neighbouring pixels anywhere in
/// `shape` clear of its edge by `inset` px. The checkerboard steps by 255
/// at every cell edge; through a blur it ramps a few levels a pixel.
pub(crate) fn steepest_step(frame: &Frame, shape: Rounded, inset: f32) -> u8 {
    let inside = |x: u32, y: u32| shape.distance(x, y) < -inset;
    frame
        .coordinates()
        .filter(|&(x, y)| x + 1 < frame.width && y + 1 < frame.height)
        .filter(|&(x, y)| inside(x, y) && inside(x + 1, y) && inside(x, y + 1))
        .flat_map(|(x, y)| {
            let here = frame.at(x, y);
            [frame.at(x + 1, y), frame.at(x, y + 1)]
                .map(|next| here.iter().zip(next).map(|(a, b)| a.abs_diff(b)).max())
        })
        .flatten()
        .max()
        .unwrap_or(0)
}

/// A frost ramps at most this many levels a pixel, where the unblurred
/// checkerboard steps by 255 at a cell edge. Clear glass's frost measures 4.
pub(crate) const FROST_STEP: u8 = 8;

/// How far inside a glass panel, in px, its frost alone shapes the ramp: the
/// glass's edge band (an e-fold of 5.8 px) steepens it nearer the rim, to
/// 17 levels a pixel at the edge.
pub(crate) const PAST_EDGE_BAND: f32 = 12.0;

/// A glass panel in a plain group frosts like the same panel on the auto
/// path, outside it the checkerboard is untouched, and inside it the
/// checkerboard's edges are blurred away.
#[test]
#[ignore = "requires GPU backend"]
fn a_glass_panel_frosts_alike_on_the_clipped_and_auto_paths() {
    let mut harness = harness();
    let mut quads = checkerboard();
    quads.push(glass(PANEL));

    let auto = harness
        .render_auto_backdrop(&quads, wgpu::Color::BLACK, 0.0)
        .expect("auto render");
    let auto = Frame::new(auto, W, H);
    auto.capture("clipped_backdrop/single_panel_auto");
    let clipped = render(&mut harness, &[group(quads)]);
    clipped.capture("clipped_backdrop/single_panel");

    compare_renders(
        "clipped_backdrop/single_panel",
        &auto.pixels,
        &clipped.pixels,
        W,
        H,
        // The auto path draws its scene capture stretched into a texture
        // rounded up to a 64 px bucket and resamples it (an open gap), so
        // its frost reads from a softened copy; the clipped path's capture
        // is exact-size.
        Fuzz {
            max_difference: 2,
            max_pixels: 20_000,
        },
    )
    .expect("the clipped path frosts the panel as the auto path does");

    let bare = bare(&mut harness);
    for (name, frame) in [("auto", &auto), ("clipped", &clipped)] {
        assert_same_where(
            frame,
            &bare,
            |x, y| PANEL.distance(x, y) > CLEAR_OF_EDGE,
            &format!("{name}: outside the panel"),
        );
        let step = steepest_step(frame, PANEL, PAST_EDGE_BAND);
        assert!(
            step <= FROST_STEP,
            "{name}: inside the panel the checkerboard steps by {step} levels between \
             neighbours; a frost ramps by at most {FROST_STEP}"
        );
    }
}

/// Text through the clipped backdrop path.
///
/// Known divergence from the auto path, pinned here as-is: the clipped
/// path draws all main-phase text after the backdrop strata composite, so
/// z-low text under a glass panel renders crisp on top instead of blurred
/// beneath (`backdrop_text.rs` shows the auto path blurring it). Routing
/// glyphs into the per-stratum backdrop interleave is a missing compositor
/// capability; until it exists, this test asserts what must always hold —
/// glyphs at any z render and are never silently dropped.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_text_renders_at_any_z() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 300))
        .expect("Failed to create harness");

    // Uniform dark background + one glass panel at (140, 60) 200x160.
    let scene_quads = || {
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(400.0, 300.0)
                .color(Color::srgb(0.1, 0.12, 0.18)),
            Quad::new()
                .at(140.0, 60.0)
                .z(1.0)
                .size(200.0, 160.0)
                .corner_radius(24.0)
                .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
        ]
    };
    let group = |quads| {
        vec![ClippedQuadGroup {
            quads,
            ..Default::default()
        }]
    };
    // "Behind" sits under the panel; z selects which side of the backdrop
    // composite it lands on. "Outside" is the plain main-pass control.
    let queue_text = |harness: &mut CompositorTestHarness, behind_z: f32| {
        harness
            .compositor_mut()
            .text("Behind the glass")
            .at(150.0, 110.0)
            .size(24.0)
            .color(Color::WHITE)
            .z(behind_z)
            .queue();
        harness
            .compositor_mut()
            .text("Outside")
            .at(10.0, 255.0)
            .size(24.0)
            .color(Color::WHITE)
            .z(0.0)
            .queue();
    };
    let region_pixels_differing = |a: &[u8], b: &[u8]| -> usize {
        let mut n = 0;
        for y in 100..160usize {
            for x in 145..335usize {
                let o = y * 400 * 4 + x * 4;
                if (0..3).any(|c| (a[o + c] as i32 - b[o + c] as i32).unsigned_abs() > 2) {
                    n += 1;
                }
            }
        }
        n
    };

    queue_text(&mut harness, 0.0);
    let with_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render with text");

    let without_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render without text");

    queue_text(&mut harness, 10.0);
    let text_on_top = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render with text on top");

    // Control: the outside label renders through the clipped path at all.
    let outside = with_text
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            let (x, y) = (i % 400, i / 400);
            (10..135).contains(&x) && (250..285).contains(&y) && p[0] > 200 && p[1] > 200
        })
        .count();
    assert!(
        outside > 30,
        "text outside the glass must render: {outside} bright pixels"
    );

    // The z-low text must appear in the panel interior: the region changes
    // when the text exists. Catches glyphs silently dropped on this path.
    // (Today it appears crisp — see the header on the compositing order.)
    let behind_contributes = region_pixels_differing(&with_text, &without_text);
    assert!(
        behind_contributes > 50,
        "z-low text under the glass must not be dropped: \
         only {behind_contributes} panel pixels changed"
    );

    // The z-high glyphs must actually be there, crisp, on top of the glass.
    // The clipped path once normalized depth against a quad-only max_z, so
    // text above every quad (z 10 here, quads top out at 1) was pushed past
    // the far plane and silently dropped.
    let on_top_crisp = text_on_top
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            let (x, y) = (i % 400, i / 400);
            (145..335).contains(&x) && (100..160).contains(&y) && p[0] > 200 && p[1] > 200
        })
        .count();
    assert!(
        on_top_crisp > 30,
        "text with z above every quad must still render (crisp, over the \
         glass): {on_top_crisp} bright pixels"
    );
}
