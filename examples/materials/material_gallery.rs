//! Material Gallery Demo
//!
//! Showcases the full diversity of materials possible with Lumina's compositor.
//! Demonstrates the orthogonal material system where effects can be freely combined.
//!
//! Materials demonstrated:
//! - Glass: Frosted, vibrant dark, black glass
//! - Gradients: Sunset (multi-stop Oklab), aurora, chrome reflections
//! - Radial: Spotlight, sapphire gemstone, fire
//! - Conic: Color wheel
//! - Metals: Rose gold, titanium
//! - Effects: Neon glow, force field, underwater
//! - Stylized: Sketchy (distortion), skewed action button
//!
//! Controls:
//!   Mouse       - Hover over materials to highlight
//!   Click       - Select material and show details
//!   Arrow keys  - Navigate selection
//!   Scroll      - Scroll gallery
//!   Q/Escape    - Quit

use std::collections::VecDeque;
use std::sync::Arc;

use web_time::Instant;

use lumina::Material;
use lumina::Quad;
use lumina::api::Color;
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::backend::pipelines::PipelineSet;
use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::{AutoBackdropRequest, BackdropConfig, Compositor};
use lumina::{DecideInputs, FramePacer, Pace, RenderLayer};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1400;
const WINDOW_HEIGHT: u32 = 900;
const FPS_SAMPLE_COUNT: usize = 60;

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
            && color.a > 0.0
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
            "Classic Apple-style translucent blur with vibrancy",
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
            BackdropConfig {
                blur_radius: 16.0,
                vibrancy: 1.2,
                brightness: -0.25,
                effect_strength: 0.92,
                tint: Color::srgba(0.05, 0.05, 0.08, 0.87),
                noise_intensity: 0.03,
                ..Default::default()
            },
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
            BackdropConfig {
                blur_radius: 16.0,
                brightness: -0.3,
                effect_strength: 0.9,
                tint: Color::srgba(0.02, 0.08, 0.12, 0.84),
                ..Default::default()
            },
        )
        .category("Neon")
        .with_border(2.0, Color::srgba(0.0, 0.9, 1.0, 0.9))
        .with_shadow(20.0, Color::srgba(0.0, 0.9, 1.0, 0.5), 0.0, 0.0),
        MaterialDef::glass(
            "Neon Magenta",
            "Cyberpunk panel with magenta glow",
            BackdropConfig {
                blur_radius: 16.0,
                brightness: -0.3,
                effect_strength: 0.9,
                tint: Color::srgba(0.1, 0.02, 0.08, 0.86),
                ..Default::default()
            },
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
            BackdropConfig {
                blur_radius: 6.0,
                vibrancy: 1.2,
                effect_strength: 0.0,
                ..Default::default()
            },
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
            BackdropConfig {
                blur_radius: 12.0,
                vibrancy: 1.2,
                effect_strength: 0.5,
                tint: Color::srgba(0.1, 0.3, 0.5, 0.37),
                ..Default::default()
            },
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
            BackdropConfig {
                blur_radius: 30.0,
                vibrancy: 0.9,
                effect_strength: 0.7,
                tint: Color::srgba(0.85, 0.92, 0.98, 0.06),
                noise_intensity: 0.04,
                ..Default::default()
            },
        )
        .category("Effect")
        .with_simple_gradient(
            Color::srgba(0.9, 0.95, 1.0, 0.25),
            Color::srgba(0.8, 0.9, 0.95, 0.15),
        )
        .with_border(1.0, Color::WHITE.with_alpha(0.5)),
    ]
}

// ============================================================================
// Application State
// ============================================================================

struct GpuState {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let surface = instance.create_surface(window).expect("create surface");

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .expect("request adapter");

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::IMMEDIATES,
                required_limits: wgpu::Limits {
                    max_immediate_size: 128,
                    ..wgpu::Limits::default()
                },
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await
            .expect("request device");

        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: PresentationMode::default().select_best(&surface_caps),
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        Self {
            device: Arc::new(device),
            queue: Arc::new(queue),
            surface,
            surface_config,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }
}

struct MaterialGalleryApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    materials: Vec<MaterialDef>,
    /// Occlusion-aware pacer: freezes the animation clock and stops
    /// redrawing while the window is hidden, and idles the loop otherwise.
    pacer: Option<FramePacer>,
    frame_times: VecDeque<f64>,
    frame_count: u64,

    // Interaction state
    mouse_pos: (f32, f32),
    hovered_index: Option<usize>,
    selected_index: Option<usize>,
    scroll_offset: f32,
    scale_factor: f32,

    // Material IDs (pre-registered at startup, remain valid across frames)
    background_material_id: Option<u32>,
    hover_border_material_id: Option<u32>,
    selected_border_material_id: Option<u32>,
}

