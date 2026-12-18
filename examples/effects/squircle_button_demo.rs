//! Interactive Squircle Button Demo
//!
//! Showcases a squircle button with real-time adjustable effects:
//! - Squircle corner smoothing (standard to superellipse)
//! - UV displacement effects (ConvexLens, ConcaveLens, Ripple, HeatHaze, Swirl, EdgeBand)
//! - Backdrop blur with vibrancy
//! - Specular highlights with dynamic lighting
//!
//! Controls:
//!   **Corner Smoothing**
//!   1/2/3       - Preset: Standard (0.0) / Squircle (0.6) / Superellipse (1.0)
//!   [/]         - Adjust corner smoothing +/- 0.05
//!
//!   **Displacement**
//!   D           - Cycle displacement shape (None/ConvexLens/ConcaveLens/Ripple/HeatHaze/Swirl/EdgeBand)
//!   Up/Down     - Adjust center displacement strength +/- 0.02
//!   E/T         - Adjust edge refraction strength +/- 0.02
//!   Left/Right  - Adjust IOR (index of refraction) +/- 0.1
//!
//!   **Backdrop Blur & Vibrancy**
//!   B/N         - Adjust blur radius +/- 2.0
//!   V/C         - Adjust vibrancy +/- 0.1
//!   I/K         - Adjust brightness +/- 0.05
//!
//!   **Specular & Lighting**
//!   S           - Toggle specular highlights
//!   L           - Cycle lighting mode (Static/Cursor/Animated)
//!   +/-         - Adjust specular intensity +/- 0.1
//!
//!   **General**
//!   Space       - Pause/resume animation
//!   R           - Reset all settings to defaults
//!   H           - Toggle on-screen help overlay (also prints controls)
//!   Q/Escape    - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::time::Instant;

use lumina::api::{AlignItems, JustifyContent};
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::{RenderError, Renderer};
use lumina::compositor::BackdropConfig;
use lumina::layout::ViewTree;
use lumina::{
    Color, DisplacementShape, LightingMode, Material, Quad, Radius, Space, TextTier, View,
};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 1200;
const WINDOW_HEIGHT: u32 = 800;
const FPS_SAMPLE_COUNT: usize = 120;

// Button dimensions
const BUTTON_WIDTH: f32 = 320.0;
const BUTTON_HEIGHT: f32 = 100.0;
const CORNER_RADIUS: Radius = Radius::Px(32.0);

// Preview button dimensions. `update_preview_bounds` rebuilds the hit areas
// from these by hand, so the layout spells them as measures, not steps.
const PREVIEW_SIZE: f32 = 70.0;
const PREVIEW_GAP: f32 = 15.0;
const PREVIEW_LABEL_GAP: f32 = 6.0;
const PREVIEW_SECTION_GAP: f32 = 16.0;
const STATUS_LINE_GAP: f32 = 4.0;
const FOOTNOTE_LINE_HEIGHT: f32 = 14.3;
const PAGE_PADDING: f32 = 30.0;

// ============================================================================
// Button Settings
// ============================================================================

#[derive(Clone, Copy)]
struct ButtonSettings {
    // Corner smoothing
    corner_smoothing: f32,

    // Displacement
    displacement_shape: DisplacementShape,
    displacement_strength: f32,
    displacement_edge_strength: f32,
    displacement_ior: f32,

    // Backdrop blur
    blur_radius: f32,
    vibrancy: f32,
    brightness: f32,

    // Specular
    specular_enabled: bool,
    specular_intensity: f32,
    specular_power: f32,
    lighting_mode: LightingMode,
}

impl Default for ButtonSettings {
    fn default() -> Self {
        Self {
            corner_smoothing: 0.6, // Squircle by default

            displacement_shape: DisplacementShape::ConvexLens,
            displacement_strength: 0.15,
            displacement_edge_strength: 0.08,
            displacement_ior: 1.5,

            blur_radius: 20.0,
            vibrancy: 1.2,
            brightness: -0.05,

            specular_enabled: true,
            specular_intensity: 0.5,
            specular_power: 12.0,
            lighting_mode: LightingMode::Cursor,
        }
    }
}

