//! Layer-filter integration — `filter: blur()` rendered through the **real
//! compositor** (`render_clipped_quads` → the filter dispatch arm), the proof that
//! Chunk 2's GPU arm renders a filtered element correctly end to end.
//!
//! A filtered group renders its subtree into an isolated `Rgba16Float`/render-format
//! RTT, blurs it (premultiplied by construction — see `LAYER_FILTER..._PLAN.md` §5.8),
//! and composites the result back over the scene with `PREMULTIPLIED_ALPHA_BLENDING`.
//!
//! The assertions state *what the filter must do*: an edge that softened, a halo
//! that only ever brightens its background, a fade with no dark ring. Where the
//! whole frame can be predicted, it is: a blur's result is the element's coverage,
//! read off the element drawn alone, blurred on the CPU with the shader's kernel
//! (`common::blur`) and laid over the surface; a colour filter's is the unfiltered
//! render through the same matrix. Every such scene goes to review
//! (`lumina::testing::capture`). The unit-level premultiplied-blur and
//! premult-composite proofs (`premultiplied_blur.rs`, `premult_composite.rs`) gate
//! the pieces; this gates them wired together through the compositor.
//!
//! Scope: a quad/gradient subtree, and — in the "Text inside a layer filter" block
//! below — a filtered subtree's text, which renders into the layer RTT and blurs
//! *with* it (plain + styled), is cache-folded, and stays correct across multiple
//! filtered layers in one frame.

use crate::common::area::CLEAR_OF_EDGE;
use crate::common::blur::gaussian_blur;
use crate::common::frame::{Frame, linear_rgb, over};
use lumina::api::{BlurRamp, Color, ColorMatrix, Filter, FilterChain, Quad};
use lumina::layout::{ClippedQuadGroup, FilterRegion};
use lumina::math::sdf::sd_rounded_box;
use lumina::testing::CompositorTestHarness;

#[cfg(feature = "text")]
use lumina::layout::PositionedText;

const W: u32 = 80;
const H: u32 = 80;
/// Centred 32×32 element (`x, y, w, h`), so its edges sit at 24 and 56.
const SQ: [f32; 4] = [24.0, 24.0, 32.0, 32.0];
const SIGMA: f32 = 4.0;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// Background fill (opaque teal): every channel is below white, so a blurred white
/// halo over it can only *brighten* it — a dark fringe would dip a channel below
/// these values. Read back as `Rgba8UnormSrgb`, so the bytes echo these sRGB inputs;
/// given as bytes because a float on half a level rounds either way by GPU.
fn bg() -> Color {
    Color::rgb(0, 77, 102)
}

/// `(r, g, b, a)` bytes at `(x, y)` of an `Rgba8` readback row buffer.
fn px(buf: &[u8], x: u32, y: u32) -> (u8, u8, u8, u8) {
    let i = ((y * W + x) * 4) as usize;
    (buf[i], buf[i + 1], buf[i + 2], buf[i + 3])
}

/// Renders `groups` over the black clear into a `W × H` frame.
fn render(harness: &mut CompositorTestHarness, groups: &[ClippedQuadGroup]) -> Frame {
    let pixels = harness
        .render_clipped_groups(groups, CLEAR)
        .expect("render");
    Frame::new(pixels, W, H)
}

/// The coverage of white content drawn alone over black, pixel by pixel: white
/// laid over black at alpha `a` stores `a` in linear light.
fn coverage(alone: &Frame) -> Vec<f32> {
    alone
        .coordinates()
        .map(|(x, y)| alone.linear(x, y)[0])
        .collect()
}

/// `plane`'s value at pixel `(x, y)` of a `width`-wide plane, and nothing
/// outside it.
fn sample(plane: &[f32], width: u32, x: i64, y: i64) -> f32 {
    if !(0..i64::from(width)).contains(&x) || y < 0 {
        return 0.0;
    }
    let index = (y * i64::from(width) + x) as usize;
    plane.get(index).copied().unwrap_or(0.0)
}

fn plain(quads: Vec<Quad>) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }
}

/// A full-canvas opaque background, drawn first so the filter composites over it.
fn background_group() -> ClippedQuadGroup {
    plain(vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(bg()),
    ])
}

/// The centred white element as one group, optionally tagged with a filter chain.
fn square_group(filter: Option<FilterChain>) -> ClippedQuadGroup {
    let [x, y, w, h] = SQ;
    let quad = Quad::new().at(x, y).size(w, h).color(Color::WHITE);
    let mut group = plain(vec![quad]);
    group.filter = filter.map(|chain| FilterRegion::new(chain, SQ));
    group
}

/// Clears the layer-filter cache entries and resets hit/miss counters so
/// merged cache sub-cases start from an empty cache on a shared harness.
fn reset_cache(harness: &mut CompositorTestHarness, w: u32, h: u32) {
    harness.resize(w, h).expect("clear layer filter cache");
    harness.compositor_mut().take_layer_filter_cache_stats();
}

/// A blurred child overflowing an `overflow: hidden` ancestor is cut at the
/// ancestor's edge after its blur, as CSS filters before it clips: past the
/// ancestor's rounded edge neither the child nor its halo draws, while inside
/// the child's own edge is soft.
#[test]
#[ignore = "requires GPU backend"]
fn filter_blur_is_cut_by_a_clipping_ancestor() {
    use lumina::api::{Overflow, Radius, View};
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::math::sdf::sd_rounded_box;

    // A 40 × 40 clip with 12 px corners at (20, 20), and inside it a white
    // bar from x = 40 to 8 px past the clip's right edge, its halo reaching
    // 3σ = 12 px further.
    let bar = View::new().with_style(|s| {
        s.absolute()
            .left(20.0)
            .top(10.0)
            .width(28.0)
            .height(20.0)
            .background(Color::WHITE)
            .filter(Filter::Blur(SIGMA))
    });
    let clip = View::new()
        .with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(40.0)
                .height(40.0)
                .corner_radius(Radius::Px(12.0))
                .overflow(Overflow::Hidden)
                .background(bg())
        })
        .child(bar);
    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(clip);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let buf = harness
        .render_clipped_groups(&scene.quad_groups, CLEAR)
        .expect("render");

    // Coverage is all or nothing 0.64 px from an edge; the rest is room for
    // the GPU's distance to differ from the CPU's.
    let outside_clip = |x: u32, y: u32| {
        let p = [x as f32 + 0.5 - 40.0, y as f32 + 0.5 - 40.0];
        sd_rounded_box(p, [20.0, 20.0], [12.0; 4]) > 0.75
    };
    let leaked = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .filter(|&(x, y)| outside_clip(x, y) && px(&buf, x, y) != (0, 0, 0, 255))
        .count();
    assert_eq!(leaked, 0, "the bar or its halo draws past the clip");

    // The bar's left edge, x = 40, lies inside the clip: its blur lifts the
    // clip's background before the edge and dims the bar after it.
    let row = 40;
    let (before, after) = (px(&buf, 36, row), px(&buf, 43, row));
    let (background, white) = (px(&buf, 24, row), (255, 255, 255, 255));
    assert!(
        before.0 > background.0 + 20 && after.0 + 20 < white.0,
        "the bar's edge is hard: {before:?} before it, {after:?} after, over {background:?}"
    );
}

