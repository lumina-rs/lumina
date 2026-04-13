//! Integration tests for stencil-based blur optimization.
//!
//! These tests verify that the stencil-enabled blur pipelines correctly
//! limit blur processing to marked regions.

use lumina::backend::pipelines::StencilCompare;

// =============================================================================
// Non-GPU Tests
// =============================================================================

/// Test that StencilCompare converts to correct wgpu functions
#[test]
fn stencil_compare_to_wgpu() {
    assert_eq!(
        StencilCompare::Always.to_wgpu(),
        wgpu::CompareFunction::Always
    );
    assert_eq!(
        StencilCompare::Never.to_wgpu(),
        wgpu::CompareFunction::Never
    );
    assert_eq!(
        StencilCompare::Equal.to_wgpu(),
        wgpu::CompareFunction::Equal
    );
    assert_eq!(
        StencilCompare::NotEqual.to_wgpu(),
        wgpu::CompareFunction::NotEqual
    );
    assert_eq!(StencilCompare::Less.to_wgpu(), wgpu::CompareFunction::Less);
    assert_eq!(
        StencilCompare::LessEqual.to_wgpu(),
        wgpu::CompareFunction::LessEqual
    );
    assert_eq!(
        StencilCompare::Greater.to_wgpu(),
        wgpu::CompareFunction::Greater
    );
    assert_eq!(
        StencilCompare::GreaterEqual.to_wgpu(),
        wgpu::CompareFunction::GreaterEqual
    );
}

/// Test StencilCompare default
#[test]
fn stencil_compare_default() {
    let compare = StencilCompare::default();
    assert_eq!(compare, StencilCompare::Always);
}

// =============================================================================
// GPU Tests - Pipeline Creation
// =============================================================================

/// Test that KawaseStencilPipeline can be created
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn kawase_stencil_pipeline_creation() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::pipelines::KawasePipeline;

    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let kawase = KawasePipeline::new(ctx.device(), wgpu::TextureFormat::Bgra8Unorm);
    let stencil = kawase.create_stencil_variant(
        ctx.device(),
        wgpu::TextureFormat::Bgra8Unorm,
        StencilCompare::Equal,
    );

    assert_eq!(stencil.compare(), StencilCompare::Equal);
}

/// Test that BlurStencilPipeline can be created
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blur_stencil_pipeline_creation() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::pipelines::BlurPipeline;

    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let blur = BlurPipeline::new(ctx.device(), wgpu::TextureFormat::Bgra8Unorm);
    let stencil = blur.create_stencil_variant(
        ctx.device(),
        wgpu::TextureFormat::Bgra8Unorm,
        StencilCompare::NotEqual,
    );

    assert_eq!(stencil.compare(), StencilCompare::NotEqual);
}

/// Test that DualFilterStencilPipeline can be created
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn dual_filter_stencil_pipeline_creation() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::pipelines::DualFilterPipeline;

    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let dual_filter = DualFilterPipeline::new(ctx.device(), wgpu::TextureFormat::Bgra8Unorm);
    let stencil = dual_filter.create_stencil_variant(
        ctx.device(),
        wgpu::TextureFormat::Bgra8Unorm,
        StencilCompare::Less,
    );

    assert_eq!(stencil.compare(), StencilCompare::Less);
}

// =============================================================================
// GPU Tests - Stencil Buffer Creation
// =============================================================================

/// Test that DepthStencilBuffer can be created for stencil operations
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn depth_stencil_buffer_creation() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::render_targets::{DepthStencilBuffer, DepthStencilMode};

    let config = HeadlessConfig::new(200, 200).force_software(true);
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Stencil-only buffer
    let stencil_only = DepthStencilBuffer::new(
        ctx.device(),
        200,
        200,
        DepthStencilMode::StencilOnly,
        Some("Test Stencil Buffer"),
    );
    assert!(stencil_only.is_ok());
    let stencil_only = stencil_only.unwrap();
    assert_eq!(stencil_only.format, wgpu::TextureFormat::Stencil8);
    assert!(stencil_only.mode.has_stencil());
    assert!(!stencil_only.mode.has_depth());

    // Depth-stencil combined buffer
    let depth_stencil = DepthStencilBuffer::new(
        ctx.device(),
        200,
        200,
        DepthStencilMode::DepthStencil,
        Some("Test Depth/Stencil Buffer"),
    );
    assert!(depth_stencil.is_ok());
    let depth_stencil = depth_stencil.unwrap();
    assert_eq!(
        depth_stencil.format,
        wgpu::TextureFormat::Depth24PlusStencil8
    );
    assert!(depth_stencil.mode.has_stencil());
    assert!(depth_stencil.mode.has_depth());
}

/// Test that DepthStencilMode::None returns error
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn depth_stencil_buffer_none_mode_fails() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::render_targets::{DepthStencilBuffer, DepthStencilMode};

    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let result = DepthStencilBuffer::new(
        ctx.device(),
        100,
        100,
        DepthStencilMode::None,
        Some("Should Fail"),
    );
    assert!(result.is_err());
}

// =============================================================================
// Non-GPU Unit Tests for Depth/Stencil Modes
// =============================================================================

/// Test DepthStencilMode format mapping
#[test]
fn depth_stencil_mode_formats() {
    use lumina::backend::render_targets::DepthStencilMode;

    assert_eq!(DepthStencilMode::None.format(), None);
    assert_eq!(
        DepthStencilMode::StencilOnly.format(),
        Some(wgpu::TextureFormat::Stencil8)
    );
    assert_eq!(
        DepthStencilMode::DepthOnly.format(),
        Some(wgpu::TextureFormat::Depth24Plus)
    );
    assert_eq!(
        DepthStencilMode::DepthStencil.format(),
        Some(wgpu::TextureFormat::Depth24PlusStencil8)
    );
}

/// Test DepthStencilMode has_stencil/has_depth
#[test]
fn depth_stencil_mode_flags() {
    use lumina::backend::render_targets::DepthStencilMode;

    // None mode
    assert!(!DepthStencilMode::None.has_stencil());
    assert!(!DepthStencilMode::None.has_depth());

    // StencilOnly
    assert!(DepthStencilMode::StencilOnly.has_stencil());
    assert!(!DepthStencilMode::StencilOnly.has_depth());

    // DepthOnly
    assert!(!DepthStencilMode::DepthOnly.has_stencil());
    assert!(DepthStencilMode::DepthOnly.has_depth());

    // DepthStencil
    assert!(DepthStencilMode::DepthStencil.has_stencil());
    assert!(DepthStencilMode::DepthStencil.has_depth());
}

/// Test DepthStencilMode default
#[test]
fn depth_stencil_mode_default() {
    use lumina::backend::render_targets::DepthStencilMode;

    let mode = DepthStencilMode::default();
    assert_eq!(mode, DepthStencilMode::None);
}