/// The edge band the measured glass presets use, logical px.
const MEASURED_EDGE_PULL: f32 = 51.5;
const MEASURED_EDGE_WIDTH: f32 = 5.8;

impl ButtonSettings {
    fn displacement_name(&self) -> &'static str {
        match self.displacement_shape {
            DisplacementShape::None => "None",
            DisplacementShape::ConvexLens => "ConvexLens (Refractive Glass)",
            DisplacementShape::ConcaveLens => "ConcaveLens (Fisheye)",
            DisplacementShape::Ripple => "Ripple (Animated)",
            DisplacementShape::HeatHaze => "HeatHaze (Animated)",
            DisplacementShape::Swirl => "Swirl (Animated)",
            DisplacementShape::EdgeBand => "EdgeBand (measured glass)",
            _ => "Other",
        }
    }

    fn short_displacement_name(&self) -> &'static str {
        match self.displacement_shape {
            DisplacementShape::None => "None",
            DisplacementShape::ConvexLens => "ConvexLens",
            DisplacementShape::ConcaveLens => "ConcaveLens",
            DisplacementShape::Ripple => "Ripple",
            DisplacementShape::HeatHaze => "HeatHaze",
            DisplacementShape::Swirl => "Swirl",
            DisplacementShape::EdgeBand => "EdgeBand",
            _ => "Other",
        }
    }

    fn lighting_mode_name(&self) -> &'static str {
        match self.lighting_mode {
            LightingMode::Static => "Static",
            LightingMode::Cursor => "Cursor-Reactive",
            LightingMode::Animated => "Animated",
            _ => "Other",
        }
    }

    fn corner_smoothing_name(&self) -> &'static str {
        if self.corner_smoothing < 0.1 {
            "Standard"
        } else if self.corner_smoothing < 0.7 {
            "Squircle"
        } else {
            "Superellipse"
        }
    }

    fn cycle_displacement(&mut self) {
        self.displacement_shape = match self.displacement_shape {
            DisplacementShape::None => DisplacementShape::ConvexLens,
            DisplacementShape::ConvexLens => DisplacementShape::ConcaveLens,
            DisplacementShape::ConcaveLens => DisplacementShape::Ripple,
            DisplacementShape::Ripple => DisplacementShape::HeatHaze,
            DisplacementShape::HeatHaze => DisplacementShape::Swirl,
            DisplacementShape::Swirl => DisplacementShape::EdgeBand,
            DisplacementShape::EdgeBand | _ => DisplacementShape::None,
        };
    }

    fn cycle_lighting_mode(&mut self) {
        self.lighting_mode = match self.lighting_mode {
            LightingMode::Static => LightingMode::Cursor,
            LightingMode::Cursor => LightingMode::Animated,
            LightingMode::Animated | _ => LightingMode::Static,
        };
    }

    /// Build material for the main button
    fn build_button_material(&self) -> Material {
        let mut backdrop_config = BackdropConfig::default()
            .blur_radius(self.blur_radius)
            .vibrancy(self.vibrancy)
            .brightness(self.brightness);
        backdrop_config.displacement_shape = self.displacement_shape as u32;
        backdrop_config.displacement_strength = self.displacement_strength;
        backdrop_config.displacement_edge_strength = self.displacement_edge_strength;
        backdrop_config.displacement_ior = self.displacement_ior;
        backdrop_config.corner_smoothing = self.corner_smoothing;
        if self.displacement_shape == DisplacementShape::EdgeBand {
            backdrop_config = backdrop_config.edge_band(MEASURED_EDGE_PULL, MEASURED_EDGE_WIDTH);
        }

        let mut material = Material::new()
            .corner_smoothing(self.corner_smoothing)
            .backdrop_blur(backdrop_config)
            .border(1.5, Color::WHITE.with_alpha(0.25))
            .shadow(24.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [0.0, 8.0])
            .bevel(0.15, 20.0);

        if self.specular_enabled {
            material = material
                .specular(self.specular_intensity, self.specular_power)
                .light_position(0.5, 0.0)
                .dynamic_lighting(self.lighting_mode, 0.5);
        }

        material
    }

    /// Build material for preview buttons
    fn build_preview_material(&self, shape: DisplacementShape, is_selected: bool) -> Material {
        let mut preview_backdrop = BackdropConfig::default().blur_radius(8.0).vibrancy(1.1);
        preview_backdrop.displacement_shape = shape as u32;
        preview_backdrop.displacement_strength = 0.2;
        preview_backdrop.displacement_ior = 1.5;
        if shape == DisplacementShape::EdgeBand {
            preview_backdrop = preview_backdrop.edge_band(MEASURED_EDGE_PULL, MEASURED_EDGE_WIDTH);
        }

        Material::new()
            .corner_smoothing(0.6)
            .backdrop_blur(preview_backdrop)
            .border(
                if is_selected { 2.5 } else { 1.0 },
                if is_selected {
                    Color::srgba(0.4, 0.8, 1.0, 1.0)
                } else {
                    Color::WHITE.with_alpha(0.2)
                },
            )
    }
}

