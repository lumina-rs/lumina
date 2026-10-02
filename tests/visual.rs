//! Golden image tests for visual regression testing.
//!
//! This module consolidates all visual/golden image tests into a single test binary
//! to reduce compilation overhead. Tests are organized into submodules by category.
//!
//! ## Running Tests
//!
//! ```bash
//! # Run all golden image tests (requires GPU)
//! cargo test --features testing --test visual -- --ignored
//!
//! # Update golden baselines
//! UPDATE_GOLDEN=1 cargo test --features testing --test visual -- --ignored
//!
//! # Run specific category
//! cargo test --features testing --test visual simple -- --ignored
//! cargo test --features testing --test visual backdrop -- --ignored
//! cargo test --features testing --test visual gradients -- --ignored
//! ```
//!
//! ## Golden Image Location
//!
//! Baseline images are stored in `tests/golden/` subdirectories:
//! - `tests/golden/simple/` - Basic quad rendering
//! - `tests/golden/backdrop/` - Blur and backdrop effects
//! - `tests/golden/gradients/` - Gradient rendering
//! - `tests/golden/accessibility/` - Accessibility fallbacks
//! - `tests/golden/edge_cases/` - Edge case handling
//! - `tests/golden/shapes/` - Shape primitives (ellipse, triangles, polygons, lines)
//! - `tests/golden/optical/` - Optical material effects (specular, inset, presets)
//! - `tests/golden/interactive/` - Interactive states (hover, focus, pressed, etc.)
//! - `tests/golden/vibrant_text/` - Vibrant (backdrop-adaptive) text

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

#[path = "visual/blend_space.rs"]
mod blend_space;

#[path = "visual/rtt_transform.rs"]
mod rtt_transform;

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

#[path = "visual/text_outline.rs"]
mod text_outline;

#[path = "visual/type_ramp.rs"]
mod type_ramp;

#[path = "visual/starter.rs"]
mod starter;

#[path = "visual/scalable_text.rs"]
mod scalable_text;

#[path = "visual/scalable_view_text.rs"]
mod scalable_view_text;

#[path = "visual/feedback.rs"]
mod feedback;

#[path = "visual/shapes.rs"]
mod shapes;

#[path = "visual/perspective.rs"]
mod perspective;

#[path = "visual/optical.rs"]
mod optical;

#[path = "visual/interactive_states.rs"]
mod interactive_states;

#[path = "visual/multi_viewtree.rs"]
mod multi_viewtree;

#[path = "visual/vibrant_text.rs"]
mod vibrant_text;

#[path = "visual/backdrop_text.rs"]
mod backdrop_text;

#[path = "visual/glass_comparison.rs"]
mod glass_comparison;

#[path = "visual/animations.rs"]
mod animations;

#[path = "visual/alpha_masks.rs"]
mod alpha_masks;

#[path = "visual/alpha_mask_multi_phase.rs"]
mod alpha_mask_multi_phase;

#[path = "visual/overflow_clip.rs"]
mod overflow_clip;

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

#[path = "visual/measured_glass.rs"]
mod measured_glass;

#[path = "visual/text_snapping.rs"]
mod text_snapping;
