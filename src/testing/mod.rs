//! Test utilities for GPU rendering.
//!
//! This module provides infrastructure for headless rendering tests,
//! golden image comparison, and compositor testing. Only available
//! with the `testing` feature.
//!
//! # Overview
//!
//! - [`HeadlessTestHarness`]: Low-level harness for basic SDF quad rendering
//! - [`CompositorTestHarness`]: High-level harness for compositor features
//! - [`compare_renders`]: a reftest, two renders of one picture compared in
//!   the run that made them
//! - [`capture`]: collects a render for review when `LUMINA_RENDER_DIR` is
//!   set (`scripts/review_renders.sh` compares two runs)
//! - [`GoldenTest`]: stored-image comparison, being retired family by family
//! - [`TestSceneBuilder`]: Factory for creating common test scenes
//! - [`BlurQualityAnalyzer`]: Blur quality analysis (halo detection, etc.)
//! - [`Probe`], [`ProbeRenderer`], [`FitReport`]: the glass probe suite, its
//!   headless mirror and the CIEDE2000 fit report against reference frames
//!
//! # Example
//!
//! ```ignore
//! use lumina::testing::{CompositorTestHarness, TestSceneBuilder};
//! use lumina::compositor::BackdropRegion;
//!
//! // Create test harness
//! let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))?;
//!
//! // Build a test scene
//! let scene = TestSceneBuilder::new(800, 600);
//! let (background, regions, foreground) = scene.backdrop_windows_scene();
//!
//! // Render and compare to golden
//! let result = harness.render_backdrop_and_compare(
//!     "backdrop_windows",
//!     &background,
//!     &regions,
//!     &foreground,
//!     wgpu::Color::BLACK,
//! )?;
//!
//! assert!(result.matches, "Visual regression: {:.2}% different", result.diff_percentage());
//! ```

mod blur_quality;
mod compositor_harness;
mod fit_report;
mod golden;
mod harness;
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
pub use harness::{HarnessError, HeadlessTestHarness};
pub use probe::{Probe, ProbeImage};
pub use probe_render::{ElementRect, PixelRect, ProbeGeometry, ProbeRenderError, ProbeRenderer};
pub use reftest::{Fuzz, RenderDiff, RenderMismatch, compare_renders};
pub use review::{
    CaptureError, RENDER_DIR_VAR, RENDERER_FILE, capture, record_renderer, render_dir,
};
pub use scene_builder::TestSceneBuilder;
