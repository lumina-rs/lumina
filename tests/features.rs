//! Feature integration tests.
//!
//! This module consolidates feature-specific integration tests that don't
//! require visual comparison (golden images), but do require GPU backend.
//!
//! ## Running Tests
//!
//! ```bash
//! # Run all feature tests
//! cargo test --features testing --test features
//!
//! # Run GPU-requiring tests
//! cargo test --features testing --test features -- --ignored
//!
//! # Run specific category
//! cargo test --features testing --test features blur -- --ignored
//! cargo test --features testing --test features damage
//! ```

mod common;

#[path = "features/blur.rs"]
mod blur;

#[path = "features/damage.rs"]
mod damage;

#[path = "features/stencil.rs"]
mod stencil;

#[path = "features/texture.rs"]
mod texture;

#[path = "features/vibrancy.rs"]
mod vibrancy;

#[path = "features/frame_api.rs"]
mod frame_api;

#[path = "features/text_quad_z_ordering.rs"]
mod text_quad_z_ordering;

#[path = "features/text_lanes.rs"]
mod text_lanes;

#[path = "features/rtt.rs"]
mod rtt;

#[path = "features/clipped_overlay_z_order.rs"]
mod clipped_overlay_z_order;

#[path = "features/content_layer_cache.rs"]
mod content_layer_cache;

#[path = "features/stencil_nonstencil_interleave.rs"]
mod stencil_nonstencil_interleave;

#[path = "features/edit_decorations.rs"]
mod edit_decorations;

#[path = "features/screen_transition.rs"]
mod screen_transition;

#[path = "features/shared_element.rs"]
mod shared_element;

#[path = "features/presence.rs"]
mod presence;

#[path = "features/text_clip.rs"]
mod text_clip;

#[path = "features/fade_layers.rs"]
mod fade_layers;

#[path = "features/foreign_texture.rs"]
mod foreign_texture;

#[path = "features/gpu_canvas.rs"]
mod gpu_canvas;

#[path = "features/flat_clipped_parity.rs"]
mod flat_clipped_parity;

#[path = "features/filter_identity.rs"]
mod filter_identity;

#[path = "features/layer_pool.rs"]
mod layer_pool;

#[path = "features/layer_origin.rs"]
mod layer_origin;

#[path = "features/ink_overflow.rs"]
mod ink_overflow;

#[path = "features/fidelity.rs"]
mod fidelity;

#[path = "features/pass_uniforms.rs"]
mod pass_uniforms;

#[path = "features/frame_text.rs"]
mod frame_text;

#[path = "features/glyph_atlas.rs"]
mod glyph_atlas;

#[path = "features/text_caches.rs"]
mod text_caches;

#[path = "features/text_sizes.rs"]
mod text_sizes;

#[path = "features/text_dilation.rs"]
mod text_dilation;

#[path = "features/text_hinting.rs"]
mod text_hinting;

#[path = "features/text_lane_order.rs"]
mod text_lane_order;

#[path = "features/material_table.rs"]
mod material_table;
#[path = "features/polygon_table.rs"]
mod polygon_table;

#[path = "features/device_ceilings.rs"]
mod device_ceilings;

#[path = "features/pipelines_on_first_use.rs"]
mod pipelines_on_first_use;

#[path = "features/gpu_memory.rs"]
mod gpu_memory;

#[path = "features/transparent_window.rs"]
mod transparent_window;

#[path = "features/host_embedded.rs"]
mod host_embedded;

#[path = "features/texture_mask.rs"]
mod texture_mask;

#[path = "features/nested_and_view_masks.rs"]
mod nested_and_view_masks;
