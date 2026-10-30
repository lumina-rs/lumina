//! Scalable text on every flat path, against the clipped path, which has
//! drawn it scalable since it gained the lane. Needs `text-sdf`: without it
//! scalable text draws raster, and these would compare raster with raster.

use super::{CARD, CLEAR, H, SLATE, W, WHITE, assert_same, context};
use crate::common::frame::Frame;
use crate::common::zorder::{Fill, Layer, Scene, label, mask};
use lumina::api::{Color, Quad, Style};
use lumina::backend::buffers::{QuadInstance, RenderLayer};
use lumina::compositor::{BackdropConfig, BackdropRegion, FeedbackConfig};
use lumina::layout::{ClippedQuadGroup, PositionedText};
use lumina::testing::CompositorTestHarness;

/// The card as a quad, for the clipped path and the Quad API.
fn card_quad() -> Quad {
    Quad::new()
        .at(CARD.rect[0], CARD.rect[1])
        .size(CARD.rect[2], CARD.rect[3])
        .z(CARD.z)
        .with_style(Style::new().background(CARD.color))
}

fn scalable_label(scalable: bool) -> PositionedText {
    PositionedText {
        scalable,
        ..label("Scalable", [20.0, 20.0, 200.0, 40.0], 28.0, 2.0, WHITE)
    }
}

/// Scalable text on the card through the clipped path, which has drawn it
/// scalable since it gained the lane: the reference for every flat path.
fn scalable_on_the_clipped_path() -> Frame {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    harness
        .compositor_mut()
        .queue_positioned_text(vec![scalable_label(true)]);
    let groups = [ClippedQuadGroup {
        quads: vec![card_quad()],
        ..ClippedQuadGroup::default()
    }];
    Frame::new(
        harness
            .render_clipped_groups(&groups, CLEAR)
            .expect("the clipped frame renders"),
        W,
        H,
    )
}

/// Scalable text draws scalable on every flat path: render_instances,
/// render_to_view and a feedback frame (the first, which draws its content
/// alone) each store the bytes the clipped path stores for it, and the same
/// label drawn raster stores others, so the comparison is not of raster with
/// raster. The flat path had no scalable lane and drew it raster.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_draws_scalable_on_every_flat_path() {
    let clipped = scalable_on_the_clipped_path();
    clipped.capture("text_lanes/scalable");

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let card = card_quad().to_instance(harness.compositor_mut());
    let mut by_instances = |label| {
        harness.compositor_mut().queue_positioned_text(vec![label]);
        Frame::new(
            harness
                .render_simple(&[card], CLEAR)
                .expect("the frame renders"),
            W,
            H,
        )
    };
    let raster = by_instances(scalable_label(false));
    let scalable = by_instances(scalable_label(true));
    assert!(
        raster.pixels != clipped.pixels,
        "the label drawn raster differs from it drawn scalable"
    );
    assert_same("scalable_by_instances", &clipped, &scalable);

    let mut ctx = context();
    let card = card_quad().to_instance(ctx.compositor_mut());
    ctx.compositor_mut()
        .queue_positioned_text(vec![scalable_label(true)]);
    ctx.render(&[card], CLEAR).expect("the frame renders");
    let to_view = Frame::new(ctx.read_pixels().expect("read back"), W, H);
    assert_same("scalable_to_view", &clipped, &to_view);

    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback_and_text(W, H))
        .expect("feedback harness");
    harness
        .enable_feedback(FeedbackConfig::default())
        .expect("feedback");
    let card = card_quad().to_instance(harness.compositor_mut());
    harness
        .compositor_mut()
        .queue_positioned_text(vec![scalable_label(true)]);
    let feedback = Frame::new(
        harness
            .render_feedback_frame(&[card], CLEAR)
            .expect("the feedback frame renders"),
        W,
        H,
    );
    assert_same("scalable_feedback", &clipped, &feedback);
}