/// A gel-style gloss — a translucent white lozenge fading from 90 % to 25 %
/// down its height, with `filter: blur(3)` — blurs as a Gaussian of its
/// premultiplied coverage: every pixel stores white over the surface at the
/// gloss's own coverage blurred by σ 3. A straight-alpha blur would dim the halo
/// below that (the dark fringe), another σ would spread it differently, and
/// nothing may land past the kernel's reach.
#[test]
#[ignore = "requires GPU backend"]
fn filter_blur_spreads_a_translucent_gloss_as_a_gaussian() {
    const SURFACE: Color = Color::rgb(10, 26, 61);
    const SIGMA: f32 = 3.0;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    // CSS `linear-gradient` defaults to "to bottom"; Lumina's 90° is top→bottom.
    let bounds = [16.0, 22.0, 48.0, 22.0];
    let [gx, gy, gw, gh] = bounds;
    let gloss = Quad::new()
        .at(gx, gy)
        .size(gw, gh)
        .corner_radii([14.0, 14.0, 8.0, 8.0])
        .gradient(
            Color::srgba(1.0, 1.0, 1.0, 0.9),
            Color::srgba(1.0, 1.0, 1.0, 0.25),
        )
        .gradient_angle_degrees(90.0);

    let blurred = gaussian_blur(
        &coverage(&render(&mut harness, &[plain(vec![gloss.clone()])])),
        W,
        H,
        SIGMA,
    );

    let mut gloss_group = plain(vec![gloss]);
    gloss_group.filter = Some(FilterRegion::new(
        FilterChain::new(Filter::Blur(SIGMA)),
        bounds,
    ));
    let surface = Quad::new()
        .at(0.0, 0.0)
        .size(W as f32, H as f32)
        .color(SURFACE);
    let frame = render(&mut harness, &[plain(vec![surface]), gloss_group]);
    frame.capture("layer_filter/gel_gloss_blur");

    let surface = linear_rgb(SURFACE);
    frame.assert_stores(2, "the blurred gloss", |x, y| {
        Some(over(surface, [1.0; 3], blurred[(y * W + x) as usize]))
    });
}

/// A 32×32 filtered square at `origin` filled with `color`, as one filtered group.
fn filtered_square(origin: [f32; 2], color: Color) -> ClippedQuadGroup {
    let [x, y] = origin;
    let bounds = [x, y, 32.0, 32.0];
    let mut group = plain(vec![Quad::new().at(x, y).size(32.0, 32.0).color(color)]);
    group.filter = Some(FilterRegion::new(
        FilterChain::new(Filter::Blur(SIGMA)),
        bounds,
    ));
    group
}

/// Cross-frame layer-filter cache proofs sharing one harness: blur caching and
/// content invalidation, translation invariance, colour-param invalidation,
/// consecutive drop-shadow param misses, and progressive-blur ramp invalidation.
#[test]
#[ignore = "requires GPU backend"]
fn filter_layer_cache_hits_misses_and_invalidation() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    // 1. Static filtered blur hits across frames; changed colour misses.
    let origin = [24.0, 24.0];
    let frame1 = harness
        .render_clipped_groups(
            &[background_group(), filtered_square(origin, Color::WHITE)],
            CLEAR,
        )
        .expect("frame 1");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "first frame should miss"
    );

    let frame2 = harness
        .render_clipped_groups(
            &[background_group(), filtered_square(origin, Color::WHITE)],
            CLEAR,
        )
        .expect("frame 2");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "unchanged second frame should hit"
    );
    assert_eq!(
        frame1, frame2,
        "a cache hit must reproduce the rendered blur exactly"
    );

    let frame3 = harness
        .render_clipped_groups(
            &[
                background_group(),
                filtered_square(origin, Color::srgb(0.9, 0.2, 0.2)),
            ],
            CLEAR,
        )
        .expect("frame 3");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "changed content should miss"
    );
    assert_ne!(
        frame2, frame3,
        "changed content must re-blur to a different result"
    );

    // 2. Cache key is translation-invariant: moving the element hits and
    // re-composites at the new position.
    reset_cache(&mut harness, W, H);
    harness
        .render_clipped_groups(
            &[
                background_group(),
                filtered_square([24.0, 24.0], Color::WHITE),
            ],
            CLEAR,
        )
        .expect("frame 1");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats().1,
        1,
        "first position should miss"
    );

    let moved = harness
        .render_clipped_groups(
            &[
                background_group(),
                filtered_square([24.0, 40.0], Color::WHITE),
            ],
            CLEAR,
        )
        .expect("frame 2");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "a pure translation should reuse the cached blur"
    );
    let (r, g, b, _) = px(&moved, 40, 56);
    assert!(
        r > 230 && g > 230 && b > 230,
        "translated layer's white core should land at the new position, got ({r},{g},{b})"
    );

    // 3. Colour-param change invalidates cache: grayscale hits, sepia misses.
    reset_cache(&mut harness, W, H);
    let render_colour = |h: &mut CompositorTestHarness, filter: Filter| {
        h.render_clipped_groups(
            &[
                background_group(),
                colour_square(saturated(), Some(FilterChain::new(filter))),
            ],
            CLEAR,
        )
        .expect("render")
    };
    let f1 = render_colour(&mut harness, Filter::Grayscale(1.0));
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "first frame misses"
    );
    let f2 = render_colour(&mut harness, Filter::Grayscale(1.0));
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "unchanged colour filter hits"
    );
    assert_eq!(f1, f2, "a hit reproduces the cached grade exactly");
    let f3 = render_colour(&mut harness, Filter::Sepia(1.0));
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "a changed colour op misses"
    );
    assert_ne!(
        f2, f3,
        "grayscale and sepia must grade to different results"
    );

    // 4. Consecutive drop-shadow param misses each render their own texture,
    // and an unchanged shadow hits byte-identically.
    reset_cache(&mut harness, W, H);
    let render_shadow = |h: &mut CompositorTestHarness, offset: [f32; 2]| {
        h.render_clipped_groups(
            &[
                background_group(),
                colour_square(Color::WHITE, Some(FilterChain::new(shadow_filter(offset)))),
            ],
            CLEAR,
        )
        .expect("render")
    };
    let right = render_shadow(&mut harness, [10.0, 0.0]);
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "first frame misses"
    );
    let left = render_shadow(&mut harness, [-10.0, 0.0]);
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "a changed offset misses"
    );
    let (_, lg, _, _) = px(&left, 16, 40);
    let (_, rg, _, _) = px(&right, 16, 40);
    assert!(
        lg + 40 < rg,
        "frame 2 must render ITS shadow (left side dark): left-shadow G {lg} \
         vs right-shadow G {rg} — equal values mean a stale texture replayed"
    );
    let (_, lg_r, _, _) = px(&left, 64, 40);
    let (_, rg_r, _, _) = px(&right, 64, 40);
    assert!(
        rg_r + 30 < lg_r,
        "and no shadow on its right side: left-shadow G {lg_r} vs right-shadow G {rg_r}"
    );
    let again = render_shadow(&mut harness, [-10.0, 0.0]);
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "unchanged shadow params hit"
    );
    assert_eq!(left, again, "a hit reproduces the cached shadow exactly");

    // 5. Static progressive blur hits until the ramp moves.
    reset_cache(&mut harness, W, H);
    let prog_scene = |ramp| [background_group(), progressive_square(SIGMA, ramp)];
    let p1 = harness
        .render_clipped_groups(&prog_scene(BlurRamp::vertical()), CLEAR)
        .expect("frame 1");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1)
    );
    let p2 = harness
        .render_clipped_groups(&prog_scene(BlurRamp::vertical()), CLEAR)
        .expect("frame 2");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0)
    );
    assert_eq!(p1, p2, "a cache hit reproduces the resolve exactly");
    let moved_ramp = BlurRamp::linear([0.5, 1.0], [0.5, 0.3]);
    let p3 = harness
        .render_clipped_groups(&prog_scene(moved_ramp), CLEAR)
        .expect("frame 3");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1)
    );
    assert_ne!(p1, p3, "a moved ramp renders differently");
}

