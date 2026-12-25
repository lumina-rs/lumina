//! Surface Effects Demo
//!
//! Showcases Lumina's animated procedural surface effects:
//!
//! - **Static**: Subtle constant refraction pattern (glass, ice)
//! - **Shimmer**: Iridescent color shift (holographic, oil on water)
//! - **Pulse**: Radial energy waves (force fields, shields)
//! - **Ripple**: Concentric caustic patterns (water surface, impacts)
//!
//! Surface effects add visual interest through animated color overlays,
//! not actual optical distortion. They're great for sci-fi UIs, energy
//! fields, and dynamic materials.
//!
//! ## API Usage
//!
//! ```ignore
//! use lumina::{Style, Material, SurfaceEffect};
//!
//! // High-level View/Style API with inline materials
//! View::new()
//!     .with_style(|s| s
//!         .background(Color::WHITE.with_alpha(0.2))
//!         .with_material(
//!             Material::new()
//!                 .surface_effect(SurfaceEffect::Pulse, 0.15) // effect, intensity
//!                 .surface_effect_speed(1.5)                   // animation speed
//!         )
//!     );
//!
//! // Combine with other optical effects
//! View::new()
//!     .with_style(|s| s.with_material(
//!         Material::new()
//!             .specular(0.3, 16.0)
//!             .surface_effect(SurfaceEffect::Shimmer, 0.1)
//!     ));
//! ```
//!
//! Controls:
//! - **Q/Escape**: Quit
//! - **Space**: Pause/resume animation

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, JustifyContent, Material, Radius, Space, SurfaceEffect, TextTier, View,
    ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 900;
const WINDOW_HEIGHT: u32 = 700;
/// Page padding and the gap between cards: the card width is computed from
/// it, so it is a measure rather than a step.
const GUTTER: f32 = 24.0;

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
            bg: Color::srgba(0.06, 0.06, 0.09, 1.0),
            card_bg: Color::srgba(0.10, 0.10, 0.14, 1.0),
            text: Color::srgba(0.95, 0.95, 0.97, 1.0),
            text_dim: Color::srgba(0.55, 0.58, 0.65, 1.0),
            accent: Color::srgba(0.4, 0.7, 1.0, 1.0),
        }
    }
}

// ============================================================================
// Surface Effect Configuration
// ============================================================================

struct EffectConfig {
    title: &'static str,
    description: &'static str,
    effect: SurfaceEffect,
    intensity: f32,
    chromatic: f32,
    speed: f32,
    color: Color,
}

fn create_effects() -> Vec<EffectConfig> {
    vec![
        EffectConfig {
            title: "Static",
            description: "Constant refraction - glass, ice, crystal",
            effect: SurfaceEffect::Static,
            intensity: 0.12,
            chromatic: 1.45,
            speed: 1.0,
            color: Color::srgba(0.7, 0.85, 0.95, 0.8),
        },
        EffectConfig {
            title: "Shimmer",
            description: "Iridescent shift - holographic, oil on water",
            effect: SurfaceEffect::Shimmer,
            intensity: 0.15,
            chromatic: 1.3,
            speed: 2.0,
            color: Color::srgba(1.0, 0.85, 0.6, 0.75),
        },
        EffectConfig {
            title: "Pulse",
            description: "Radial energy - force fields, shields",
            effect: SurfaceEffect::Pulse,
            intensity: 0.18,
            chromatic: 1.6,
            speed: 1.2,
            color: Color::srgba(0.4, 0.7, 1.0, 0.7),
        },
        EffectConfig {
            title: "Ripple",
            description: "Concentric caustics - water, impacts",
            effect: SurfaceEffect::Ripple,
            intensity: 0.2,
            chromatic: 1.4,
            speed: 1.0,
            color: Color::srgba(0.5, 0.9, 0.8, 0.75),
        },
    ]
}

// ============================================================================
// View Builders
// ============================================================================

