//! Backdrop blur effect demonstration.
//!
//! This example demonstrates Lumina's real-time background blur and
//! compositing effects. It renders a colorful animated background, then
//! applies a Gaussian blur and overlays translucent panels.
//!
//! **Architecture Note:** This demo shows two rendering patterns:
//! 1. **Procedural rendering** (`create_background_instances`) - Manual Quad
//!    creation for animated/procedural content that can't be expressed declaratively.
//! 2. **ViewTree-first rendering** - The foreground panels use `ViewTree::generate_quads()`
//!    as the single source of truth. This is the recommended pattern for most UIs as it
//!    enables the visual inspector without maintaining parallel representations.
//!
//! This demo uses `Renderer::frame().quads().present()` which handles backdrop blur
//! automatically via the style's `backdrop` and `backdrop_blur` properties.
//!
//! Controls:
//! - Space: Toggle blur on/off
//! - Up/Down: Adjust blur strength
//! - F12: Toggle visual inspector (shows layout bounds, padding, margin)
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::Quad;
use lumina::Renderer;
use lumina::backend::{RenderError, SurfaceFailure};

// ViewTree is always used for foreground rendering, inspector is optional
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Position, View, ViewTree,
};

#[cfg(feature = "dev-tools")]
use lumina::{Inspector, Key};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const FPS_SAMPLE_COUNT: usize = 120;

struct BackdropApp {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    blur_radius: f32,
    blur_enabled: bool,
    /// ViewTree is the single source of truth for foreground panel layout.
    /// This is used both for rendering (via generate_quads()) and for inspector hit-testing.
    view_tree: Option<ViewTree>,
    /// Inspector for debugging layout (only available with dev-tools feature)
    #[cfg(feature = "dev-tools")]
    inspector: Inspector,
    #[allow(dead_code)]
    mouse_pos: (f32, f32),
}

impl BackdropApp {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            blur_radius: 16.0,
            blur_enabled: true,
            view_tree: None,
            #[cfg(feature = "dev-tools")]
            inspector: Inspector::new(),
            mouse_pos: (0.0, 0.0),
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg_frame_time: f64 =
            self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg_frame_time > 0.0 {
            1.0 / avg_frame_time
        } else {
            0.0
        }
    }

    /// Rebuilds the ViewTree with current blur settings.
    fn rebuild_view_tree(&mut self) {
        if let Some(renderer) = &self.renderer {
            let (w, h) = renderer.size();
            let blur = if self.blur_enabled {
                self.blur_radius
            } else {
                0.0
            };
            self.view_tree = Some(create_panel_view_tree(w, h, blur));
        }
    }
}

/// Creates animated background quads.
fn create_background_instances(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(100);

    // Animated colorful rectangles as background content
    for i in 0..50 {
        let phase = i as f32 * 0.3 + time;
        let x = (phase.sin() * 0.4 + 0.5) * width - 60.0;
        let y = ((phase * 0.7).cos() * 0.4 + 0.5) * height - 40.0;

        let hue = ((i as f32 / 50.0) + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.9, 0.6);

        instances.push(
            Quad::new()
                .at(x, y)
                .size(120.0, 80.0)
                .color(Color::srgba(r, g, b, 1.0))
                .corner_radii([16.0, 16.0, 16.0, 16.0])
                .shadow(8.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [4.0, 4.0]),
        );
    }

    // Add some larger shapes orbiting the center
    for i in 0..10 {
        let angle = i as f32 * std::f32::consts::TAU / 10.0 + time * 0.3;
        let radius = 200.0;
        let x = width / 2.0 + angle.cos() * radius - 75.0;
        let y = height / 2.0 + angle.sin() * radius - 50.0;

        instances.push(
            Quad::new()
                .at(x, y)
                .size(150.0, 100.0)
                .color(Color::srgba(0.2, 0.5, 0.9, 0.9))
                .corner_radii([20.0, 20.0, 20.0, 20.0])
                .border(2.0, Color::srgba(0.4, 0.7, 1.0, 1.0))
                .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [6.0, 6.0]),
        );
    }

    instances
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