// === Colour-matrix segments on a layer ===
//
// A chain's colour run (grayscale / saturate / invert / sepia / …) folds to one
// `FilterSegment::Color` matrix and runs as a premult-aware ping-pong pass over the
// layer RTT (unpremultiply → matrix → re-premultiply, §5.8). These drive the real
// compositor: tag a coloured square, render through the arm, read back, and assert
// the colour relationship the filter must produce. Pixel sampling, not stored bytes,
// so the checks are GPU-environment independent.

/// A saturated red so a desaturating or inverting filter has an unambiguous effect:
/// the red channel dominates, the others are low.
fn saturated() -> Color {
    Color::srgb(0.85, 0.12, 0.12)
}

/// The centred 32×32 square filled with `color`, tagged with `chain` (or plain when
/// `None`) as one filtered group over the element bounds `SQ`.
fn colour_square(color: Color, chain: Option<FilterChain>) -> ClippedQuadGroup {
    let [x, y, w, h] = SQ;
    let mut group = plain(vec![Quad::new().at(x, y).size(w, h).color(color)]);
    group.filter = chain.map(|chain| FilterRegion::new(chain, SQ));
    group
}

/// Multi-segment filter chains through the ping-pong sharing one harness:
/// `blur + grayscale` executes both segments, `blur` and `grayscale` commute
/// in premultiplied linear space, `drop-shadow + blur` runs both spatial
/// segments, and `drop-shadow` does not commute with colour ops (CSS order).
#[test]
#[ignore = "requires GPU backend"]
fn filter_multi_segment_chains_and_ordering() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    // 1. `blur(σ) grayscale(1)` runs both segments.
    let blur_then_grey_chain = FilterChain::new(Filter::Blur(SIGMA)).then(Filter::Grayscale(1.0));
    let blur_then_grey = harness
        .render_clipped_groups(
            &[
                background_group(),
                colour_square(saturated(), Some(blur_then_grey_chain)),
            ],
            CLEAR,
        )
        .expect("render blur+grayscale");
    let sharp_red = harness
        .render_clipped_groups(
            &[background_group(), colour_square(saturated(), None)],
            CLEAR,
        )
        .expect("render baseline");

    let (fr, fg, fb, _) = px(&blur_then_grey, 40, 40);
    let spread = fr.max(fg).max(fb) as i32 - fr.min(fg).min(fb) as i32;
    assert!(
        spread <= 10,
        "mixed chain core should be desaturated (R≈G≈B), got ({fr},{fg},{fb}) spread {spread}"
    );
    let (halo_r, _, _, _) = px(&blur_then_grey, 40, 58);
    let (base_r, _, _, _) = px(&sharp_red, 40, 58);
    assert!(
        halo_r as i32 > base_r as i32 + 12,
        "blur should bleed a halo past the edge: filtered R {halo_r} vs sharp baseline R {base_r}"
    );

    // 2. Blur and grayscale commute in premultiplied-linear space.
    let grey_then_blur = harness
        .render_clipped_groups(
            &[
                background_group(),
                colour_square(
                    saturated(),
                    Some(FilterChain::new(Filter::Grayscale(1.0)).then(Filter::Blur(SIGMA))),
                ),
            ],
            CLEAR,
        )
        .expect("render grayscale→blur");

    let mut max_diff = 0i32;
    let mut differing = 0usize;
    for (a, b) in blur_then_grey.iter().zip(grey_then_blur.iter()) {
        let d = (*a as i32 - *b as i32).abs();
        max_diff = max_diff.max(d);
        if d > 2 {
            differing += 1;
        }
    }
    assert!(
        max_diff <= 6,
        "blur and grayscale should commute: max channel difference {max_diff} is too large \
         to be quantisation — a premult round-trip bug makes the orders diverge"
    );
    assert!(
        differing < (W * H) as usize / 8,
        "blur and grayscale should commute across the layer: {differing} channels differ by >2"
    );

    // 3. `drop-shadow(…) blur(σ)` runs both spatial segments.
    let shadow_blur_chain = FilterChain::new(shadow_filter([10.0, 10.0])).then(Filter::Blur(2.0));
    let shadow_blur = harness
        .render_clipped_groups(
            &[
                background_group(),
                colour_square(Color::WHITE, Some(shadow_blur_chain)),
            ],
            CLEAR,
        )
        .expect("render drop-shadow + blur");
    let white_baseline = harness
        .render_clipped_groups(
            &[background_group(), colour_square(Color::WHITE, None)],
            CLEAR,
        )
        .expect("render baseline");

    let (_, fg, _, _) = px(&shadow_blur, 40, 62);
    let (_, bgn, _, _) = px(&white_baseline, 40, 62);
    assert!(
        fg + 30 < bgn,
        "shadow should darken below-right: filtered G {fg} vs baseline G {bgn}"
    );
    let (fr, _, _, _) = px(&shadow_blur, 40, 22);
    let (br, _, _, _) = px(&white_baseline, 40, 22);
    assert!(
        fr > br + 20,
        "blur should bleed a white halo past the top edge: filtered R {fr} vs baseline R {br}"
    );

    // 4. Drop-shadow does not commute with colour ops: CSS left-to-right order.
    let red_shadow = Filter::DropShadow {
        offset: [0.0, 12.0],
        blur: 4.0,
        color: Color::linear(1.0, 0.0, 0.0, 1.0),
    };
    let shadow_then_grey = harness
        .render_clipped_groups(
            &[
                background_group(),
                colour_square(
                    Color::WHITE,
                    Some(FilterChain::new(red_shadow).then(Filter::Grayscale(1.0))),
                ),
            ],
            CLEAR,
        )
        .expect("render drop-shadow → grayscale");
    let grey_then_shadow = harness
        .render_clipped_groups(
            &[
                background_group(),
                colour_square(Color::WHITE, Some(Filter::Grayscale(1.0).then(red_shadow))),
            ],
            CLEAR,
        )
        .expect("render grayscale → drop-shadow");

    let (ar, ag, ab, _) = px(&shadow_then_grey, 40, 62);
    let (br, bgn, bb, _) = px(&grey_then_shadow, 40, 62);
    let spread = ar.max(ag).max(ab) as i32 - ar.min(ag).min(ab) as i32;
    assert!(
        spread <= 8,
        "grading after the shadow must desaturate it: got ({ar},{ag},{ab}) spread {spread}"
    );
    assert!(
        br as i32 > bgn as i32 + 60 && br as i32 > bb as i32 + 60,
        "a shadow added after the grade keeps its tint: got ({br},{bgn},{bb})"
    );
}

