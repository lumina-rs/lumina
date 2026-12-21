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
    let mut g = ClippedQuadGroup::default();
    g.quads = quads;
    g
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

/// The `glass_lens` preset over the checkerboard: every pixel past the
/// panel is the bare checkerboard's, the panel changes what it covers, and the
/// lens magnifies — along the row through its centre, the cell under the centre
/// spans more than its own width. How the preset looks is for review.
fn check_glass_lens_preset(harness: &mut CompositorTestHarness, bare: &Frame) {
    let name = "clipped_backdrop/preset_glass_lens";
    let preset = Material::glass_lens();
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
    let lens = Material::glass_lens();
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

/// Text through the clipped backdrop path: text at `z < glass_z` paints into
/// the scene before the backdrop blur captures it (so it appears softly
/// frosted beneath the glass, matching the auto-backdrop path in
/// `backdrop_text.rs`), while text at `z > glass_z` draws crisp on top.
fn check_clipped_backdrop_text(harness: &mut CompositorTestHarness) {
    let panel = Rounded {
        x: 140.0,
        y: 60.0,
        width: 200.0,
        height: 160.0,
        radius: 24.0,
    };
    // Uniform dark background + one glass panel at (140, 60) 200x160.
    let scene_quads = || {
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(400.0, 300.0)
                .color(Color::srgb(0.1, 0.12, 0.18)),
            Quad::new()
                .at(panel.x, panel.y)
                .z(1.0)
                .size(panel.width, panel.height)
                .corner_radius(panel.radius)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
        ]
    };
    let group = |quads| {
        let mut g = ClippedQuadGroup::default();
        g.quads = quads;
        vec![g]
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
    let with_text_frame = Frame::new(with_text.clone(), W, H);
    with_text_frame.capture("clipped_backdrop/text_behind_glass");

    let without_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render without text");

    queue_text(harness, 10.0);
    let text_on_top = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render with text on top");
    let text_on_top_frame = Frame::new(text_on_top.clone(), W, H);
    text_on_top_frame.capture("clipped_backdrop/text_above_glass");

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

    // The z-low text must appear in the panel interior (not dropped), AND be
    // genuinely frosted by the glass rather than drawn crisp on top.
    let behind_contributes = region_pixels_differing(&with_text, &without_text);
    assert!(
        behind_contributes > 50,
        "z-low text under the glass must not be dropped: \
         only {behind_contributes} panel pixels changed"
    );
    let behind_step = steepest_step(&with_text_frame, panel, PAST_EDGE_BAND);
    assert!(
        behind_step <= 24,
        "z-low text under Regular glass must be blurred, but steps by \
         {behind_step} levels between neighbours inside the panel"
    );

    // The z-high glyphs must actually be there, crisp, on top of the glass.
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
    let on_top_step = steepest_step(&text_on_top_frame, panel, PAST_EDGE_BAND);
    assert!(
        on_top_step > 60,
        "text above the glass must stay crisp, got steepest_step {on_top_step}"
    );
}

/// Stacked desktop windows: a background window with crisp text at `z = 10`
/// partially covered by a `Filter::DropShadow` + `Material::glass` window at
/// `z = 20` carrying its own crisp title text at `z = 20.5`.
/// Text behind the foreground glass window must blur; text on the foreground
/// window must remain crisp.
fn check_stacked_filtered_glass_window_over_text(harness: &mut CompositorTestHarness) {
    use lumina::api::{Filter, FilterChain};
    use lumina::layout::FilterRegion;

    let fg_panel = Rounded {
        x: 130.0,
        y: 50.0,
        width: 220.0,
        height: 190.0,
        radius: 16.0,
    };
    let fg_filter = FilterRegion::new(
        FilterChain::new(Filter::DropShadow {
            offset: [0.0, 10.0],
            blur: 20.0,
            color: Color::BLACK.with_alpha(0.45),
        }),
        [fg_panel.x, fg_panel.y, fg_panel.width, fg_panel.height],
    );

    let build_groups = || {
        let mut bg = ClippedQuadGroup::default();
        bg.quads = vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(400.0, 300.0)
                .color(Color::srgb(0.08, 0.1, 0.16)),
            Quad::new()
                .at(20.0, 40.0)
                .z(10.0)
                .size(240.0, 210.0)
                .corner_radius(12.0)
                .color(Color::srgb(0.12, 0.14, 0.2)),
        ];
        let mut fg = ClippedQuadGroup::default();
        fg.filter = Some(fg_filter.clone());
        fg.quads = vec![
            Quad::new()
                .at(fg_panel.x, fg_panel.y)
                .z(20.0)
                .size(fg_panel.width, fg_panel.height)
                .corner_radius(fg_panel.radius)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
        ];
        vec![bg, fg]
    };

    // Background window text in the lower half of the foreground panel (y=165),
    // foreground window title in the top titlebar strip (y=68).
    let queue_bg_text = |harness: &mut CompositorTestHarness| {
        harness
            .compositor_mut()
            .text("Background log line")
            .at(40.0, 165.0)
            .size(22.0)
            .color(Color::WHITE)
            .z(10.0)
            .queue();
    };
    let queue_fg_text = |harness: &mut CompositorTestHarness| {
        harness
            .compositor_mut()
            .text("Inspector")
            .at(150.0, 68.0)
            .size(20.0)
            .color(Color::WHITE)
            .z(20.5)
            .queue();
    };

    queue_bg_text(harness);
    queue_fg_text(harness);
    let full = Frame::new(
        harness
            .render_clipped_groups(&build_groups(), wgpu::Color::BLACK)
            .expect("render stacked windows"),
        W,
        H,
    );
    full.capture("clipped_backdrop/stacked_glass_window_over_text");

    queue_fg_text(harness);
    let no_bg_text = Frame::new(
        harness
            .render_clipped_groups(&build_groups(), wgpu::Color::BLACK)
            .expect("render without bg text"),
        W,
        H,
    );

    // Lower interior of fg_panel covers the background text (y in 150..210).
    let lower_window = Rounded {
        x: fg_panel.x,
        y: 145.0,
        width: fg_panel.width,
        height: 75.0,
        radius: 0.0,
    };
    let mut behind_changed = 0usize;
    for y in 150..210usize {
        for x in 148..260usize {
            let a = full.at(x as u32, y as u32);
            let b = no_bg_text.at(x as u32, y as u32);
            if (0..3).any(|c| (a[c] as i32 - b[c] as i32).unsigned_abs() > 2) {
                behind_changed += 1;
            }
        }
    }
    assert!(
        behind_changed > 40,
        "background window text must show through foreground glass window: \
         only {behind_changed} pixels changed"
    );
    let behind_step = steepest_step(&full, lower_window, PAST_EDGE_BAND);
    assert!(
        behind_step <= 24,
        "background window text under foreground DropShadow+Glass window must \
         be frosted, got steepest_step {behind_step}"
    );

    // Foreground title text in the titlebar (y in 60..100) must stay crisp.
    let titlebar = Rounded {
        x: fg_panel.x,
        y: fg_panel.y,
        width: fg_panel.width,
        height: 60.0,
        radius: 0.0,
    };
    let title_step = steepest_step(&full, titlebar, PAST_EDGE_BAND);
    assert!(
        title_step > 60,
        "foreground glass window title text must stay crisp, got steepest_step {title_step}"
    );
}

