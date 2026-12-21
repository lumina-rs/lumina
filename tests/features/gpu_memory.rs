//! GPU allocation-churn and lazy-target regression tests.
//!
//! Uses [`lumina::backend::gpu_allocation_stats`] (counters on every buffer and
//! texture created through `backend::allocate`) together with
//! [`HeadlessFrame::submit`] (no readback staging buffer) to catch:
//! - Eager flat-path `RenderTargetManager::scene` allocation on clipped apps
//! - Per-frame GPU buffer or texture allocations during continuous animations
//!   (spinners, rounded `overflow: hidden` clips, layer filters, backdrop blur)
//!
//! Every test runs in CI on Lavapipe (`--run-ignored only`) and locally on
//! Metal/Vulkan/DX12. A process-wide mutex serializes `gpu_allocation_stats()`
//! deltas when multiple tests run in one binary (`cargo test --test features`).

use std::sync::Mutex;

use lumina::api::{
    Color, ContinuousAnimation, Filter, Overflow, Position, Radius, Shape, Style, View,
};
use lumina::backend::gpu_allocation_stats;
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext};

const CLEAR: wgpu::Color = wgpu::Color::BLACK;

/// Serializes `gpu_allocation_stats()` snapshots within a single test binary.
static ALLOC_LOCK: Mutex<()> = Mutex::new(());

fn layout_tree(ctx: &mut HeadlessContext, width: f32, height: f32, root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("view tree");
    match ctx.compositor_mut().text_renderer_mut() {
        Some(measurer) => tree.compute_layout_with_text(width, height, measurer),
        None => tree.compute_layout(width, height),
    }
    .expect("layout");
    tree
}

fn submit_clipped_frame(ctx: &mut HeadlessContext, tree: &ViewTree, time: f64) {
    ctx.frame(CLEAR)
        .time(time)
        .animated_clipped_view_tree(tree, 0.0)
        .submit()
        .expect("submit clipped frame");
}

