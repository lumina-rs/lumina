//! Material Gallery Demo
//!
//! Showcases Lumina's material system in an interactive scrollable gallery:
//! - Glass: Frosted, vibrant dark, black glass
//! - Gradients: Sunset (multi-stop Oklab), aurora, chrome reflections
//! - Radial: Spotlight, sapphire gemstone, fire
//! - Conic: Color wheel
//! - Metals: Rose gold, titanium
//! - Effects: Neon glow, force field, underwater
//! - Stylized: Sketchy edges, skewed action button
//! - Optical: Dynamic cursor-lit frosted, holographic, machined metal,
//!   touch surface, chrome bar, and energy field materials
//!
//! Controls:
//!   Mouse       - Hover cards & move cursor for dynamic specular lighting
//!   Click       - Select material and show details
//!   Arrow keys  - Navigate selection
//!   Scroll      - Browse all rows
//!   Q/Escape    - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::RenderLayer;
use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::backend::{RenderError, Renderer, RendererConfig};
use lumina::compositor::BackdropConfig;
use lumina::{ColorScheme, CursorPosition, GlassVariant, Material, Quad};

use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 1400;
const WINDOW_HEIGHT: u32 = 900;

// Grid layout
const HEADER_HEIGHT: f32 = 84.0;
const DETAIL_BAR_HEIGHT: f32 = 64.0;
const CARD_WIDTH: f32 = 200.0;
const CARD_HEIGHT: f32 = 140.0;
const CARD_SPACING: f32 = 24.0;
const GRID_COLS: usize = 5;
const GRID_MARGIN_X: f32 = 60.0;
const GRID_MARGIN_Y: f32 = 96.0;

// ============================================================================
// Material Definitions
// ============================================================================

/// Describes a material's gradient type
#[derive(Clone)]
enum GradientType {
    /// No gradient
    None,
    /// Simple 2-color linear gradient (top, bottom)
    Simple(Color, Color),
    /// Advanced gradient - uses a builder function
    Advanced {
        kind: &'static str,
        builder: fn() -> GradientDefinition,
    },
}

#[derive(Clone)]
struct MaterialDef {
    name: &'static str,
    description: &'static str,
    /// Category for display grouping
    category: &'static str,
    /// Backdrop blur config (for glass materials)
    config: BackdropConfig,
    /// Card fill color
    fill: Color,
    /// Border: (width, color)
    border: Option<(f32, Color)>,
    /// Shadow settings: (radius, color, offset_x, offset_y)
    shadow: Option<(f32, Color, f32, f32)>,
    /// Whether this material uses backdrop blur
    uses_blur: bool,
    /// Gradient type
    gradient: GradientType,
    /// Skew transform: (x, y)
    skew: Option<(f32, f32)>,
    /// SDF distortion strength for wobbly edges
    distortion: Option<f32>,
    /// Optional optical preset factory (specular highlights, rim & inset shadow)
    optical_builder: Option<fn() -> Material>,
    /// Registered material ID (filled during init)
    material_id: u32,
    /// Registered gradient ID for advanced gradients (filled during init)
    gradient_id: Option<u32>,
}

impl MaterialDef {
    fn glass(name: &'static str, description: &'static str, config: BackdropConfig) -> Self {
        Self {
            name,
            description,
            category: "Glass",
            config,
            fill: Color::srgba(1.0, 1.0, 1.0, 0.0),
            border: Some((1.0, Color::srgba(1.0, 1.0, 1.0, 0.35))),
            shadow: Some((16.0, Color::srgba(0.0, 0.0, 0.0, 0.3), 0.0, 6.0)),
            uses_blur: true,
            gradient: GradientType::None,
            skew: None,
            distortion: None,
            optical_builder: None,
            material_id: 0,
            gradient_id: None,
        }
    }

    fn solid(name: &'static str, description: &'static str, fill: Color) -> Self {
        Self {
            name,
            description,
            category: "Solid",
            config: BackdropConfig::default(),
            fill,
            border: Some((0.5, Color::srgba(0.0, 0.0, 0.0, 0.1))),
            shadow: Some((12.0, Color::srgba(0.0, 0.0, 0.0, 0.2), 0.0, 4.0)),
            uses_blur: false,
            gradient: GradientType::None,
            skew: None,
            distortion: None,
            optical_builder: None,
            material_id: 0,
            gradient_id: None,
        }
    }

    fn gradient_card(
        name: &'static str,
        description: &'static str,
        kind: &'static str,
        builder: fn() -> GradientDefinition,
    ) -> Self {
        Self {
            name,
            description,
            category: "Gradient",
            config: BackdropConfig::default(),
            fill: Color::WHITE,
            border: Some((0.5, Color::srgba(1.0, 1.0, 1.0, 0.2))),
            shadow: Some((12.0, Color::srgba(0.0, 0.0, 0.0, 0.25), 0.0, 6.0)),
            uses_blur: false,
            gradient: GradientType::Advanced { kind, builder },
            skew: None,
            distortion: None,
            optical_builder: None,
            material_id: 0,
            gradient_id: None,
        }
    }