/// `filter: grayscale(1)` over a red→yellow gradient lozenge greys its own
/// layer and nothing else: every pixel clear of the lozenge stores the blue
/// surface untouched, and every pixel inside it stores the unfiltered pixel
/// through the grayscale matrix — equal channels at its luminance.
#[test]
#[ignore = "requires GPU backend"]
fn filter_grayscale_greys_its_own_layer_only() {
    const SURFACE: Color = Color::rgb(26, 51, 140);
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    let surface = || {
        plain(vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(W as f32, H as f32)
                .color(SURFACE),
        ])
    };
    let bounds = [16.0, 24.0, 48.0, 32.0];
    let [lx, ly, lw, lh] = bounds;
    let lozenge = Quad::new()
        .at(lx, ly)
        .size(lw, lh)
        .corner_radii([16.0; 4])
        .gradient(Color::rgb(230, 26, 26), Color::rgb(242, 217, 26))
        .gradient_angle_degrees(90.0);

    let unfiltered = render(&mut harness, &[surface(), plain(vec![lozenge.clone()])]);
    let mut lozenge_group = plain(vec![lozenge]);
    lozenge_group.filter = Some(FilterRegion::new(
        FilterChain::new(Filter::Grayscale(1.0)),
        bounds,
    ));
    let frame = render(&mut harness, &[surface(), lozenge_group]);
    frame.capture("layer_filter/grayscale_layer");

    let distance = |x: u32, y: u32| {
        let p = [
            x as f32 + 0.5 - (lx + lw / 2.0),
            y as f32 + 0.5 - (ly + lh / 2.0),
        ];
        sd_rounded_box(p, [lw / 2.0, lh / 2.0], [16.0; 4])
    };
    frame.assert_stores(0, "the surface around the lozenge", |x, y| {
        (distance(x, y) > CLEAR_OF_EDGE).then(|| linear_rgb(SURFACE))
    });
    let grayscale = ColorMatrix::grayscale(1.0);
    frame.assert_stores(1, "the greyed lozenge", |x, y| {
        (distance(x, y) < -CLEAR_OF_EDGE).then(|| {
            let [r, g, b] = unfiltered.linear(x, y);
            let [r, g, b, _] = grayscale.apply([r, g, b, 1.0]);
            [r, g, b]
        })
    });
}

// === Drop-shadow segments on a layer ===
//
// A `FilterSegment::DropShadow` blurs the layer's premultiplied working buffer
// (its alpha channel becomes the blurred coverage), then runs the composite-under
// pass: sample the blurred buffer at `uv − offset`, tint with the shadow colour,
// and put the untouched content OVER it. These drive the real compositor through
// the segment ping-pong; the pass itself is pinned in isolation by
// `premult_drop_shadow.rs`.

/// The house drop-shadow for these tests: down-right, σ = 2 (blur 4), opaque
/// black — every property (offset side, under-ness, tint) reads unambiguously
/// against the teal background.
fn shadow_filter(offset: [f32; 2]) -> Filter {
    Filter::DropShadow {
        offset,
        blur: 4.0,
        color: Color::BLACK,
    }
}

/// `drop-shadow(4px 6px 8px rgba(0, 0, 0, .55))` under an opaque coral card lays
/// the card's coverage, blurred by σ 4 (half the CSS blur) and moved by the
/// offset, under the card at 55 % black: every pixel stores the card over the
/// surface darkened by that shadow, so the card stays coral, the shadow falls
/// down and to the right, and nothing reaches up and to the left.
#[test]
#[ignore = "requires GPU backend"]
fn filter_drop_shadow_lays_the_blurred_coverage_under_the_card() {
    const SURFACE: Color = Color::rgb(237, 240, 245);
    const CORAL: Color = Color::rgb(240, 107, 92);
    const OFFSET: [i64; 2] = [4, 6];
    const SHADOW_ALPHA: f32 = 0.55;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    let bounds = [18.0, 16.0, 44.0, 30.0];
    let [lx, ly, lw, lh] = bounds;
    let card = |color: Color| {
        Quad::new()
            .at(lx, ly)
            .size(lw, lh)
            .corner_radii([10.0; 4])
            .color(color)
    };

    let card_coverage = coverage(&render(&mut harness, &[plain(vec![card(Color::WHITE)])]));
    let shadow = gaussian_blur(&card_coverage, W, H, 4.0);

    let mut filtered = plain(vec![card(CORAL)]);
    filtered.filter = Some(FilterRegion::new(
        FilterChain::new(Filter::DropShadow {
            offset: OFFSET.map(|o| o as f32),
            blur: 8.0,
            color: Color::srgba(0.0, 0.0, 0.0, SHADOW_ALPHA),
        }),
        bounds,
    ));
    let surface = Quad::new()
        .at(0.0, 0.0)
        .size(W as f32, H as f32)
        .color(SURFACE);
    let frame = render(&mut harness, &[plain(vec![surface]), filtered]);
    frame.capture("layer_filter/drop_shadow_layer");

    let (surface, coral) = (linear_rgb(SURFACE), linear_rgb(CORAL));
    frame.assert_stores(2, "the card over its shadow", |x, y| {
        let a = card_coverage[(y * W + x) as usize];
        let cast = sample(
            &shadow,
            W,
            i64::from(x) - OFFSET[0],
            i64::from(y) - OFFSET[1],
        );
        let shaded = surface.map(|s| s * (1.0 - SHADOW_ALPHA * cast));
        Some(over(shaded, coral, a))
    });
}

