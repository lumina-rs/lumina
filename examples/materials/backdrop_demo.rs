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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::Quad;
use lumina::Renderer;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;

use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Radius, Space, TextTier, View,
    ViewTree,
};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

struct BackdropApp {
    blur_radius: f32,
    blur_enabled: bool,
    view_tree: Option<ViewTree>,
}

impl BackdropApp {
    fn new() -> Self {
        Self {
            blur_radius: 16.0,
            blur_enabled: true,
            view_tree: None,
        }
    }

    /// Rebuilds the ViewTree with current blur settings.
    fn rebuild_view_tree(&mut self, renderer: &mut Renderer) {
        let (w, h) = renderer.size();
        let tree = create_panel_view_tree(renderer, w, h, self.blur_enabled, self.blur_radius);
        self.view_tree = Some(tree);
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

/// Creates the ViewTree for foreground panels, status badge, and bottom HUD.
fn create_panel_view_tree(
    renderer: &mut Renderer,
    width: f32,
    height: f32,
    blur_enabled: bool,
    blur_radius: f32,
) -> ViewTree {
    let active_blur = if blur_enabled { blur_radius } else { 0.0 };
    let panel_width = 400.0;
    let panel_height = 300.0;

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

    let central_panel = View::new()
        .with_style(|mut s| {
            s.background = Color::srgba(1.0, 1.0, 1.0, 0.15);
            s.width = Dimension::Px(panel_width);
            s.height = Dimension::Px(panel_height);
            let bc = Color::srgba(1.0, 1.0, 1.0, 0.3);
            s.flex_direction = FlexDirection::Column;
            if active_blur > 0.0 {
                s.backdrop = true;
                s.backdrop_blur = active_blur;
            }
            s.border(1.0, bc)
                .padding(Space::Xxl)
                .gap(Space::Xl)
                .corner_radius(Radius::Xl)
        })
        .label("Central Panel")
        .children(inner_views);

    let badge_label = if blur_enabled {
        format!("Blur: {:.0} px", blur_radius)
    } else {
        "Blur: Off".to_string()
    };

    let status_indicator = View::new()
        .with_style(|mut s| {
            s.background = if blur_enabled {
                Color::srgba(0.18, 0.62, 0.36, 0.92)
            } else {
                Color::srgba(0.58, 0.22, 0.26, 0.92)
            };
            let bc = if blur_enabled {
                Color::srgba(0.4, 0.95, 0.6, 0.9)
            } else {
                Color::srgba(0.95, 0.45, 0.48, 0.9)
            };
            s.absolute()
                .top(20.0)
                .right(20.0)
                .padding_vh(Space::Sm, Space::Lg)
                .border(1.5, bc)
                .corner_radius(Radius::Lg)
        })
        .label("Status Indicator")
        .child(
            View::new()
                .text(badge_label)
                .text_tier(TextTier::Callout)
                .text_color(Color::WHITE),
        );

    let hud_line = format!(
        "Blur: {} ({:.0} px)  |  Space: Toggle  |  Up/Down: Radius  |  F12: Inspector  |  Q/Esc: Quit",
        if blur_enabled { "On" } else { "Off" },
        blur_radius,
    );
    let hud_bar = View::new()
        .with_style(|s| {
            s.absolute()
                .bottom(20.0)
                .padding_vh(Space::Sm, Space::Lg)
                .background(Color::srgba(0.06, 0.08, 0.12, 0.86))
                .corner_radius(Radius::Lg)
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.16))
        })
        .label("Controls HUD")
        .child(
            View::new()
                .text(hud_line)
                .text_tier(TextTier::Footnote)
                .text_color(Color::srgba(0.90, 0.94, 1.0, 0.95)),
        );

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
        .child(status_indicator)
        .child(hud_bar);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    renderer
        .layout_view_tree(&mut tree, width, height, 0.0)
        .expect("layout failed");
    tree
}

impl App for BackdropApp {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        // Configure global backdrop settings.
        renderer.compositor_mut().set_backdrop_config(
            lumina::compositor::BackdropConfig::default()
                .blur_radius(self.blur_radius)
                .capture_scale(0.5)
                .effect_strength(0.9),
        );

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
        let time = frame.time;
        let (width, height) = (frame.width, frame.height);

        let background = create_background_instances(width, height, time);
        let clear_color = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };

        let mut f = frame.renderer.frame(clear_color, time)?;
        f = f.quads(&background);
        if let Some(tree) = self.view_tree.as_mut() {
            f = f.animated_view_tree(tree);
        }
        f.present()?;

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