    fn optical(
        name: &'static str,
        description: &'static str,
        fill: Color,
        builder: fn() -> Material,
    ) -> Self {
        Self {
            name,
            description,
            category: "Optical",
            config: BackdropConfig::default(),
            fill,
            border: None,
            shadow: None,
            uses_blur: false,
            gradient: GradientType::None,
            skew: None,
            distortion: None,
            optical_builder: Some(builder),
            material_id: 0,
            gradient_id: None,
        }
    }

    fn category(mut self, cat: &'static str) -> Self {
        self.category = cat;
        self
    }

    fn with_border(mut self, width: f32, color: Color) -> Self {
        self.border = Some((width, color));
        self
    }

    fn with_shadow(mut self, radius: f32, color: Color, ox: f32, oy: f32) -> Self {
        self.shadow = Some((radius, color, ox, oy));
        self
    }

    fn with_simple_gradient(mut self, top: Color, bottom: Color) -> Self {
        self.gradient = GradientType::Simple(top, bottom);
        self
    }

    fn with_skew(mut self, x: f32, y: f32) -> Self {
        self.skew = Some((x, y));
        self
    }

    fn with_distortion(mut self, strength: f32) -> Self {
        self.distortion = Some(strength);
        self
    }

    /// Converts this MaterialDef to a Material with all effects.
    fn to_material(&self) -> Material {
        if let Some(builder) = self.optical_builder {
            return builder();
        }
        let mut mat = Material::new();

        // Add backdrop blur for glass materials
        if self.uses_blur {
            mat = mat.backdrop_blur(self.config);
        }

        // Add gradient
        match &self.gradient {
            GradientType::None => {}
            GradientType::Simple(top, bottom) => {
                mat = mat.gradient(*top, *bottom, 90.0);
            }
            GradientType::Advanced { .. } => {
                if let Some(id) = self.gradient_id {
                    mat = mat.advanced_gradient(id);
                }
            }
        }

        // Add border if specified
        if let Some((width, color)) = self.border
            && color.alpha() > 0.0
        {
            mat = mat.border(width, color);
        }

        // Add shadow if specified
        if let Some((softness, color, ox, oy)) = self.shadow {
            mat = mat.shadow(softness, color, [ox, oy]);
        }

        // Add skew if specified
        if let Some((x, y)) = self.skew {
            mat = mat.skew(x, y);
        }

        // Add distortion if specified
        if let Some(strength) = self.distortion {
            mat = mat.distortion(strength);
        }

        mat
    }
}