// === Text inside a layer filter ===
//
// A filtered subtree's glyphs must render INTO the layer RTT — in RTT-local space,
// before the chain — so they blur *with* the layer, instead of drawing sharp on
// top. These drive the real compositor: queue tagged `PositionedText`, render the
// matching filtered group, read back. Coverage mirrors the quad cases: a
// relationship pixel assertion (edges that softened), the cache (a text edit
// re-blurs), and the whole frame predicted from the label's own coverage.

/// Canvas for the text cases — roomy enough that a blurred glyph's halo and the
/// padded RTT both stay inside it.
#[cfg(feature = "text")]
const TW: u32 = 140;
#[cfg(feature = "text")]
const TH: u32 = 72;

/// A white single-line label at `(x, y)`, optionally tagged for `filter`'s layer
/// so the compositor routes its glyphs into that layer's RTT.
#[cfg(feature = "text")]
fn label(text: &str, x: f32, y: f32, filter: Option<&FilterRegion>) -> PositionedText {
    use lumina::api::{TextOverflow, ViewId};
    PositionedText {
        view_id: ViewId(0),
        text: text.to_string(),
        spans: Vec::new(),
        x,
        y,
        z_index: 1.0,
        width: TW as f32,
        height: 48.0,
        font_size: 36.0,
        line_height: 42.0,
        color: [1.0, 1.0, 1.0, 1.0],
        paper: None,
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        letter_spacing: 0.0,
        font_weight: None,
        font_style: None,
        font_features: None,
        render_layer: Default::default(),
        text_scale: 1.0,
        rotation: 0.0,
        scroll_container_key: None,
        filter_layer: filter.map(|f| f.identity()),
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }
}

/// A filtered text layer: a group carrying `chain` over `bounds` with no quads of
/// its own, so the only thing in the RTT is the routed text — isolating the text
/// blur from any backing fill.
#[cfg(feature = "text")]
fn filtered_text_layer(bounds: [f32; 4], chain: FilterChain) -> ClippedQuadGroup {
    let mut group = plain(vec![]);
    group.filter = Some(FilterRegion::new(chain, bounds));
    group
}

/// Count of pixels whose brightest channel falls in the half-open band `[lo, hi)`.
/// The dark background sits below ~30, solid white text at 255; the in-between
/// band is the glyph-edge ramp — a thin AA rim for sharp text, a wide gradient
/// once blurred.
#[cfg(feature = "text")]
fn band_count(buf: &[u8], lo: u16, hi: u16) -> usize {
    buf.as_chunks::<4>()
        .0
        .iter()
        .filter(|p| {
            let l = p[0].max(p[1]).max(p[2]) as u16;
            l >= lo && l < hi
        })
        .count()
}

/// The dark surface under the text cases, so white glyphs read as bright ink.
#[cfg(feature = "text")]
const TEXT_SURFACE: Color = Color::rgb(8, 13, 26);

/// [`TEXT_SURFACE`] covering the whole canvas.
#[cfg(feature = "text")]
fn text_surface() -> ClippedQuadGroup {
    plain(vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(TW as f32, TH as f32)
            .color(TEXT_SURFACE),
    ])
}

/// Filtered-text cache invalidation (text edits and scalable lane switch) and
/// styled text (outline) through the RTT filter arm, sharing one text harness.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn filter_text_cache_and_styled_text() {
    use lumina::api::{TextOutline, TextOverflow, ViewId};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(TW, TH)).expect("harness");
    let bounds = [12.0, 12.0, 116.0, 48.0];
    let chain = FilterChain::new(Filter::Blur(3.0));
    let region = FilterRegion::new(chain.clone(), bounds);

    // 1. Text edit invalidates cache.
    let render_text = |h: &mut CompositorTestHarness, text: &str| {
        h.compositor_mut()
            .queue_positioned_text(vec![label(text, 24.0, 16.0, Some(&region))]);
        h.render_clipped_groups(
            &[
                text_surface(),
                filtered_text_layer(bounds, FilterChain::new(Filter::Blur(3.0))),
            ],
            CLEAR,
        )
        .expect("render")
    };
    let f1 = render_text(&mut harness, "Alpha");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "first frame misses"
    );
    let f2 = render_text(&mut harness, "Alpha");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "unchanged label hits"
    );
    assert_eq!(f1, f2, "a hit reproduces the cached blurred text exactly");
    let f3 = render_text(&mut harness, "Bravo");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "changed text misses"
    );
    assert_ne!(f2, f3, "changed text must re-blur to a different result");

    // 2. Switching a label's scalable lane invalidates cache.
    #[cfg(feature = "text-sdf")]
    {
        reset_cache(&mut harness, TW, TH);
        let render_lane = |h: &mut CompositorTestHarness, scalable: bool| {
            let mut text = label("Alpha", 24.0, 16.0, Some(&region));
            text.scalable = scalable;
            h.compositor_mut().queue_positioned_text(vec![text]);
            h.render_clipped_groups(
                &[
                    text_surface(),
                    filtered_text_layer(bounds, FilterChain::new(Filter::Blur(3.0))),
                ],
                CLEAR,
            )
            .expect("render")
        };
        let raster = render_lane(&mut harness, false);
        assert_eq!(
            harness.compositor_mut().take_layer_filter_cache_stats(),
            (0, 1),
            "first frame misses"
        );
        let scalable = render_lane(&mut harness, true);
        assert_eq!(
            harness.compositor_mut().take_layer_filter_cache_stats(),
            (0, 1),
            "the label made scalable misses"
        );
        assert_ne!(
            raster, scalable,
            "the scalable glyphs re-blur to another result"
        );
    }

    // 3. Styled text (outline) takes the styled-pipeline RTT path and blurs.
    reset_cache(&mut harness, TW, TH);
    let styled = |filter: Option<&FilterRegion>| PositionedText {
        outline: Some(TextOutline {
            color: Color::srgb(0.2, 0.5, 1.0),
            width: 2.0,
        }),
        view_id: ViewId(0),
        text: "Glow".to_string(),
        spans: Vec::new(),
        x: 24.0,
        y: 16.0,
        z_index: 1.0,
        width: TW as f32,
        height: 48.0,
        font_size: 36.0,
        line_height: 42.0,
        color: [1.0, 1.0, 1.0, 1.0],
        paper: None,
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        vibrant: None,
        font_family: None,
        letter_spacing: 0.0,
        font_weight: None,
        font_style: None,
        font_features: None,
        render_layer: Default::default(),
        text_scale: 1.0,
        rotation: 0.0,
        scroll_container_key: None,
        filter_layer: filter.map(|f| f.identity()),
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    };

    harness
        .compositor_mut()
        .queue_positioned_text(vec![styled(Some(&region))]);
    let filtered = harness
        .render_clipped_groups(&[text_surface(), filtered_text_layer(bounds, chain)], CLEAR)
        .expect("render filtered styled text");

    harness
        .compositor_mut()
        .queue_positioned_text(vec![styled(None)]);
    let baseline = harness
        .render_clipped_groups(&[text_surface()], CLEAR)
        .expect("render baseline styled text");

    assert!(
        band_count(&filtered, 60, 256) > 30,
        "styled text should render glyphs through the filter"
    );
    let soft_filtered = band_count(&filtered, 40, 210);
    let soft_baseline = band_count(&baseline, 40, 210);
    assert!(
        soft_filtered > soft_baseline * 2,
        "blurred styled glyph edges should be much softer: filtered {soft_filtered} \
         vs sharp baseline {soft_baseline}"
    );
}

