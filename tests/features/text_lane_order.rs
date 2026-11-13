//! A band's text draws in z order, whatever lane each line takes.
//!
//! The clipped path draws text in lanes, each its own pass: plain raster
//! glyphs, styled ones (shadows, outlines), scalable ones and vibrant ones.
//! Lines of one band at different z must still cover each other by z, as
//! they would were they one lane, and whatever order they were queued in:
//! in the main phase, in a scroll container's texture and in a filter
//! layer's.
//!
//! Each scene lays an upper line over a lower one, queued first. The
//! prediction is the scene drawn with the lower line alone, under the upper
//! line's coverage (the upper line drawn alone in white on black) in its
//! colour. The target blends in linear light and the tree states the
//! panel as each line's paper, so the upper line blends with the coverage
//! `math::text_blend` gives its ink on the panel.

use crate::common::frame::{Frame, linear_rgb, over};
use lumina::api::{Color, Filter, FilterChain, Space, View};
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext, Overflow};

const W: u32 = 320;
const H: u32 = 120;
const PANEL: Color = Color::rgb(46, 52, 64);
const LOWER_INK: Color = Color::rgb(235, 203, 139);
const UPPER_INK: Color = Color::rgb(136, 192, 208);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lane {
    Plain,
    Styled,
    Scalable,
    Vibrant,
}

/// Where the two lines live: each draws its text through another of the
/// clipped path's text passes.
#[derive(Clone, Copy, Debug)]
enum Holder {
    Main,
    Scroll,
    Filter,
}

#[derive(Clone, Copy)]
struct Line {
    lane: Lane,
    z: f32,
    ink: Color,
}

fn line(text: &str, line: Line, left: f32) -> View {
    let view = View::new()
        .with_style(move |s| {
            s.absolute()
                .left(left)
                .top(24.0)
                .width(240.0)
                .height(56.0)
                .z_index(line.z)
                .text_color(line.ink)
        })
        .text(text)
        .font_size(44.0);
    match line.lane {
        Lane::Plain => view,
        Lane::Styled => view.text_shadow(Color::rgb(20, 20, 20), [4.0, 4.0]),
        Lane::Scalable => view.text_scalable(),
        Lane::Vibrant => view.text_vibrant_auto(),
    }
}

/// `lines` over a panel of `panel` in `holder`, on a root of `panel`.
fn tree(holder: Holder, panel: Color, lines: Vec<View>) -> ViewTree {
    let content = View::new()
        .with_style(move |s| s.width(280.0).height(100.0).background(panel))
        .children(lines);
    let held = match holder {
        Holder::Main => content,
        Holder::Scroll => View::new()
            .key("scroller")
            .with_style(|s| s.width(280.0).height(100.0).overflow(Overflow::Scroll))
            .child(content),
        Holder::Filter => View::new()
            .with_style(|s| {
                s.width(280.0)
                    .height(100.0)
                    .filter(FilterChain::new(Filter::Brightness(1.0)))
            })
            .child(content),
    };
    let root = View::new()
        .with_style(move |s| {
            s.width(W as f32)
                .height(H as f32)
                .padding(Space::Px(10.0))
                .background(panel)
        })
        .child(held);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

fn draw(ctx: &mut HeadlessContext, tree: &ViewTree) -> Frame {
    let pixels = ctx
        .frame(wgpu::Color::BLACK)
        .animated_clipped_view_tree(tree, 1.0)
        .render()
        .expect("frame renders");
    Frame::new(pixels, W, H)
}

fn context() -> HeadlessContext {
    let config = HeadlessConfig::new(W, H).with_vibrant_text();
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

/// Draws `lower` under `upper` in `holder`, the upper line queued first,
/// and checks the frame against the prediction.
fn upper_covers_lower(holder: Holder, lower: Lane, upper: Lane) {
    let lower = Line {
        lane: lower,
        z: 1.0,
        ink: LOWER_INK,
    };
    let upper = Line {
        lane: upper,
        z: 5.0,
        ink: UPPER_INK,
    };
    let mut ctx = context();
    let frame = draw(
        &mut ctx,
        &tree(
            holder,
            PANEL,
            vec![line("WAVE", upper, 30.0), line("MMMM", lower, 40.0)],
        ),
    );
    let name = format!(
        "text_lane_order/{holder:?}_{:?}_under_{:?}",
        lower.lane, upper.lane
    );
    frame.capture(&name);
    let alone = draw(
        &mut context(),
        &tree(holder, PANEL, vec![line("MMMM", lower, 40.0)]),
    );
    let empty = draw(&mut context(), &tree(holder, PANEL, Vec::new()));
    let lower_ink = alone
        .coordinates()
        .filter(|&(x, y)| alone.at(x, y) != empty.at(x, y))
        .count();
    assert!(lower_ink > 100, "{name}: the lower line never drew alone");
    let white = Line {
        ink: Color::WHITE,
        ..upper
    };
    let mask = draw(
        &mut context(),
        &tree(holder, Color::BLACK, vec![line("WAVE", white, 30.0)]),
    );
    let inked = mask
        .coordinates()
        .filter(|&(x, y)| mask.at(x, y)[0] == 255)
        .count();
    assert!(inked > 20, "{name}: the upper line never drew alone");

    // The upper line's coverage, read back from 8 bits, is off by up to half
    // a level; a filter layer stores its content once more before it
    // composites, which can add a level.
    let tolerance = match holder {
        Holder::Main | Holder::Scroll => 2,
        Holder::Filter => 3,
    };
    frame.assert_stores(tolerance, &name, |x, y| {
        // White on a black panel stores the blend of the encoded values,
        // which is the coverage itself.
        let coverage = f32::from(mask.at(x, y)[0]) / 255.0;
        let blended = lumina::math::text_blend::blended_coverage(
            coverage,
            linear_rgb(upper.ink),
            Some(linear_rgb(PANEL)),
        );
        Some(over(alone.linear(x, y), linear_rgb(upper.ink), blended))
    });
}

#[test]
#[ignore = "requires GPU backend"]
fn a_bands_text_draws_in_z_order_whatever_its_lanes() {
    let mut failures = Vec::new();
    for holder in [Holder::Main, Holder::Scroll, Holder::Filter] {
        for (lower, upper) in [
            (Lane::Plain, Lane::Plain),
            (Lane::Styled, Lane::Plain),
            (Lane::Scalable, Lane::Plain),
            (Lane::Vibrant, Lane::Plain),
            (Lane::Plain, Lane::Scalable),
        ] {
            // Vibrant text leaves a filter layer and draws above it
            // unfiltered, which the frame reports as a degradation.
            if let (Holder::Filter, Lane::Vibrant) = (holder, lower) {
                continue;
            }
            let case = std::panic::catch_unwind(|| upper_covers_lower(holder, lower, upper));
            if let Err(panic) = case {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .unwrap_or_else(|| format!("{holder:?} {lower:?} under {upper:?} panicked"));
                failures.push(message);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