impl MaterialGalleryApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            materials: create_material_definitions(),
            pacer: None,
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            mouse_pos: (0.0, 0.0),
            hovered_index: None,
            selected_index: None,
            scroll_offset: 0.0,
            scale_factor: 1.0,
            background_material_id: None,
            hover_border_material_id: None,
            selected_border_material_id: None,
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg: f64 = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg > 0.0 { 1.0 / avg } else { 0.0 }
    }

    fn card_position(&self, index: usize) -> (f32, f32) {
        let col = index % GRID_COLS;
        let row = index / GRID_COLS;
        let x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - self.scroll_offset;
        (x, y)
    }

    fn viewport_height(&self) -> f32 {
        self.compositor
            .as_ref()
            .map_or(WINDOW_HEIGHT as f32, |c| c.logical_size().1)
    }

    fn max_scroll(&self, viewport_height: f32) -> f32 {
        let rows = self.materials.len().div_ceil(GRID_COLS);
        let content_bottom = GRID_MARGIN_Y + rows as f32 * (CARD_HEIGHT + CARD_SPACING) + 24.0;
        let visible_bottom = viewport_height - DETAIL_BAR_HEIGHT;
        (content_bottom - visible_bottom).max(0.0)
    }

    fn hit_test(&self, mx: f32, my: f32) -> Option<usize> {
        let vh = self.viewport_height();
        if my < HEADER_HEIGHT || my > vh - DETAIL_BAR_HEIGHT {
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

        // Label background - offset for skewed cards
        let label_w = card_w - 16.0;
        instances.push(
            Quad::new()
                .at(card_x + 8.0 + label_x_offset, card_y + card_h - 36.0)
                .size(label_w, 28.0)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.4))
                .corner_radii([6.0; 4]),
        );
    }

    instances
}

// ============================================================================
// Event Handling
// ============================================================================