// ============================================================================
// UI Building
// ============================================================================

/// Build a preview button for a displacement shape
fn build_preview_button(shape: DisplacementShape, label: &str, settings: &ButtonSettings) -> View {
    let is_selected = shape as u32 == settings.displacement_shape as u32;
    let material = settings.build_preview_material(shape, is_selected);

    View::new()
        .with_style(|s| {
            s.column()
                .align(AlignItems::Center)
                .gap(Space::Px(PREVIEW_LABEL_GAP))
        })
        .child(View::new().with_style(|s| {
            s.width(PREVIEW_SIZE)
                .height(PREVIEW_SIZE)
                .background(if is_selected {
                    Color::srgba(0.2, 0.5, 0.8, 0.6)
                } else {
                    Color::srgba(0.1, 0.1, 0.15, 0.6)
                })
                .corner_radius(Radius::Px(14.0))
                .with_material(material)
        }))
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Footnote)
                .text_color(if is_selected {
                    Color::srgba(0.6, 0.9, 1.0, 1.0)
                } else {
                    Color::srgba(1.0, 1.0, 1.0, 0.5)
                }),
        )
}

/// Build the main UI layout
fn build_ui(settings: &ButtonSettings, paused: bool, w: f32, h: f32) -> View {
    let button_material = settings.build_button_material();

    let paused_prefix = if paused { "PAUSED  |  " } else { "" };
    let status_line_1 = format!(
        "{paused_prefix}Smoothing: {:.2} ({})  |  Disp: {:.2}  |  Edge: {:.2}  |  IOR: {:.1}",
        settings.corner_smoothing,
        settings.corner_smoothing_name(),
        settings.displacement_strength,
        settings.displacement_edge_strength,
        settings.displacement_ior,
    );
    let specular_state = if settings.specular_enabled {
        "ON"
    } else {
        "OFF"
    };
    let status_line_2 = format!(
        "Blur: {:.0}  |  Vibrancy: {:.1}  |  Brightness: {:+.2}  |  Specular: {} ({:.1})  |  Lighting: {}",
        settings.blur_radius,
        settings.vibrancy,
        settings.brightness,
        specular_state,
        settings.specular_intensity,
        settings.lighting_mode_name(),
    );

    View::new()
        .with_style(|s| {
            s.width(w)
                .height(h)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding(Space::Px(PAGE_PADDING))
        })
        // Header section
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(Space::Md))
                .child(
                    View::new()
                        .text("Interactive Squircle Button Demo")
                        .text_tier(TextTier::Title)
                        .text_color(Color::WHITE),
                )
                .child(
                    View::new()
                        .text("Click a shape below or press: D: Cycle | Up/Down: Disp | E/T: Edge | Left/Right: IOR | Space: Pause | H: Help")
                        .text_tier(TextTier::Caption)
                        .text_color(Color::srgba(1.0, 1.0, 1.0, 0.55)),
                ),
        )
        // Main button section
        .child(
            View::new()
                .with_style(|s| {
                    s.width(BUTTON_WIDTH)
                        .height(BUTTON_HEIGHT)
                        .background(Color::srgba(0.15, 0.15, 0.2, 0.7))
                        .corner_radius(CORNER_RADIUS)
                        .column()
                        .align(AlignItems::Center)
                        .justify(JustifyContent::Center)
                        .gap(Space::Md)
                        .with_material(button_material)
                })
                .child(
                    View::new()
                        .text("Squircle Button")
                        .text_tier(TextTier::Subtitle)
                        .text_color(Color::WHITE)
                        .text_shadow(Color::BLACK.with_alpha(0.5), [2.0, 2.0]),
                )
                .child(
                    View::new()
                        .text(settings.short_displacement_name())
                        .text_tier(TextTier::Callout)
                        .text_color(Color::srgba(0.7, 0.9, 1.0, 0.9)),
                ),
        )
        // Preview buttons section
        .child(
            View::new()
                .with_style(|s| {
                    s.column()
                        .align(AlignItems::Center)
                        .gap(Space::Px(PREVIEW_SECTION_GAP))
                })
                .child(
                    View::new()
                        .with_style(|s| s.row().gap(Space::Px(PREVIEW_GAP)))
                        .child(build_preview_button(DisplacementShape::None, "None", settings))
                        .child(build_preview_button(DisplacementShape::ConvexLens, "Convex", settings))
                        .child(build_preview_button(DisplacementShape::ConcaveLens, "Concave", settings))
                        .child(build_preview_button(DisplacementShape::Ripple, "Ripple", settings))
                        .child(build_preview_button(DisplacementShape::HeatHaze, "Heat", settings))
                        .child(build_preview_button(DisplacementShape::Swirl, "Swirl", settings))
                        .child(build_preview_button(DisplacementShape::EdgeBand, "EdgeBand", settings)),
                )
                .child(
                    View::new()
                        .with_style(|s| {
                            s.column()
                                .align(AlignItems::Center)
                                .gap(Space::Px(STATUS_LINE_GAP))
                        })
                        .child(
                            View::new()
                                .text(&status_line_1)
                                .text_tier(TextTier::Footnote)
                                .text_color(if paused {
                                    Color::srgba(1.0, 0.82, 0.35, 0.9)
                                } else {
                                    Color::srgba(1.0, 1.0, 1.0, 0.55)
                                }),
                        )
                        .child(
                            View::new()
                                .text(&status_line_2)
                                .text_tier(TextTier::Footnote)
                                .text_color(Color::srgba(1.0, 1.0, 1.0, 0.45)),
                        ),
                ),
        )
}

