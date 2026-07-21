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
fn compositor_max_backdrop_regions_none_when_uninitialized() {
    let compositor = Compositor::create_empty(800, 600, 1.0);
    assert!(compositor.max_backdrop_regions().is_none());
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
    let queued = &compositor.state.queued_text[0];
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
            x: 10.0,
            y: 20.0,
            z_index: 0.0,
            width: 200.0,
            height: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: [1.0, 0.5, 0.25, 1.0],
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
            scroll_container_key: None,
            filter_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: view2.id(),
            text: "Second line".to_string(),
            x: 10.0,
            y: 50.0,
            z_index: 0.0,
            width: 200.0,
            height: 30.0,
            font_size: 14.0,
            line_height: 18.0,
            color: [0.0, 1.0, 0.0, 0.8],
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
            scroll_container_key: None,
            filter_layer: None,
            view_key: None,
            edit_info: None,
            scalable: true,
        },
    ];

    compositor.queue_positioned_text(positioned_text.to_vec());

    assert_eq!(compositor.queued_text_count(), 2);

    let queued = &compositor.state.queued_text;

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

    compositor.queue_positioned_text(empty.to_vec());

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
        x: 100.0,
        y: 100.0,
        z_index: 0.0,
        width: 50.0,
        height: 20.0,
        font_size: 12.0,
        line_height: 15.0,
        color: [1.0; 4],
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
        scroll_container_key: None,
        filter_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }];

    compositor.queue_positioned_text(positioned_text.to_vec());

    // Should have both
    assert_eq!(compositor.queued_text_count(), 2);
    assert_eq!(compositor.state.queued_text[0].content, "Existing");
    assert_eq!(compositor.state.queued_text[1].content, "New");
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
        x: 10.0,
        y: 20.0,
        z_index: 1.0,
        width: 200.0,
        height: 30.0,
        font_size: 16.0,
        line_height: 20.0,
        color: [1.0, 1.0, 1.0, 1.0],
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
        scroll_container_key: None,
        filter_layer: None,
        view_key: None,
        edit_info: Some(edit_info.clone()),
        scalable: false,
    }];

    compositor.queue_positioned_text(positioned_text.to_vec());

    assert_eq!(compositor.queued_text_count(), 1);
    let queued = &compositor.state.queued_text[0];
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
        x: 10.0,
        y: 20.0,
        z_index: 0.0,
        width: 200.0,
        height: 30.0,
        font_size: 16.0,
        line_height: 20.0,
        color: [1.0, 1.0, 1.0, 1.0],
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
        scroll_container_key: None,
        filter_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }];

    compositor.queue_positioned_text(positioned_text.to_vec());

    assert_eq!(compositor.queued_text_count(), 1);
    assert!(compositor.state.queued_text[0].edit_info.is_none());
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
        x: 10.0,
        y: 20.0,
        z_index: 0.0,
        width: 200.0,
        height: 30.0,
        font_size: 16.0,
        line_height: 20.0,
        color: [1.0, 1.0, 1.0, 1.0],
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
        scroll_container_key: None,
        filter_layer: None,
        view_key: None,
        edit_info: Some(edit_info),
        scalable: false,
    }];

    compositor.queue_positioned_text(positioned_text.to_vec());

    let queued = &compositor.state.queued_text[0];
    let caret = queued.edit_info.as_ref().unwrap().caret.as_ref().unwrap();
    // Alpha should be preserved as 0.0 — the renderer checks this
    assert!((caret.color.a - 0.0).abs() < f32::EPSILON);
}

// --- Alpha mask coalescing tests ---

fn make_mask(bounds: [f32; 4], radii: [f32; 4], feather: f32) -> crate::layout::AlphaMaskRegion {
    crate::layout::AlphaMaskRegion {
        shape: crate::api::Shape::RoundedRect,
        bounds,
        corner_radii: radii,
        feather,
    }
}

#[test]
fn alpha_masks_match_identical() {
    let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    assert!(super::alpha_masks_match(&a, &b));
}

#[test]
fn alpha_masks_mismatch_bounds() {
    let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    let b = make_mask([10.0, 20.0, 200.0, 50.0], [5.0; 4], 1.0);
    assert!(!super::alpha_masks_match(&a, &b));
}

#[test]
fn alpha_masks_mismatch_radii() {
    let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    let b = make_mask([10.0, 20.0, 100.0, 50.0], [8.0, 5.0, 5.0, 5.0], 1.0);
    assert!(!super::alpha_masks_match(&a, &b));
}

