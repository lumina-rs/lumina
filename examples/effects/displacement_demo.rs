//! Displacement Effects Demo
//!
//! Showcases Lumina's UV displacement effects for optical distortion:
//!
//! - **ConvexLens**: Center magnifies, edges compress (refractive lens)
//! - **ConcaveLens**: Center shrinks, edges expand (fisheye)
//! - **Ripple**: Animated concentric waves (water surface)
//! - **HeatHaze**: Animated noise shimmer (heat distortion)
//! - **Swirl**: Rotational vortex (portal effects)
//!
//! Unlike surface effects (color overlays), displacement effects actually
//! distort the UV coordinates used to sample the backdrop, creating
//! realistic refraction like looking through glass or water.
//!
//! Controls:
//! - **Q/Escape**: Quit
//! - **Space**: Pause/resume animation

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::{PresentationMode, RenderError, Renderer, RendererConfig};
use lumina::compositor::BackdropConfig;
use lumina::{DisplacementShape, Material, Quad};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 900;
const WINDOW_HEIGHT: u32 = 600;

// ============================================================================
// Displacement Effect Configuration
// ============================================================================

struct DisplacementConfig {
    title: &'static str,
    shape: DisplacementShape,
    strength: f32,
    ior: f32,
    color: Color,
}

fn create_displacement_configs() -> Vec<DisplacementConfig> {
    vec![
        DisplacementConfig {
            title: "Convex Lens",
            shape: DisplacementShape::ConvexLens,
            strength: 0.3,
            ior: 1.5,
            color: Color::srgba(0.3, 0.6, 1.0, 0.3),
        },
        DisplacementConfig {
            title: "Concave Lens",
            shape: DisplacementShape::ConcaveLens,
            strength: 0.3,
            ior: 1.5,
            color: Color::srgba(1.0, 0.5, 0.3, 0.3),
        },
        DisplacementConfig {
            title: "Ripple",
            shape: DisplacementShape::Ripple,
            strength: 0.1,
            ior: 2.0, // wave frequency
            color: Color::srgba(0.2, 0.7, 0.9, 0.3),
        },
        DisplacementConfig {
            title: "Heat Haze",
            shape: DisplacementShape::HeatHaze,
            strength: 0.05,
            ior: 1.5, // noise scale
            color: Color::srgba(1.0, 0.6, 0.2, 0.3),
        },
        DisplacementConfig {
            title: "Swirl",
            shape: DisplacementShape::Swirl,
            strength: 0.8,
            ior: 2.0, // falloff
            color: Color::srgba(0.6, 0.3, 0.9, 0.3),
        },
    ]
}

// ============================================================================
// Application State
// ============================================================================

struct DisplacementDemo {
    configs: Vec<DisplacementConfig>,
    paused: bool,
    animation_time: f64,
}

impl DisplacementDemo {
    fn new() -> Self {
        Self {
            configs: create_displacement_configs(),
            paused: false,
            animation_time: 0.0,
        }
    }
}

