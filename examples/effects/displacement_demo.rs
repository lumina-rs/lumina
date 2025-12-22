//! Displacement Effects Demo
//!
//! Showcases Lumina's animated displacement material effects:
//!
//! - **Static**: Subtle constant refraction (glass, ice)
//! - **Shimmer**: Vertical wave pattern (heat haze, rising air)
//! - **Pulse**: Radial expansion from center (force fields, shields)
//! - **Ripple**: Concentric waves (water surface, impact effects)
//!
//! Each effect creates the illusion of light bending through or around
//! the material, with chromatic aberration based on the IOR setting.
//!
//! ## API Usage
//!
//! ```ignore
//! use lumina::{Style, Material, DisplacementMode};
//!
//! // High-level View/Style API with inline materials
//! View::new()
//!     .with_style(|s| s
//!         .background(Color::WHITE.with_alpha(0.2))
//!         .with_material(
//!             Material::new()
//!                 .displacement(0.15, 1.5)          // strength, IOR
//!                 .displacement_mode(DisplacementMode::Pulse)
//!                 .displacement_speed(1.5)          // animation speed multiplier
//!         )
//!     );
//!
//! // Combine with other optical effects
//! View::new()
//!     .with_style(|s| s.with_material(
//!         Material::new()
//!             .specular(0.3, 16.0)
//!             .displacement(0.1, 1.3)
//!             .displacement_mode(DisplacementMode::Shimmer)
//!     ));
//! ```
//!
//! Controls:
//! - **Q/Escape**: Quit
//! - **Space**: Pause/resume animation

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, DisplacementMode, JustifyContent, Material, Renderer, View, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 900;
const WINDOW_HEIGHT: u32 = 700;

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: Color,
    card_bg: Color,
    text: Color,
    text_dim: Color,
    accent: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::new(0.06, 0.06, 0.09, 1.0),
            card_bg: Color::new(0.10, 0.10, 0.14, 1.0),
            text: Color::new(0.95, 0.95, 0.97, 1.0),
            text_dim: Color::new(0.55, 0.58, 0.65, 1.0),
            accent: Color::new(0.4, 0.7, 1.0, 1.0),
        }
    }
}

// ============================================================================
// Displacement Effect Configuration
// ============================================================================

struct DisplacementEffect {
    title: &'static str,
    description: &'static str,
    mode: DisplacementMode,
    strength: f32,
    ior: f32,
    speed: f32,
    color: Color,
}

fn create_effects() -> Vec<DisplacementEffect> {
    vec![
        DisplacementEffect {
            title: "Static",
            description: "Constant refraction - glass, ice, crystal",
            mode: DisplacementMode::Static,
            strength: 0.12,
            ior: 1.45,
            speed: 1.0,
            color: Color::new(0.7, 0.85, 0.95, 0.8),
        },
        DisplacementEffect {
            title: "Shimmer",
            description: "Vertical waves - heat haze, rising air",
            mode: DisplacementMode::Shimmer,
            strength: 0.15,
            ior: 1.3,
            speed: 2.0,
            color: Color::new(1.0, 0.85, 0.6, 0.75),
        },
        DisplacementEffect {
            title: "Pulse",
            description: "Radial expansion - force fields, shields",
            mode: DisplacementMode::Pulse,
            strength: 0.18,
            ior: 1.6,
            speed: 1.2,
            color: Color::new(0.4, 0.7, 1.0, 0.7),
        },
        DisplacementEffect {
            title: "Ripple",
            description: "Concentric waves - water, impacts",
            mode: DisplacementMode::Ripple,
            strength: 0.2,
            ior: 1.4,
            speed: 1.0,
            color: Color::new(0.5, 0.9, 0.8, 0.75),
        },
    ]
}

// ============================================================================
// View Builders
// ============================================================================

/// Build a single effect card with displacement material
fn build_effect_card(effect: &DisplacementEffect, theme: &Theme, width: f32) -> View {
    // Create the displacement material
    let material = Material::new()
        .displacement(effect.strength, effect.ior)
        .displacement_mode(effect.mode)
        .displacement_speed(effect.speed)
        .specular(0.25, 16.0)
        .border(1.0, Color::WHITE.with_alpha(0.15));

    // Card container
    View::new()
        .with_style(|s| {
            s.width(width)
                .column()
                .background(theme.card_bg)
                .corner_radius(16.0)
                .padding(16.0)
                .gap(12.0)
        })
        // Effect panel with displacement
        .child(
            View::new().with_style(|s| {
                s.height(140.0)
                    .background(effect.color)
                    .corner_radius(12.0)
                    .with_material(material)
            }),
        )
        // Title
        .child(
            View::new()
                .text(effect.title)
                .font_size(18.0)
                .text_color(theme.text),
        )
        // Description
        .child(
            View::new()
                .text(effect.description)
                .font_size(12.0)
                .text_color(theme.text_dim),
        )
        // Parameters
        .child(
            View::new()
                .text(&format!(
                    "strength: {:.2}  ior: {:.2}  speed: {:.1}x",
                    effect.strength, effect.ior, effect.speed
                ))
                .font_size(11.0)
                .text_color(theme.accent),
        )
}