/// Draw the centered controls modal above the backdrop layer.
#[cfg(feature = "text")]
fn push_help_overlay(quads: &mut Vec<Quad>, renderer: &mut Renderer, w: f32, h: f32) {
    let card_w = 560.0;
    let card_h = 510.0;
    let card_x = (w - card_w) * 0.5;
    let card_y = (h - card_h) * 0.5;

    // Scrim and modal card sit above backdrop z (0.0) so they render sharp.
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(w, h)
            .z(4.0)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.55)),
    );
    quads.push(
        Quad::new()
            .at(card_x, card_y)
            .size(card_w, card_h)
            .z(5.0)
            .color(Color::srgba(0.08, 0.09, 0.13, 0.96))
            .corner_radius(16.0)
            .border(1.5, Color::WHITE.with_alpha(0.22)),
    );

    let text_x = card_x + 24.0;
    let mut y = card_y + 20.0;

    renderer
        .text("Controls — Press H to close")
        .at(text_x, y)
        .z(6.0)
        .size(18.0)
        .font_weight(700)
        .color(Color::WHITE)
        .queue();
    y += 32.0;

    let sections: &[(&str, &[&str])] = &[
        (
            "Corner Smoothing",
            &[
                "1 / 2 / 3       Standard (0.0) / Squircle (0.6) / Superellipse (1.0)",
                "[ / ]           Adjust corner smoothing +/- 0.05",
            ],
        ),
        (
            "Displacement",
            &[
                "D / Click       Cycle or pick shape (incl. EdgeBand)",
                "Up / Down       Center displacement strength +/- 0.02",
                "E / T           Edge refraction strength +/- 0.02",
                "Left / Right    Index of refraction (IOR) +/- 0.1",
            ],
        ),
        (
            "Backdrop Blur & Vibrancy",
            &[
                "B / N           Blur radius +/- 2.0",
                "V / C           Vibrancy +/- 0.1",
                "I / K           Brightness +/- 0.05",
            ],
        ),
        (
            "Specular & Lighting",
            &[
                "S               Toggle specular highlights",
                "L               Cycle lighting mode (Static / Cursor / Animated)",
                "+ / -           Specular intensity +/- 0.1",
            ],
        ),
        (
            "General",
            &[
                "Space           Pause / resume animation",
                "R               Reset all settings to defaults",
                "H               Toggle this help overlay",
                "Q / Escape      Quit",
            ],
        ),
    ];

    for &(heading, rows) in sections {
        renderer
            .text(heading)
            .at(text_x, y)
            .z(6.0)
            .size(13.0)
            .font_weight(700)
            .color(Color::srgba(0.5, 0.85, 1.0, 1.0))
            .queue();
        y += 20.0;

        for &row in rows {
            renderer
                .text(row)
                .at(text_x + 8.0, y)
                .z(6.0)
                .size(12.5)
                .color(Color::WHITE.with_alpha(0.88))
                .queue();
            y += 18.0;
        }
        y += 8.0;
    }
}