/// Creates the ViewTree for foreground panels.
///
/// When `blur_radius > 0`, the central panel will have backdrop blur enabled,
/// which causes the Renderer's auto-detection to blur the background behind it.
fn create_panel_view_tree(width: f32, height: f32, blur_radius: f32) -> ViewTree {
    let panel_width = 400.0;
    let panel_height = 300.0;

    // Inner content panels using proper flexbox layout
    let inner_views: Vec<View> = (0..3)
        .map(|i| {
            View::new()
                .with_style(|mut s| {
                    s.background = Color::srgba(1.0, 1.0, 1.0, 0.1);
                    s.width = Dimension::Percent(100.0);
                    s.height = Dimension::Px(60.0);
                    s.corner_radii = [12.0, 12.0, 12.0, 12.0];
                    s
                })
                .label(format!("Inner Panel {}", i + 1))
        })
        .collect();

    // Central panel with flexbox layout and optional backdrop blur
    let central_panel = View::new()
        .with_style(|mut s| {
            s.background = Color::srgba(1.0, 1.0, 1.0, 0.15);
            s.width = Dimension::Px(panel_width);
            s.height = Dimension::Px(panel_height);
            s.corner_radii = [24.0, 24.0, 24.0, 24.0];
            let bc = Color::srgba(1.0, 1.0, 1.0, 0.3);
            s.border_top = Some((1.0, bc));
            s.border_right = Some((1.0, bc));
            s.border_bottom = Some((1.0, bc));
            s.border_left = Some((1.0, bc));
            s.flex_direction = FlexDirection::Column;
            s.padding = [40.0, 30.0, 40.0, 30.0];
            s.gap = 20.0;
            // Enable backdrop blur when blur_radius > 0
            if blur_radius > 0.0 {
                s.backdrop = true;
                s.backdrop_blur = blur_radius;
            }
            s
        })
        .label("Central Panel")
        .children(inner_views);

    // Status indicator - absolutely positioned
    let status_indicator = View::new()
        .with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_top = Dimension::Px(20.0);
            s.inset_right = Dimension::Px(20.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(40.0);
            s.background = Color::srgba(0.2, 0.8, 0.4, 0.9);
            s.corner_radii = [8.0, 8.0, 8.0, 8.0];
            let bc = Color::srgba(0.4, 1.0, 0.6, 1.0);
            s.border_top = Some((2.0, bc));
            s.border_right = Some((2.0, bc));
            s.border_bottom = Some((2.0, bc));
            s.border_left = Some((2.0, bc));
            s
        })
        .label("Status Indicator");

    // Root view centers its children
    let root = View::new()
        .label("Root")
        .with_style(|mut s| {
            s.width = Dimension::Px(width);
            s.height = Dimension::Px(height);
            s.justify_content = JustifyContent::Center;
            s.align_items = AlignItems::Center;
            s
        })
        .child(central_panel)
        .child(status_indicator);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(width, height).unwrap();
    tree
}

#[cfg(feature = "dev-tools")]
fn keycode_to_key(keycode: KeyCode) -> Option<Key> {
    match keycode {
        KeyCode::F12 => Some(Key::F12),
        KeyCode::F11 => Some(Key::F11),
        KeyCode::F5 => Some(Key::F5),
        KeyCode::Escape => Some(Key::Escape),
        KeyCode::Space => Some(Key::Space),
        _ => None,
    }
}