fn create_material_definitions() -> Vec<MaterialDef> {
    vec![
        // =====================================================================
        // ROW 1: Glass Materials
        // =====================================================================
        MaterialDef::glass(
            "Frosted Glass",
            "Classic translucent blur with adaptive vibrancy",
            BackdropConfig::frosted_glass(),
        ),
        MaterialDef::glass(
            "Vibrant Dark",
            "Dark mode sidebar material with color pass-through",
            BackdropConfig::vibrant_dark(),
        )
        .with_border(0.5, Color::srgba(1.0, 1.0, 1.0, 0.15)),
        MaterialDef::glass(
            "Black Glass",
            "Luxury dark with subtle depth",
            BackdropConfig::default()
                .blur_radius(16.0)
                .vibrancy(1.2)
                .brightness(-0.25)
                .effect_strength(0.92)
                .tint(Color::srgba(0.05, 0.05, 0.08, 0.87))
                .noise_intensity(0.03),
        )
        .with_border(0.5, Color::srgba(1.0, 1.0, 1.0, 0.12))
        .with_shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.5), 0.0, 10.0)
        .with_simple_gradient(
            Color::srgba(1.0, 1.0, 1.0, 0.08),
            Color::srgba(1.0, 1.0, 1.0, 0.0),
        ),
        MaterialDef::glass(
            "Neon Cyan",
            "Cyberpunk panel with glowing edge",
            BackdropConfig::default()
                .blur_radius(16.0)
                .brightness(-0.3)
                .effect_strength(0.9)
                .tint(Color::srgba(0.02, 0.08, 0.12, 0.84)),
        )
        .category("Neon")
        .with_border(2.0, Color::srgba(0.0, 0.9, 1.0, 0.9))
        .with_shadow(20.0, Color::srgba(0.0, 0.9, 1.0, 0.5), 0.0, 0.0),
        MaterialDef::glass(
            "Neon Magenta",
            "Cyberpunk panel with magenta glow",
            BackdropConfig::default()
                .blur_radius(16.0)
                .brightness(-0.3)
                .effect_strength(0.9)
                .tint(Color::srgba(0.1, 0.02, 0.08, 0.86)),
        )
        .category("Neon")
        .with_border(2.0, Color::srgba(1.0, 0.0, 0.8, 0.9))
        .with_shadow(20.0, Color::srgba(1.0, 0.0, 0.8, 0.5), 0.0, 0.0),
        // =====================================================================
        // ROW 2: Multi-Stop Linear Gradients
        // =====================================================================
        MaterialDef::gradient_card(
            "Sunset",
            "Multi-stop gradient with Oklab interpolation",
            "Linear (5-stop, Oklab)",
            || {
                Gradient::linear(90.0)
                    .stop(Color::srgba(1.0, 0.42, 0.42, 1.0), 0.0) // Coral
                    .stop(Color::srgba(1.0, 0.63, 0.48, 1.0), 0.25) // Light salmon
                    .stop(Color::srgba(1.0, 0.9, 0.43, 1.0), 0.5) // Yellow
                    .stop(Color::srgba(0.52, 0.37, 0.76, 1.0), 0.75) // Purple
                    .stop(Color::srgba(0.17, 0.24, 0.31, 1.0), 1.0) // Dark blue
                    .in_oklab()
                    .build()
            },
        ),
        MaterialDef::gradient_card(
            "Aurora",
            "Northern lights flowing colors",
            "Linear (6-stop, Oklab)",
            || {
                Gradient::linear(135.0) // Diagonal
                    .stop(Color::srgba(0.1, 0.1, 0.18, 1.0), 0.0) // Deep purple
                    .stop(Color::srgba(0.09, 0.13, 0.24, 1.0), 0.2) // Navy
                    .stop(Color::srgba(0.06, 0.2, 0.38, 1.0), 0.4) // Blue
                    .stop(Color::srgba(0.0, 1.0, 0.64, 1.0), 0.6) // Bright green
                    .stop(Color::srgba(0.0, 0.85, 1.0, 1.0), 0.8) // Cyan
                    .stop(Color::srgba(0.7, 0.53, 1.0, 1.0), 1.0) // Lavender
                    .in_oklab()
                    .build()
            },
        )
        .with_shadow(16.0, Color::srgba(0.0, 0.8, 0.6, 0.3), 0.0, 0.0),
        MaterialDef::gradient_card(
            "Chrome",
            "Multi-stop mimicking reflections",
            "Linear (5-stop)",
            || {
                Gradient::linear(90.0)
                    .stop(Color::srgba(0.9, 0.9, 0.95, 1.0), 0.0)
                    .stop(Color::srgba(0.3, 0.3, 0.35, 1.0), 0.3)
                    .stop(Color::srgba(0.95, 0.95, 1.0, 1.0), 0.5)
                    .stop(Color::srgba(0.4, 0.4, 0.45, 1.0), 0.7)
                    .stop(Color::srgba(0.85, 0.85, 0.9, 1.0), 1.0)
                    .build()
            },
        )
        .category("Metal")
        .with_border(0.5, Color::srgba(0.6, 0.6, 0.65, 0.6)),
        MaterialDef::gradient_card(
            "Ocean Depths",
            "Deep blue to turquoise",
            "Linear (5-stop, Oklab)",
            || {
                Gradient::linear(180.0) // Bottom to top
                    .stop(Color::srgba(0.05, 0.08, 0.27, 1.0), 0.0) // Deep ocean
                    .stop(Color::srgba(0.1, 0.23, 0.36, 1.0), 0.3) // Mid blue
                    .stop(Color::srgba(0.18, 0.55, 0.55, 1.0), 0.6) // Teal
                    .stop(Color::srgba(0.28, 0.82, 0.8, 1.0), 0.85) // Turquoise
                    .stop(Color::srgba(0.5, 1.0, 0.83, 1.0), 1.0) // Aquamarine
                    .in_oklab()
                    .build()
            },
        ),
        MaterialDef::solid("Rose Gold", "Warm metallic pink-gold", Color::WHITE)
            .category("Metal")
            .with_simple_gradient(
                Color::srgba(0.95, 0.82, 0.78, 1.0),
                Color::srgba(0.78, 0.62, 0.58, 1.0),
            )
            .with_border(0.5, Color::srgba(0.6, 0.45, 0.4, 0.4))
            .with_shadow(10.0, Color::srgba(0.4, 0.2, 0.15, 0.3), 0.0, 4.0),
        // =====================================================================
        // ROW 3: Radial Gradients
        // =====================================================================
        MaterialDef::gradient_card(
            "Spotlight",
            "Radial light effect for highlighting",
            "Radial (elliptical)",
            || {
                Gradient::radial()
                    .center(0.5, 0.3) // Offset upward
                    .radius(0.6, 0.8) // Elliptical
                    .stop(Color::srgba(1.0, 1.0, 1.0, 0.5), 0.0)
                    .stop(Color::srgba(1.0, 1.0, 1.0, 0.15), 0.5)
                    .stop(Color::srgba(0.1, 0.1, 0.15, 1.0), 1.0)
                    .build()
            },
        )
        .category("Radial"),
        MaterialDef::gradient_card(
            "Sapphire",
            "Gemstone with off-center highlight",
            "Radial (Oklab)",
            || {
                Gradient::radial()
                    .center(0.3, 0.3) // Off-center highlight
                    .radius(0.8, 0.8)
                    .stop(Color::srgba(0.25, 0.41, 0.88, 1.0), 0.0) // Royal blue
                    .stop(Color::srgba(0.12, 0.23, 0.54, 1.0), 0.5) // Deep blue
                    .stop(Color::srgba(0.06, 0.09, 0.16, 1.0), 1.0) // Near black
                    .in_oklab()
                    .build()
            },
        )
        .category("Radial")
        .with_border(0.5, Color::srgba(0.5, 0.6, 0.9, 0.5))
        .with_shadow(12.0, Color::srgba(0.2, 0.3, 0.6, 0.4), 0.0, 4.0),
        MaterialDef::gradient_card(
            "Fire",
            "Radial from white-hot core",
            "Radial (6-stop)",
            || {
                Gradient::radial()
                    .center(0.5, 1.0) // Bottom center
                    .radius(0.8, 1.2)
                    .stop(Color::srgba(1.0, 1.0, 1.0, 1.0), 0.0) // White hot
                    .stop(Color::srgba(1.0, 1.0, 0.0, 1.0), 0.15) // Yellow
                    .stop(Color::srgba(1.0, 0.65, 0.0, 1.0), 0.35) // Orange
                    .stop(Color::srgba(1.0, 0.27, 0.0, 1.0), 0.55) // Red-orange
                    .stop(Color::srgba(0.55, 0.0, 0.0, 1.0), 0.75) // Dark red
                    .stop(Color::srgba(0.0, 0.0, 0.0, 0.0), 1.0) // Transparent
                    .build()
            },
        )
        .category("Radial")
        .with_shadow(16.0, Color::srgba(1.0, 0.27, 0.0, 0.4), 0.0, -4.0),
        MaterialDef::gradient_card(
            "Vignette",
            "Darkening from center to edges",
            "Radial",
            || {
                Gradient::radial()
                    .center(0.5, 0.5)
                    .radius(0.7, 0.7)
                    .stop(Color::srgba(0.2, 0.2, 0.25, 1.0), 0.0) // Lighter center
                    .stop(Color::srgba(0.05, 0.05, 0.08, 1.0), 1.0) // Dark edges
                    .build()
            },
        )
        .category("Radial")
        .with_border(0.5, Color::srgba(0.3, 0.3, 0.35, 0.3)),
        MaterialDef::solid("Titanium", "Subtle warm-gray metal", Color::WHITE)
            .category("Metal")
            .with_simple_gradient(
                Color::srgba(0.68, 0.66, 0.64, 1.0),
                Color::srgba(0.52, 0.50, 0.48, 1.0),
            )
            .with_shadow(8.0, Color::BLACK.with_alpha(0.2), 0.0, 4.0),
        // =====================================================================
        // ROW 4: Conic, Effects, Stylized
        // =====================================================================
        MaterialDef::gradient_card(
            "Color Wheel",
            "Full hue spectrum conic sweep",
            "Conic (7-stop, Oklab)",
            || {
                Gradient::conic()
                    .center(0.5, 0.5)
                    .stop(Color::srgba(1.0, 0.0, 0.0, 1.0), 0.0) // Red
                    .stop(Color::srgba(1.0, 1.0, 0.0, 1.0), 0.166) // Yellow
                    .stop(Color::srgba(0.0, 1.0, 0.0, 1.0), 0.333) // Green
                    .stop(Color::srgba(0.0, 1.0, 1.0, 1.0), 0.5) // Cyan
                    .stop(Color::srgba(0.0, 0.0, 1.0, 1.0), 0.666) // Blue
                    .stop(Color::srgba(1.0, 0.0, 1.0, 1.0), 0.833) // Magenta
                    .stop(Color::srgba(1.0, 0.0, 0.0, 1.0), 1.0) // Red again
                    .in_oklab()
                    .build()
            },
        )
        .category("Conic"),
        MaterialDef::glass(
            "Force Field",
            "Energy shield with distortion",
            BackdropConfig::default()
                .blur_radius(6.0)
                .vibrancy(1.2)
                .effect_strength(0.0),
        )
        .category("Effect")
        .with_simple_gradient(
            Color::srgba(0.2, 0.6, 1.0, 0.2),
            Color::srgba(0.6, 0.2, 1.0, 0.1),
        )
        .with_border(2.0, Color::srgba(0.4, 0.7, 1.0, 0.6))
        .with_distortion(1.5),
        MaterialDef::glass(
            "Underwater",
            "View through water",
            BackdropConfig::default()
                .blur_radius(12.0)
                .vibrancy(1.2)
                .effect_strength(0.5)
                .tint(Color::srgba(0.1, 0.3, 0.5, 0.37)),
        )
        .category("Effect")
        .with_simple_gradient(
            Color::srgba(0.2, 0.5, 0.7, 0.15),
            Color::srgba(0.1, 0.3, 0.5, 0.25),
        )
        .with_distortion(3.0),
        MaterialDef::solid("Sketchy Card", "Hand-drawn with wobbly edges", Color::WHITE)
            .category("Stylized")
            .with_simple_gradient(
                Color::srgba(0.98, 0.97, 0.95, 1.0),
                Color::srgba(0.95, 0.94, 0.92, 1.0),
            )
            .with_border(2.5, Color::srgba(0.2, 0.2, 0.2, 0.8))
            .with_distortion(15.0),
        MaterialDef::solid("Skewed Button", "Slanted for gaming UIs", Color::WHITE)
            .category("Stylized")
            .with_simple_gradient(
                Color::srgba(0.0, 0.7, 0.9, 1.0),
                Color::srgba(0.0, 0.5, 0.7, 1.0),
            )
            .with_border(2.0, Color::srgba(0.3, 0.9, 1.0, 0.8))
            .with_shadow(12.0, Color::srgba(0.0, 0.6, 0.8, 0.4), 4.0, 4.0)
            .with_skew(0.2, 0.0),
        // =====================================================================
        // ROW 5: Cards and Premium
        // =====================================================================
        MaterialDef::solid(
            "Obsidian",
            "Deep black with subtle reflections",
            Color::WHITE,
        )
        .category("Premium")
        .with_simple_gradient(
            Color::srgba(0.15, 0.15, 0.18, 1.0),
            Color::srgba(0.04, 0.04, 0.05, 1.0),
        )
        .with_border(0.5, Color::srgba(0.3, 0.3, 0.35, 0.4))
        .with_shadow(16.0, Color::srgba(0.0, 0.0, 0.0, 0.6), 0.0, 8.0),
        MaterialDef::gradient_card(
            "Pearl",
            "Iridescent white color shift",
            "Linear (Oklab)",
            || {
                Gradient::linear(135.0)
                    .stop(Color::srgba(0.98, 0.96, 0.94, 1.0), 0.0)
                    .stop(Color::srgba(0.95, 0.92, 0.96, 1.0), 0.3)
                    .stop(Color::srgba(0.92, 0.95, 0.98, 1.0), 0.6)
                    .stop(Color::srgba(0.96, 0.94, 0.92, 1.0), 1.0)
                    .in_oklab()
                    .build()
            },
        )
        .category("Premium")
        .with_border(0.5, Color::WHITE.with_alpha(0.6))
        .with_shadow(12.0, Color::srgba(0.9, 0.85, 0.9, 0.3), 0.0, 4.0),
        MaterialDef::solid(
            "Elevated Card",
            "Clean white with subtle shadow",
            Color::WHITE,
        )
        .category("Card")
        .with_simple_gradient(
            Color::srgba(1.0, 1.0, 1.0, 1.0),
            Color::srgba(0.98, 0.98, 0.99, 1.0),
        )
        .with_border(0.5, Color::srgba(0.0, 0.0, 0.0, 0.08))
        .with_shadow(8.0, Color::srgba(0.0, 0.0, 0.0, 0.12), 0.0, 4.0),
        MaterialDef::glass(
            "Game HUD",
            "Temporal smoothing for games",
            BackdropConfig::game_hud(),
        )
        .category("Gaming")
        .with_simple_gradient(Color::BLACK.with_alpha(0.6), Color::BLACK.with_alpha(0.4))
        .with_border(1.0, Color::WHITE.with_alpha(0.2)),
        MaterialDef::glass(
            "Frosted Ice",
            "Frozen window effect",
            BackdropConfig::default()
                .blur_radius(30.0)
                .vibrancy(0.9)
                .effect_strength(0.7)
                .tint(Color::srgba(0.85, 0.92, 0.98, 0.06))
                .noise_intensity(0.04),
        )
        .category("Effect")
        .with_simple_gradient(
            Color::srgba(0.9, 0.95, 1.0, 0.25),
            Color::srgba(0.8, 0.9, 0.95, 0.15),
        )
        .with_border(1.0, Color::WHITE.with_alpha(0.5)),
        // =====================================================================
        // ROW 6: Optical & Dynamic Lighting Materials
        // =====================================================================
        MaterialDef::optical(
            "Optical Glass",
            "Frosted surface with specular rim reflection",
            Color::srgba(0.12, 0.14, 0.18, 0.72),
            || Material::glass(GlassVariant::Regular, ColorScheme::Light),
        ),
        MaterialDef::optical(
            "Holographic",
            "Iridescent specular sweep responding to cursor light",
            Color::srgba(0.20, 0.40, 0.60, 0.75),
            Material::holographic,
        ),
        MaterialDef::optical(
            "Machined Metal",
            "Brushed metallic sheen with bevel shadow",
            Color::srgba(0.70, 0.72, 0.76, 1.0),
            Material::machined_metal,
        ),
        MaterialDef::optical(
            "Touch Surface",
            "Tactile inset bezel for hardware controls",
            Color::srgba(0.15, 0.18, 0.24, 1.0),
            Material::touch_surface,
        ),
        MaterialDef::optical(
            "Chrome Bar",
            "Specular metallic bar with subtle highlight",
            Color::srgba(0.82, 0.85, 0.90, 0.92),
            Material::chrome_bar,
        ),
        MaterialDef::optical(
            "Energy Field",
            "Luminous translucent shield responding to cursor",
            Color::srgba(0.20, 0.58, 0.90, 0.65),
            Material::energy_field,
        ),
    ]
}