#[test]
fn alpha_masks_mismatch_feather() {
    let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 2.0);
    assert!(!super::alpha_masks_match(&a, &b));
}

#[test]
fn alpha_masks_match_feather_within_epsilon() {
    let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0005);
    assert!(super::alpha_masks_match(&a, &b));
}

#[test]
fn alpha_masks_mismatch_shape() {
    let mut a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    a.shape = crate::api::Shape::Ellipse;
    let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
    assert!(!super::alpha_masks_match(&a, &b));
}

// ---------------------------------------------------------------------------
// Stratum boundary accumulator tests
// ---------------------------------------------------------------------------

use super::{QuadBackdropInfo, StratumBounds, compute_stratum_boundaries};

fn q(is_backdrop: bool, z: f32) -> QuadBackdropInfo {
    QuadBackdropInfo {
        is_backdrop,
        original_z: z,
    }
}

fn sb(start: u32, count: u32, region_sources: &[u32]) -> StratumBounds {
    StratumBounds {
        start,
        count,
        region_sources: region_sources.to_vec(),
    }
}

/// Zero backdrops → single stratum spanning all quads, no regions.
#[test]
fn strata_zero_backdrops() {
    let quads = [q(false, 1.0), q(false, 2.0), q(false, 3.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(strata, vec![sb(0, 3, &[])]);
}

/// One backdrop in the middle splits into two strata:
/// stratum 0 = content before backdrop (with the backdrop's region for the
/// blur composite), stratum 1 = backdrop quad + content after (no regions,
/// SDF draws on top).
#[test]
fn strata_one_backdrop_middle() {
    let quads = [q(false, 1.0), q(false, 2.0), q(true, 3.0), q(false, 4.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(strata, vec![sb(0, 2, &[2]), sb(2, 2, &[])]);
}

/// Two backdrops at the same z merge into one boundary.
#[test]
fn strata_two_backdrops_same_z() {
    let quads = [q(false, 1.0), q(true, 2.0), q(true, 2.0), q(false, 3.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 1, &[1, 2]), // content before, 2 merged regions
            sb(1, 3, &[]),     // both backdrops + trailing content
        ]
    );
}

/// Two backdrops at distinct z → three strata.
#[test]
fn strata_two_backdrops_distinct_z() {
    let quads = [
        q(false, 1.0),
        q(true, 2.0),
        q(false, 3.0),
        q(true, 4.0),
        q(false, 5.0),
    ];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 1, &[1]), // content before z=2 backdrop
            sb(1, 2, &[3]), // z=2 quad + middle content, z=4's region
            sb(3, 2, &[]),  // z=4 quad + trailing content
        ]
    );
}

/// First quad is a backdrop → stratum 0 has count=0 (empty content, blur runs
/// first), stratum 1 has the backdrop quad + following content.
#[test]
fn strata_backdrop_is_first_quad() {
    let quads = [q(true, 1.0), q(false, 2.0), q(false, 3.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 0, &[0]), // empty, 1 region
            sb(0, 3, &[]),  // backdrop + content
        ]
    );
}

/// Last quad is a backdrop → two strata.
#[test]
fn strata_backdrop_is_last_quad() {
    let quads = [q(false, 1.0), q(false, 2.0), q(true, 3.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 2, &[2]), // content before, 1 region
            sb(2, 1, &[]),  // backdrop quad only
        ]
    );
}

/// Every quad is a backdrop at distinct z → N+1 strata (empty first + one per quad).
#[test]
fn strata_every_quad_is_backdrop() {
    let quads = [q(true, 1.0), q(true, 2.0), q(true, 3.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 0, &[0]), // empty, z=1 region
            sb(0, 1, &[1]), // z=1 quad, z=2 region
            sb(1, 1, &[2]), // z=2 quad, z=3 region
            sb(2, 1, &[]),  // z=3 quad, no regions
        ]
    );
}

/// Empty group → single stratum with zero count.
#[test]
fn strata_empty_group() {
    let strata = compute_stratum_boundaries(&[]);
    assert_eq!(strata, vec![sb(0, 0, &[])]);
}

/// All backdrops at the same z → two strata: one with all regions, one with all quads.
#[test]
fn strata_all_backdrops_same_z() {
    let quads = [q(true, 1.0), q(true, 1.0), q(true, 1.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 0, &[0, 1, 2]), // empty, 3 merged regions
            sb(0, 3, &[]),        // all 3 backdrop quads
        ]
    );
}