impl ApplicationHandler for BackdropApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Backdrop Blur Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        // Create renderer - it handles all GPU setup internally
        let mut renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        // Configure global backdrop settings
        renderer
            .compositor_mut()
            .set_backdrop_config(lumina::compositor::BackdropConfig {
                blur_radius: self.blur_radius,
                downsample_factor: 0.5,
                tint: Color::srgba(1.0, 1.0, 1.0, 0.9),
                ..Default::default()
            });

        // Initialize ViewTree
        let (w, h) = renderer.size();
        let blur = if self.blur_enabled {
            self.blur_radius
        } else {
            0.0
        };
        self.view_tree = Some(create_panel_view_tree(w, h, blur));

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("Lumina Backdrop Blur Demo");
        println!("=========================");
        println!("Controls:");
        println!("  Space: Toggle blur on/off");
        println!("  Up/Down: Adjust blur strength (sigma)");
        #[cfg(feature = "dev-tools")]
        {
            println!("  F12: Toggle visual inspector");
            println!("       Hover: highlight element (blue=bounds, green=padding, orange=margin)");
            println!("       Click: select element and print details to console");
        }
        println!("  Q/Escape: Quit");
        println!();
        println!("Blur radius: {:.1}", self.blur_radius);
        #[cfg(feature = "dev-tools")]
        println!("Inspector: DISABLED (press F12 to enable)");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize, scale factor, and cursor events
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    // Try inspector first (F12)
                    #[cfg(feature = "dev-tools")]
                    if let PhysicalKey::Code(keycode) = event.physical_key
                        && let Some(key) = keycode_to_key(keycode)
                    {
                        let was_enabled = self.inspector.is_enabled();
                        if self.inspector.handle_key(key) {
                            if self.inspector.is_enabled() != was_enabled {
                                println!(
                                    "Inspector: {}",
                                    if self.inspector.is_enabled() {
                                        "ENABLED - hover to highlight, click to select"
                                    } else {
                                        "DISABLED"
                                    }
                                );
                            }
                            if let Some(window) = &self.window {
                                window.request_redraw();
                            }
                            return;
                        }
                    }

                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.blur_enabled = !self.blur_enabled;
                            self.rebuild_view_tree();
                            println!(
                                "Backdrop blur: {}",
                                if self.blur_enabled {
                                    "ENABLED"
                                } else {
                                    "DISABLED"
                                }
                            );
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.blur_radius = (self.blur_radius + 2.0).min(50.0);
                            self.rebuild_view_tree();
                            // Also update global config for tint/downsample
                            if let Some(renderer) = &mut self.renderer {
                                let mut config = *renderer.compositor().backdrop_config();
                                config.blur_radius = self.blur_radius;
                                renderer.compositor_mut().set_backdrop_config(config);
                            }
                            println!("Blur radius: {:.1}", self.blur_radius);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                            self.rebuild_view_tree();
                            // Also update global config for tint/downsample
                            if let Some(renderer) = &mut self.renderer {
                                let mut config = *renderer.compositor().backdrop_config();
                                config.blur_radius = self.blur_radius;
                                renderer.compositor_mut().set_backdrop_config(config);
                            }
                            println!("Blur radius: {:.1}", self.blur_radius);
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(renderer) = &self.renderer {
                    let (x, y) = renderer.to_logical(position.x as f32, position.y as f32);
                    self.mouse_pos = (x, y);

                    #[cfg(feature = "dev-tools")]
                    if let Some(view_tree) = &self.view_tree {
                        self.inspector.update_hover(x, y, view_tree);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state.is_pressed() && button == winit::event::MouseButton::Left {
                    #[cfg(feature = "dev-tools")]
                    if self.inspector.is_enabled()
                        && let Some(view_tree) = &self.view_tree
                    {
                        self.inspector.handle_click(view_tree);
                        if let Some(data) = self.inspector.inspect_selected(view_tree) {
                            println!("--- Selected: {} ---", data.display_label);
                            println!(
                                "  Position: ({:.0}, {:.0})  Size: {:.0}×{:.0}",
                                data.bounds.x, data.bounds.y, data.bounds.width, data.bounds.height
                            );
                            if data.padding.iter().any(|&p| p > 0.0) {
                                println!(
                                    "  Padding: [{:.0}, {:.0}, {:.0}, {:.0}]",
                                    data.padding[0],
                                    data.padding[1],
                                    data.padding[2],
                                    data.padding[3]
                                );
                            }
                        }
                    }
                }
            }
            WindowEvent::Resized(_) => {
                // Renderer already handled resize above
                self.rebuild_view_tree();
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let time = self.start_time.elapsed().as_secs_f32();
                let (width, height) = renderer.size();

                // Background: Procedural animated content
                let background = create_background_instances(width, height, time);

                // Foreground: Static panels from ViewTree (with backdrop blur in style)
                let foreground = self
                    .view_tree
                    .as_ref()
                    .map(|tree| tree.generate_quads())
                    .unwrap_or_default();

                // Add inspector overlay (quads + text) if enabled
                #[cfg(feature = "dev-tools")]
                let foreground = {
                    let mut fg = foreground;
                    if let Some(view_tree) = &self.view_tree {
                        let text_measurer = renderer.compositor_mut().text_renderer_mut().unwrap();
                        let overlay =
                            self.inspector
                                .render_overlay(view_tree, width, height, text_measurer);
                        fg.extend(overlay.quads);
                        renderer
                            .compositor_mut()
                            .queue_positioned_text(&overlay.text);
                    }
                    fg
                };

                // Combine background and foreground - auto-backdrop detection
                // will see the backdrop flag on foreground quads and apply blur
                let all_quads: Vec<_> = background.into_iter().chain(foreground).collect();

                let clear_color = wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                };

                // Renderer handles everything: surface, encoding, backdrop detection, present
                let rendered = renderer
                    .frame(clear_color, time)
                    .and_then(|frame| frame.quads(&all_quads).present());
                if let Err(e) = rendered {
                    match e {
                        // Transient: window hidden or surface reconfiguring —
                        // skip this frame and render on the next redraw.
                        RenderError::SurfaceOccluded
                        | RenderError::SurfaceAcquire(
                            SurfaceFailure::Lost | SurfaceFailure::Outdated,
                        ) => {}
                        e => {
                            eprintln!("Render error: {e}");
                        }
                    }
                }

                // Track frame time
                let frame_time = frame_start.elapsed().as_secs_f64();
                if self.frame_times.len() >= FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(frame_time);
                self.frame_count += 1;

                // Print stats every 120 frames
                if self.frame_count.is_multiple_of(120) {
                    println!(
                        "FPS: {:.1} | Backdrop blur: {}",
                        self.avg_fps(),
                        self.blur_enabled
                    );
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = BackdropApp::new();
    event_loop.run_app(&mut app).unwrap();
}