// ============================================================================
// Application State
// ============================================================================

struct MaterialGalleryApp {
    materials: Vec<MaterialDef>,

    // Interaction state
    mouse_pos: (f32, f32),
    hovered_index: Option<usize>,
    selected_index: Option<usize>,
    scroll_offset: f32,
    viewport_height: f32,

    // Material IDs (pre-registered at startup, remain valid across frames)
    background_material_id: Option<u32>,
    hover_border_material_id: Option<u32>,
    selected_border_material_id: Option<u32>,
}

impl MaterialGalleryApp {
    fn new() -> Self {
        Self {
            materials: create_material_definitions(),
            mouse_pos: (WINDOW_WIDTH as f32 * 0.5, WINDOW_HEIGHT as f32 * 0.5),
            hovered_index: None,
            selected_index: None,
            scroll_offset: 0.0,
            viewport_height: WINDOW_HEIGHT as f32,
            background_material_id: None,
            hover_border_material_id: None,
            selected_border_material_id: None,
        }
    }

    fn card_position(&self, index: usize) -> (f32, f32) {
        let col = index % GRID_COLS;
        let row = index / GRID_COLS;
        let x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - self.scroll_offset;
        (x, y)
    }

    fn max_scroll(&self, viewport_height: f32) -> f32 {
        let rows = self.materials.len().div_ceil(GRID_COLS);
        let content_bottom = GRID_MARGIN_Y + rows as f32 * (CARD_HEIGHT + CARD_SPACING) + 24.0;
        let visible_bottom = viewport_height - DETAIL_BAR_HEIGHT;
        (content_bottom - visible_bottom).max(0.0)
    }