/// Build animated background quads
fn build_background_quads(w: f32, h: f32, time: f64) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Dark gradient base
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(w, h)
            .gradient(Color::srgb(0.08, 0.08, 0.12), Color::srgb(0.15, 0.12, 0.18))
            .gradient_angle_degrees(135.0),
    );

    // Floating colorful shapes to show backdrop blur effect
    for i in 0..30 {
        // Phases in f64: an f32 phase grown from hours of uptime moves in
        // visible steps.
        let phase = f64::from(i) * 0.3 + time * 0.5;
        let x = (phase.sin() * 0.35 + 0.5) as f32 * w;
        let y = ((phase * 0.7).cos() * 0.35 + 0.5) as f32 * h;

        let hue = ((f64::from(i) / 30.0 + time * 0.05) % 1.0) as f32;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.7, 0.5);

        quads.push(
            Quad::new()
                .at(x - 40.0, y - 30.0)
                .size(80.0, 60.0)
                .color(Color::srgba(r, g, b, 0.9))
                .corner_radius(12.0),
        );
    }

    // Stripe pattern (visible through displacement)
    for i in 0..60 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.2, 0.4, 0.7, 0.6)
        } else {
            Color::srgba(0.7, 0.4, 0.2, 0.6)
        };
        quads.push(Quad::new().at(x, 0.0).size(10.0, h).color(color));
    }

    quads
}

/// HSL to RGB conversion.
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

// ============================================================================
// Application State
// ============================================================================

struct SquircleApp {
    settings: ButtonSettings,
    /// Animation clock in visible seconds — advanced by the paced frame
    /// delta, so it freezes automatically while the window is hidden and
    /// (separately) while the user pauses.
    anim_time: f64,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    paused: bool,
    #[cfg(feature = "text")]
    show_help: bool,
    cursor_pos: (f32, f32),
    // Preview button bounds for click detection: [(x, y, w, h, shape), ...]
    preview_bounds: Vec<(f32, f32, f32, f32, DisplacementShape)>,
}