/// A white label inside `filter: blur(2)` blurs as a Gaussian of its glyphs'
/// coverage: every pixel stores white over the surface at the label's own
/// coverage — read off the label drawn alone, sharp — blurred by σ 2. Text
/// drawn sharp over the layer, or blurred in another place or by another σ,
/// lands elsewhere.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn filter_blur_spreads_text_as_a_gaussian() {
    const SIGMA: f32 = 2.0;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(TW, TH)).expect("harness");
    let bounds = [12.0, 12.0, 116.0, 48.0];
    let chain = FilterChain::new(Filter::Blur(SIGMA));
    let region = FilterRegion::new(chain.clone(), bounds);

    harness
        .compositor_mut()
        .queue_positioned_text(vec![label("Frost", 22.0, 16.0, None)]);
    let alone = harness.render_clipped_groups(&[], CLEAR).expect("render");
    let blurred = gaussian_blur(&coverage(&Frame::new(alone, TW, TH)), TW, TH, SIGMA);

    harness
        .compositor_mut()
        .queue_positioned_text(vec![label("Frost", 22.0, 16.0, Some(&region))]);
    let pixels = harness
        .render_clipped_groups(&[text_surface(), filtered_text_layer(bounds, chain)], CLEAR)
        .expect("render");
    let frame = Frame::new(pixels, TW, TH);
    frame.capture("layer_filter/blur_text");

    let surface = linear_rgb(TEXT_SURFACE);
    frame.assert_stores(2, "the blurred label", |x, y| {
        Some(over(surface, [1.0; 3], blurred[(y * TW + x) as usize]))
    });
}

/// Two filtered text layers of **different sizes** in one frame must each blur in
/// their own RTT-local space. This is the guard for per-layer uniforms: the RTT
/// viewport differs per layer, and buffer writes are immediate while passes are
/// deferred — a single shared text uniform would let the last layer's viewport win
/// for both, misprojecting the other. Decisive check: each layer's region in the
/// combined render is byte-identical to that layer rendered alone (a clobber would
/// perturb the first layer when the second's uniform overwrote it).
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn multiple_filtered_text_layers_each_blur_independently() {
    const MW: u32 = 160;
    const MH: u32 = 128;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(MW, MH)).expect("harness");

    // Distinct sizes → distinct RTT viewports → exercises uniform isolation.
    let bounds_a = [12.0, 8.0, 100.0, 40.0];
    let bounds_b = [12.0, 72.0, 136.0, 44.0];
    let region = |b: [f32; 4]| FilterRegion::new(FilterChain::new(Filter::Blur(3.0)), b);
    let surface = || {
        plain(vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(MW as f32, MH as f32)
                .color(Color::srgb(0.03, 0.05, 0.10)),
        ])
    };

    // Layer A alone.
    harness.compositor_mut().queue_positioned_text(vec![label(
        "AVA",
        18.0,
        12.0,
        Some(&region(bounds_a)),
    )]);
    let solo_a = harness
        .render_clipped_groups(
            &[
                surface(),
                filtered_text_layer(bounds_a, FilterChain::new(Filter::Blur(3.0))),
            ],
            CLEAR,
        )
        .expect("render solo A");

    // Layer B alone.
    harness.compositor_mut().queue_positioned_text(vec![label(
        "WMW",
        18.0,
        76.0,
        Some(&region(bounds_b)),
    )]);
    let solo_b = harness
        .render_clipped_groups(
            &[
                surface(),
                filtered_text_layer(bounds_b, FilterChain::new(Filter::Blur(3.0))),
            ],
            CLEAR,
        )
        .expect("render solo B");

    // Both together, in one frame (two RTTs, two uniforms).
    harness.compositor_mut().queue_positioned_text(vec![
        label("AVA", 18.0, 12.0, Some(&region(bounds_a))),
        label("WMW", 18.0, 76.0, Some(&region(bounds_b))),
    ]);
    let combined = harness
        .render_clipped_groups(
            &[
                surface(),
                filtered_text_layer(bounds_a, FilterChain::new(Filter::Blur(3.0))),
                filtered_text_layer(bounds_b, FilterChain::new(Filter::Blur(3.0))),
            ],
            CLEAR,
        )
        .expect("render combined");

    // Differing pixels between two buffers within rows `[y0, y1)`.
    let region_diff = |a: &[u8], b: &[u8], y0: u32, y1: u32| -> usize {
        let mut n = 0;
        for y in y0..y1 {
            for x in 0..MW {
                let i = ((y * MW + x) * 4) as usize;
                if a[i..i + 4] != b[i..i + 4] {
                    n += 1;
                }
            }
        }
        n
    };

    // A's region (well above B's RTT, which starts at y≈63) is identical whether B
    // is present or not; likewise B's region. Sanity: each actually drew ink.
    assert!(
        band_count(&solo_a, 60, 256) > 20 && band_count(&solo_b, 60, 256) > 20,
        "each layer alone should render glyphs"
    );
    assert_eq!(
        region_diff(&combined, &solo_a, 0, 50),
        0,
        "layer A's region must be unaffected by layer B — a shared uniform would clobber it"
    );
    assert_eq!(
        region_diff(&combined, &solo_b, 70, MH),
        0,
        "layer B's region must be unaffected by layer A — a shared uniform would clobber it"
    );
}

