//! Tests for the Compositor.
//!
//! Separated from compositor.rs to keep the main module under 1500 lines.

use super::*;
use crate::compositor::config::BlurAlgorithm;

#[test]
fn compositor_create_empty_is_not_initialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(!compositor.is_initialized());
}

#[test]
fn compositor_create_empty_has_correct_size() {
    let compositor = Compositor::create_empty(1920, 1080, 1.0);
    assert_eq!(compositor.physical_size(), (1920, 1080));
    assert_eq!(compositor.logical_size(), (1920.0, 1080.0));
}

#[test]
fn cursor_smoothing_disabled_passes_raw_cursor_through() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(!compositor.cursor_smoothing_enabled());
    let cursor = crate::backend::CursorPosition::at(200.0, 100.0);
    let uniforms = compositor.frame_uniforms([800.0, 600.0], 0.0, Some(&cursor));
    assert_eq!((uniforms.cursor_x, uniforms.cursor_y), (200.0, 100.0));
}

#[test]
fn cursor_smoothing_lags_shader_cursor_behind_pointer_jump() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    compositor.enable_cursor_smoothing(crate::Transition::GENTLE);
    assert!(compositor.cursor_smoothing_enabled());

    let cursor = crate::backend::CursorPosition::at(0.0, 0.0);
    let settled = compositor.frame_uniforms([800.0, 600.0], 0.0, Some(&cursor));
    assert_eq!((settled.cursor_x, settled.cursor_y), (0.0, 0.0));

    // Pointer jumps 400px; one 60fps frame later the shader cursor has moved
    // toward it but not caught up — the highlight trails the pointer.
    cursor.update_with_pressure(400.0, 0.0, 0.5);
    let next = compositor.frame_uniforms([800.0, 600.0], 1.0 / 60.0, Some(&cursor));
    assert!(
        next.cursor_x > 0.0 && next.cursor_x < 400.0,
        "expected lag between 0 and 400, got {}",
        next.cursor_x
    );
    // Pressure is not smoothed; it passes through raw.
    assert_eq!(next.cursor_pressure, 0.5);

    // A second pass built in the same frame sees the identical position.
    let repeat = compositor.frame_uniforms([800.0, 600.0], 1.0 / 60.0, Some(&cursor));
    assert_eq!(next.cursor_x, repeat.cursor_x);

    // Disabling restores rigid tracking.
    compositor.disable_cursor_smoothing();
    let raw = compositor.frame_uniforms([800.0, 600.0], 2.0 / 60.0, Some(&cursor));
    assert_eq!(raw.cursor_x, 400.0);
}

#[test]
fn compositor_default_scale_factor() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!((compositor.scale_factor() - 1.0).abs() < 0.001);
}

#[test]
fn compositor_set_scale_factor() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    compositor.set_scale_factor(2.0);
    assert!((compositor.scale_factor() - 2.0).abs() < 0.001);
}

#[test]
fn compositor_scale_factor_clamps_to_positive() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    compositor.set_scale_factor(0.0);
    assert!(compositor.scale_factor() > 0.0);
    compositor.set_scale_factor(-1.0);
    assert!(compositor.scale_factor() > 0.0);
}

#[test]
fn compositor_backdrop_config_default() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.backdrop_enabled());
    assert_eq!(
        compositor.backdrop_config().algorithm,
        BlurAlgorithm::Kawase
    );
    assert!((compositor.backdrop_config().blur_radius - 10.0).abs() < 0.001);
    assert!(compositor.backdrop_config().filter_space.is_linear());
}

#[test]
fn compositor_toggle_backdrop() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    compositor.set_backdrop_enabled(false);
    assert!(!compositor.backdrop_enabled());
    compositor.set_backdrop_enabled(true);
    assert!(compositor.backdrop_enabled());
}

#[test]
fn compositor_device_queue_none_without_from_device() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.device().is_none());
    assert!(compositor.queue().is_none());
    assert!(!compositor.sdf_pipeline_ready());
}

#[test]
fn compositor_logical_size_with_scale_factor() {
    // Scale factor passed at construction
    let compositor = Compositor::create_empty(1920, 1080, 2.0);
    // Logical size should be physical / scale
    assert_eq!(compositor.logical_size(), (960.0, 540.0));
}

#[test]
fn compositor_scale_factor_at_construction() {
    let compositor = Compositor::create_empty(800, 600, 2.5);
    assert!((compositor.scale_factor() - 2.5).abs() < 0.001);
}

#[test]
fn compositor_scale_factor_clamped_at_construction() {
    // Negative and zero scale factors should be clamped
    let compositor = Compositor::create_empty(800, 600, -1.0);
    assert!(compositor.scale_factor() > 0.0);

    let compositor = Compositor::create_empty(800, 600, 0.0);
    assert!(compositor.scale_factor() > 0.0);
}

// ========================================================================
// Occlusion Culling Tests
// ========================================================================

#[test]
fn compositor_occlusion_culling_disabled_by_default() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(!compositor.occlusion_culling_enabled());
    assert!(compositor.occlusion_tracker().is_none());
}

