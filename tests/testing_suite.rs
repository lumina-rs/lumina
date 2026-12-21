//! Integration tests requiring the `testing` feature (headless harness,
//! glass probe mirror, and GPU resource pooling).
//!
//! Grouped into one binary so `cargo test` links them once; `visual` and
//! `features` stay standalone for `scripts/review_renders.sh`.

mod common;

#[path = "testing_suite/glass_mirror.rs"]
mod glass_mirror;
#[path = "testing_suite/headless.rs"]
mod headless;
#[path = "testing_suite/performance.rs"]
mod performance;