// ---------------------------------------------------------------------------
// Progressive blur through the compositor
// ---------------------------------------------------------------------------

/// The centred white square under a `ProgressiveBlur` with the given ramp.
fn progressive_square(sigma: f32, ramp: BlurRamp) -> ClippedQuadGroup {
    square_group(Some(FilterChain::new(Filter::progressive_blur(
        sigma, ramp,
    ))))
}

/// Per row of `frame`, how many pixels of the left edge's ramp lie between
/// 10 % and 90 % of the way from the background to the element's interior,
/// read at `x = 40` on the channel where the two differ most: the width of the
/// edge, which a blur widens.
fn left_edge_width(frame: &Frame, y: u32) -> usize {
    let (outside, inside) = (frame.at(4, y), frame.at(40, y));
    let channel = (0..3)
        .max_by_key(|&c| outside[c].abs_diff(inside[c]))
        .unwrap_or(0);
    let (from, to) = (f32::from(outside[channel]), f32::from(inside[channel]));
    (4..40)
        .filter(|&x| {
            let t = (f32::from(frame.at(x, y)[channel]) - from) / (to - from);
            t > 0.1 && t < 0.9
        })
        .count()
}

/// Vertical and radial `BlurRamp` progressive blurs sharing one harness: a
/// vertical ramp widens a gradient square's edge row by row toward the blurred
/// end while keeping the sharp end untouched, and a radial ramp dissolves a
/// 4 × 4 checker outward from a sharp symmetric centre.
#[test]
#[ignore = "requires GPU backend"]
fn progressive_blur_vertical_and_radial_ramps() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    // 1. Vertical ramp over a yellow→blue gradient square.
    let [x, y, w, h] = SQ;
    let square = Quad::new()
        .at(x, y)
        .size(w, h)
        .corner_radii([6.0; 4])
        .gradient(Color::rgb(255, 217, 77), Color::rgb(51, 128, 255))
        .gradient_angle_degrees(90.0);
    let sharp = render(
        &mut harness,
        &[background_group(), plain(vec![square.clone()])],
    );
    let mut group = plain(vec![square]);
    group.filter = Some(FilterRegion::new(
        FilterChain::new(Filter::progressive_blur(SIGMA, BlurRamp::vertical())),
        SQ,
    ));
    let frame = render(&mut harness, &[background_group(), group]);
    frame.capture("layer_filter/progressive_blur_vertical");

    // The layer is the square padded by 3σ = 12 px; below the square the ramp
    // clamps to sharp, so nothing spreads there either.
    let background = linear_rgb(bg());
    frame.assert_stores(0, "the background below and around the square", |x, y| {
        let padded = (12..68).contains(&x) && (12..68).contains(&y);
        (!padded || y >= 56).then_some(background)
    });
    frame.assert_stores(2, "the sharp end and the lower interior", |x, y| {
        let sharp_end = (54..56).contains(&y) && (30..50).contains(&x);
        let interior = (36..54).contains(&y) && (36..44).contains(&x);
        (sharp_end || interior).then(|| sharp.linear(x, y))
    });

    let widths: Vec<usize> = (28..=52)
        .rev()
        .step_by(4)
        .map(|y| left_edge_width(&frame, y))
        .collect();
    assert!(
        widths.windows(2).all(|pair| pair[1] >= pair[0]) && widths[6] >= widths[0] + 6,
        "the left edge should widen from the bottom (y 52) to the top (y 28): {widths:?}"
    );

    // 2. Radial ramp over a 4 × 4 checker.
    let cells = || {
        let mut quads = Vec::new();
        for row in 0..4 {
            for col in 0..4 {
                if (row + col) % 2 == 0 {
                    quads.push(
                        Quad::new()
                            .at(SQ[0] + col as f32 * 8.0, SQ[1] + row as f32 * 8.0)
                            .size(8.0, 8.0)
                            .color(Color::WHITE),
                    );
                }
            }
        }
        quads
    };
    let sharp = render(&mut harness, &[background_group(), plain(cells())]);
    let mut group = plain(cells());
    group.filter = Some(FilterRegion::new(
        FilterChain::new(Filter::progressive_blur(
            SIGMA,
            BlurRamp::radial([0.5, 0.5], 0.15, 0.6),
        )),
        SQ,
    ));
    let frame = render(&mut harness, &[background_group(), group]);
    frame.capture("layer_filter/progressive_blur_radial");

    // Radii are fractions of the element's longer side: sharp within 0.15 × 32.
    let inner = 0.15 * SQ[2];
    let centre = [SQ[0] + SQ[2] / 2.0, SQ[1] + SQ[3] / 2.0];
    frame.assert_stores(1, "the sharp centre", |x, y| {
        let d = (x as f32 + 0.5 - centre[0]).hypot(y as f32 + 0.5 - centre[1]);
        (d < inner).then(|| sharp.linear(x, y))
    });

    // The checker and the ramp are both symmetric; a level of rounding may
    // differ between sums taken over mirrored taps.
    for (name, image_of) in [
        (
            "a half turn",
            (|x, y| (W - 1 - x, H - 1 - y)) as fn(u32, u32) -> (u32, u32),
        ),
        ("a transpose", |x, y| (y, x)),
    ] {
        frame.assert_stores(1, &format!("the frame under {name}"), |x, y| {
            let (mx, my) = image_of(x, y);
            Some(frame.linear(mx, my))
        });
    }

    // How far a cell's centre has moved from its own colour, by cell: the four
    // inner cells sit 5.7 px from the centre, the eight edge cells 12.6 px and
    // the four corners 17 px, so each class is blurred more than the last.
    let drift = |row: u32, col: u32| {
        let (x, y) = (28 + 8 * col, 28 + 8 * row);
        let (got, want) = (frame.linear(x, y), sharp.linear(x, y));
        (0..3).map(|c| (got[c] - want[c]).abs()).fold(0.0, f32::max)
    };
    for white in [true, false] {
        let class = |cells: &[(u32, u32)]| {
            cells
                .iter()
                .filter(|&&(r, c)| ((r + c) % 2 == 0) == white)
                .map(|&(r, c)| drift(r, c))
                .fold(0.0, f32::max)
        };
        let inner = class(&[(1, 1), (1, 2), (2, 1), (2, 2)]);
        let edge = class(&[
            (0, 1),
            (0, 2),
            (1, 0),
            (2, 0),
            (1, 3),
            (2, 3),
            (3, 1),
            (3, 2),
        ]);
        let corner = class(&[(0, 0), (0, 3), (3, 0), (3, 3)]);
        assert!(
            inner + 0.02 < edge && edge + 0.02 < corner,
            "{} cells should drift more toward the corners: inner {inner:.3}, edge {edge:.3}, \
             corner {corner:.3} (linear)",
            if white { "white" } else { "background" }
        );
    }
}