impl SquircleApp {
    fn new() -> Self {
        Self {
            settings: ButtonSettings::default(),
            anim_time: 0.0,
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            paused: false,
            #[cfg(feature = "text")]
            show_help: false,
            cursor_pos: (0.0, 0.0),
            preview_bounds: Vec::new(),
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

    /// Check if a point is inside a rectangle
    fn point_in_rect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32) -> bool {
        px >= x && px <= x + w && py >= y && py <= y + h
    }

    /// Handle click at position, returns true if a preview button was clicked
    fn handle_click(&mut self, x: f32, y: f32) -> bool {
        for (bx, by, bw, bh, shape) in &self.preview_bounds {
            if Self::point_in_rect(x, y, *bx, *by, *bw, *bh) {
                self.settings.displacement_shape = *shape;
                println!("Displacement: {}", self.settings.displacement_name());
                return true;
            }
        }
        false
    }

    fn print_status(&self) {
        println!("\n=== Squircle Button Settings ===");
        println!(
            "Corner Smoothing: {:.2} ({})",
            self.settings.corner_smoothing,
            self.settings.corner_smoothing_name()
        );
        println!();
        println!("Displacement: {}", self.settings.displacement_name());
        println!(
            "  Center Strength: {:.2}",
            self.settings.displacement_strength
        );
        println!(
            "  Edge Strength: {:.2}",
            self.settings.displacement_edge_strength
        );
        println!("  IOR: {:.1}", self.settings.displacement_ior);
        println!();
        println!("Backdrop Blur:");
        println!("  Radius: {:.1}", self.settings.blur_radius);
        println!("  Vibrancy: {:.2}", self.settings.vibrancy);
        println!("  Brightness: {:.2}", self.settings.brightness);
        println!();
        println!(
            "Specular: {}",
            if self.settings.specular_enabled {
                "ON"
            } else {
                "OFF"
            }
        );
        if self.settings.specular_enabled {
            println!("  Intensity: {:.2}", self.settings.specular_intensity);
            println!("  Power: {:.1}", self.settings.specular_power);
            println!("  Lighting: {}", self.settings.lighting_mode_name());
        }
        println!("================================\n");
    }

    fn print_help() {
        println!("\n=== Controls ===");
        println!("Corner Smoothing:");
        println!("  1/2/3     - Preset: Standard/Squircle/Superellipse");
        println!("  [/]       - Adjust smoothing +/- 0.05");
        println!();
        println!("Displacement:");
        println!(
            "  D          - Cycle shape (None/ConvexLens/ConcaveLens/Ripple/HeatHaze/Swirl/EdgeBand)"
        );
        println!("  Up/Down    - Adjust center displacement strength +/- 0.02");
        println!("  E/T        - Adjust edge refraction strength +/- 0.02");
        println!("  Left/Right - Adjust IOR +/- 0.1");
        println!();
        println!("Backdrop Blur:");
        println!("  B/N       - Blur radius +/- 2.0");
        println!("  V/C       - Vibrancy +/- 0.1");
        println!("  I/K       - Brightness +/- 0.05");
        println!();
        println!("Specular:");
        println!("  S         - Toggle specular");
        println!("  L         - Cycle lighting mode");
        println!("  +/-       - Intensity +/- 0.1");
        println!();
        println!("General:");
        println!("  Space     - Pause/resume");
        println!("  R         - Reset to defaults");
        println!("  H         - Toggle on-screen help overlay");
        println!("  Q/Escape  - Quit");
        println!("================\n");
    }

    /// Update preview button bounds based on layout
    fn update_preview_bounds(&mut self, w: f32, h: f32) {
        self.preview_bounds.clear();

        // Calculate preview button positions (they're in a row at the bottom)
        // This matches the layout structure in build_ui
        let shapes = [
            DisplacementShape::None,
            DisplacementShape::ConvexLens,
            DisplacementShape::ConcaveLens,
            DisplacementShape::Ripple,
            DisplacementShape::HeatHaze,
            DisplacementShape::Swirl,
            DisplacementShape::EdgeBand,
        ];

        let count = shapes.len() as f32;
        let total_width = count * PREVIEW_SIZE + (count - 1.0) * PREVIEW_GAP;
        let start_x = (w - total_width) / 2.0;
        let status_block_h = 2.0 * FOOTNOTE_LINE_HEIGHT + STATUS_LINE_GAP;
        let item_h = PREVIEW_SIZE + PREVIEW_LABEL_GAP + FOOTNOTE_LINE_HEIGHT;
        let y = h - PAGE_PADDING - status_block_h - PREVIEW_SECTION_GAP - item_h;

        for (i, shape) in shapes.iter().enumerate() {
            let x = start_x + i as f32 * (PREVIEW_SIZE + PREVIEW_GAP);
            self.preview_bounds
                .push((x, y, PREVIEW_SIZE, item_h, *shape));
        }
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl App for SquircleApp {
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        println!("\n==========================================");
        println!("   Lumina Interactive Squircle Button Demo");
        println!("==========================================\n");
        println!("A showcase of squircle geometry with:");
        println!("  - Corner smoothing (standard to superellipse)");
        println!("  - UV displacement effects (refractive glass)");
        println!("  - Backdrop blur with vibrancy");
        println!("  - Dynamic specular lighting\n");

        Self::print_help();
        self.print_status();
        Ok(())
    }

    // Background shapes drift continuously; redraw every visible frame while
    // running, and idle while paused (occlusion still stops rendering).
    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = cx.renderer.to_logical(position.x as f32, position.y as f32);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                use winit::event::{ElementState, MouseButton};
                if *state == ElementState::Pressed && *button == MouseButton::Left {
                    let (x, y) = self.cursor_pos;
                    self.handle_click(x, y);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyQ) | PhysicalKey::Code(KeyCode::Escape) => {
                        cx.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.paused = !self.paused;
                        println!(
                            "Animation {}",
                            if self.paused { "PAUSED" } else { "RESUMED" }
                        );
                    }
                    PhysicalKey::Code(KeyCode::KeyH) => {
                        #[cfg(feature = "text")]
                        {
                            self.show_help = !self.show_help;
                        }
                        Self::print_help();
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.settings = ButtonSettings::default();
                        println!("Settings reset to defaults");
                        self.print_status();
                    }

                    // Corner smoothing presets
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.settings.corner_smoothing = 0.0;
                        println!("Corner: Standard (0.0)");
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.settings.corner_smoothing = 0.6;
                        println!("Corner: Squircle (0.6)");
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.settings.corner_smoothing = 1.0;
                        println!("Corner: Superellipse (1.0)");
                    }
                    PhysicalKey::Code(KeyCode::BracketLeft) => {
                        self.settings.corner_smoothing =
                            (self.settings.corner_smoothing - 0.05).max(0.0);
                        println!("Corner smoothing: {:.2}", self.settings.corner_smoothing);
                    }
                    PhysicalKey::Code(KeyCode::BracketRight) => {
                        self.settings.corner_smoothing =
                            (self.settings.corner_smoothing + 0.05).min(1.0);
                        println!("Corner smoothing: {:.2}", self.settings.corner_smoothing);
                    }

                    // Displacement
                    PhysicalKey::Code(KeyCode::KeyD) => {
                        self.settings.cycle_displacement();
                        println!("Displacement: {}", self.settings.displacement_name());
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.settings.displacement_strength =
                            (self.settings.displacement_strength + 0.02).min(0.5);
                        println!(
                            "Displacement strength: {:.2}",
                            self.settings.displacement_strength
                        );
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.settings.displacement_strength =
                            (self.settings.displacement_strength - 0.02).max(0.0);
                        println!(
                            "Displacement strength: {:.2}",
                            self.settings.displacement_strength
                        );
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        self.settings.displacement_ior =
                            (self.settings.displacement_ior + 0.1).min(3.0);
                        println!("IOR: {:.1}", self.settings.displacement_ior);
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        self.settings.displacement_ior =
                            (self.settings.displacement_ior - 0.1).max(1.0);
                        println!("IOR: {:.1}", self.settings.displacement_ior);
                    }
                    PhysicalKey::Code(KeyCode::KeyE) => {
                        self.settings.displacement_edge_strength =
                            (self.settings.displacement_edge_strength + 0.02).min(0.5);
                        println!(
                            "Edge strength: {:.2}",
                            self.settings.displacement_edge_strength
                        );
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.settings.displacement_edge_strength =
                            (self.settings.displacement_edge_strength - 0.02).max(0.0);
                        println!(
                            "Edge strength: {:.2}",
                            self.settings.displacement_edge_strength
                        );
                    }

                    // Backdrop blur
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        self.settings.blur_radius = (self.settings.blur_radius + 2.0).min(60.0);
                        println!("Blur radius: {:.1}", self.settings.blur_radius);
                    }
                    PhysicalKey::Code(KeyCode::KeyN) => {
                        self.settings.blur_radius = (self.settings.blur_radius - 2.0).max(0.0);
                        println!("Blur radius: {:.1}", self.settings.blur_radius);
                    }
                    PhysicalKey::Code(KeyCode::KeyV) => {
                        self.settings.vibrancy = (self.settings.vibrancy + 0.1).min(2.5);
                        println!("Vibrancy: {:.2}", self.settings.vibrancy);
                    }
                    PhysicalKey::Code(KeyCode::KeyC) => {
                        self.settings.vibrancy = (self.settings.vibrancy - 0.1).max(0.0);
                        println!("Vibrancy: {:.2}", self.settings.vibrancy);
                    }
                    PhysicalKey::Code(KeyCode::KeyI) => {
                        self.settings.brightness = (self.settings.brightness + 0.05).min(0.5);
                        println!("Brightness: {:.2}", self.settings.brightness);
                    }
                    PhysicalKey::Code(KeyCode::KeyK) => {
                        self.settings.brightness = (self.settings.brightness - 0.05).max(-0.5);
                        println!("Brightness: {:.2}", self.settings.brightness);
                    }

