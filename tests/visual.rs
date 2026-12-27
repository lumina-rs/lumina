//! Visual tests: rendered output checked by pixel assertions and same-run
//! reftests (`lumina::testing::compare_renders`), with each scene handed to
//! review (`lumina::testing::capture`).
//!
//! All visual tests share one binary to keep compilation down; submodules
//! are by category.
//!
//! ```bash
//! # Run them (requires a GPU)
//! cargo test --features testing --test visual -- --ignored
//!
//! # One category
//! cargo test --features testing --test visual accessibility -- --ignored
//!
//! # Every scene the branch moved, against its merge-base, side by side
//! scripts/review_renders.sh
//! ```

mod common;

#[path = "visual/simple.rs"]
mod simple;

#[path = "visual/box_shadow.rs"]
mod box_shadow;

#[path = "visual/output_filter.rs"]
mod output_filter;

#[path = "visual/premultiplied_blur.rs"]
mod premultiplied_blur;

#[path = "visual/premult_composite.rs"]
mod premult_composite;

#[path = "visual/premult_color_matrix.rs"]
mod premult_color_matrix;

#[path = "visual/premult_drop_shadow.rs"]
mod premult_drop_shadow;

#[path = "visual/font_fallback.rs"]
mod font_fallback;

#[path = "visual/gel.rs"]
mod gel;

#[path = "visual/z_order.rs"]
mod z_order;

#[path = "visual/clipped_layer_overlay.rs"]
mod clipped_layer_overlay;

#[path = "visual/backdrop.rs"]
mod backdrop;

#[path = "visual/backdrop_polygon_clip.rs"]
mod backdrop_polygon_clip;

#[path = "visual/blend_space.rs"]
mod blend_space;

#[path = "visual/blend_modes.rs"]
mod blend_modes;

#[path = "visual/raster_image.rs"]
mod raster_image;

#[path = "visual/accessibility.rs"]
mod accessibility;

#[path = "visual/gradients.rs"]
mod gradients;

#[path = "visual/edge_cases.rs"]
mod edge_cases;

#[path = "visual/text.rs"]
mod text;

#[path = "visual/color_emoji.rs"]
mod color_emoji;

#[path = "visual/styled_spans.rs"]
mod styled_spans;

#[path = "visual/text_outline.rs"]
mod text_outline;

#[path = "visual/text_dilation.rs"]
mod text_dilation;

#[path = "visual/text_paper.rs"]
mod text_paper;

#[path = "visual/large_text.rs"]
mod large_text;

#[path = "visual/type_ramp.rs"]
mod type_ramp;

#[path = "visual/scalable_view_text.rs"]
mod scalable_view_text;

#[path = "visual/scalable_styled_text.rs"]
mod scalable_styled_text;

#[path = "visual/feedback.rs"]
mod feedback;

#[path = "visual/shapes.rs"]
mod shapes;

#[path = "visual/perspective.rs"]
mod perspective;

#[path = "visual/optical.rs"]
mod optical;

#[path = "visual/material_lengths_hidpi.rs"]
mod material_lengths_hidpi;

#[path = "visual/material_rim.rs"]
mod material_rim;

#[path = "visual/interactive_states.rs"]
mod interactive_states;

#[path = "visual/multi_viewtree.rs"]
mod multi_viewtree;

#[path = "visual/vibrant_text.rs"]
mod vibrant_text;

#[path = "visual/backdrop_text.rs"]
mod backdrop_text;

#[path = "visual/animations.rs"]
mod animations;

#[path = "visual/alpha_masks.rs"]
mod alpha_masks;

#[path = "visual/alpha_mask_multi_phase.rs"]
mod alpha_mask_multi_phase;

#[path = "visual/overflow_clip.rs"]
mod overflow_clip;

#[path = "visual/overflow_clip_corner_radius.rs"]
mod overflow_clip_corner_radius;

#[path = "visual/corner_radius.rs"]
mod corner_radius;

#[path = "visual/sdf_compute.rs"]
mod sdf_compute;

#[path = "visual/sdf_vs_alpha_mask_aa.rs"]
mod sdf_vs_alpha_mask_aa;

#[path = "visual/interior_fill.rs"]
mod interior_fill;

#[path = "visual/clipped_backdrop.rs"]
mod clipped_backdrop;

#[path = "visual/clipped_backdrop_stencil.rs"]
mod clipped_backdrop_stencil;

#[path = "visual/clipped_backdrop_alpha_mask.rs"]
mod clipped_backdrop_alpha_mask;

#[path = "visual/clipped_backdrop_scroll.rs"]
mod clipped_backdrop_scroll;

#[path = "visual/clipped_backdrop_nested.rs"]
mod clipped_backdrop_nested;

#[path = "visual/clipped_backdrop_overlay.rs"]
mod clipped_backdrop_overlay;

#[path = "visual/magnifier.rs"]
mod magnifier;

#[path = "visual/clipped_backdrop_cascade_groups.rs"]
mod clipped_backdrop_cascade_groups;

#[path = "visual/filter_space.rs"]
mod filter_space;

#[path = "visual/layer_filter.rs"]
mod layer_filter;

#[path = "visual/mip_pyramid.rs"]
mod mip_pyramid;

#[path = "visual/backdrop_progressive.rs"]
mod backdrop_progressive;

#[path = "visual/blur_plan.rs"]
mod blur_plan;

#[path = "visual/grid.rs"]
mod grid;

#[path = "visual/border_coverage.rs"]
mod border_coverage;

#[path = "visual/border_gradient.rs"]
mod border_gradient;

#[path = "visual/css_borders.rs"]
mod css_borders;

#[path = "visual/shape_coverage.rs"]
mod shape_coverage;

#[path = "visual/adaptive_clip_mask.rs"]
mod adaptive_clip_mask;

#[path = "visual/transform_origin.rs"]
mod transform_origin;

#[path = "visual/filter_over_backdrop.rs"]
mod filter_over_backdrop;

#[path = "visual/scroll_timeline.rs"]
mod scroll_timeline;

#[cfg(feature = "hdr")]
#[path = "visual/bloom.rs"]
mod bloom;

#[cfg(feature = "hdr")]
#[path = "visual/hdr10.rs"]
mod hdr10;

#[path = "visual/text_snapping.rs"]
mod text_snapping;

#[path = "visual/antialiasing.rs"]
mod antialiasing;

#[path = "visual/rtl.rs"]
mod rtl;

#[path = "visual/content_fit.rs"]
mod content_fit;

#[path = "visual/display_p3.rs"]
mod display_p3;

#[path = "visual/vector_paths.rs"]
mod vector_paths;

/// Records the GPU this run renders on beside the renders a review collects,
/// so a review reuses earlier renders only when the same renderer drew them.
#[test]
#[ignore = "requires GPU backend"]
fn review_records_the_renderer() {
    if lumina::testing::render_dir().is_none() {
        return;
    }
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(1, 1))).expect("context");
    lumina::testing::record_renderer(ctx.adapter_info()).expect("record");
}
