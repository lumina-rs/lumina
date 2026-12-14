//! Headless integration tests for [`Renderer::release_surface`].
//!
//! GPU tests are `#[ignore]` so host-only `cargo test` passes without a GPU.
//! For the full windowed `release_surface` / `resume_surface` / `resume_window`
//! cycle (which requires a display server and the main thread on macOS), run:
//! ```bash
//! cargo test --test surface_lifecycle_windowed
//! ```

use lumina::api::{Color, Quad};
use lumina::backend::{Renderer, RendererConfig};

/// Offscreen/headless renderers have no OS swapchain; `release_surface` is a
/// no-op and rendering continues normally.
#[test]
#[ignore]
fn headless_release_surface_is_noop_and_keeps_rendering() {
    let mut renderer = pollster::block_on(Renderer::new_headless(
        160,
        120,
        1.0,
        RendererConfig::default(),
    ))
    .expect("headless renderer init");

    assert!(renderer.is_headless());
    assert!(!renderer.has_surface());

    renderer.release_surface();
    assert!(renderer.is_headless());
    assert!(!renderer.has_surface());

    let quad = Quad::new()
        .at(10.0, 10.0)
        .size(40.0, 40.0)
        .color(Color::rgb(220, 80, 60));
    renderer
        .frame(wgpu::Color::BLACK, 0.0)
        .expect("headless frame after release_surface")
        .quads(&[quad])
        .present()
        .expect("headless present after release_surface");
}