#[test]
fn compositor_enable_occlusion_culling() {
    let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
    compositor.enable_occlusion_culling();

    assert!(compositor.occlusion_culling_enabled());
    assert!(compositor.occlusion_tracker().is_some());

    // Tracker should have correct viewport size
    let tracker = compositor.occlusion_tracker().unwrap();
    assert_eq!(tracker.viewport(), (1920.0, 1080.0));
}

#[test]
fn compositor_disable_occlusion_culling() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    compositor.enable_occlusion_culling();
    assert!(compositor.occlusion_culling_enabled());

    compositor.disable_occlusion_culling();
    assert!(!compositor.occlusion_culling_enabled());
    assert!(compositor.occlusion_tracker().is_none());
}

#[test]
fn compositor_is_layer_visible_without_culling() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    // Without culling enabled, all layers are visible
    let rect = crate::layout::Rect::new(0.0, 0.0, 100.0, 100.0);
    assert!(compositor.is_layer_visible(&rect, 0));
}

#[test]
fn compositor_is_layer_visible_with_occlusion() {
    use crate::compositor::OpaqueRegion;
    use crate::layout::Rect;

    let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
    compositor.enable_occlusion_culling();

    // Add fullscreen opaque window at z=10
    compositor
        .occlusion_tracker_mut()
        .unwrap()
        .add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));

    // Wallpaper at z=0 should be occluded
    let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    assert!(!compositor.is_layer_visible(&wallpaper, 0));

    // The window itself at z=10 should be visible
    let window = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    assert!(compositor.is_layer_visible(&window, 10));
}

#[test]
fn compositor_clear_occlusion() {
    use crate::compositor::OpaqueRegion;
    use crate::layout::Rect;

    let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
    compositor.enable_occlusion_culling();

    // Add opaque region
    compositor
        .occlusion_tracker_mut()
        .unwrap()
        .add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));
    let rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    assert!(!compositor.is_layer_visible(&rect, 0));

    // Clear and check again
    compositor.clear_occlusion();
    assert!(compositor.is_layer_visible(&rect, 0));
}

#[test]
fn compositor_clear_occlusion_noop_when_disabled() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    // Should not panic even when disabled
    compositor.clear_occlusion();
}

// ========================================================================
// Coordinate Conversion Tests
// ========================================================================

#[test]
fn compositor_to_logical() {
    let compositor = Compositor::create_empty(800, 600, 2.0);
    let (lx, ly) = compositor.to_logical(100.0, 200.0);
    assert!((lx - 50.0).abs() < 0.001);
    assert!((ly - 100.0).abs() < 0.001);
}

#[test]
fn compositor_to_logical_identity_at_scale_1() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    let (lx, ly) = compositor.to_logical(150.0, 300.0);
    assert!((lx - 150.0).abs() < 0.001);
    assert!((ly - 300.0).abs() < 0.001);
}

// ========================================================================
// Backdrop Config Tests
// ========================================================================

#[test]
fn compositor_set_backdrop_config() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    let config = BackdropConfig {
        blur_radius: 30.0,
        algorithm: BlurAlgorithm::DualFilter,
        filter_space: crate::backend::BlendSpace::Srgb,
        ..Default::default()
    };
    compositor.set_backdrop_config(config);

    assert!((compositor.backdrop_config().blur_radius - 30.0).abs() < 0.001);
    assert_eq!(
        compositor.backdrop_config().algorithm,
        BlurAlgorithm::DualFilter
    );
    assert!(!compositor.backdrop_config().filter_space.is_linear());
}

// ========================================================================
// Resource Access Tests
// ========================================================================

#[test]
fn compositor_render_targets_none_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.render_targets().is_none());
}

#[test]
#[ignore = "requires GPU backend"]
fn compositor_render_targets_stays_lazy_until_flat_scene_frame() {
    use crate::testing::CompositorTestHarness;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 150)).expect("create harness");
    let device = harness.device().clone();

    // Initialized compositor keeps flat-path RenderTargetManager unallocated.
    assert!(harness.compositor().render_targets().is_none());

    // Resizing while lazy updates tracked dimensions without allocating.
    harness
        .compositor_mut()
        .resize(&device, 240, 160)
        .expect("resize");
    assert!(harness.compositor().render_targets().is_none());

    // A flat-path backdrop frame allocates RenderTargetManager at the resized dimensions.
    let region = crate::compositor::BackdropRegion::default_at(20.0, 20.0, 80.0, 60.0);
    harness
        .render_with_backdrop(&[], &[region], &[], wgpu::Color::BLACK)
        .expect("backdrop frame allocates flat scene target");
    let targets = harness
        .compositor()
        .render_targets()
        .expect("flat render targets allocated");
    assert_eq!((targets.scene.width, targets.scene.height), (240, 160));
}

#[test]
fn compositor_max_backdrop_regions_none_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.max_backdrop_regions().is_none());
}