/// Build the complete UI layout
fn build_ui(
    theme: &Theme,
    effects: &[DisplacementEffect],
    width: f32,
    height: f32,
    paused: bool,
) -> View {
    let card_width = (width - 72.0) / 2.0; // 24px padding + 24px gap + 24px padding

    // Build the 2x2 grid of cards
    let row1 = View::new()
        .with_style(|s| s.row().gap(24.0).justify(JustifyContent::Center))
        .child(build_effect_card(&effects[0], theme, card_width))
        .child(build_effect_card(&effects[1], theme, card_width));

    let row2 = View::new()
        .with_style(|s| s.row().gap(24.0).justify(JustifyContent::Center))
        .child(build_effect_card(&effects[2], theme, card_width))
        .child(build_effect_card(&effects[3], theme, card_width));

    let status = if paused { "PAUSED" } else { "PLAYING" };

    // Main layout
    View::new()
        .with_style(|s| {
            s.width(width)
                .height(height)
                .background(theme.bg)
                .column()
                .align(AlignItems::Center)
                .padding(24.0)
                .gap(20.0)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(8.0))
                .child(
                    View::new()
                        .text("Displacement Effects")
                        .font_size(28.0)
                        .text_color(theme.text),
                )
                .child(
                    View::new()
                        .text("Animated light-bending effects for optical materials")
                        .font_size(14.0)
                        .text_color(theme.text_dim),
                ),
        )
        // Cards grid
        .child(
            View::new()
                .with_style(|s| s.column().gap(20.0).flex_grow(1.0))
                .child(row1)
                .child(row2),
        )
        // Footer
        .child(
            View::new()
                .text(&format!("Space: Pause/Play ({})  |  Q: Quit", status))
                .font_size(12.0)
                .text_color(theme.text_dim),
        )
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    effects: Vec<DisplacementEffect>,
    start_time: Instant,
    paused: bool,
    pause_time: f32,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            effects: create_effects(),
            start_time: Instant::now(),
            paused: false,
            pause_time: 0.0,
        }
    }

    fn get_time(&self) -> f32 {
        if self.paused {
            self.pause_time
        } else {
            self.start_time.elapsed().as_secs_f32()
        }
    }

    fn toggle_pause(&mut self) {
        if self.paused {
            // Resume: adjust start time to maintain continuity
            let elapsed_since_pause = self.pause_time;
            self.start_time =
                Instant::now() - std::time::Duration::from_secs_f32(elapsed_since_pause);
            self.paused = false;
        } else {
            // Pause: save current time
            self.pause_time = self.start_time.elapsed().as_secs_f32();
            self.paused = true;
        }
    }

    fn render(&mut self) {
        // Get time before borrowing renderer
        let time = self.get_time();
        let paused = self.paused;

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        let (w, h) = renderer.size();
        let theme = Theme::dark();

        // Build UI with View/ViewTree API
        let ui = build_ui(&theme, &self.effects, w, h, paused);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        // Layout with text measurement
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("compositor should have text support");
        tree.compute_layout_with_text(w, h, text_renderer)
            .expect("layout computation failed");

        // Generate quads and text from ViewTree
        let quads = tree.generate_quads();
        let positioned_text = tree.generate_positioned_text();

        // Queue positioned text
        renderer
            .compositor_mut()
            .queue_positioned_text(&positioned_text);

        // Render frame
        let clear_color = wgpu::Color {
            r: theme.bg.r as f64,
            g: theme.bg.g as f64,
            b: theme.bg.b as f64,
            a: 1.0,
        };

        let frame = match renderer.frame(clear_color, time) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("Frame error: {:?}", e);
                return;
            }
        };

        if let Err(e) = frame.quads(&quads).present() {
            eprintln!("Present error: {:?}", e);
        }
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Displacement Effects Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let renderer =
            pollster::block_on(Renderer::from_arc_window(window.clone(), size.width, size.height))
                .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("Displacement Effects Demo");
        println!("========================");
        println!("Controls:");
        println!("  Space - Pause/Resume animation");
        println!("  Q     - Quit");
        println!();
        println!("This demo uses the View/Style API with inline materials:");
        println!();
        println!("  View::new()");
        println!("      .with_style(|s| s");
        println!("          .with_material(");
        println!("              Material::new()");
        println!("                  .displacement(0.15, 1.5)");
        println!("                  .displacement_mode(DisplacementMode::Pulse)");
        println!("          )");
        println!("      );");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.toggle_pause();
                            if let Some(window) = self.window.as_ref() {
                                window.request_redraw();
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
                // Request continuous redraws for animation
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

// ============================================================================
// Entry Point
// ============================================================================

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