    fn hit_test(&self, mx: f32, my: f32) -> Option<usize> {
        if my < HEADER_HEIGHT || my > self.viewport_height - DETAIL_BAR_HEIGHT {
            return None;
        }
        for (i, _) in self.materials.iter().enumerate() {
            let (x, y) = self.card_position(i);
            if mx >= x && mx <= x + CARD_WIDTH && my >= y && my <= y + CARD_HEIGHT {
                return Some(i);
            }
        }
        None
    }

    #[cfg(feature = "text")]
    fn selected_detail_lines(&self) -> (String, String) {
        let Some(idx) = self.selected_index else {
            return (
                "No material selected".to_string(),
                "Click a card or use Arrow keys to inspect its properties.".to_string(),
            );
        };
        let mat = &self.materials[idx];
        let title = format!("{} [{}] — {}", mat.name, mat.category, mat.description);
        let mut parts = Vec::new();
        if mat.uses_blur {
            parts.push(format!(
                "Backdrop blur (radius {:.1}px, vibrancy {:.2})",
                mat.config.blur_radius, mat.config.vibrancy
            ));
        } else {
            parts.push("Solid surface".to_string());
        }
        match &mat.gradient {
            GradientType::None => {}
            GradientType::Simple(_, _) => parts.push("Gradient: 2-color linear".to_string()),
            GradientType::Advanced { kind, .. } => parts.push(format!("Gradient: {kind}")),
        }
        if mat.skew.is_some() {
            parts.push("Skew transform".to_string());
        }
        if let Some(d) = mat.distortion {
            parts.push(format!("Edge distortion ({d:.1})"));
        }
        (title, parts.join("  •  "))
    }

