//! Filter over backdrop — one isolation group carrying both a `FilterChain`
//! and backdrop-blur quads (a frosted card under `filter: blur()`), rendered
//! through the real clipped path (`render_clipped_quads` → the filter arm).
//!
//! The specified order (`LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §5.5,
//! `FILTER_OVER_BACKDROP_PLAN.md`): the backdrop resolves into the layer
//! first, then the chain runs over the layer — a blurred frosted card blurs
//! its frost, as CSS `backdrop-filter` resolves before an ancestor `filter`.

use lumina::api::{Color, Filter, FilterChain, Quad};
use lumina::backend::materials::Material;
use lumina::compositor::BackdropConfig;
use lumina::layout::{ClippedQuadGroup, FilterRegion};
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};
use lumina::{ColorScheme, GlassVariant};

const W: u32 = 200;
const H: u32 = 150;
const CELL: f32 = 20.0;
/// The card's box `[x, y, w, h]`: centred, with room for the chain's halo.
const CARD: [f32; 4] = [50.0, 35.0, 100.0, 80.0];

/// A black-and-white checkerboard: displacement warps its grid lines and any
/// tint or blur shows unambiguously against pure black and white.
fn checkerboard() -> ClippedQuadGroup {
    checkerboard_sized(W, H)
}

fn checkerboard_sized(w: u32, h: u32) -> ClippedQuadGroup {
    let mut quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(w as f32, h as f32)
            .color(Color::WHITE),
    ];
    let (cols, rows) = ((w as f32 / CELL) as u32, (h as f32 / CELL) as u32);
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
    ClippedQuadGroup {
        quads,
        ..Default::default()
    }
}

/// The card as one isolation group: a glass (backdrop-blur) quad, or an
/// opaque control with no backdrop, optionally under a filter chain.
fn card(chain: Option<FilterChain>, glass: bool) -> ClippedQuadGroup {
    let glass = glass.then(|| Material::glass(GlassVariant::Clear, ColorScheme::Light));
    card_at(CARD, chain, glass)
}

fn card_at(
    bounds: [f32; 4],
    chain: Option<FilterChain>,
    glass: Option<Material>,
) -> ClippedQuadGroup {
    let [x, y, w, h] = bounds;
    let quad = Quad::new().at(x, y).z(1.0).size(w, h).corner_radius(16.0);
    let quad = match glass {
        Some(material) => quad.with_material(material),
        None => quad.color(Color::srgb(0.85, 0.88, 0.95)),
    };
    ClippedQuadGroup {
        filter: chain.map(|chain| FilterRegion::new(chain, bounds)),
        quads: vec![quad],
        ..Default::default()
    }
}

/// Mean absolute luminance deviation over `[x0, x1) × [y0, y1)` of an
/// `Rgba8` readback `width` pixels wide — a checkerboard scores high, a
/// blurred one low.
fn contrast(buf: &[u8], width: u32, x0: u32, x1: u32, y0: u32, y1: u32) -> f32 {
    let lum = |x: u32, y: u32| {
        let i = ((y * width + x) * 4) as usize;
        (0.2126 * buf[i] as f32 + 0.7152 * buf[i + 1] as f32 + 0.0722 * buf[i + 2] as f32) / 255.0
    };
    let n = ((x1 - x0) * (y1 - y0)) as f32;
    let mean = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| lum(x, y))
        .sum::<f32>()
        / n;
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| (lum(x, y) - mean).abs())
        .sum::<f32>()
        / n
}

fn blur() -> FilterChain {
    FilterChain::new(Filter::Blur(4.0))
}

/// A filtered layer that blurs its backdrop depends on the scene behind it,
/// which the layer cache key never sees — so it must never enter the cache:
/// no hit, and no miss either, on any frame. The same card without a
/// backdrop still caches (miss, then hit), proving the opt-out is specific.
#[test]
#[ignore = "requires GPU backend"]
fn filtered_backdrop_layer_never_enters_the_layer_cache() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    for frame in 1..=2 {
        harness
            .render_clipped_groups(
                &[checkerboard(), card(Some(blur()), true)],
                wgpu::Color::BLACK,
            )
            .expect("render");
        assert_eq!(
            harness.compositor_mut().take_layer_filter_cache_stats(),
            (0, 0),
            "frame {frame}: a backdrop-dependent layer must bypass the cache entirely"
        );
    }

    harness
        .render_clipped_groups(
            &[checkerboard(), card(Some(blur()), false)],
            wgpu::Color::BLACK,
        )
        .expect("render control");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "a backdrop-free filtered layer still misses on first sight"
    );
    harness
        .render_clipped_groups(
            &[checkerboard(), card(Some(blur()), false)],
            wgpu::Color::BLACK,
        )
        .expect("render control again");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "…and hits on the unchanged next frame"
    );
}