/// The reported capacity is the smaller of the blur pool's realized capacity
/// and the material pipeline's uniform slots. The pool buckets its texture
/// array to 4/8/16, so those two disagree for any request between buckets —
/// admitting regions on the pool's word alone would hand the composite pass
/// more regions than it has uniform slots for. A pipeline the first backdrop
/// frame builds after the pool is sized gets the budget, not the bucket.
#[test]
#[ignore = "requires GPU backend"]
fn compositor_region_capacity_is_the_lesser_of_pool_and_pipeline() {
    use crate::testing::CompositorTestHarness;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("create harness");
    let device = harness.device().clone();

    // 12 buckets the pool up to 16 while the pipeline gets exactly 12.
    harness
        .compositor_mut()
        .set_max_backdrop_regions(&device, 12)
        .expect("raise the budget");

    let resources = harness
        .compositor()
        .resources
        .as_ref()
        .expect("initialized");
    assert!(
        resources.region_blur_pool.is_none(),
        "blur pool stays unallocated until a frame actually blurs a backdrop region"
    );
    assert_eq!(harness.compositor().max_backdrop_regions(), Some(12));

    let region = crate::compositor::BackdropRegion::default_at(40.0, 40.0, 100.0, 80.0);
    harness
        .render_with_backdrop(&[], &[region], &[], wgpu::Color::BLACK)
        .expect("a backdrop frame builds the material pipeline and lazy blur pool");
    let resources = harness
        .compositor()
        .resources
        .as_ref()
        .expect("initialized");
    assert!(
        resources.region_blur_pool.as_ref().unwrap().capacity() >= 12,
        "pool should hold at least the requested capacity once allocated"
    );
    assert_eq!(harness.compositor().max_backdrop_regions(), Some(12));
}

#[test]
#[ignore = "requires GPU backend"]
fn idle_region_blur_pool_releases_after_idle_blur_pool_frames() {
    use crate::compositor::compositor::IDLE_BLUR_POOL_FRAMES;
    use crate::testing::CompositorTestHarness;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 150)).expect("create harness");
    assert!(
        harness
            .compositor()
            .resources
            .as_ref()
            .expect("initialized")
            .region_blur_pool
            .is_none(),
        "blur pool starts unallocated before any backdrop frame"
    );

    let region = crate::compositor::BackdropRegion::default_at(20.0, 20.0, 80.0, 60.0);
    harness
        .render_with_backdrop(&[], &[region], &[], wgpu::Color::BLACK)
        .expect("backdrop frame allocates pool lazily");
    assert!(
        harness
            .compositor()
            .resources
            .as_ref()
            .expect("initialized")
            .region_blur_pool
            .is_some()
    );

    // Pool stays warm up to IDLE_BLUR_POOL_FRAMES consecutive non-backdrop calls.
    for _ in 0..IDLE_BLUR_POOL_FRAMES {
        harness.compositor_mut().end_render_call();
    }
    assert!(
        harness
            .compositor()
            .resources
            .as_ref()
            .expect("initialized")
            .region_blur_pool
            .is_some(),
        "pool should stay warm within IDLE_BLUR_POOL_FRAMES"
    );

    // One call past IDLE_BLUR_POOL_FRAMES drops the pool.
    harness.compositor_mut().end_render_call();
    assert!(
        harness
            .compositor()
            .resources
            .as_ref()
            .expect("initialized")
            .region_blur_pool
            .is_none(),
        "pool should release once idle past IDLE_BLUR_POOL_FRAMES"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn idle_aux_targets_release_after_idle_aux_target_frames() {
    use crate::backend::render_targets::{DepthStencilBuffer, DepthStencilMode, RenderTarget};
    use crate::compositor::compositor::IDLE_AUX_TARGET_FRAMES;
    use crate::testing::CompositorTestHarness;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 150)).expect("create harness");
    let device = harness.device().clone();
    let format = harness
        .compositor()
        .resources
        .as_ref()
        .expect("initialized")
        .surface_format;

    // Populate both auxiliary full-viewport targets and mark them active on frame 0.
    {
        let resources = harness
            .compositor_mut()
            .resources
            .as_mut()
            .expect("initialized");
        resources.clip_stencil_buffer = Some(
            DepthStencilBuffer::new(
                &device,
                200,
                150,
                DepthStencilMode::StencilOnly,
                Some("Test Stencil"),
            )
            .expect("stencil"),
        );
        #[cfg(feature = "text")]
        {
            resources.text.vibrant_backdrop = Some(
                RenderTarget::new(&device, 200, 150, format, Some("Test Vibrant"))
                    .expect("vibrant"),
            );
        }
    }
    harness.compositor_mut().note_clip_stencil_used();
    #[cfg(feature = "text")]
    harness.compositor_mut().note_vibrant_backdrop_used();
    harness.compositor_mut().end_render_call();

    // Targets stay warm up to IDLE_AUX_TARGET_FRAMES consecutive idle calls.
    for _ in 0..IDLE_AUX_TARGET_FRAMES {
        harness.compositor_mut().end_render_call();
    }
    {
        let resources = harness
            .compositor()
            .resources
            .as_ref()
            .expect("initialized");
        assert!(
            resources.clip_stencil_buffer.is_some(),
            "clip_stencil_buffer should stay warm within IDLE_AUX_TARGET_FRAMES"
        );
        #[cfg(feature = "text")]
        assert!(
            resources.text.vibrant_backdrop.is_some(),
            "vibrant_backdrop should stay warm within IDLE_AUX_TARGET_FRAMES"
        );
    }

    // One call past IDLE_AUX_TARGET_FRAMES releases both targets.
    harness.compositor_mut().end_render_call();
    {
        let resources = harness
            .compositor()
            .resources
            .as_ref()
            .expect("initialized");
        assert!(
            resources.clip_stencil_buffer.is_none(),
            "clip_stencil_buffer should release once idle past IDLE_AUX_TARGET_FRAMES"
        );
        #[cfg(feature = "text")]
        assert!(
            resources.text.vibrant_backdrop.is_none(),
            "vibrant_backdrop should release once idle past IDLE_AUX_TARGET_FRAMES"
        );
    }
}

