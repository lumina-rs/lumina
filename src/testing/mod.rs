//! Test utilities for GPU rendering.
//!
//! This module provides infrastructure for headless rendering tests and
//! compositor testing. Only available with the `testing` feature.
//!
//! # Overview
//!
//! - [`CompositorTestHarness`]: High-level harness for compositor features
//! - [`compare_renders`]: a reftest, two renders of one picture compared in
//!   the run that made them
//! - [`capture`]: collects a render for review when `LUMINA_RENDER_DIR` is
//!   set, and [`write_review_page`] shows what changed between two runs
//!   (`scripts/review_renders.sh` makes both and calls it)
//! - [`GoldenTest`]: stored-image comparison, which lumina's own tests no
//!   longer use; lumina-ui's still do
//! - [`TestSceneBuilder`]: Factory for creating common test scenes
//! - [`BlurQualityAnalyzer`]: Blur quality analysis (halo detection, etc.)
//! - [`Probe`], [`ProbeRenderer`], [`FitReport`]: the glass probe suite, its
//!   headless mirror and the CIEDE2000 fit report against reference frames
//!
//! # Example
//!
//! ```ignore
//! use lumina::testing::{CompositorTestHarness, TestSceneBuilder, capture};
//! use lumina::compositor::BackdropRegion;
//!
//! let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))?;
//! let scene = TestSceneBuilder::new(800, 600);
//! let (background, regions, foreground) = scene.backdrop_windows_scene();
//!
//! let clear = wgpu::Color::BLACK;
//! let frosted = harness.render_with_backdrop(&background, &regions, &foreground, clear)?;
//! let sharp = harness.render_with_backdrop(&background, &[], &foreground, clear)?;
//! // Assert what the frost changed inside the regions and left alone outside
//! // them, then pass the render on for review.
//! capture("backdrop_windows", &frosted, 800, 600)?;
//! ```

mod blur_quality;
mod compositor_harness;
mod fit_report;
mod golden;
#[cfg(test)]
mod no_text_parity_tests;
mod probe;
mod probe_render;
mod reftest;
mod review;
mod scene_builder;

pub use blur_quality::{BlurQualityAnalyzer, HaloDetectionResult, check_for_dark_halo};
pub use compositor_harness::{CompositorHarnessError, CompositorTestHarness};
pub use fit_report::{
    FitError, FitReport, FitRow, FitStats, Frame, compare_region, compare_region_excluding,
};
pub use golden::{
    BaselineProvenance, ComparisonResult, GoldenTest, GoldenTestError, compute_ssim,
    update_golden_requested,
};
pub use probe::{Probe, ProbeImage};
pub use probe_render::{ElementRect, PixelRect, ProbeGeometry, ProbeRenderError, ProbeRenderer};
pub use reftest::{Fuzz, RenderDiff, RenderMismatch, compare_renders};
pub use review::{
    CaptureError, RENDER_DIR_VAR, RENDERER_FILE, RenderReview, ReviewError, capture,
    record_renderer, render_dir, write_review_page,
};
pub use scene_builder::TestSceneBuilder;