                    // Specular
                    PhysicalKey::Code(KeyCode::KeyS) => {
                        self.settings.specular_enabled = !self.settings.specular_enabled;
                        println!(
                            "Specular: {}",
                            if self.settings.specular_enabled {
                                "ON"
                            } else {
                                "OFF"
                            }
                        );
                    }
                    PhysicalKey::Code(KeyCode::KeyL) => {
                        self.settings.cycle_lighting_mode();
                        println!("Lighting: {}", self.settings.lighting_mode_name());
                    }
                    PhysicalKey::Code(KeyCode::Equal) | PhysicalKey::Code(KeyCode::NumpadAdd) => {
                        self.settings.specular_intensity =
                            (self.settings.specular_intensity + 0.1).min(1.0);
                        println!(
                            "Specular intensity: {:.2}",
                            self.settings.specular_intensity
                        );
                    }
                    PhysicalKey::Code(KeyCode::Minus)
                    | PhysicalKey::Code(KeyCode::NumpadSubtract) => {
                        self.settings.specular_intensity =
                            (self.settings.specular_intensity - 0.1).max(0.0);
                        println!(
                            "Specular intensity: {:.2}",
                            self.settings.specular_intensity
                        );
                    }

                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let frame_start = Instant::now();

        // Advance the animation only while running. frame.dt is paced —
        // already zero across any hidden interval — so this freezes on both
        // pause and occlusion without special-casing either.
        if !self.paused {
            self.anim_time += f64::from(frame.dt);
        }
        let time = self.anim_time;
        let (w, h) = (frame.width, frame.height);