#[test]
fn compositor_text_pipeline_none_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.text_pipeline().is_none());
}

// ========================================================================
// Pipeline Status Tests
// ========================================================================

#[test]
fn compositor_initialized_pipelines_empty_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    let set = compositor.initialized_pipelines();
    assert!(set.is_empty());
}

#[test]
fn compositor_sdf_pipeline_not_ready_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(!compositor.sdf_pipeline_ready());
}

// ========================================================================
// Builder Tests
// ========================================================================

#[test]
fn compositor_builder_returns_builder() {
    let builder = Compositor::builder();
    // Builder should be usable (can set size)
    let _builder = builder.size(1920, 1080);
}

// ========================================================================
// Occlusion Culling Additional Tests
// ========================================================================

#[test]
fn compositor_enable_occlusion_culling_idempotent() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    compositor.enable_occlusion_culling();
    compositor.enable_occlusion_culling(); // Should not create another tracker
    assert!(compositor.occlusion_culling_enabled());
}

#[test]
fn compositor_occlusion_tracker_mut() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.occlusion_tracker_mut().is_none());

    compositor.enable_occlusion_culling();
    assert!(compositor.occlusion_tracker_mut().is_some());
}

// ========================================================================
// Logical/Physical Size Edge Cases
// ========================================================================

#[test]
fn compositor_logical_size_with_high_dpi() {
    let compositor = Compositor::create_empty(2880, 1800, 3.0);
    let (w, h) = compositor.logical_size();
    assert!((w - 960.0).abs() < 0.001);
    assert!((h - 600.0).abs() < 0.001);
}

#[test]
fn compositor_physical_size_unchanged_after_scale() {
    let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
    compositor.set_scale_factor(2.0);

    // Physical size should remain the same
    assert_eq!(compositor.physical_size(), (1920, 1080));

    // Logical size should change
    assert_eq!(compositor.logical_size(), (960.0, 540.0));
}

// ========================================================================
// High-Level Text API Tests
// ========================================================================

#[test]
fn compositor_has_text_support_false_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(!compositor.has_text_support());
}

#[cfg(feature = "text")]
#[test]
fn compositor_queued_text_count_initially_zero() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert_eq!(compositor.queued_text_count(), 0);
}

#[cfg(feature = "text")]
#[test]
fn compositor_text_queues_correctly() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);

    compositor.text("Hello").queue();
    assert_eq!(compositor.queued_text_count(), 1);

    compositor.text("World").queue();
    assert_eq!(compositor.queued_text_count(), 2);
}

#[cfg(feature = "text")]
#[test]
fn compositor_clear_text_queue() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);

    compositor.text("Test 1").queue();
    compositor.text("Test 2").queue();
    assert_eq!(compositor.queued_text_count(), 2);

    compositor.clear_text_queue();
    assert_eq!(compositor.queued_text_count(), 0);
}

#[cfg(feature = "text")]
#[test]
fn compositor_text_renderer_mut_none_when_not_enabled() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.text_renderer_mut().is_none());
}

#[cfg(feature = "text")]
#[test]
fn compositor_glyph_atlas_mut_none_when_not_enabled() {
    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.glyph_atlas_mut().is_none());
}

#[cfg(feature = "text")]
#[test]
fn compositor_text_with_all_builder_options() {
    use crate::api::Color;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);

    compositor
        .text("Styled text")
        .at(100.0, 200.0)
        .size(24.0)
        .line_height(30.0)
        .color(Color::linear(1.0, 0.5, 0.0, 0.9))
        .max_width(400.0)
        .queue();

    assert_eq!(compositor.queued_text_count(), 1);
    let queued = &compositor.state.text.queued_text[0];
    assert_eq!(queued.content, "Styled text");
    assert_eq!(queued.position, [100.0, 200.0]);
    assert_eq!(queued.font_size, 24.0);
    assert_eq!(queued.line_height, 30.0);
    assert_eq!(queued.color, Color::linear(1.0, 0.5, 0.0, 0.9));
    assert_eq!(queued.max_width, Some(400.0));
}

