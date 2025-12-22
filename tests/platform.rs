//! Platform-specific integration tests.
//!
//! This module contains tests for platform-specific functionality
//! like DRM/KMS on Linux, input handling, etc.
//!
//! ## Running Tests
//!
//! ```bash
//! # Run all platform tests (Linux-only tests require Linux)
//! cargo test --features testing,platform-drm --test platform
//!
//! # Run hardware-specific tests
//! cargo test --features testing,platform-drm --test platform -- --ignored
//! ```

mod common;

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
#[path = "platform/linux.rs"]
mod linux;
