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

use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::Frame;
use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::math::sdf::{sd_rounded_box, sd_rounded_box_smooth};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{BackdropConfig, ColorScheme, GlassVariant};

pub(crate) const W: u32 = 400;
pub(crate) const H: u32 = 300;

/// The checkerboard's cell, in px. Clear glass blurs hard enough to all but
/// erase a 40 px period (the panel read as flat grey over 20 px cells); a
/// 160 px period keeps three quarters of its contrast through the frost, so
/// the frost shows which cells lie under it, and a frost sampled from the
/// wrong place, or from nothing, shows too.
const CELL: f32 = 80.0;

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
fn check_single_panel(harness: &mut CompositorTestHarness, bare: &Frame) {
    let mut quads = checkerboard();
    quads.push(glass(PANEL));

    let auto = harness
        .render_auto_backdrop(&quads, wgpu::Color::BLACK, 0.0)
        .expect("auto render");
    let auto = Frame::new(auto, W, H);
    auto.capture("clipped_backdrop/single_panel_auto");
    let clipped = render(harness, &[group(quads)]);
    clipped.capture("clipped_backdrop/single_panel");

    compare_renders(
        "clipped_backdrop/single_panel",
        &auto.pixels,
        &clipped.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("the clipped path frosts the panel as the auto path does");

    for (name, frame) in [("auto", &auto), ("clipped", &clipped)] {
        assert_same_where(
            frame,
            bare,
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

/// The `liquid_glass_lens` preset over the checkerboard: every pixel past the
/// panel is the bare checkerboard's, the panel changes what it covers, and the
/// lens magnifies — along the row through its centre, the cell under the centre
/// spans more than its own width. How the preset looks is for review.
fn check_liquid_glass_lens_preset(harness: &mut CompositorTestHarness, bare: &Frame) {
    let name = "clipped_backdrop/preset_liquid_glass_lens";
    let preset = Material::liquid_glass_lens();
    // Measured on the corners the preset draws, which smoothing fills out
    // past a circular arc.
    let smoothing = preset.quad().corner_smoothing;
    let distance = |x: u32, y: u32| {
        let p = [
            x as f32 + 0.5 - (PANEL.x + PANEL.width / 2.0),
            y as f32 + 0.5 - (PANEL.y + PANEL.height / 2.0),
        ];
        let half = [PANEL.width / 2.0, PANEL.height / 2.0];
        sd_rounded_box_smooth(p, half, [PANEL.radius; 4], smoothing)
    };
    let mut quads = checkerboard();
    quads.push(
        Quad::new()
            .at(PANEL.x, PANEL.y)
            .z(1.0)
            .size(PANEL.width, PANEL.height)
            .corner_radius(PANEL.radius)
            .with_material(preset),
    );
    let frame = render(harness, &[group(quads)]);
    frame.capture(name);
    assert_same_where(
        &frame,
        bare,
        |x, y| distance(x, y) > CLEAR_OF_EDGE,
        &format!("{name}: outside the panel"),
    );
    let changed = frame
        .coordinates()
        .filter(|&(x, y)| distance(x, y) < -CLEAR_OF_EDGE && frame.at(x, y) != bare.at(x, y))
        .count();
    assert!(
        changed > 10_000,
        "{name} changes its panel: {changed} pixels"
    );

    assert_eq!(cell_span(bare), CELL, "the bare cell spans its width");
    // The same lens with its displacement off: the frost and the
    // rim alone, which shift the crossings a little on their own.
    let lens = Material::liquid_glass_lens();
    let mut flat = BackdropConfig::from_material(lens.quad());
    flat.displacement_strength = 0.0;
    flat.displacement_edge_strength = 0.0;
    let mut unbent = checkerboard();
    unbent.push(
        Quad::new()
            .at(PANEL.x, PANEL.y)
            .z(1.0)
            .size(PANEL.width, PANEL.height)
            .corner_radius(PANEL.radius)
            .with_material(lens.clone().backdrop_blur(flat)),
    );
    let unbent = cell_span(&render(harness, &[group(unbent)]));
    // The lens's centre magnification, as the shader documents it: a
    // parabolic profile, `1 + (ior - 1) strength (1 - r²) / 2` at `r`
    // of the half width from the centre. A cell edge half a cell out
    // shows at the point p that maps back to it, p = CELL/2 · mag(p),
    // so each crossing moves out by p - CELL/2.
    let q = lens.quad();
    let magnification = |p: f32| {
        let r = p / (PANEL.width / 2.0);
        let height = (1.0 - r * r).max(0.0);
        1.0 + (q.displacement_ior - 1.0) * q.displacement_strength * height / 2.0
    };
    let mut edge = CELL / 2.0;
    for _ in 0..8 {
        edge = CELL / 2.0 * magnification(edge);
    }
    let expected = 2.0 * (edge - CELL / 2.0);
    assert!(
        expected > 1.0,
        "the preset magnifies visibly: {expected} px"
    );
    let grown = cell_span(&frame) - unbent;
    assert!(
        (grown - expected).abs() <= 1.0,
        "the lens grows the cell under its centre by {grown} px; its magnification \
         grows it by {expected}"
    );
}

/// How wide the checkerboard cell under the panel's centre reads along the
/// row through it: the distance between the points either side where the
/// row, in green, crosses halfway from the centre's level to the darkest the
/// panel shows on that side. A blur moves neither crossing, since a square
/// wave blurred crosses halfway at its edges; a lens that magnifies moves
/// both out.
fn cell_span(frame: &Frame) -> f32 {
    let cx = (PANEL.x + PANEL.width / 2.0) as u32;
    let y = (PANEL.y + PANEL.height / 2.0) as u32;
    let level = |x: u32| f32::from(frame.at(x, y)[1]);
    let centre = level(cx);
    let inner = (PANEL.x + PANEL_EDGE) as u32..(PANEL.x + PANEL.width - PANEL_EDGE) as u32;
    let crossing = |side: std::ops::Range<u32>, toward: i32| {
        let trough = side.clone().map(level).fold(f32::MAX, f32::min);
        let mid = (centre + trough) / 2.0;
        let mut x = cx;
        while level(x.saturating_add_signed(toward)) > mid {
            x = x.saturating_add_signed(toward);
            assert!(
                side.contains(&x),
                "the row crosses halfway inside the panel"
            );
        }
        let next = x.saturating_add_signed(toward);
        let (a, b) = (level(x), level(next));
        x as f32 + 0.5 + toward as f32 * (a - mid) / (a - b)
    };
    crossing(cx..inner.end, 1) - crossing(inner.start..cx, -1)
}

/// How far in from a panel's edge its own rim and bevel stop shaping what it
/// shows of the row through its centre.
const PANEL_EDGE: f32 = 16.0;

/// Text through the clipped backdrop path.
///
/// Known divergence from the auto path, pinned here as-is: the clipped
/// path draws all main-phase text after the backdrop strata composite, so
/// z-low text under a glass panel renders crisp on top instead of blurred
/// beneath (`backdrop_text.rs` shows the auto path blurring it). Routing
/// glyphs into the per-stratum backdrop interleave is a missing compositor
/// capability; until it exists, this test asserts what must always hold —
/// glyphs at any z render and are never silently dropped.
fn check_clipped_backdrop_text(harness: &mut CompositorTestHarness) {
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

    queue_text(harness, 0.0);
    let with_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render with text");

    let without_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render without text");

    queue_text(harness, 10.0);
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

/// Every quad-only clipped backdrop arm sharing one 400 × 300 harness and one
/// bare checkerboard reference.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_quad_paths() {
    let mut harness = harness();
    let bare_frame = bare(&mut harness);

    check_single_panel(&mut harness, &bare_frame);
    check_liquid_glass_lens_preset(&mut harness, &bare_frame);
    crate::clipped_backdrop_alpha_mask::check_alpha_mask(&mut harness, &bare_frame);
    crate::clipped_backdrop_cascade_groups::check_cascade_groups(&mut harness, &bare_frame);
    crate::clipped_backdrop_nested::check_nested_strata(&mut harness);
    crate::clipped_backdrop_overlay::check_overlay_panel(&mut harness);
    crate::clipped_backdrop_stencil::check_stencil_clip(&mut harness, &bare_frame);
    crate::clipped_backdrop_scroll::check_scroll_panel(&mut harness);
    crate::clipped_backdrop_scroll::check_scroll_clipped_and_nested(&mut harness);
}

/// Every text-bearing clipped backdrop arm (main pass, overlay, and scroll
/// container) sharing one 400 × 300 text harness.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_text_paths() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    check_clipped_backdrop_text(&mut harness);
    crate::clipped_backdrop_overlay::check_overlay_text(&mut harness);
    crate::clipped_backdrop_scroll::check_scroll_text(&mut harness);
}