/// Luminance of an `Rgba8` readback pixel, 0–255.
fn lum(buf: &[u8], width: u32, x: u32, y: u32) -> f32 {
    let i = ((y * width + x) * 4) as usize;
    0.2126 * buf[i] as f32 + 0.7152 * buf[i + 1] as f32 + 0.0722 * buf[i + 2] as f32
}

/// What the untouched checkerboard shows at `(x, y)`.
fn checker_lum(x: u32, y: u32) -> f32 {
    if ((x as f32 / CELL) as u32 + (y as f32 / CELL) as u32).is_multiple_of(2) {
        0.0
    } else {
        255.0
    }
}

const WIDE: u32 = 320;
const CONTROL: [f32; 4] = [30.0, 35.0, 100.0, 80.0];
const FILTERED: [f32; 4] = [190.0, 35.0, 100.0, 80.0];

/// Two cards of `material` over the checkerboard, each with text beneath it
/// and a label above it: the left a plain backdrop group (the control), the
/// right the same card under `filter: blur(4)`.
fn render_two_cards(material: &Material) -> Vec<u8> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(WIDE, H)).expect("create harness");
    for (label, [x, ..]) in [("plain", CONTROL), ("filtered", FILTERED)] {
        harness
            .compositor_mut()
            .text("frost")
            .at(x + 22.0, 60.0)
            .size(28.0)
            .color(Color::srgb(1.0, 0.85, 0.2))
            .z(0.5)
            .queue();
        harness
            .compositor_mut()
            .text(label)
            .at(x + 4.0, 122.0)
            .size(14.0)
            .color(Color::srgb(0.2, 0.6, 1.0))
            .z(2.0)
            .queue();
    }
    let groups = [
        checkerboard_sized(WIDE, H),
        card_at(CONTROL, None, Some(material.clone())),
        card_at(FILTERED, Some(blur()), Some(material.clone())),
    ];
    harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("render")
}

/// The relationships every two-card render must show. `frost_limit` is the
/// interior contrast allowed as a fraction of the raw checkerboard's.
///
/// - **Frost:** both cards smooth the checkerboard behind them.
/// - **Layer blur:** the σ = 4 px chain smears the filtered card outward
///   into the 2–12 px band beyond its left edge, where the control card
///   leaves the checkerboard intact; the band's deviation from the known
///   checkerboard separates the two, whatever the material's own shadow
///   adds equally to both.
fn assert_frosted_and_filtered(pixels: &[u8], frost_limit: f32) {
    let raw = contrast(pixels, WIDE, 140, 180, 45, 105);
    let control = contrast(pixels, WIDE, 50, 110, 45, 105);
    let filtered = contrast(pixels, WIDE, 210, 270, 45, 105);
    assert!(
        control < raw * frost_limit,
        "the control card must frost the checkerboard: contrast {control:.3} vs raw {raw:.3}"
    );
    assert!(
        filtered < raw * frost_limit,
        "the filtered card must keep its frost: contrast {filtered:.3} vs raw {raw:.3}"
    );

    let halo = |edge: u32| {
        let band: Vec<(u32, u32)> = (45..105u32)
            .flat_map(|y| (edge - 12..edge - 2).map(move |x| (x, y)))
            .collect();
        band.iter()
            .map(|&(x, y)| (lum(pixels, WIDE, x, y) - checker_lum(x, y)).abs())
            .sum::<f32>()
            / band.len() as f32
    };
    // A ratio, not a margin: the smear is invisible over cells of the
    // card's own tone, so half the band contributes nothing for either card.
    let (control_halo, filtered_halo) = (halo(30), halo(190));
    assert!(
        filtered_halo > 2.0 * control_halo + 5.0,
        "the filter must smear the card beyond its edge: halo deviation {filtered_halo:.1} \
         (filtered) vs {control_halo:.1} (control)"
    );
}

/// Heavy dark glass: the backdrop composites through the material pipeline
/// (brightness and lens displacement), and the text beneath vanishes into a
/// 48 px frost — correct, and why the labels above the cards exist.
#[test]
#[ignore = "requires GPU backend"]
fn a_filtered_dark_glass_card_frosts_before_its_chain_blurs() {
    let pixels = render_two_cards(&Material::glass(GlassVariant::Regular, ColorScheme::Dark));
    capture(
        "filter_over_backdrop/filtered_dark_glass_card",
        &pixels,
        WIDE,
        H,
    )
    .expect("capture");
    assert_frosted_and_filtered(&pixels, 0.25);
}