impl App for DisplacementDemo {
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        println!("UV Displacement Effects Demo");
        println!("============================");
        println!("Controls:");
        println!("  Space - Pause/Resume animation");
        println!("  Q/Esc - Quit");
        println!();
        println!("Effects shown (left to right):");
        for config in &self.configs {
            println!(
                "  - {}: shape={:?}, strength={:.2}, ior={:.1}",
                config.title, config.shape, config.strength, config.ior
            );
        }
        Ok(())
    }

    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::KeyQ | KeyCode::Escape) => cx.exit(),
                PhysicalKey::Code(KeyCode::Space) => {
                    self.paused = !self.paused;
                    println!(
                        "Animation {}",
                        if self.paused { "PAUSED" } else { "RESUMED" }
                    );
                    cx.request_frame();
                }
                _ => {}
            }
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if !self.paused {
            self.animation_time += f64::from(frame.dt);
        }
        let time = self.animation_time;
        let (w, h) = (frame.width, frame.height);
        let compositor = frame.renderer.compositor_mut();

        // Build quads
        let mut quads = Vec::new();

        // === Background with colorful stripes to show displacement ===

        // Base dark background
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(w, h)
                .color(Color::srgba(0.08, 0.08, 0.12, 1.0)),
        );

        // Vertical stripes
        let v_stripes = (w / 20.0).ceil() as usize + 1;
        for i in 0..v_stripes {
            let x = i as f32 * 20.0;
            let color = if i % 2 == 0 {
                Color::srgba(0.3, 0.5, 0.8, 1.0)
            } else {
                Color::srgba(0.8, 0.5, 0.3, 1.0)
            };
            quads.push(Quad::new().at(x, 0.0).size(10.0, h).color(color));
        }

        // Horizontal stripes (semi-transparent)
        let h_stripes = (h / 20.0).ceil() as usize + 1;
        for i in 0..h_stripes {
            let y = i as f32 * 20.0;
            let color = if i % 2 == 0 {
                Color::srgba(0.2, 0.7, 0.3, 0.4)
            } else {
                Color::srgba(0.7, 0.2, 0.6, 0.4)
            };
            quads.push(Quad::new().at(0.0, y).size(w, 10.0).color(color));
        }

        // === Displacement effect panels ===
        let panel_width = 150.0;
        let panel_height = 150.0;
        let gap = 20.0;
        let start_x = (w - (5.0 * panel_width + 4.0 * gap)) / 2.0;
        let panel_y = (h - panel_height) / 2.0;

        for (i, config) in self.configs.iter().enumerate() {
            let x = start_x + i as f32 * (panel_width + gap);

            // Create backdrop config with displacement
            let mut backdrop_config = BackdropConfig::default().blur_radius(8.0).vibrancy(1.1);
            backdrop_config.displacement_shape = config.shape as u32;
            backdrop_config.displacement_strength = config.strength;
            backdrop_config.displacement_ior = config.ior;
            // Use continuous-curvature squircle corners (0.6) for lens effects
            // This provides G2+ continuous curvature, eliminating diagonal artifacts
            if config.shape == DisplacementShape::ConvexLens
                || config.shape == DisplacementShape::ConcaveLens
            {
                backdrop_config.corner_smoothing = 0.6;
            }

            // Panel with backdrop blur and displacement
            let material = Material::new()
                .backdrop_blur(backdrop_config)
                .specular(0.3, 20.0)
                .border(1.0, Color::WHITE.with_alpha(0.2))
                .build()
                .expect("displacement material has no shadows");

            let material_id = compositor
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(material);

            quads.push(
                Quad::new()
                    .at(x, panel_y)
                    .size(panel_width, panel_height)
                    .color(config.color)
                    .corner_radius(16.0)
                    .material(material_id),
            );

            // Panel label pill sits above the backdrop z (0.0) so auto-backdrop keeps it sharp.
            #[cfg(feature = "text")]
            {
                let label_y = panel_y + panel_height + 10.0;
                quads.push(
                    Quad::new()
                        .at(x, label_y)
                        .size(panel_width, 28.0)
                        .z(2.0)
                        .color(Color::srgba(0.06, 0.06, 0.10, 0.85))
                        .corner_radius(8.0),
                );
                compositor
                    .text(config.title)
                    .at(x + 12.0, label_y + 6.0)
                    .size(14.0)
                    .color(Color::WHITE)
                    .z(3.0)
                    .queue();
            }
        }

        // === HUD header and footer ===
        #[cfg(feature = "text")]
        {
            quads.push(
                Quad::new()
                    .at(0.0, 0.0)
                    .size(w, 42.0)
                    .z(2.0)
                    .color(Color::srgba(0.06, 0.06, 0.10, 0.85)),
            );
            compositor
                .text("UV Displacement Effects")
                .at(16.0, 11.0)
                .size(18.0)
                .color(Color::WHITE)
                .z(3.0)
                .queue();

            if self.paused {
                compositor
                    .text("PAUSED")
                    .at(w - 84.0, 13.0)
                    .size(14.0)
                    .color(Color::srgba(1.0, 0.78, 0.3, 1.0))
                    .z(3.0)
                    .queue();
            }

            quads.push(
                Quad::new()
                    .at(0.0, h - 34.0)
                    .size(w, 34.0)
                    .z(2.0)
                    .color(Color::srgba(0.06, 0.06, 0.10, 0.85)),
            );
            compositor
                .text("Space: Pause/Resume  |  Q/Esc: Quit")
                .at(16.0, h - 24.0)
                .size(13.0)
                .color(Color::WHITE.with_alpha(0.85))
                .z(3.0)
                .queue();
        }

        // === Render with auto-backdrop ===
        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    let config = RendererConfig::default()
        .with_presentation_mode(PresentationMode::Vsync)
        .with_max_backdrop_regions(8);
    if let Err(e) = AppLoop::new("Lumina - UV Displacement Effects Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .renderer_config(config)
        .run(DisplacementDemo::new())
    {
        eprintln!("Event loop error: {e}");
    }
}
