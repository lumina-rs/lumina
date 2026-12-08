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
//! - F12: Toggle visual inspector (requires `--features devtools`)
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::time::Instant;

use lumina::Quad;
#[cfg(feature = "text")]
use lumina::RenderLayer;
use lumina::Renderer;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;

// ViewTree is always used for foreground rendering, inspector is optional
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Position, Radius, Space, View,
    ViewTree,
};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const FPS_SAMPLE_COUNT: usize = 120;

struct BackdropApp {
    frame_times: VecDeque<f64>,
    frame_count: u64,
    blur_radius: f32,
    blur_enabled: bool,
    /// ViewTree is the single source of truth for foreground panel layout.
    /// This is used both for rendering (via generate_quads()) and for inspector hit-testing.
    view_tree: Option<ViewTree>,
}

impl BackdropApp {
    fn new() -> Self {
        Self {
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            blur_radius: 16.0,
            blur_enabled: true,
            view_tree: None,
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
    fn rebuild_view_tree(&mut self, renderer: &Renderer) {
        let (w, h) = renderer.size();
        let blur = if self.blur_enabled {
            self.blur_radius
        } else {
            0.0
        };
        self.view_tree = Some(create_panel_view_tree(w, h, blur));
    }
}

/// Creates animated background quads.
fn create_background_instances(width: f32, height: f32, time: f64) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(100);

    // Animated colorful rectangles as background content
    for i in 0..50 {
        // Phases in f64: an f32 phase grown from hours of uptime moves in
        // visible steps.
        let phase = f64::from(i) * 0.3 + time;
        let x = (phase.sin() * 0.4 + 0.5) as f32 * width - 60.0;
        let y = ((phase * 0.7).cos() * 0.4 + 0.5) as f32 * height - 40.0;

        let hue = ((f64::from(i) / 50.0 + time * 0.1) % 1.0) as f32;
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
        let angle = f64::from(i) * std::f64::consts::TAU / 10.0 + time * 0.3;
        let radius = 200.0;
        let x = width / 2.0 + angle.cos() as f32 * radius - 75.0;
        let y = height / 2.0 + angle.sin() as f32 * radius - 50.0;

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
                    s.corner_radius(Radius::Xl)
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
            let bc = Color::srgba(1.0, 1.0, 1.0, 0.3);
            s.border_top = Some((1.0, bc));
            s.border_right = Some((1.0, bc));
            s.border_bottom = Some((1.0, bc));
            s.border_left = Some((1.0, bc));
            s.flex_direction = FlexDirection::Column;
            // Enable backdrop blur when blur_radius > 0
            if blur_radius > 0.0 {
                s.backdrop = true;
                s.backdrop_blur = blur_radius;
            }
            s.padding(Space::Xxl)
                .gap(Space::Xl)
                .corner_radius(Radius::Px(24.0))
        })
        .label("Central Panel")
        .children(inner_views);

    // Status indicator - absolutely positioned, reflects blur_enabled state
    let blur_on = blur_radius > 0.0;
    let status_indicator = View::new()
        .with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_top = Dimension::Px(20.0);
            s.inset_right = Dimension::Px(20.0);
            s.width = Dimension::Px(136.0);
            s.height = Dimension::Px(40.0);
            s.background = if blur_on {
                Color::srgba(0.2, 0.8, 0.4, 0.9)
            } else {
                Color::srgba(0.6, 0.25, 0.28, 0.9)
            };
            let bc = if blur_on {
                Color::srgba(0.4, 1.0, 0.6, 1.0)
            } else {
                Color::srgba(0.9, 0.45, 0.48, 1.0)
            };
            s.border_top = Some((2.0, bc));
            s.border_right = Some((2.0, bc));
            s.border_bottom = Some((2.0, bc));
            s.border_left = Some((2.0, bc));
            s.corner_radius(Radius::Lg)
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

impl App for BackdropApp {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        // Configure global backdrop settings.
        renderer
            .compositor_mut()
            .set_backdrop_config(lumina::compositor::BackdropConfig {
                blur_radius: self.blur_radius,
                capture_scale: 0.5,
                effect_strength: 0.9,
                ..Default::default()
            });

        self.rebuild_view_tree(renderer);