/// A filtered container wrapping multiple nested clipped cards (inner rounded
/// alpha mask + inner rectangular clip) and text labels at the same `z` must:
/// 1. Composite as ONE grayscale filter layer (every pixel neutral grey).
/// 2. Clip overflowing content to each card's inner clip/mask inside the RTT.
/// 3. Render every card's text visibly ON TOP of all opaque cards (never
///    buried under later member groups' quads).
/// 4. Reuse the layer cache on unchanged frames and invalidate when text edits.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn multi_group_filter_layer_preserves_inner_clips_and_text_over_cards() {
    use lumina::api::Shape;
    use lumina::layout::AlphaMaskRegion;

    const MW: u32 = 200;
    const MH: u32 = 120;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(MW, MH)).expect("harness");

    let layer_bounds = [0.0, 0.0, MW as f32, MH as f32];
    let region = FilterRegion::new(FilterChain::new(Filter::Grayscale(1.0)), layer_bounds)
        .with_ancestor_clip(None, None);

    let card1_box = [12.0, 12.0, 160.0, 44.0];
    let card2_box = [12.0, 64.0, 160.0, 44.0];

    let groups = || {
        // Group 0: outer saturated blue artboard background.
        let mut g0 = plain(vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(MW as f32, MH as f32)
                .color(Color::rgb(30, 80, 210)),
        ]);
        g0.filter = Some(region.clone());

        // Group 1: inner rounded alpha-masked dark red card + overflowing
        // bright green bar that must clip cleanly at x = 172.
        let mut g1 = plain(vec![
            Quad::new()
                .at(card1_box[0], card1_box[1])
                .z(0.0)
                .size(card1_box[2], card1_box[3])
                .color(Color::rgb(60, 15, 15)),
            Quad::new()
                .at(card1_box[0] + 130.0, card1_box[1] + 8.0)
                .z(0.0)
                .size(65.0, 28.0)
                .color(Color::rgb(40, 240, 60)),
        ]);
        g1.clip_rect = Some(card1_box);
        g1.alpha_mask = Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: card1_box,
            corner_radii: [8.0; 4],
            feather: 0.0,
        });
        g1.filter = Some(region.clone());

        // Group 2: second inner rectangular-clipped dark green card.
        let mut g2 = plain(vec![
            Quad::new()
                .at(card2_box[0], card2_box[1])
                .z(0.0)
                .size(card2_box[2], card2_box[3])
                .color(Color::rgb(15, 55, 25)),
        ]);
        g2.clip_rect = Some(card2_box);
        g2.filter = Some(region.clone());

        vec![g0, g1, g2]
    };

    let render_case = |h: &mut CompositorTestHarness, top_text: &str, bot_text: &str| {
        let mut t1 = label(top_text, 22.0, 14.0, Some(&region));
        t1.z_index = 0.0;
        t1.font_size = 24.0;
        t1.line_height = 28.0;
        t1.clip_bounds = Some(card1_box);

        let mut t2 = label(bot_text, 22.0, 66.0, Some(&region));
        t2.z_index = 0.0;
        t2.font_size = 24.0;
        t2.line_height = 28.0;
        t2.clip_bounds = Some(card2_box);

        h.compositor_mut().queue_positioned_text(vec![t1, t2]);
        h.render_clipped_groups(&groups(), CLEAR).expect("render")
    };

    let f1 = render_case(&mut harness, "TOP", "BOT");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "first multi-group filter frame misses once for the whole span"
    );

    // 1. Every pixel inside the grayscale-filtered container is neutral grey.
    for y in 0..MH {
        for x in 0..MW {
            let i = ((y * MW + x) * 4) as usize;
            let (r, g, b) = (f1[i], f1[i + 1], f1[i + 2]);
            let spread = r.max(g).max(b) - r.min(g).min(b);
            assert!(
                spread <= 2,
                "pixel ({x}, {y}) was not grayscale-filtered: ({r}, {g}, {b})"
            );
        }
    }

    // 2. The overflowing bright green bar inside card 1 must stay clipped
    //    inside card1_box (x <= 172): pixels at x = 185 must match the
    //    background at x = 185, y = 4, not the bright bar at x = 155, y = 34.
    let px = |buf: &[u8], x: u32, y: u32| buf[((y * MW + x) * 4) as usize];
    let bg_luma = px(&f1, 185, 4);
    let inside_bar_luma = px(&f1, 155, 34);
    let outside_clip_luma = px(&f1, 185, 34);
    assert!(
        inside_bar_luma > bg_luma + 40,
        "bar should be visibly bright inside card 1: inside={inside_bar_luma} vs bg={bg_luma}"
    );
    assert!(
        outside_clip_luma.abs_diff(bg_luma) <= 2,
        "overflowing bar must clip at card 1's inner clip/mask: outside={outside_clip_luma} vs bg={bg_luma}"
    );

    // 3. White text in BOTH card 1 and card 2 must render brightly ON TOP of
    //    the dark opaque cards (not buried under later member groups).
    let bright_pixels = |buf: &[u8], x0: u32, x1: u32, y0: u32, y1: u32| -> usize {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| px(buf, x, y)))
            .filter(|&l| l > 180)
            .count()
    };
    let card1_text_px = bright_pixels(&f1, 20, 120, 14, 52);
    let card2_text_px = bright_pixels(&f1, 20, 120, 66, 104);
    assert!(
        card1_text_px >= 40,
        "card 1 text must stay visible on top of later cards (got {card1_text_px} bright px)"
    );
    assert!(
        card2_text_px >= 40,
        "card 2 text must stay visible on top of card 2 (got {card2_text_px} bright px)"
    );

    // 4. Second identical frame hits the layer cache once; editing card 2's
    //    text misses and changes pixels.
    let f2 = render_case(&mut harness, "TOP", "BOT");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "unchanged multi-group filter layer hits cache"
    );
    assert_eq!(f1, f2);

    let f3 = render_case(&mut harness, "TOP", "NEW");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "editing text in any member group invalidates the span cache"
    );
    assert_ne!(f2, f3);
}