/// A backdrop region beside scalable text leaves the text as the frame
/// without the region draws it: the blurred path stores the same bytes
/// outside the region, and a region that falls back to its solid colour
/// draws as that quad would, everywhere.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_draws_scalable_beside_a_backdrop() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let card = card_quad().to_instance(harness.compositor_mut());
    let region_at = |config| BackdropRegion::new(170.0, 10.0, 60.0, 60.0, config);
    let blurred = region_at(BackdropConfig::frosted_glass());
    let solid = region_at(
        BackdropConfig::frosted_glass().with_reduced_transparency(Some(Color::rgb(230, 230, 235))),
    );

    let queue_label = |harness: &mut CompositorTestHarness| {
        harness
            .compositor_mut()
            .queue_positioned_text(vec![scalable_label(true)])
    };
    queue_label(&mut harness);
    let without = Frame::new(
        harness.render_simple(&[card], CLEAR).expect("plain frame"),
        W,
        H,
    );
    assert_same(
        "scalable_without_backdrop",
        &scalable_on_the_clipped_path(),
        &without,
    );

    queue_label(&mut harness);
    let beside = Frame::new(
        harness
            .render_with_backdrop(&[card], &[blurred], &[], CLEAR)
            .expect("blurred frame"),
        W,
        H,
    );
    beside.capture("text_lanes/scalable_beside_backdrop");
    let (rx, ry, rw, rh) = blurred.bounds();
    let outside = |x: u32, y: u32| {
        let (x, y) = (x as f32, y as f32);
        !(x >= rx && x < rx + rw && y >= ry && y < ry + rh)
    };
    let differing = without
        .coordinates()
        .filter(|&(x, y)| outside(x, y) && without.at(x, y) != beside.at(x, y))
        .count();
    assert_eq!(
        differing, 0,
        "outside the blurred region the frame is the frame without it"
    );

    queue_label(&mut harness);
    let fallback = Frame::new(
        harness
            .render_with_backdrop(&[card], &[solid], &[], CLEAR)
            .expect("fallback frame"),
        W,
        H,
    );
    let fallback_quad = QuadInstance::new()
        .at(rx, ry)
        .size(rw, rh)
        .color(solid.config.solid_fallback(lumina::ColorScheme::Light))
        .layer(RenderLayer::Foreground);
    queue_label(&mut harness);
    let reference = Frame::new(
        harness
            .render_simple(&[card, fallback_quad], CLEAR)
            .expect("reference frame"),
        W,
        H,
    );
    assert_same("scalable_beside_solid_backdrop", &reference, &fallback);
}

/// A quad above scalable text draws over it: the frame is the label drawn
/// alone with the bar laid over it. The scalable lane draws in its batch's
/// place among the quads, not after them.
#[test]
#[ignore = "requires GPU backend"]
fn a_quad_above_scalable_text_draws_over_it() {
    let bar = Fill {
        rect: [10.0, 34.0, 220.0, 12.0],
        radius: 0.0,
        z: 3.0,
        color: Color::rgb(204, 51, 51),
    };
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let card = card_quad().to_instance(harness.compositor_mut());
    harness
        .compositor_mut()
        .queue_positioned_text(vec![scalable_label(true)]);
    let label_alone = Frame::new(
        harness.render_simple(&[card], CLEAR).expect("label alone"),
        W,
        H,
    );
    harness
        .compositor_mut()
        .queue_positioned_text(vec![scalable_label(true)]);
    let frame = Frame::new(
        harness
            .render_simple(&[card, bar.instance()], CLEAR)
            .expect("the frame renders"),
        W,
        H,
    );
    frame.capture("text_lanes/scalable_under_quad");
    let scene = Scene::new([0.0; 3], vec![Layer::image(&label_alone, 2.0), bar.layer()]);
    frame.assert_stores(0, "the bar over the scalable label", |x, y| scene.at(x, y));
}

/// A frame of scalable text alone clears to its clear colour first: every
/// pixel is the label's coverage of white over the ground, after a frame
/// that filled the target red, on render_instances and on render_to_view.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_alone_clears_the_frame() {
    let red = Fill {
        rect: [0.0, 0.0, W as f32, H as f32],
        radius: 0.0,
        z: 0.0,
        color: Color::rgb(255, 0, 0),
    };
    let label = scalable_label(true);
    let mut ctx = context();
    let coverage = mask(&mut ctx, &label);
    let ground = [SLATE.r as f32, SLATE.g as f32, SLATE.b as f32];
    let scene = Scene::new(ground, vec![Layer::text(&coverage, 2.0, WHITE)]);
    let check = |name: &str, frame: Frame| {
        frame.capture(&format!("text_lanes/scalable_alone_{name}"));
        frame.assert_stores(2, "the label over the clear colour", |x, y| scene.at(x, y));
    };

    ctx.render(&[red.instance()], CLEAR).expect("red frame");
    ctx.compositor_mut()
        .queue_positioned_text(vec![label.clone()]);
    ctx.render(&[], SLATE).expect("the frame renders");
    check(
        "to_view",
        Frame::new(ctx.read_pixels().expect("read back"), W, H),
    );

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    harness
        .render_simple(&[red.instance()], CLEAR)
        .expect("red frame");
    harness.compositor_mut().queue_positioned_text(vec![label]);
    check(
        "by_instances",
        Frame::new(
            harness
                .render_simple(&[], SLATE)
                .expect("the frame renders"),
            W,
            H,
        ),
    );
}