/// Light frost with no material effects: the backdrop composites through the
/// effect-free *copy* pipeline, whose full-viewport UV map is the path that
/// needed re-anchoring inside an RTT — a mis-anchored source rect shows as
/// the wrong patch of checkerboard under the card. The checkerboard and the
/// text beneath stay legible through the frost (four Kawase iterations —
/// the default algorithm, so the look does not depend on which blur
/// pipelines a frame has warmed), blurred once by the frost on both cards
/// and again by the chain on the right.
#[test]
#[ignore = "requires GPU backend"]
fn a_filtered_light_frost_card_frosts_before_its_chain_blurs() {
    let pixels = render_two_cards(&light_frost());
    capture(
        "filter_over_backdrop/filtered_light_frost_card",
        &pixels,
        WIDE,
        H,
    )
    .expect("capture");
    assert_frosted_and_filtered(&pixels, 0.75);
}

/// A light frost with no material effects, which composites through the
/// effect-free copy pipeline.
fn light_frost() -> Material {
    Material::new()
        .backdrop_blur(BackdropConfig::default().blur_radius(20.0))
        .border(1.0, Color::WHITE.with_alpha(0.7))
}

/// A frosted card under a chain that changes nothing (`brightness(1)`, whose
/// pass is skipped) still renders through its filter layer, whose copy
/// pipeline has to re-anchor the frost's source rect from the screen into
/// the layer: the card draws the bytes it draws with no filter at all. A
/// source rect left in screen space frosts the wrong patch of checkerboard.
#[test]
#[ignore = "requires GPU backend"]
fn an_identity_chain_leaves_a_frosted_card_as_it_was() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let mut render = |chain| {
        harness
            .render_clipped_groups(
                &[checkerboard(), card_at(CARD, chain, Some(light_frost()))],
                wgpu::Color::BLACK,
            )
            .expect("render")
    };
    let unfiltered = render(None);
    let identity = render(Some(FilterChain::new(Filter::Brightness(1.0))));
    compare_renders(
        "filter_over_backdrop/identity_chain",
        &unfiltered,
        &identity,
        W,
        H,
        // The layer holds the card premultiplied at 8 bits, so a partly
        // covered pixel on its rim rounds once more on the way back, and the
        // GPU reads that byte to within half a level of it
        // (`common::filter::srgb_read_error`): two levels, on at most the
        // rim's 340-odd pixels. An opaque pixel's byte reads back as itself,
        // so inside the card the two routes agree exactly.
        Fuzz {
            max_difference: 2,
            max_pixels: 340,
        },
    )
    .expect("an identity chain leaves the frosted card as it was");
}

/// `(r, g, b)` at `(x, y)` of an `Rgba8` readback `width` pixels wide.
fn rgb(buf: &[u8], width: u32, x: u32, y: u32) -> (u8, u8, u8) {
    let i = ((y * width + x) * 4) as usize;
    (buf[i], buf[i + 1], buf[i + 2])
}

/// Mean `(r, g, b)` over `[x0, x1)` of row `y`.
fn mean_rgb(buf: &[u8], width: u32, x0: u32, x1: u32, y: u32) -> (f32, f32, f32) {
    let n = (x1 - x0) as f32;
    let (r, g, b) = (x0..x1).fold((0.0, 0.0, 0.0), |acc, x| {
        let (r, g, b) = rgb(buf, width, x, y);
        (acc.0 + r as f32, acc.1 + g as f32, acc.2 + b as f32)
    });
    (r / n, g / n, b / n)
}

