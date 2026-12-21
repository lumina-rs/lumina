//! Default-feature integration test harness.
//!
//! Grouped into one binary so `cargo test` links these suites once instead of
//! linking a separate executable per file. Filter by module name:
//! `cargo test --test integration <module_name>`.

#[cfg(not(target_arch = "wasm32"))]
#[path = "integration/app_loop_headless.rs"]
mod app_loop_headless;
#[path = "integration/complexity_budgets.rs"]
mod complexity_budgets;
#[path = "integration/design_lint.rs"]
mod design_lint;
#[cfg(not(target_arch = "wasm32"))]
#[path = "integration/fuzz_corpus_replay.rs"]
mod fuzz_corpus_replay;
#[path = "integration/patch_subtree_orphan_repro.rs"]
mod patch_subtree_orphan_repro;
#[cfg(not(target_arch = "wasm32"))]
#[path = "integration/proptest_view_tree.rs"]
mod proptest_view_tree;
#[cfg(all(feature = "macros", not(target_arch = "wasm32")))]
#[path = "integration/reactive_composition.rs"]
mod reactive_composition;
#[path = "integration/surface_lifecycle.rs"]
mod surface_lifecycle;