/// Build a single effect card with surface effect material
fn build_effect_card(config: &EffectConfig, theme: &Theme, width: f32) -> View {
    // Create the surface effect material
    let material = Material::new()
        .surface_effect(config.effect, config.intensity)
        .surface_effect_chromatic(config.chromatic)
        .surface_effect_speed(config.speed)
        .specular(0.25, 16.0)
        .border(1.0, Color::WHITE.with_alpha(0.15));

    // Card container
    View::new()
        .with_style(|s| {
            s.width(width)
                .column()
                .background(theme.card_bg)
                .corner_radius(Radius::Px(16.0))
                .padding(Space::Lg)
                .gap(Space::Lg)
        })
        // Effect panel with surface effect
        .child(View::new().with_style(|s| {
            s.height(140.0)
                .background(config.color)
                .corner_radius(Radius::Xl)
                .with_material(material)
        }))
        // Title
        .child(
            View::new()
                .text(config.title)
                .text_tier(TextTier::Subtitle)
                .text_color(theme.text),
        )
        // Description
        .child(
            View::new()
                .text(config.description)
                .text_tier(TextTier::Caption)
                .text_color(theme.text_dim),
        )
        // Parameters
        .child(
            View::new()
                .text(format!(
                    "intensity: {:.2}  chromatic: {:.2}  speed: {:.1}x",
                    config.intensity, config.chromatic, config.speed
                ))
                .text_tier(TextTier::Footnote)
                .text_color(theme.accent),
        )
}

/// Build the complete UI layout
fn build_ui(
    theme: &Theme,
    effects: &[EffectConfig],
    width: f32,
    height: f32,
    paused: bool,
) -> View {
    let card_width = (width - GUTTER * 3.0) / 2.0;

    // Build the 2x2 grid of cards
    let row1 = View::new()
        .with_style(|s| {
            s.row()
                .gap(Space::Px(GUTTER))
                .justify(JustifyContent::Center)
        })
        .child(build_effect_card(&effects[0], theme, card_width))
        .child(build_effect_card(&effects[1], theme, card_width));

    let row2 = View::new()
        .with_style(|s| {
            s.row()
                .gap(Space::Px(GUTTER))
                .justify(JustifyContent::Center)
        })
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
                .padding(Space::Px(GUTTER))
                .gap(Space::Xl)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(Space::Md))
                .child(
                    View::new()
                        .text("Surface Effects")
                        .text_tier(TextTier::Title)
                        .text_color(theme.text),
                )
                .child(
                    View::new()
                        .text("Animated procedural overlays for dynamic materials")
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_dim),
                ),
        )
        // Cards grid
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Xl).flex_grow(1.0))
                .child(row1)
                .child(row2),
        )
        // Footer
        .child(
            View::new()
                .text(format!("Space: Pause/Play ({})  |  Q: Quit", status))
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_dim),
        )
}

// ============================================================================
// Application
// ============================================================================

struct SurfaceEffectApp {
    effects: Vec<EffectConfig>,
    /// Animation clock in visible seconds — advanced by the paced frame
    /// delta, so it freezes automatically while the window is hidden and
    /// (separately) while the user pauses.
    anim_time: f64,
    paused: bool,
    tree: Option<ViewTree>,
}

impl SurfaceEffectApp {
    fn new() -> Self {
        Self {
            effects: create_effects(),
            anim_time: 0.0,
            paused: false,
            tree: None,
        }
    }

    fn rebuild_tree(&mut self, renderer: &mut lumina::Renderer) {
        let (w, h) = renderer.size();
        let theme = Theme::dark();
        let ui = build_ui(&theme, &self.effects, w, h, self.paused);
        let tree = self.tree.get_or_insert_with(|| {
            ViewTree::new(build_ui(&theme, &self.effects, w, h, self.paused)).expect("tree")
        });
        let _ = tree.set_root(ui);
        renderer
            .layout_view_tree(tree, w, h, 0.0)
            .expect("layout computation failed");
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl App for SurfaceEffectApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        self.rebuild_tree(renderer);
        println!("Surface Effects Demo");
        println!("====================");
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
        println!("                  .surface_effect(SurfaceEffect::Pulse, 0.15)");
        println!("          )");
        println!("      );");
        Ok(())
    }

    // Animate continuously while visible and running; idle when paused.
    // Occlusion still stops rendering regardless of this flag.
    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                        cx.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.paused = !self.paused;
                        self.rebuild_tree(cx.renderer);
                        cx.request_frame();
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(_) => {
                self.rebuild_tree(cx.renderer);
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if !self.paused {
            self.anim_time += f64::from(frame.dt);
        }
        let time = self.anim_time;
        let theme = Theme::dark();

        let clear_color = wgpu::Color {
            r: theme.bg.linear_r() as f64,
            g: theme.bg.linear_g() as f64,
            b: theme.bg.linear_b() as f64,
            a: 1.0,
        };

        let mut render_frame = frame.renderer.frame(clear_color, time)?;
        if let Some(tree) = self.tree.as_mut() {
            render_frame = render_frame.animated_view_tree(tree);
        }
        render_frame.present()?;

        Ok(())
    }
}

// ============================================================================
// Entry Point
// ============================================================================

fn main() {
    AppLoop::new("Lumina - Surface Effects Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(SurfaceEffectApp::new())
        .expect("event loop failed");
}
