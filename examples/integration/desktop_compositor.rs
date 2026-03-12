//! Desktop compositor example demonstrating automatic occlusion culling.
//!
//! This example simulates a desktop compositor with:
//! - Wallpaper layer (z=0)
//! - Application windows (z=10-20)
//! - Dock panel (z=100)
//!
//! **Key insight:** Occlusion culling is AUTOMATIC with Lumina's Renderer API.
//! Opaque quads (alpha = 1.0) automatically block quads behind them.
//! No manual tracking required - just call `renderer.frame().quads().present()`.
//!
//! The demo shows:
//! - Automatic culling when fullscreen window covers wallpaper
//! - Terminal window behind browser is also culled when occluded
//! - Toggle to disable culling and see all layers rendered
//!
//! Controls:
//! - Space: Toggle fullscreen window
//! - D: Toggle dock visibility
//! - O: Toggle occlusion culling (to see performance difference)
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::{Color, Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Layer System
// ============================================================================

/// Z-index constants for layer ordering
mod z_order {
    pub const WALLPAPER: f32 = 0.0;
    pub const TERMINAL: f32 = 10.0;
    pub const BROWSER: f32 = 11.0;
    pub const DOCK: f32 = 100.0;
}

// ============================================================================
// Desktop State
// ============================================================================

struct DesktopState {
    /// Whether fullscreen mode is active
    fullscreen: bool,
    /// Whether dock is visible
    dock_visible: bool,
    /// Whether occlusion culling is enabled (for comparison)
    culling_enabled: bool,
    /// Frame counter
    frame_count: u64,
}

impl DesktopState {
    fn new() -> Self {
        Self {
            fullscreen: false,
            dock_visible: true,
            culling_enabled: true,
            frame_count: 0,
        }
    }

    /// Build the scene quads based on current state
    fn build_scene(&self, width: f32, height: f32) -> Vec<Quad> {
        let mut quads = Vec::new();

        // Wallpaper - full screen gradient (opaque, z=0)
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .z(z_order::WALLPAPER)
                .size(width, height)
                .gradient(
                    Color::from_linear_rgb(0.05, 0.1, 0.25),
                    Color::from_linear_rgb(0.15, 0.25, 0.45),
                ),
        );

        // Terminal window (opaque, z=10)
        // When browser is fullscreen, this gets culled automatically
        quads.push(
            Quad::new()
                .at(50.0, 50.0)
                .z(z_order::TERMINAL)
                .size(400.0, 300.0)
                .color(Color::from_linear_rgb(0.12, 0.12, 0.12))
                .corner_radius(8.0)
                .border(1.0, Color::from_linear_rgb(0.3, 0.3, 0.3)),
        );

        // Terminal title bar
        quads.push(
            Quad::new()
                .at(50.0, 50.0)
                .z(z_order::TERMINAL + 0.1)
                .size(400.0, 28.0)
                .color(Color::from_linear_rgb(0.18, 0.18, 0.18))
                .corner_radii([8.0, 8.0, 0.0, 0.0]),
        );

        // Browser window (opaque, z=11)
        let (browser_x, browser_y, browser_w, browser_h) = if self.fullscreen {
            (0.0, 0.0, width, height)
        } else {
            (200.0, 100.0, 600.0, 450.0)
        };

        quads.push(
            Quad::new()
                .at(browser_x, browser_y)
                .z(z_order::BROWSER)
                .size(browser_w, browser_h)
                .color(Color::from_linear_rgb(0.96, 0.96, 0.96))
                .corner_radius(if self.fullscreen { 0.0 } else { 8.0 }),
        );

        // Browser address bar
        if !self.fullscreen {
            quads.push(
                Quad::new()
                    .at(browser_x, browser_y)
                    .z(z_order::BROWSER + 0.1)
                    .size(browser_w, 40.0)
                    .color(Color::from_linear_rgb(0.88, 0.88, 0.88))
                    .corner_radii([8.0, 8.0, 0.0, 0.0]),
            );
        }

        // Dock panel (opaque, z=100)
        if self.dock_visible {
            let dock_width = 600.0;
            let dock_height = 60.0;
            let dock_x = (width - dock_width) / 2.0;
            let dock_y = height - dock_height - 15.0;

            quads.push(
                Quad::new()
                    .at(dock_x, dock_y)
                    .z(z_order::DOCK)
                    .size(dock_width, dock_height)
                    .color(Color::from_linear_rgba(0.15, 0.15, 0.18, 1.0))
                    .corner_radius(16.0)
                    .shadow(20.0, Color::from_linear_rgba(0.0, 0.0, 0.0, 0.4), [0.0, 4.0]),
            );

            // Dock icons (simple colored squares)
            let icon_size = 40.0;
            let icon_spacing = 55.0;
            let icons_start = dock_x + (dock_width - icon_spacing * 6.0) / 2.0 + 10.0;
            let icon_y = dock_y + (dock_height - icon_size) / 2.0;

            let icon_colors = [
                Color::from_linear_rgb(0.2, 0.6, 0.95),  // Blue
                Color::from_linear_rgb(0.95, 0.4, 0.3),  // Red
                Color::from_linear_rgb(0.3, 0.8, 0.4),   // Green
                Color::from_linear_rgb(0.95, 0.75, 0.2), // Yellow
                Color::from_linear_rgb(0.7, 0.4, 0.9),   // Purple
                Color::from_linear_rgb(0.95, 0.5, 0.1),  // Orange
            ];

            for (i, color) in icon_colors.iter().enumerate() {
                quads.push(
                    Quad::new()
                        .at(icons_start + i as f32 * icon_spacing, icon_y)
                        .z(z_order::DOCK + 0.1)
                        .size(icon_size, icon_size)
                        .color(*color)
                        .corner_radius(10.0),
                );
            }
        }

        quads
    }
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    desktop: DesktopState,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            desktop: DesktopState::new(),
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };

        self.desktop.frame_count += 1;
        let (width, height) = renderer.size();
        let _time = self.start_time.elapsed().as_secs_f32();

        // Build scene - all the occlusion culling happens automatically!
        let quads = self.desktop.build_scene(width, height);

        // Print stats periodically
        if self.desktop.frame_count.is_multiple_of(120) {
            let status = if self.desktop.culling_enabled {
                "ON (automatic)"
            } else {
                "OFF"
            };
            let fullscreen_status = if self.desktop.fullscreen {
                "FULLSCREEN"
            } else {
                "windowed"
            };
            println!(
                "Frame {}: Culling {} | {} | Total quads: {}",
                self.desktop.frame_count,
                status,
                fullscreen_status,
                quads.len()
            );
            if self.desktop.culling_enabled && self.desktop.fullscreen {
                println!("  -> Wallpaper and terminal automatically culled (behind fullscreen browser)");
            }
        }

        let clear_color = wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };

        renderer.frame(clear_color, 0.0)?.quads(&quads).present()?;

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Desktop Compositor - Automatic Occlusion Culling")
                        .with_inner_size(winit::dpi::LogicalSize::new(1280, 720)),
                )
                .unwrap(),
        );

        let size = window.inner_size();
        let mut renderer =
            pollster::block_on(Renderer::from_arc_window(window.clone(), size.width, size.height, event_loop))
                .expect("Failed to create renderer");

        // Occlusion culling is enabled by default!
        // But we provide a toggle to demonstrate the difference
        if !self.desktop.culling_enabled {
            renderer.compositor_mut().disable_occlusion_culling();
        }

        self.window = Some(window);
        self.renderer = Some(renderer);

        println!("Desktop Compositor - Automatic Occlusion Culling Demo");
        println!("=====================================================");
        println!();
        println!("Occlusion culling is AUTOMATIC with Lumina's Renderer API.");
        println!("Opaque quads automatically block quads behind them.");
        println!();
        println!("Controls:");
        println!("  Space  - Toggle fullscreen window");
        println!("  D      - Toggle dock visibility");
        println!("  O      - Toggle occlusion culling (compare performance)");
        println!("  Q/Esc  - Quit");
        println!();
        println!("Try: Press Space to go fullscreen, then toggle O to see culling effect.");
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::KeyQ) | PhysicalKey::Code(KeyCode::Escape) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.desktop.fullscreen = !self.desktop.fullscreen;
                            println!(
                                "Fullscreen: {}",
                                if self.desktop.fullscreen { "ON" } else { "OFF" }
                            );
                        }
                        PhysicalKey::Code(KeyCode::KeyD) => {
                            self.desktop.dock_visible = !self.desktop.dock_visible;
                            println!(
                                "Dock: {}",
                                if self.desktop.dock_visible {
                                    "visible"
                                } else {
                                    "hidden"
                                }
                            );
                        }
                        PhysicalKey::Code(KeyCode::KeyO) => {
                            if let Some(renderer) = &mut self.renderer {
                                self.desktop.culling_enabled = !self.desktop.culling_enabled;
                                if self.desktop.culling_enabled {
                                    renderer.compositor_mut().enable_occlusion_culling();
                                    println!("Occlusion culling: ON (automatic)");
                                } else {
                                    renderer.compositor_mut().disable_occlusion_culling();
                                    println!("Occlusion culling: OFF (all layers rendered)");
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render() {
                    eprintln!("Render error: {:?}", e);
                }
                if let Some(ref window) = self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