    fn select_material(&mut self, index: usize) {
        if index < self.materials.len() {
            self.selected_index = Some(index);
            let mat = &self.materials[index];
            println!("\n========================================");
            println!("  {} [{}]", mat.name, mat.category);
            println!("========================================");
            println!("  {}", mat.description);
            println!();
            if mat.uses_blur {
                println!("  Type: Backdrop blur");
                println!("  Blur radius: {:.1}", mat.config.blur_radius);
                println!("  Vibrancy: {:.2}", mat.config.vibrancy);
            } else {
                println!("  Type: Solid surface");
            }
            match &mat.gradient {
                GradientType::None => {}
                GradientType::Simple(_, _) => {
                    println!("  Gradient: 2-color linear");
                }
                GradientType::Advanced { kind, .. } => {
                    println!("  Gradient: {}", kind);
                }
            }
            if mat.skew.is_some() {
                println!("  Transform: Skew applied");
            }
            if mat.distortion.is_some() {
                println!("  Effect: Edge distortion");
            }
            println!();
        }
    }
}

// ============================================================================
// Rendering
// ============================================================================

/// Creates a single-quad background using a gradient material.
fn create_background(width: f32, height: f32, material_id: u32) -> Vec<Quad> {
    vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .color(Color::WHITE)
            .material(material_id),
    ]
}