#[cfg(feature = "text")]
#[test]
fn compositor_queue_positioned_text() {
    use crate::api::Color;
    use crate::api::View;
    use crate::api::text_content::TextOverflow;
    use crate::layout::PositionedText;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);

    // Create views to get valid ViewIds
    let view1 = View::new();
    let view2 = View::new();

    let positioned_text = vec![
        PositionedText {
            view_id: view1.id(),
            text: "Hello World".to_string(),
            spans: Vec::new(),
            x: 10.0,
            y: 20.0,
            z_index: 0.0,
            width: 200.0,
            height: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: [1.0, 0.5, 0.25, 1.0],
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
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
            ..PositionedText::default()
        },
        PositionedText {
            view_id: view2.id(),
            text: "Second line".to_string(),
            spans: Vec::new(),
            x: 10.0,
            y: 50.0,
            z_index: 0.0,
            width: 200.0,
            height: 30.0,
            font_size: 14.0,
            line_height: 18.0,
            color: [0.0, 1.0, 0.0, 0.8],
            paper: None,
            overflow: TextOverflow::Ellipsis,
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
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: true,
            ..PositionedText::default()
        },
    ];

    compositor.queue_positioned_text(positioned_text);

    assert_eq!(compositor.queued_text_count(), 2);

    let queued = &compositor.state.text.queued_text;

    // First text item
    assert_eq!(queued[0].content, "Hello World");
    assert_eq!(queued[0].position, [10.0, 20.0]);
    assert_eq!(queued[0].font_size, 16.0);
    assert_eq!(queued[0].line_height, 20.0);
    assert_eq!(queued[0].color, Color::linear(1.0, 0.5, 0.25, 1.0));
    assert_eq!(queued[0].max_width, Some(200.0));
    assert!(!queued[0].scalable);

    // Second text item
    assert_eq!(queued[1].content, "Second line");
    assert_eq!(queued[1].position, [10.0, 50.0]);
    assert_eq!(queued[1].font_size, 14.0);
    assert_eq!(queued[1].line_height, 18.0);
    assert_eq!(queued[1].color, Color::linear(0.0, 1.0, 0.0, 0.8));
    assert_eq!(queued[1].max_width, Some(200.0));
    assert!(
        queued[1].scalable,
        "PositionedText::scalable must survive into QueuedText"
    );
}

#[cfg(feature = "text")]
#[test]
fn compositor_queue_positioned_text_empty() {
    use crate::layout::PositionedText;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    let empty: Vec<PositionedText> = vec![];

    compositor.queue_positioned_text(empty);

    assert_eq!(compositor.queued_text_count(), 0);
}

#[cfg(feature = "text")]
#[test]
fn compositor_queue_positioned_text_appends_to_existing() {
    use crate::api::View;
    use crate::api::text_content::TextOverflow;
    use crate::layout::PositionedText;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);

    // First queue some text via the builder API
    compositor.text("Existing").at(0.0, 0.0).queue();
    assert_eq!(compositor.queued_text_count(), 1);

    // Create a view to get a valid ViewId
    let view = View::new();

    // Then queue positioned text
    let positioned_text = vec![PositionedText {
        view_id: view.id(),
        text: "New".to_string(),
        spans: Vec::new(),
        x: 100.0,
        y: 100.0,
        z_index: 0.0,
        width: 50.0,
        height: 20.0,
        font_size: 12.0,
        line_height: 15.0,
        color: [1.0; 4],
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
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
        ..PositionedText::default()
    }];

    compositor.queue_positioned_text(positioned_text);

    // Should have both
    assert_eq!(compositor.queued_text_count(), 2);
    assert_eq!(compositor.state.text.queued_text[0].content, "Existing");
    assert_eq!(compositor.state.text.queued_text[1].content, "New");
}

// --- TextEditInfo propagation tests ---

#[cfg(feature = "text")]
#[test]
fn compositor_queue_positioned_text_with_edit_info() {
    use crate::api::Color;
    use crate::api::View;
    use crate::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo, TextOverflow};
    use crate::layout::PositionedText;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    let view = View::new();

    let edit_info = TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: 5,
            color: Color::srgb(0.0, 0.5, 1.0),
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 2.0,
        }),
        selection: Some(SelectionInfo {
            anchor: 2,
            active: 5,
            color: Color::srgba(0.0, 0.5, 1.0, 0.3),
        }),
    };

    let positioned_text = vec![PositionedText {
        view_id: view.id(),
        text: "Hello World".to_string(),
        spans: Vec::new(),
        x: 10.0,
        y: 20.0,
        z_index: 1.0,
        width: 200.0,
        height: 30.0,
        font_size: 16.0,
        line_height: 20.0,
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
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: Some(edit_info.clone()),
        scalable: false,
        ..PositionedText::default()
    }];

    compositor.queue_positioned_text(positioned_text);

    assert_eq!(compositor.queued_text_count(), 1);
    let queued = &compositor.state.text.queued_text[0];
    assert!(queued.edit_info.is_some());

    let ei = queued.edit_info.as_ref().unwrap();
    let caret = ei.caret.as_ref().unwrap();
    assert_eq!(caret.byte_offset, 5);
    assert!((caret.width - 2.0).abs() < f32::EPSILON);
    assert!((caret.corner_radius - 1.0).abs() < f32::EPSILON);
    assert!((caret.height_padding - 2.0).abs() < f32::EPSILON);

    let sel = ei.selection.as_ref().unwrap();
    assert_eq!(sel.anchor, 2);
    assert_eq!(sel.active, 5);
}