        println!("Lumina Backdrop Blur Demo");
        println!("=========================");
        println!("Controls:");
        println!("  Space: Toggle blur on/off");
        println!("  Up/Down: Adjust blur strength (sigma)");
        #[cfg(feature = "devtools")]
        {
            println!("  F12: Toggle visual inspector");
            println!("       Hover: highlight element (blue=bounds, green=padding, orange=margin)");
            println!("       Click: select element and print details to console");
        }
        println!("  Q/Escape: Quit");
        println!();
        println!("Blur radius: {:.1}", self.blur_radius);
        #[cfg(feature = "devtools")]
        println!("Inspector: DISABLED (press F12 to enable)");
        Ok(())
    }

    // The background animates continuously; keep redrawing while visible.
    fn is_animating(&self) -> bool {
        true
    }

    // The whole inspector integration: the runner owns F12, hit-testing and
    // the overlay.
    fn view_tree(&self) -> Option<&ViewTree> {
        self.view_tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                        cx.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.blur_enabled = !self.blur_enabled;
                        self.rebuild_view_tree(cx.renderer);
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
                        self.rebuild_view_tree(cx.renderer);
                        // Also update global config for tint/downsample.
                        let mut config = *cx.renderer.compositor().backdrop_config();
                        config.blur_radius = self.blur_radius;
                        cx.renderer.compositor_mut().set_backdrop_config(config);
                        println!("Blur radius: {:.1}", self.blur_radius);
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                        self.rebuild_view_tree(cx.renderer);
                        let mut config = *cx.renderer.compositor().backdrop_config();
                        config.blur_radius = self.blur_radius;
                        cx.renderer.compositor_mut().set_backdrop_config(config);
                        println!("Blur radius: {:.1}", self.blur_radius);
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(_) => {
                self.rebuild_view_tree(cx.renderer);
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let frame_start = Instant::now();

        // Paced time: frozen while the window is hidden, so the background
        // resumes in place on reveal.
        let time = frame.time;
        let (width, height) = (frame.width, frame.height);

        // Background: procedural animated content.
        let background = create_background_instances(width, height, time);

        // Foreground: static panels from the ViewTree (backdrop blur in style).
        let foreground = self
            .view_tree
            .as_ref()
            .map(|tree| tree.generate_quads())
            .unwrap_or_default();

        // Combine background and foreground — auto-backdrop detection sees
        // the backdrop flag on foreground quads and applies blur.
        #[cfg_attr(not(feature = "text"), allow(unused_mut))]
        let mut all_quads: Vec<_> = background.into_iter().chain(foreground).collect();

        #[cfg(feature = "text")]
        {
            // Status badge label (top-right)
            let badge_label = if self.blur_enabled {
                format!("Blur: {:.0}px", self.blur_radius)
            } else {
                "Blur: OFF".to_string()
            };
            frame
                .renderer
                .text(&badge_label)
                .at(width - 140.0, 31.0)
                .size(14.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();

            // Bottom HUD bar with current state and controls
            let hud_w = (width - 40.0).min(760.0);
            let hud_h = 40.0;
            let hud_x = (width - hud_w) / 2.0;
            let hud_y = (height - hud_h - 20.0).max(20.0);
            all_quads.push(
                Quad::new()
                    .at(hud_x, hud_y)
                    .size(hud_w, hud_h)
                    .color(Color::srgba(0.06, 0.08, 0.12, 0.84))
                    .corner_radius(10.0)
                    .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.16))
                    .layer(RenderLayer::Overlay),
            );
            let hud_line = format!(
                "Blur: {} ({:.0}px)  |  Space: Blur | Up/Down: Radius | F12: Inspector (devtools) | Q/Esc: Quit",
                if self.blur_enabled { "ON" } else { "OFF" },
                self.blur_radius,
            );
            frame
                .renderer
                .text(&hud_line)
                .at(hud_x + 16.0, hud_y + 12.0)
                .size(12.5)
                .color(Color::srgba(0.9, 0.94, 1.0, 0.95))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        let clear_color = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .quads(&all_quads)
            .present()?;

        // Track frame time and print stats periodically.
        let frame_time = frame_start.elapsed().as_secs_f64();
        if self.frame_times.len() >= FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }
        self.frame_times.push_back(frame_time);
        self.frame_count += 1;

        if self.frame_count.is_multiple_of(120) {
            println!(
                "FPS: {:.1} | Backdrop blur: {}",
                self.avg_fps(),
                self.blur_enabled
            );
        }

        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina Backdrop Blur Demo")
        .size(1280, 720)
        .run(BackdropApp::new())
        .expect("event loop failed");
}
