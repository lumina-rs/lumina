//! Test utilities for GPU rendering.
//!
//! This module provides infrastructure for headless rendering tests
//! and golden image comparison. Only available in tests.

mod golden;
mod harness;

pub use golden::{ComparisonResult, GoldenTest, GoldenTestError};
pub use harness::HeadlessTestHarness;