#[cfg(feature = "text")]
#[test]
fn compositor_queue_positioned_text_without_edit_info_is_none() {
    use crate::api::View;
    use crate::api::text_content::TextOverflow;
    use crate::layout::PositionedText;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    let view = View::new();

    let positioned_text = vec![PositionedText {
        view_id: view.id(),
        text: "Plain text".to_string(),
        spans: Vec::new(),
        x: 10.0,
        y: 20.0,
        z_index: 0.0,
        width: 200.0,
        height: 30.0,
        font_size: 16.0,
        line_height: 20.0,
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
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
        ..PositionedText::default()
    }];

    compositor.queue_positioned_text(positioned_text);

    assert_eq!(compositor.queued_text_count(), 1);
    assert!(compositor.state.text.queued_text[0].edit_info.is_none());
}

#[cfg(feature = "text")]
#[test]
fn compositor_edit_info_caret_zero_alpha_is_preserved() {
    use crate::api::Color;
    use crate::api::View;
    use crate::api::text_content::{CaretInfo, TextEditInfo, TextOverflow};
    use crate::layout::PositionedText;

    let mut compositor = Compositor::create_empty(800, 600, 1.0);
    let view = View::new();

    // Zero-alpha caret (cursor blink off state)
    let edit_info = TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: 3,
            color: Color::srgba(0.0, 0.5, 1.0, 0.0),
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 0.0,
        }),
        selection: None,
    };

    let positioned_text = vec![PositionedText {
        view_id: view.id(),
        text: "Test".to_string(),
        spans: Vec::new(),
        x: 10.0,
        y: 20.0,
        z_index: 0.0,
        width: 200.0,
        height: 30.0,
        font_size: 16.0,
        line_height: 20.0,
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
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: Some(edit_info),
        scalable: false,
        ..PositionedText::default()
    }];

    compositor.queue_positioned_text(positioned_text);

    let queued = &compositor.state.text.queued_text[0];
    let caret = queued.edit_info.as_ref().unwrap().caret.as_ref().unwrap();
    // Alpha should be preserved as 0.0 — the renderer checks this
    assert!((caret.color.alpha() - 0.0).abs() < f32::EPSILON);
}

/// Repeated direct-path renders with per-frame-unique appearances must not
/// accumulate style entries across frames. Before the per-frame style epoch,
/// the direct entry points never cleared the style dedup table, so animated
/// colors grew it without bound — the whole table re-uploaded every frame
/// and the bind group eventually exceeded wgpu's 128 MiB binding limit.
#[test]
fn styles_clear_per_frame_on_direct_path() {
    use crate::api::{Color, Quad};
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};

    let config = HeadlessConfig::new(64, 64).software();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");

    const QUADS: usize = 8;
    for frame in 0..3usize {
        // Every color is unique across all frames, so without a per-frame
        // clear the style table grows by QUADS entries each iteration.
        let instances: Vec<_> = (0..QUADS)
            .map(|i| {
                let t = (frame * QUADS + i) as f32 / (3 * QUADS) as f32;
                Quad::new()
                    .at(i as f32 * 8.0, 0.0)
                    .size(8.0, 8.0)
                    .background(Color::srgb(t, 0.5, 1.0 - t))
                    .to_instance(ctx.compositor_mut())
            })
            .collect();
        ctx.render(&instances, wgpu::Color::BLACK)
            .expect("frame renders");

        let styles_len = ctx
            .compositor_mut()
            .resources
            .as_ref()
            .expect("resources initialized")
            .styles
            .len();
        assert!(
            styles_len <= QUADS,
            "frame {frame}: style table holds {styles_len} entries for {QUADS} \
             unique styles — the per-frame style epoch is not clearing"
        );
    }
}