        // Update preview button bounds (no borrow conflict now)
        self.update_preview_bounds(w, h);

        // Build animated background quads
        let background_quads = build_background_quads(w, h, time);

        // Build UI with ViewTree
        let ui = build_ui(&self.settings, self.paused, w, h);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        let renderer = &mut *frame.renderer;

        // Layout with text measurement
        #[cfg(feature = "text")]
        {
            let text_renderer = renderer
                .compositor_mut()
                .text_renderer_mut()
                .expect("compositor should have text support");
            tree.compute_layout_with_text(w, h, text_renderer)
                .expect("layout computation failed");
        }
        #[cfg(not(feature = "text"))]
        tree.compute_layout(w, h)
            .expect("layout computation failed");

        let ui_quads = tree.generate_quads();

        #[cfg(feature = "text")]
        {
            let positioned_text = tree.generate_positioned_text(None);
            renderer
                .compositor_mut()
                .queue_positioned_text(positioned_text.to_vec());
        }

        // Combine background and UI quads
        let mut all_quads = background_quads;
        all_quads.extend(ui_quads);

        #[cfg(feature = "text")]
        if self.show_help {
            push_help_overlay(&mut all_quads, renderer, w, h);
        }

        // Render frame
        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        renderer
            .frame(clear_color, time)?
            .quads(&all_quads)
            .present()?;

        // Track frame time
        let frame_time = frame_start.elapsed().as_secs_f64();
        if self.frame_times.len() >= FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }
        self.frame_times.push_back(frame_time);
        self.frame_count += 1;

        // Print FPS periodically
        if self.frame_count.is_multiple_of(300) {
            println!(
                "FPS: {:.1} | {} | Smoothing: {:.2}",
                self.avg_fps(),
                self.settings.displacement_name(),
                self.settings.corner_smoothing,
            );
        }

        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina - Interactive Squircle Button Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(SquircleApp::new())
        .expect("event loop failed");
}