#[test]
#[ignore = "requires GPU backend"]
fn clipped_4k_startup_leaves_flat_scene_unallocated_and_has_zero_steady_churn() {
    let _guard = ALLOC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(3840, 2160)
            .scale_factor(2.0)
            .with_text(),
    ))
    .expect("4K headless context");

    let root = View::new()
        .style(
            Style::new()
                .width(1920.0)
                .height(1080.0)
                .background(Color::srgb(0.08, 0.09, 0.12))
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(48.0)
                        .top(48.0)
                        .width(420.0)
                        .height(120.0)
                        .corner_radius(Radius::Px(12.0))
                        .background(Color::srgb(0.15, 0.18, 0.24)),
                )
                .child(
                    View::new()
                        .text("Lumina 4K clipped steady-state check")
                        .font_size(18.0)
                        .text_color(Color::WHITE),
                ),
        );
    let tree = layout_tree(&mut ctx, 1920.0, 1080.0, root);

    // Warmup frame allocates clipped scene target + text atlas on first use.
    submit_clipped_frame(&mut ctx, &tree, 0.0);
    assert!(
        ctx.compositor()
            .render_targets()
            .expect("render targets")
            .scene()
            .is_none(),
        "clipped-path 4K app must never allocate the flat-path scene target"
    );

    // Steady-state frame must allocate zero GPU buffers and zero GPU textures.
    let before = gpu_allocation_stats();
    submit_clipped_frame(&mut ctx, &tree, 1.0 / 60.0);
    let delta = gpu_allocation_stats().delta_since(before);
    assert_eq!(
        (delta.buffers_created, delta.textures_created),
        (0, 0),
        "steady-state 4K clipped frame allocated GPU resources: {delta:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn clipped_animated_spinner_allocates_zero_gpu_resources_per_frame() {
    let _guard = ALLOC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(800, 600).with_text(),
    ))
    .expect("headless context");

    let root = View::new()
        .style(
            Style::new()
                .width(800.0)
                .height(600.0)
                .background(Color::srgb(0.1, 0.1, 0.14))
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new()
                .key("spinner")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(120.0)
                        .top(120.0)
                        .width(36.0)
                        .height(36.0)
                        .corner_radius(Radius::Px(18.0))
                        .background(Color::srgb(0.25, 0.65, 0.98)),
                )
                .animate(ContinuousAnimation::Rotate(1.0)),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(180.0)
                        .top(128.0)
                        .width(240.0)
                        .height(24.0),
                )
                .text("Running workflow...")
                .font_size(14.0)
                .text_color(Color::WHITE),
        );
    let tree = layout_tree(&mut ctx, 800.0, 600.0, root);

    // Warm up pipelines, uniform pools, and staging belt.
    for frame in 0..2 {
        submit_clipped_frame(&mut ctx, &tree, frame as f64 / 60.0);
    }

    let before = gpu_allocation_stats();
    for frame in 2..14 {
        submit_clipped_frame(&mut ctx, &tree, frame as f64 / 60.0);
    }
    let delta = gpu_allocation_stats().delta_since(before);
    assert_eq!(
        (delta.buffers_created, delta.textures_created),
        (0, 0),
        "animated spinner allocated GPU resources across 12 frames: {delta:?}"
    );
    assert!(
        ctx.compositor()
            .render_targets()
            .expect("render targets")
            .scene()
            .is_none(),
        "clipped spinner path must leave flat-path scene target unallocated"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn rounded_overflow_mask_and_layer_filter_allocate_zero_gpu_resources_per_frame() {
    let _guard = ALLOC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(640, 480)))
        .expect("headless context");

    let root = View::new()
        .style(
            Style::new()
                .width(640.0)
                .height(480.0)
                .background(Color::srgb(0.08, 0.08, 0.1))
                .overflow(Overflow::Hidden),
        )
        // Non-rect shape clip (exercises TextureMask -> MaskedBlitPipeline::encode_pooled)
        .child(
            View::new()
                .key("masked-card")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(32.0)
                        .top(32.0)
                        .width(180.0)
                        .height(140.0)
                        .shape(Shape::Ellipse)
                        .corner_radius(Radius::Px(24.0))
                        .background(Color::srgb(0.18, 0.22, 0.3))
                        .overflow(Overflow::Hidden),
                )
                .child(
                    View::new()
                        .key("masked-spinner")
                        .style(
                            Style::new()
                                .position(Position::Absolute)
                                .left(40.0)
                                .top(30.0)
                                .width(80.0)
                                .height(80.0)
                                .corner_radius(Radius::Px(10.0))
                                .background(Color::srgb(0.95, 0.45, 0.2)),
                        )
                        .animate(ContinuousAnimation::Rotate(1.2)),
                ),
        )
        // Filtered layer (exercises BlurPipeline + PremultCompositePipeline pooled uniforms)
        .child(
            View::new()
                .key("filtered-card")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(260.0)
                        .top(32.0)
                        .width(160.0)
                        .height(120.0)
                        .corner_radius(Radius::Px(14.0))
                        .background(Color::srgb(0.25, 0.55, 0.85))
                        .filter(Filter::Blur(3.0)),
                )
                .child(
                    View::new()
                        .key("filtered-spinner")
                        .style(
                            Style::new()
                                .position(Position::Absolute)
                                .left(50.0)
                                .top(35.0)
                                .width(50.0)
                                .height(50.0)
                                .background(Color::WHITE),
                        )
                        .animate(ContinuousAnimation::Rotate(0.8)),
                ),
        );
    let tree = layout_tree(&mut ctx, 640.0, 480.0, root);

    for frame in 0..2 {
        submit_clipped_frame(&mut ctx, &tree, frame as f64 / 60.0);
    }

    let before = gpu_allocation_stats();
    for frame in 2..12 {
        submit_clipped_frame(&mut ctx, &tree, frame as f64 / 60.0);
    }
    let delta = gpu_allocation_stats().delta_since(before);
    assert_eq!(
        (delta.buffers_created, delta.textures_created),
        (0, 0),
        "animated masked/filtered scene allocated GPU resources across 10 frames: {delta:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn backdrop_blur_animated_allocates_zero_gpu_resources_in_steady_state() {
    let _guard = ALLOC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(640, 480)))
        .expect("headless context");

    let root = View::new()
        .style(
            Style::new()
                .width(640.0)
                .height(480.0)
                .background(Color::srgb(0.1, 0.14, 0.22))
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new()
                .key("bg-spinner")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(140.0)
                        .top(120.0)
                        .width(160.0)
                        .height(160.0)
                        .corner_radius(Radius::Px(20.0))
                        .background(Color::srgb(0.95, 0.35, 0.45)),
                )
                .animate(ContinuousAnimation::Rotate(1.5)),
        )
        .child(
            View::new().key("glass-panel").style(
                Style::new()
                    .position(Position::Absolute)
                    .left(100.0)
                    .top(90.0)
                    .width(260.0)
                    .height(200.0)
                    .corner_radius(Radius::Px(16.0))
                    .background(Color::srgba(1.0, 1.0, 1.0, 0.14))
                    .backdrop(16.0),
            ),
        );
    let tree = layout_tree(&mut ctx, 640.0, 480.0, root);

    for frame in 0..2 {
        submit_clipped_frame(&mut ctx, &tree, frame as f64 / 60.0);
    }

    let before = gpu_allocation_stats();
    for frame in 2..12 {
        submit_clipped_frame(&mut ctx, &tree, frame as f64 / 60.0);
    }
    let delta = gpu_allocation_stats().delta_since(before);
    assert_eq!(
        (delta.buffers_created, delta.textures_created),
        (0, 0),
        "animated backdrop blur allocated GPU resources across 10 frames: {delta:?}"
    );
}