/// Validates the primitive the container-sized scroll RTT design builds on:
/// rendering the same content through frame uniforms `(viewport_offset O,
/// viewport_size V)` into a V-sized texture is exactly a crop at `O` of the
/// full-window render. One quad sits fully inside the crop window, one
/// crosses its edge (proving target-bounds clipping matches cropping).
#[test]
fn sdf_viewport_offset_is_crop_equivalent() {
    use crate::api::{Color, Quad};
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};
    use crate::backend::pipelines::SdfFrameUniforms;
    use crate::backend::readback::TextureReadback;

    const WIN_W: u32 = 200;
    const WIN_H: u32 = 152;
    const OX: u32 = 32;
    const OY: u32 = 24;
    const VW: u32 = 96;
    const VH: u32 = 64;

    let config = HeadlessConfig::new(WIN_W, WIN_H).software();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");

    let instances = {
        let comp = ctx.compositor_mut();
        vec![
            // Fully inside the crop window [32..128) × [24..88).
            Quad::new()
                .at(48.0, 40.0)
                .size(40.0, 24.0)
                .background(Color::srgb(0.8, 0.2, 0.2))
                .to_instance(comp),
            // Crosses the crop window's right and bottom edges.
            Quad::new()
                .at(100.0, 60.0)
                .size(60.0, 60.0)
                .background(Color::srgb(0.2, 0.4, 0.8))
                .to_instance(comp),
        ]
    };

    // Pass A: normal full-window render — this also uploads the frame's
    // instance buffer, which pass B replays.
    ctx.render(&instances, wgpu::Color::BLACK)
        .expect("frame renders");

    let device = ctx.device().clone();
    let queue = ctx.queue().clone();

    let full_readback = TextureReadback::new(&device, WIN_W, WIN_H).expect("readback");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("crop-equivalence full readback"),
    });
    full_readback.copy_texture_to_buffer(&mut encoder, &ctx.render_target().texture);
    queue.submit(std::iter::once(encoder.finish()));
    let full = full_readback
        .read_pixels_blocking(&device)
        .expect("read full render");

    // Pass B: replay the same uploaded instances into a V-sized texture whose
    // frame uniforms view the window through (origin O, viewport V).
    let format = ctx.render_target().format;
    let window_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("crop-equivalence window target"),
        size: wgpu::Extent3d {
            width: VW,
            height: VH,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let window_view = window_texture.create_view(&wgpu::TextureViewDescriptor::default());

    let comp = ctx.compositor_mut();
    let resources = comp.resources.as_ref().expect("compositor initialized");
    assert_eq!(
        resources.background_buffer.len(),
        2,
        "precondition: both quads routed through the background buffer"
    );

    let mut uniforms = SdfFrameUniforms::without_cursor([VW as f32, VH as f32], 0.0);
    uniforms.viewport_offset = [OX as f32, OY as f32];
    let frame_bind_group = resources
        .sdf_pipeline
        .create_frame_bind_group(&device, &uniforms, None);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("crop-equivalence offset render"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("crop-equivalence offset pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &window_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(resources.sdf_pipeline.pipeline());
        pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
        pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
        pass.set_bind_group(2, &frame_bind_group, &[]);
        pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
        resources
            .background_buffer
            .draw(&mut pass, 0..resources.background_buffer.len() as u32);
    }
    let window_readback = TextureReadback::new(&device, VW, VH).expect("readback");
    window_readback.copy_texture_to_buffer(&mut encoder, &window_texture);
    queue.submit(std::iter::once(encoder.finish()));
    let window = window_readback
        .read_pixels_blocking(&device)
        .expect("read offset render");

    // The offset render must equal the full render cropped at O, byte for
    // byte — same pixel density, same sample positions, same SDF math.
    let full_stride = (WIN_W * 4) as usize;
    let win_stride = (VW * 4) as usize;
    for y in 0..VH as usize {
        let full_row_start = (OY as usize + y) * full_stride + (OX as usize) * 4;
        let full_row = &full[full_row_start..full_row_start + win_stride];
        let win_row = &window[y * win_stride..(y + 1) * win_stride];
        assert_eq!(
            full_row, win_row,
            "row {y}: offset render must be a crop of the full render"
        );
    }
}

/// A cached scroll container under a lifted quad cuts the main phase in two
/// with no text in the scene, and the quad draws in the second band. The
/// visual suite holds this scene too but needs the `text` feature to build;
/// here it also runs without it, where the second band once had no entry in
/// the text plan.
#[test]
#[ignore = "requires GPU backend"]
fn lifted_quad_covers_a_cached_container_in_a_scene_without_text() {
    use crate::api::{Color, Quad, Style};
    use crate::layout::{ClippedQuadGroup, ScrollContainerInfo};
    use crate::testing::CompositorTestHarness;

    const W: u32 = 200;
    const H: u32 = 100;
    /// The container's right half, where the cover overlaps it.
    const OVERLAP_X: std::ops::Range<u32> = 84..156;

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    let quad = |x: f32, w: f32, z: f32, color: Color| Quad {
        position: [x, 0.0, z],
        size: [w, H as f32],
        style: Style::new().background(color),
        render_layer: Default::default(),
        camera: None,
    };
    let groups = [
        ClippedQuadGroup {
            quads: vec![quad(0.0, W as f32, 0.0, Color::rgb(10, 10, 10))],
            ..Default::default()
        },
        ClippedQuadGroup {
            clip_rect: Some([0.0, 0.0, 160.0, H as f32]),
            quads: vec![quad(0.0, 160.0, 0.0, Color::rgb(220, 30, 30))],
            scroll_container_key: Some(std::sync::Arc::from("scroller")),
            ..Default::default()
        },
        ClippedQuadGroup {
            quads: vec![quad(80.0, 100.0, 1.0, Color::rgb(30, 200, 30))],
            ..Default::default()
        },
    ];
    let containers = [ScrollContainerInfo {
        key: "scroller".to_string(),
        bounds: [0.0, 0.0, 160.0, H as f32],
        clip: [0.0, 0.0, 160.0, H as f32],
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
        clip_rounded_rect: None,
        nested_filters: 0,
        call_order: 0,
    }];

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &containers, true)
        .expect("render the container scene");

    // Flat fills well inside every edge: the cover's green, not the
    // container's red, at each pixel. The margins are wide of any GPU's
    // rounding of these colours.
    for y in 4..(H - 4) {
        for x in OVERLAP_X {
            let at = ((y * W + x) * 4) as usize;
            let (r, g, b) = (pixels[at], pixels[at + 1], pixels[at + 2]);
            assert!(
                g > 150 && r < 80 && b < 80,
                "({x}, {y}) should be the cover's green over the container, got ({r}, {g}, {b})"
            );
        }
    }
}

