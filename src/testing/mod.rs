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
//! - [`GoldenTest`]: Golden image comparison utility
//! - [`TestSceneBuilder`]: Factory for creating common test scenes
//! - [`BlurQualityAnalyzer`]: Blur quality analysis (halo detection, etc.)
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
mod golden;
mod harness;
#[cfg(test)]
mod no_text_parity_tests;
mod scene_builder;

pub use blur_quality::{BlurQualityAnalyzer, HaloDetectionResult, check_for_dark_halo};
pub use compositor_harness::{CompositorHarnessError, CompositorTestHarness};
pub use golden::{
    BaselineProvenance, ComparisonResult, GoldenTest, GoldenTestError, compute_ssim,
    update_golden_requested,
};
pub use harness::{HarnessError, HeadlessTestHarness};
pub use scene_builder::TestSceneBuilder;