/// One filtered layer holding three strata: a red quad beneath a frosted
/// card, the card, and a blue quad above it — each reaching past the card so
/// its untouched colour is on screen beside the covered part. The strata
/// must interleave around the backdrop composite: red renders, the frost
/// composites over it, the card's own SDF draws, then blue draws crisp on
/// top; and the chain runs once over all of it.
///
/// What a backdrop inside a layer sees is the scene *behind the layer* (the
/// same source the alpha-mask arm uses; a scroll container's sees only its
/// own texture), not the layer's own lower strata — so the red beneath the
/// card is covered at the frost's opacity, not blurred into it. Pinned as it
/// is; see the plan's out-of-scope list for the primitive that would change
/// it.
#[test]
#[ignore = "requires GPU backend"]
fn a_filtered_layers_strata_interleave_around_its_backdrop() {
    const LAYER: [f32; 4] = [20.0, 20.0, 160.0, 110.0];
    let frost = light_frost();
    let red = Color::srgb(1.0, 0.05, 0.05);
    let blue = Color::srgb(0.05, 0.2, 1.0);
    let [cx, cy, cw, ch] = CARD;
    let layer = ClippedQuadGroup {
        filter: Some(FilterRegion::new(
            FilterChain::new(Filter::Blur(3.0)),
            LAYER,
        )),
        quads: vec![
            Quad::new()
                .at(25.0, 60.0)
                .z(0.5)
                .size(60.0, 30.0)
                .color(red),
            Quad::new()
                .at(cx, cy)
                .z(1.0)
                .size(cw, ch)
                .corner_radius(16.0)
                .with_material(frost),
            Quad::new()
                .at(115.0, 90.0)
                .z(2.0)
                .size(60.0, 30.0)
                .color(blue),
        ],
        ..Default::default()
    };

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let pixels = harness
        .render_clipped_groups(&[checkerboard(), layer], wgpu::Color::BLACK)
        .expect("render");
    capture(
        "filter_over_backdrop/layer_strata_interleave",
        &pixels,
        W,
        H,
    )
    .expect("capture");

    // Row 75 crosses the red quad: bare from x 25 to 50, under the card beyond.
    let red_bare = mean_rgb(&pixels, W, 30, 45, 75);
    let red_covered = mean_rgb(&pixels, W, 60, 80, 75);
    assert!(
        red_bare.0 > 200.0 && red_bare.1 < 60.0,
        "the red quad must survive the chain where nothing covers it: {red_bare:?}"
    );
    assert!(
        red_covered.0 < red_bare.0 - 60.0 && red_covered.2 > red_covered.1 - 10.0,
        "under the card the red must sit beneath the frost composite: {red_covered:?} vs bare {red_bare:?}"
    );

    // Row 105 crosses the blue quad: over the card from x 115 to 150, bare beyond.
    let blue_over = mean_rgb(&pixels, W, 120, 145, 105);
    let blue_bare = mean_rgb(&pixels, W, 155, 170, 105);
    assert!(
        blue_bare.2 > 200.0 && blue_bare.0 < 60.0,
        "the blue quad must survive the chain where it clears the card: {blue_bare:?}"
    );
    assert!(
        (blue_over.2 - blue_bare.2).abs() < 12.0 && (blue_over.0 - blue_bare.0).abs() < 12.0,
        "above the card the blue must draw on top of the composite, unattenuated: \
         {blue_over:?} over vs {blue_bare:?} bare"
    );
}

/// A filtered backdrop layer composites at its group's paint-order position
/// across text bands: text below the card's z is painted first and the
/// (opaque) frost covers it, text above the card's z paints crisp on top.
/// Swapping which label is below proves the band logic, not the text.
#[test]
#[ignore = "requires GPU backend"]
fn filtered_backdrop_layer_keeps_its_place_between_text_bands() {
    let [cx, cy, cw, ch] = CARD;
    let inside = |pixels: &[u8], pick: fn((u8, u8, u8)) -> bool| {
        (cy as u32 + 8..(cy + ch) as u32 - 8)
            .flat_map(|y| (cx as u32 + 8..(cx + cw) as u32 - 8).map(move |x| (x, y)))
            .filter(|&(x, y)| pick(rgb(pixels, W, x, y)))
            .count()
    };
    let yellow = |(r, g, b): (u8, u8, u8)| r > 180 && g > 150 && b < 90;
    let cyan = |(r, g, b): (u8, u8, u8)| r < 100 && g > 150 && b > 150;

    let render = |harness: &mut CompositorTestHarness, yellow_z: f32, cyan_z: f32| {
        harness
            .compositor_mut()
            .text("under")
            .at(cx + 12.0, cy + 26.0)
            .size(26.0)
            .color(Color::srgb(1.0, 0.85, 0.2))
            .z(yellow_z)
            .queue();
        harness
            .compositor_mut()
            .text("over")
            .at(cx + 18.0, cy + 26.0)
            .size(26.0)
            .color(Color::srgb(0.1, 0.9, 0.9))
            .z(cyan_z)
            .queue();
        harness
            .render_clipped_groups(
                &[
                    checkerboard(),
                    card_at(
                        CARD,
                        Some(blur()),
                        Some(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
                    ),
                ],
                wgpu::Color::BLACK,
            )
            .expect("render")
    };

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");
    let pixels = render(&mut harness, 0.5, 2.0);
    let (hidden, shown) = (inside(&pixels, yellow), inside(&pixels, cyan));
    assert!(
        hidden < 10,
        "text below the card's z must be covered by the frost: {hidden} yellow pixels"
    );
    assert!(
        shown > 40,
        "text above the card's z must paint on top of the filtered layer: {shown} cyan pixels"
    );

    let pixels = render(&mut harness, 2.0, 0.5);
    let (shown, hidden) = (inside(&pixels, yellow), inside(&pixels, cyan));
    assert!(
        shown > 40 && hidden < 10,
        "swapped: {shown} yellow (now above) and {hidden} cyan (now below) pixels"
    );
}