/// Real `ViewTree` seam: a cached scroll window (`cache_scroll_content(true)`)
/// at `z = 10` containing crisp white rows, overlapped by a `Filter::DropShadow`
/// + `Material::glass` window at `z = 20` carrying its own child title text.
fn check_viewtree_glass_window_over_scroll_text() {
    use lumina::api::{Filter, FilterChain};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::{Overflow, Position, Radius, Space, Style, TextTier, View, ViewTree};

    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H).with_text().bundled_fonts_only(),
    ))
    .expect("headless context");

    let fg_panel = Rounded {
        x: 130.0,
        y: 50.0,
        width: 220.0,
        height: 190.0,
        radius: 16.0,
    };

    let build_tree = |ctx: &mut HeadlessContext, with_bg_text: bool| -> ViewTree {
        let mut list = View::new().key("bg-scroll").style(
            Style::new()
                .width(220.0)
                .height(170.0)
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
                .column()
                .gap(Space::Sm)
                .padding(Space::Sm),
        );
        if with_bg_text {
            for i in 0..8 {
                list = list.child(
                    View::new()
                        .key(format!("row-{i}"))
                        .text(format!("Event stream entry #{i:02}"))
                        .text_tier(TextTier::Subheading)
                        .text_color(Color::WHITE),
                );
            }
        }

        let bg_window = View::new()
            .key("bg-window")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(20.0)
                    .top(40.0)
                    .width(240.0)
                    .height(210.0)
                    .z_index(10.0)
                    .corner_radius(Radius::Lg)
                    .background(Color::srgb(0.12, 0.14, 0.2))
                    .padding(Space::Sm),
            )
            .child(list);

        let fg_window = View::new()
            .key("fg-window")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(fg_panel.x)
                    .top(fg_panel.y)
                    .width(fg_panel.width)
                    .height(fg_panel.height)
                    .z_index(20.0)
                    .column()
                    .corner_radius(Radius::Px(fg_panel.radius))
                    .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark))
                    .filter(FilterChain::new(Filter::DropShadow {
                        offset: [0.0, 10.0],
                        blur: 20.0,
                        color: Color::BLACK.with_alpha(0.45),
                    }))
                    .padding(Space::Md),
            )
            .child(
                View::new()
                    .key("fg-title")
                    .text("Inspector")
                    .text_tier(TextTier::Heading)
                    .text_color(Color::WHITE),
            );

        let root = View::new()
            .style(
                Style::new()
                    .width(W as f32)
                    .height(H as f32)
                    .background(Color::srgb(0.08, 0.1, 0.16)),
            )
            .child(bg_window)
            .child(fg_window);

        let mut tree = ViewTree::new(root).expect("build view tree");
        ctx.layout_view_tree(&mut tree, W as f32, H as f32, 1.0)
            .expect("layout view tree");
        tree
    };

    let full_tree = build_tree(&mut ctx, true);
    let full = Frame::new(
        ctx.render_clipped_view_tree(&full_tree, wgpu::Color::BLACK)
            .expect("render full ViewTree"),
        W,
        H,
    );
    full.capture("clipped_backdrop/viewtree_glass_over_scroll_text");

    let no_bg_tree = build_tree(&mut ctx, false);
    let no_bg = Frame::new(
        ctx.render_clipped_view_tree(&no_bg_tree, wgpu::Color::BLACK)
            .expect("render no-bg ViewTree"),
        W,
        H,
    );

    // Lower interior of fg_panel covers the scrolled rows (y in 120..220).
    let mut behind_changed = 0usize;
    for y in 120..220usize {
        for x in 148..255usize {
            let a = full.at(x as u32, y as u32);
            let b = no_bg.at(x as u32, y as u32);
            if (0..3).any(|c| (a[c] as i32 - b[c] as i32).unsigned_abs() > 2) {
                behind_changed += 1;
            }
        }
    }
    assert!(
        behind_changed > 40,
        "cached scroll text under DropShadow+Glass ViewTree window must show through: \
         only {behind_changed} pixels changed"
    );
    let lower_window = Rounded {
        x: fg_panel.x,
        y: 120.0,
        width: fg_panel.width,
        height: 100.0,
        radius: 0.0,
    };
    let behind_step = steepest_step(&full, lower_window, PAST_EDGE_BAND);
    assert!(
        behind_step <= 24,
        "cached scroll text under foreground glass ViewTree window must be frosted, \
         got steepest_step {behind_step}"
    );

    let titlebar = Rounded {
        x: fg_panel.x,
        y: fg_panel.y,
        width: fg_panel.width,
        height: 60.0,
        radius: 0.0,
    };
    let title_step = steepest_step(&full, titlebar, PAST_EDGE_BAND);
    assert!(
        title_step > 60,
        "foreground glass ViewTree window title must stay crisp, got steepest_step {title_step}"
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
    check_glass_lens_preset(&mut harness, &bare_frame);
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
    check_stacked_filtered_glass_window_over_text(&mut harness);
    check_viewtree_glass_window_over_scroll_text();
    crate::clipped_backdrop_overlay::check_overlay_text(&mut harness);
    crate::clipped_backdrop_scroll::check_scroll_text(&mut harness);
}