/// A sharp-cornered (`corner_radius == 0`) `Material::glass` panel flush with
/// the left edge of a rounded alpha-masked parent (e.g. a shell sidebar inside
/// a rounded artboard) must stay strictly within its own bounds.
///
/// Previously two bugs compounded here: `region_physical_bounds` expanded the
/// composite scissor by `displacement_padding` (59.5px for `EdgeBand`) while
/// `material.wgsl::clip_mask_alpha` skipped SDF clipping when `max_radius == 0`,
/// and `RttCoordinateTransform::pixel_rect_to_target` clamped negative x to 0
/// without trimming width — leaking the sidebar ~119px past its right edge.
#[test]
#[ignore = "requires GPU backend"]
fn sharp_corner_glass_panel_inside_rounded_alpha_mask_does_not_overreach() {
    use crate::api::{Color, ColorScheme, Quad, Radius, Shape, Style};
    use crate::backend::materials::{GlassVariant, Material};
    use crate::layout::{AlphaMaskRegion, ClippedQuadGroup};
    use crate::testing::CompositorTestHarness;

    const W: u32 = 360;
    const H: u32 = 160;
    const ART_X: f32 = 40.0;
    const ART_Y: f32 = 20.0;
    const ART_W: f32 = 280.0;
    const ART_H: f32 = 120.0;
    const SIDEBAR_W: f32 = 80.0;

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let bg_color = Color::hex(0x0E0E13);

    let artboard_mask = AlphaMaskRegion {
        shape: Shape::RoundedRect,
        bounds: [ART_X, ART_Y, ART_W, ART_H],
        corner_radii: [12.0; 4],
        feather: 0.0,
    };

    let groups = [
        // Outer pasteboard
        ClippedQuadGroup {
            quads: vec![Quad {
                position: [0.0, 0.0, 0.0],
                size: [W as f32, H as f32],
                style: Style::new().background(Color::hex(0x09090D)),
                render_layer: Default::default(),
                camera: None,
            }],
            ..Default::default()
        },
        // Artboard content: background + sharp-cornered glass sidebar at x = ART_X..ART_X+SIDEBAR_W
        ClippedQuadGroup {
            clip_rect: Some([ART_X, ART_Y, ART_W, ART_H]),
            alpha_mask: Some(artboard_mask),
            quads: vec![
                Quad {
                    position: [ART_X, ART_Y, 1.0],
                    size: [ART_W, ART_H],
                    style: Style::new().background(bg_color),
                    render_layer: Default::default(),
                    camera: None,
                },
                Quad {
                    position: [ART_X, ART_Y, 2.0],
                    size: [SIDEBAR_W, ART_H],
                    style: Style::new()
                        .corner_radius(Radius::Px(0.0))
                        .background(Color::TRANSPARENT)
                        .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
                    render_layer: Default::default(),
                    camera: None,
                },
            ],
            ..Default::default()
        },
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("render sharp glass inside alpha mask");

    let px = |x: u32, y: u32| {
        let o = ((y * W + x) * 4) as usize;
        (pixels[o], pixels[o + 1], pixels[o + 2])
    };

    let mid_y = (ART_Y + ART_H * 0.5) as u32;
    let inside = px((ART_X + SIDEBAR_W * 0.5) as u32, mid_y);
    let far_bg = px((ART_X + ART_W - 12.0) as u32, mid_y);
    assert!(
        (inside.0 as i32 - far_bg.0 as i32).abs() > 8,
        "glass sidebar should visibly render inside its bounds: inside={inside:?}, bg={far_bg:?}"
    );

    // Every pixel past the sidebar's right edge (ART_X + SIDEBAR_W = 120) must
    // match the plain artboard background, not leaked glass.
    for x in ((ART_X + SIDEBAR_W) as u32 + 2)..((ART_X + ART_W) as u32 - 4) {
        let got = px(x, mid_y);
        assert!(
            (got.0 as i32 - far_bg.0 as i32).abs() <= 2
                && (got.1 as i32 - far_bg.1 as i32).abs() <= 2
                && (got.2 as i32 - far_bg.2 as i32).abs() <= 2,
            "glass sidebar overreached past x={} at ({x}, {mid_y}): got {got:?}, expected bg {far_bg:?}",
            (ART_X + SIDEBAR_W) as u32
        );
    }
}
