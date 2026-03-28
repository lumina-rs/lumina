//! Clipped Overlay Z-Order Test
//!
//! Verifies that overlay backgrounds occlude main-tree text when using
//! the clipped rendering path (`animated_clipped_view_tree`).
//!
//! What to look for:
//! - Press Space to toggle the overlay
//! - When the overlay is visible, its dark scrim + card background should
//!   FULLY occlude the "Main Text" labels behind it
//! - The overlay's own text ("OVERLAY CONTENT") should be visible on top
//! - If main-tree text bleeds through the overlay background, the bug is present
//!
//! Controls:
//! - Space: Toggle overlay
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::layout::OverlayLayer;
use lumina::{AlignItems, Color, Renderer, View, ViewTree};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// Build main tree: a grid of text labels that should be occluded by the overlay.
fn build_main_tree() -> View {
    let mut rows = Vec::new();
    for row in 0..8 {
        let mut cols = Vec::new();
        for col in 0..4 {
            cols.push(
                View::new()
                    .text(&format!("Main Text [{row},{col}]"))
                    .font_size(18.0)
                    .text_color(Color::WHITE)
                    .with_style(|s| s.padding(12.0)),
            );
        }
        rows.push(
            View::new()
                .with_style(|s| s.row().gap(20.0).center())
                .children(cols),
        );
    }

    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.1, 0.1, 0.15))
                .width_percent(100.0)
                .height_percent(100.0)
                .center()
                .column()
                .gap(8.0)
        })
        .children(rows)
}

/// Build overlay content: a centered card with text.
fn build_overlay_content() -> View {
    View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0).center())
        .child(
            View::new()
                .with_style(|s| {
                    s.background(Color::srgb(0.2, 0.2, 0.28))
                        .corner_radius(12.0)
                        .padding(40.0)
                        .column()
                        .gap(16.0)
                        .align(AlignItems::Center)
                })
                .child(
                    View::new()
                        .text("OVERLAY CONTENT")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                )
                .child(
                    View::new()
                        .text("If you can read 'Main Text' through")
                        .font_size(14.0)
                        .text_color(Color::srgb(0.7, 0.7, 0.75)),
                )
                .child(
                    View::new()
                        .text("the dark background, the bug is present.")
                        .font_size(14.0)
                        .text_color(Color::srgb(0.7, 0.7, 0.75)),
                )
                .child(
                    View::new()
                        .text("Press Space to toggle overlay")
                        .font_size(12.0)
                        .text_color(Color::srgb(0.5, 0.5, 0.55)),
                ),
        )
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    show_overlay: bool,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = WindowAttributes::default()
            .with_title("Clipped Overlay Z-Order Test")
            .with_inner_size(winit::dpi::LogicalSize::new(800, 600));
        let window = Arc::new(event_loop.create_window(attrs).unwrap());
        let size = window.inner_size();
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");
        self.renderer = Some(renderer);
        self.window = Some(window);
        println!("Press Space to toggle overlay. Press Q or Escape to quit.");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.show_overlay = !self.show_overlay;
                        if let Some(ref window) = self.window {
                            window.request_redraw();
                        }
                    }
                    _ => {}
                }
            }

            WindowEvent::Resized(size) => {
                if let Some(ref mut renderer) = self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }

            WindowEvent::RedrawRequested => {
                let Some(ref mut renderer) = self.renderer else {
                    return;
                };

                let (w, h) = renderer.size();
                let time = self.start_time.elapsed().as_secs_f32();

                let ui = build_main_tree();
                let mut tree = ViewTree::new(ui).expect("failed to create view tree");

                if self.show_overlay {
                    let overlay_view = build_overlay_content();
                    let overlay_tree = ViewTree::new(overlay_view).expect("overlay tree");
                    let mut layer = OverlayLayer::new("test-overlay", overlay_tree)
                        .as_modal(0.7);
                    // Skip animation — set to fully visible so we can verify
                    // that overlay quads properly occlude main-tree text.
                    layer.animation_progress = 1.0;
                    tree.set_overlay(layer);
                }

                renderer
                    .layout_view_tree(&mut tree, w, h)
                    .expect("layout failed");

                let clear_color = wgpu::Color {
                    r: 0.1,
                    g: 0.1,
                    b: 0.15,
                    a: 1.0,
                };

                let result = renderer.frame(clear_color, time).map(|frame| {
                    frame
                        .animated_clipped_view_tree(&mut tree, 0.0)
                        .present()
                });

                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("Render error: {e}"),
                    Err(e) => eprintln!("Frame error: {e}"),
                }
            }

            _ => {}
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App {
        window: None,
        renderer: None,
        start_time: Instant::now(),
        show_overlay: false,
    };

    event_loop.run_app(&mut app).unwrap();
}