/// Merged same-z backdrops need not be consecutive: a content quad tied at
/// the same z can sit between them in the z-sorted input. The region sources
/// must be the backdrop quads' indices — the interleaved content quad must
/// not appear. This is the case a count-based reconstruction ("the first N
/// quads of the next stratum") gets wrong.
#[test]
fn strata_interleaved_same_z_backdrops_attach_correct_sources() {
    let quads = [q(true, 5.0), q(false, 5.0), q(true, 5.0), q(false, 6.0)];
    let strata = compute_stratum_boundaries(&quads);
    assert_eq!(
        strata,
        vec![
            sb(0, 0, &[0, 2]), // both backdrops, NOT the content quad at 1
            sb(0, 4, &[]),     // everything renders in the merged stratum
        ]
    );
}

/// Structural invariants over every backdrop placement pattern of length 6
/// (z ascending with ties): strata tile `0..len` contiguously, every region
/// source is a backdrop quad, and stratum N's sources all lie inside stratum
/// N+1's range (the backdrop that closed N opens N+1). Production adds a
/// constant `group_start` to every `start`, which preserves all of these.
#[test]
fn strata_tile_input_and_sources_are_next_stratum_backdrops() {
    const LEN: usize = 6;
    for pattern in 0u32..(1 << LEN) {
        for z_step in [0.0, 1.0] {
            // z_step 0.0 makes every quad the same z (maximal merging);
            // 1.0 gives strictly ascending z (no merging).
            let quads: Vec<QuadBackdropInfo> = (0..LEN)
                .map(|i| q(pattern & (1 << i) != 0, i as f32 * z_step))
                .collect();
            let strata = compute_stratum_boundaries(&quads);

            let mut expected_start = 0u32;
            for (i, stratum) in strata.iter().enumerate() {
                assert_eq!(
                    stratum.start, expected_start,
                    "pattern {pattern:06b} z_step {z_step}: stratum {i} not contiguous"
                );
                expected_start += stratum.count;

                for &src in &stratum.region_sources {
                    assert!(
                        quads[src as usize].is_backdrop,
                        "pattern {pattern:06b} z_step {z_step}: source {src} is not a backdrop"
                    );
                    let next = &strata[i + 1];
                    assert!(
                        (next.start..next.start + next.count).contains(&src),
                        "pattern {pattern:06b} z_step {z_step}: source {src} outside next stratum"
                    );
                }
            }
            assert_eq!(
                expected_start,
                quads.len() as u32,
                "pattern {pattern:06b} z_step {z_step}: strata do not cover the input"
            );
            assert!(
                strata.last().is_some_and(|s| s.region_sources.is_empty()),
                "pattern {pattern:06b} z_step {z_step}: final stratum has regions"
            );
        }
    }
}

/// The rotation embedded in a `BackdropRegion` recovers the z-axis rotation
/// angle from the instance quaternion `(0, 0, sin θ/2, cos θ/2)`.
#[test]
fn build_backdrop_region_rotation_extraction() {
    use crate::backend::buffers::QuadInstance;

    for degrees in [0.0f32, 45.0, 90.0, 180.0] {
        let theta = degrees.to_radians();
        let quad = QuadInstance {
            rotation: [0.0, 0.0, (theta / 2.0).sin(), (theta / 2.0).cos()],
            ..QuadInstance::default()
        };
        let region = super::build_backdrop_region(
            &quad,
            None,
            crate::compositor::config::BackdropConfig::default(),
        );
        assert!(
            (region.rotation - theta).abs() < 1e-5,
            "{degrees}°: expected {theta}, got {}",
            region.rotation
        );
    }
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

    let config = HeadlessConfig::new(64, 64).force_software(true);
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
        ctx.render(&instances, wgpu::Color::BLACK);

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

    let config = HeadlessConfig::new(WIN_W, WIN_H).force_software(true);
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
    ctx.render(&instances, wgpu::Color::BLACK);

    let device = ctx.device().clone();
    let queue = ctx.queue().clone();

    let full_readback = TextureReadback::new(&device, WIN_W, WIN_H);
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
    let uniforms_offset = resources
        .sdf_pipeline
        .write_frame_uniforms(&queue, &uniforms);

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
        pass.set_bind_group(
            2,
            resources.sdf_pipeline.frame_uniforms_bind_group(),
            &[uniforms_offset],
        );
        pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
        pass.set_vertex_buffer(1, resources.background_buffer.slice());
        pass.draw(0..6, 0..resources.background_buffer.len() as u32);
    }
    let window_readback = TextureReadback::new(&device, VW, VH);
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