/// Creates all material cards (both blur and solid).
fn create_all_cards(
    materials: &[MaterialDef],
    hovered: Option<usize>,
    selected: Option<usize>,
    scroll_offset: f32,
    viewport_height: f32,
    hover_border_material: u32,
    selected_border_material: u32,
) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(materials.len() * 5);

    for (i, mat) in materials.iter().enumerate() {
        let col = i % GRID_COLS;
        let row = i / GRID_COLS;
        let base_x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let base_y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - scroll_offset;

        // Skip if off-screen relative to the live viewport height
        if base_y + CARD_HEIGHT < HEADER_HEIGHT || base_y > viewport_height {
            continue;
        }

        let is_hovered = hovered == Some(i);
        let is_selected = selected == Some(i);
        let corner = 16.0;

        // Determine fill color
        let fill_color = match &mat.gradient {
            GradientType::Simple(top, _) => *top,
            _ => mat.fill,
        };

        // For skewed cards, adjust size and position so the skewed shape fits in the grid cell
        let (card_x, card_y, card_w, card_h, label_x_offset) = if let Some((skew_x, _)) = mat.skew {
            // Skew shifts bottom edge by skew_x * height
            // Make card narrower and offset to fit within cell
            let skew_offset = skew_x.abs() * CARD_HEIGHT;
            let adjusted_width = CARD_WIDTH - skew_offset;
            // Center the narrower card, offset label to align with skewed bottom
            let x_offset = skew_offset / 2.0;
            (
                base_x + x_offset,
                base_y,
                adjusted_width,
                CARD_HEIGHT,
                skew_x * (CARD_HEIGHT - 36.0) / 2.0,
            )
        } else {
            (base_x, base_y, CARD_WIDTH, CARD_HEIGHT, 0.0)
        };

        // Card with material
        let card = Quad::new()
            .at(card_x, card_y)
            .size(card_w, card_h)
            .color(fill_color)
            .corner_radii([corner; 4])
            .material(mat.material_id);

        instances.push(card);

        // Selection/hover indicator
        if is_selected || is_hovered {
            let border_material = if is_selected {
                selected_border_material
            } else {
                hover_border_material
            };
            instances.push(
                Quad::new()
                    .at(card_x, card_y)
                    .size(card_w, card_h)
                    .color(Color::TRANSPARENT)
                    .corner_radii([corner; 4])
                    .material(border_material),
            );
        }

        let label_w = card_w - 16.0;
        instances.push(
            Quad::new()
                .at(card_x + 8.0 + label_x_offset, card_y + card_h - 36.0)
                .size(label_w, 28.0)
                .color(Color::srgba(0.04, 0.05, 0.09, 0.95))
                .border(0.5, Color::srgba(1.0, 1.0, 1.0, 0.16))
                .corner_radii([6.0; 4]),
        );
    }

    instances
}

// ============================================================================
// Event Handling
// ============================================================================

impl App for MaterialGalleryApp {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        self.viewport_height = renderer.size().1;
        let compositor = renderer.compositor_mut();

        // Create vibrant multi-stop background gradient
        let bg_gradient_id = compositor
            .gradients_mut()
            .expect("compositor initialized")
            .add(
                &Gradient::linear(135.0)
                    .stop(Color::srgba(0.12, 0.08, 0.22, 1.0), 0.0)
                    .stop(Color::srgba(0.18, 0.06, 0.28, 1.0), 0.25)
                    .stop(Color::srgba(0.08, 0.14, 0.26, 1.0), 0.55)
                    .stop(Color::srgba(0.04, 0.10, 0.18, 1.0), 0.8)
                    .stop(Color::srgba(0.02, 0.06, 0.12, 1.0), 1.0)
                    .in_oklab()
                    .build(),
            );

        let bg_material_id = compositor
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(Material::new().advanced_gradient(bg_gradient_id));
        self.background_material_id = Some(bg_material_id);

        // Hover border material with glow
        let hover_border_id = compositor
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(
                Material::new()
                    .border(2.0, Color::srgba(0.4, 0.9, 1.0, 0.9))
                    .shadow(12.0, Color::srgba(0.2, 0.8, 1.0, 0.5), [0.0, 0.0]),
            );
        self.hover_border_material_id = Some(hover_border_id);

        // Selected border material with glow
        let selected_border_id = compositor
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(
                Material::new()
                    .border(3.0, Color::srgba(1.0, 0.4, 0.8, 1.0))
                    .shadow(16.0, Color::srgba(1.0, 0.3, 0.7, 0.6), [0.0, 0.0]),
            );
        self.selected_border_material_id = Some(selected_border_id);

        // Register advanced gradients and materials for each card
        for mat_def in &mut self.materials {
            if let GradientType::Advanced { builder, .. } = &mat_def.gradient {
                let gradient_def = builder();
                let gid = compositor
                    .gradients_mut()
                    .expect("compositor initialized")
                    .add(&gradient_def);
                mat_def.gradient_id = Some(gid);
            }

            mat_def.material_id = compositor
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(mat_def.to_material());
        }