impl ApplicationHandler for MaterialGalleryApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Material Gallery")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(
            event_loop
                .create_window(window_attrs)
                .expect("create window"),
        );
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height));

        let builder = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::rich())
            .max_backdrop_regions(16);
        #[cfg(feature = "text")]
        let builder = builder.with_text();
        let mut compositor = builder
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("create compositor");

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
            // Register advanced gradient if needed
            if let GradientType::Advanced { builder, .. } = &mat_def.gradient {
                let gradient_def = builder();
                let gid = compositor
                    .gradients_mut()
                    .expect("compositor initialized")
                    .add(&gradient_def);
                mat_def.gradient_id = Some(gid);
            }

            // Register material
            mat_def.material_id = compositor
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(mat_def.to_material());
        }

        self.compositor = Some(compositor);
        self.scale_factor = scale_factor;
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.pacer = Some(FramePacer::new(Instant::now()));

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
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = &mut self.pacer {
            pacer.observe_window_event(&event, now);
        }

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            let next = self.selected_index.map(|i| i + 1).unwrap_or(0);
                            if next < self.materials.len() {
                                self.select_material(next);
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft) => {
                            if let Some(i) = self.selected_index
                                && i > 0
                            {
                                self.select_material(i - 1);
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            let next = self.selected_index.map(|i| i + GRID_COLS).unwrap_or(0);
                            if next < self.materials.len() {
                                self.select_material(next);
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            if let Some(i) = self.selected_index
                                && i >= GRID_COLS
                            {
                                self.select_material(i - GRID_COLS);
                            }
                        }
                        _ => {}
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                if let Some(compositor) = &self.compositor {
                    self.mouse_pos = compositor.to_logical(position.x as f32, position.y as f32);
                    self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed
                    && button == MouseButton::Left
                    && let Some(idx) = self.hovered_index
                {
                    self.select_material(idx);
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let scroll_amount = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => -y * 40.0,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => -pos.y as f32,
                };
                let max_scroll = self.max_scroll(self.viewport_height());
                self.scroll_offset = (self.scroll_offset + scroll_amount).clamp(0.0, max_scroll);
                self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
            }

            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor
                        .resize(&gpu.device, size.width, size.height)
                        .expect("the window fits the device's textures");
                }
                let max_scroll = self.max_scroll(self.viewport_height());
                self.scroll_offset = self.scroll_offset.clamp(0.0, max_scroll);
                self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
            }

            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                #[cfg(feature = "text")]
                let avg_fps = self.avg_fps();
                let scroll_offset = self.scroll_offset;
                let hovered_index = self.hovered_index;
                let selected_index = self.selected_index;
                // Visible-time clock: frozen while the window is hidden, so
                // the animated materials resume in place instead of jumping.
                let time = self.pacer.as_ref().map_or(0.0, |p| p.time(now));
                let bg_material_id = self.background_material_id.unwrap_or(0);
                let hover_border_id = self.hover_border_material_id.unwrap_or(0);
                let selected_border_id = self.selected_border_material_id.unwrap_or(0);

                // Card positions with skew adjustments for label alignment.
                // Hoisted above the `&mut self` borrows below.
                #[cfg(feature = "text")]
                let card_positions: Vec<(f32, f32, f32, &str)> = self
                    .materials
                    .iter()
                    .enumerate()
                    .map(|(i, mat)| {
                        let (base_x, y) = self.card_position(i);
                        // Apply same skew adjustment as in create_all_cards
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

                let Some(gpu) = &mut self.gpu else { return };
                let Some(compositor) = &mut self.compositor else {
                    return;
                };

                let (width, height) = compositor.logical_size();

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
                    compositor
                        .text("Material Gallery")
                        .at(GRID_MARGIN_X, 16.0)
                        .size(30.0)
                        .color(Color::WHITE)
                        .layer(RenderLayer::Overlay)
                        .queue();

                    compositor
                        .text(
                            "Hover: Highlight \u{2022} Click/Arrows: Select \u{2022} Scroll: Browse \u{2022} Q/Esc: Quit",
                        )
                        .at(GRID_MARGIN_X, 54.0)
                        .size(13.5)
                        .color(Color::srgba(1.0, 1.0, 1.0, 0.65))
                        .layer(RenderLayer::Overlay)
                        .queue();

                    let fps_text = format!("{:.0} FPS", avg_fps);
                    compositor
                        .text(&fps_text)
                        .at(width - 88.0, 24.0)
                        .size(14.0)
                        .color(Color::srgba(0.6, 0.8, 1.0, 0.85))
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

                    // Selected material details in bottom bar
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

                // Map the acquire outcome into a `Result` the pacer can read:
                // a failed acquire (occluded / the timeout macOS reports for
                // invisible windows) is how a hidden window is inferred.
                let acquired: Result<wgpu::SurfaceTexture, RenderError> =
                    match gpu.surface.get_current_texture() {
                        wgpu::CurrentSurfaceTexture::Success(frame)
                        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Ok(frame),
                        wgpu::CurrentSurfaceTexture::Occluded => Err(RenderError::SurfaceOccluded),
                        wgpu::CurrentSurfaceTexture::Timeout => {
                            Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout))
                        }
                        wgpu::CurrentSurfaceTexture::Outdated => {
                            Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated))
                        }
                        wgpu::CurrentSurfaceTexture::Lost => {
                            Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost))
                        }
                        wgpu::CurrentSurfaceTexture::Validation => {
                            Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation))
                        }
                    };

                if let Some(pacer) = &mut self.pacer {
                    pacer.observe_frame_result(&acquired, now);
                }

                let output = match acquired {
                    Ok(frame) => frame,
                    // Surface needs reconfiguring: rebuild it and re-arm a
                    // frame so the pacer schedules the recovery redraw.
                    Err(RenderError::SurfaceAcquire(
                        SurfaceFailure::Outdated | SurfaceFailure::Lost,
                    )) => {
                        let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                        gpu.resize(w, h);
                        if let Some(pacer) = &self.pacer {
                            pacer.activity().request_frame();
                        }
                        return;
                    }
                    // Occluded / timeout / validation: skip this frame. The
                    // pacer has recorded any occlusion and will drive the
                    // probe/reveal itself — no busy redraw here.
                    Err(_) => return,
                };

                let view = output
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let mut encoder =
                    gpu.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("Render Encoder"),
                        });

                let clear_color = wgpu::Color {
                    r: 0.02,
                    g: 0.06,
                    b: 0.12,
                    a: 1.0,
                };

                compositor
                    .render_with_auto_backdrop(
                        &gpu.device,
                        &gpu.queue,
                        AutoBackdropRequest {
                            encoder: &mut encoder,
                            output: &view,
                            quads: &quads,
                            clear_color,
                            time,
                            texture: None,
                            textures: None,
                            cursor: None,
                        },
                    )
                    .expect("render failed");

                gpu.queue.submit(std::iter::once(encoder.finish()));
                gpu.queue.present(output);

                let frame_time = frame_start.elapsed().as_secs_f64();
                if self.frame_times.len() >= FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(frame_time);
                self.frame_count += 1;

                if self.frame_count.is_multiple_of(300) {
                    println!("FPS: {:.1}", self.avg_fps());
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            return;
        };
        // The materials animate continuously (distortion, force-field, and
        // underwater shimmer are time-driven), so declare a continuous
        // redraw; the pacer gates it on visibility.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: true,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(instant) => event_loop.set_control_flow(ControlFlow::WaitUntil(instant)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().expect("create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = MaterialGalleryApp::new();
    event_loop.run_app(&mut app).expect("run app");
}