        println!("\n==========================================");
        println!("       Lumina Material Gallery");
        println!("==========================================\n");
        println!("Displaying {} materials:\n", self.materials.len());
        for (i, mat) in self.materials.iter().enumerate() {
            let marker = if mat.uses_blur { "[blur]" } else { "[solid]" };
            println!("  {:2}. {} {} - {}", i + 1, mat.name, marker, mat.category);
        }
        println!("\nControls:");
        println!("  Mouse hover - Highlight material");
        println!("  Click       - Select and show details");
        println!("  Arrow keys  - Navigate selection");
        println!("  Scroll      - Scroll gallery");
        println!("  Q/Esc       - Quit\n");
        Ok(())
    }

    fn is_animating(&self) -> bool {
        false
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        let next = self.selected_index.map(|i| i + 1).unwrap_or(0);
                        if next < self.materials.len() {
                            self.select_material(next);
                            cx.request_frame();
                        }
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        if let Some(i) = self.selected_index
                            && i > 0
                        {
                            self.select_material(i - 1);
                            cx.request_frame();
                        }
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        let next = self.selected_index.map(|i| i + GRID_COLS).unwrap_or(0);
                        if next < self.materials.len() {
                            self.select_material(next);
                            cx.request_frame();
                        }
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        if let Some(i) = self.selected_index
                            && i >= GRID_COLS
                        {
                            self.select_material(i - GRID_COLS);
                            cx.request_frame();
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = cx.renderer.to_logical(position.x as f32, position.y as f32);
                self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
                cx.request_frame();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if *state == ElementState::Pressed
                    && *button == MouseButton::Left
                    && let Some(idx) = self.hovered_index
                {
                    self.select_material(idx);
                    cx.request_frame();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scroll_amount = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => -y * 40.0,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => -pos.y as f32,
                };
                let max_scroll = self.max_scroll(self.viewport_height);
                self.scroll_offset = (self.scroll_offset + scroll_amount).clamp(0.0, max_scroll);
                self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
                cx.request_frame();
            }
            WindowEvent::Resized(_) => {
                self.viewport_height = cx.renderer.size().1;
                let max_scroll = self.max_scroll(self.viewport_height);
                self.scroll_offset = self.scroll_offset.clamp(0.0, max_scroll);
                self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
                cx.request_frame();
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let (width, height) = (frame.width, frame.height);
        self.viewport_height = height;

        let scroll_offset = self.scroll_offset;
        let hovered_index = self.hovered_index;
        let selected_index = self.selected_index;
        let bg_material_id = self.background_material_id.unwrap_or(0);
        let hover_border_id = self.hover_border_material_id.unwrap_or(0);
        let selected_border_id = self.selected_border_material_id.unwrap_or(0);

        #[cfg(feature = "text")]
        let card_positions: Vec<(f32, f32, f32, &str)> = self
            .materials
            .iter()
            .enumerate()
            .map(|(i, mat)| {
                let (base_x, y) = self.card_position(i);
                let (card_x, label_x_offset) = if let Some((skew_x, _)) = mat.skew {
                    let skew_offset = skew_x.abs() * CARD_HEIGHT;
                    let x_offset = skew_offset / 2.0;
                    (base_x + x_offset, skew_x * (CARD_HEIGHT - 36.0) / 2.0)
                } else {
                    (base_x, 0.0)
                };
                (card_x, y, label_x_offset, mat.name)
            })
            .collect();

        #[cfg(feature = "text")]
        let (detail_title, detail_body) = self.selected_detail_lines();

        let mut quads = create_background(width, height, bg_material_id);
        let cards = create_all_cards(
            &self.materials,
            hovered_index,
            selected_index,
            scroll_offset,
            height,
            hover_border_id,
            selected_border_id,
        );
        quads.extend(cards);

        // Fixed opaque header mask so scrolled cards never bleed behind the title.
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(width, HEADER_HEIGHT)
                .color(Color::srgba(0.07, 0.06, 0.14, 0.96))
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.08))
                .layer(RenderLayer::Overlay),
        );

        // Fixed bottom detail bar showing selected material info.
        quads.push(
            Quad::new()
                .at(0.0, (height - DETAIL_BAR_HEIGHT).max(HEADER_HEIGHT))
                .size(width, DETAIL_BAR_HEIGHT)
                .color(Color::srgba(0.06, 0.07, 0.13, 0.96))
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.10))
                .layer(RenderLayer::Overlay),
        );

        #[cfg(feature = "text")]
        {
            let compositor = frame.renderer.compositor_mut();
            compositor
                .text("Material Gallery")
                .at(GRID_MARGIN_X, 16.0)
                .size(30.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();

            compositor
                .text(
                    "Hover: Highlight \u{2022} Click/Arrows: Select \u{2022} Scroll: Browse \u{2022} Move Cursor: Dynamic Lighting \u{2022} Q/Esc: Quit",
                )
                .at(GRID_MARGIN_X, 54.0)
                .size(13.5)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.72))
                .layer(RenderLayer::Overlay)
                .queue();

            for (x, y, label_offset, name) in &card_positions {
                let label_y = *y + CARD_HEIGHT - 28.0;
                if label_y < HEADER_HEIGHT || label_y + 16.0 > height - DETAIL_BAR_HEIGHT {
                    continue;
                }
                compositor
                    .text(name)
                    .at(*x + 16.0 + *label_offset, label_y)
                    .size(13.0)
                    .color(Color::WHITE)
                    .layer(RenderLayer::Foreground)
                    .queue();
            }

            let detail_y = (height - DETAIL_BAR_HEIGHT).max(HEADER_HEIGHT);
            compositor
                .text(&detail_title)
                .at(GRID_MARGIN_X, detail_y + 12.0)
                .size(15.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();
            compositor
                .text(&detail_body)
                .at(GRID_MARGIN_X, detail_y + 36.0)
                .size(12.5)
                .color(Color::srgba(0.75, 0.83, 0.95, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        let clear_color = wgpu::Color {
            r: 0.02,
            g: 0.06,
            b: 0.12,
            a: 1.0,
        };

        let cursor = CursorPosition::at(self.mouse_pos.0, self.mouse_pos.1);

        frame
            .renderer
            .frame(clear_color, frame.time)?
            .cursor(&cursor)
            .quads(&quads)
            .present()?;

        Ok(())
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    tracing_subscriber::fmt::init();

    let config = RendererConfig::default().with_max_backdrop_regions(16);
    AppLoop::new("Lumina Material Gallery")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .renderer_config(config)
        .run(MaterialGalleryApp::new())
        .expect("run app");
}
