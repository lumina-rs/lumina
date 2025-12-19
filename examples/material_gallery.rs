//! Material Gallery Demo
//!
//! Showcases the variety of materials possible with Lumina's compositor.
//! Unlike materials_showcase which focuses on blur quality with animated content,
//! this demo displays a gallery of distinct material styles.
//!
//! Materials demonstrated:
//! - Glass variants: Frosted, Smoked, Black, Ultra-thin
//! - Neon/Sci-fi: Cyan glow, Magenta glow, Hologram
//! - Metallic: Rose Gold, Champagne Gold
//! - Solid: Obsidian, Neumorphic, Elevated cards
//!
//! Controls:
//!   Mouse       - Hover over materials to highlight
//!   Click       - Select material and show details
//!   Arrow keys  - Navigate selection
//!   Q/Escape    - Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::PipelineSet;
use lumina::backend::PresentationMode;
use lumina::compositor::{
    BackdropConfig, BackdropRegion, BackdropRequest, Compositor, RenderRequest,
};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1400;
const WINDOW_HEIGHT: u32 = 900;
const FPS_SAMPLE_COUNT: usize = 60;

// Grid layout
const CARD_WIDTH: f32 = 200.0;
const CARD_HEIGHT: f32 = 140.0;
const CARD_SPACING: f32 = 24.0;
const GRID_COLS: usize = 5;
const GRID_MARGIN_X: f32 = 60.0;
const GRID_MARGIN_Y: f32 = 80.0;

// ============================================================================
// Material Definitions
// ============================================================================

#[derive(Clone)]
struct MaterialDef {
    name: &'static str,
    description: &'static str,
    config: BackdropConfig,
    /// Card fill color (for non-blur materials or tint)
    fill: Color,
    /// Border color
    border: Color,
    /// Shadow settings: (radius, color, offset_x, offset_y)
    shadow: Option<(f32, Color, f32, f32)>,
    /// Whether this material uses backdrop blur
    uses_blur: bool,
    /// Gradient overlay: (top_color, bottom_color) - applied as subtle overlay
    gradient: Option<(Color, Color)>,
}

impl MaterialDef {
    fn glass(name: &'static str, description: &'static str, config: BackdropConfig) -> Self {
        Self {
            name,
            description,
            config,
            fill: Color::new(1.0, 1.0, 1.0, 0.0), // Transparent, blur shows through
            border: Color::new(1.0, 1.0, 1.0, 0.35),
            shadow: Some((16.0, Color::new(0.0, 0.0, 0.0, 0.3), 0.0, 6.0)),
            uses_blur: true,
            gradient: None,
        }
    }

    fn solid(name: &'static str, description: &'static str, fill: Color) -> Self {
        Self {
            name,
            description,
            config: BackdropConfig::default(),
            fill,
            border: Color::new(0.0, 0.0, 0.0, 0.1),
            shadow: Some((12.0, Color::new(0.0, 0.0, 0.0, 0.2), 0.0, 4.0)),
            uses_blur: false,
            gradient: None,
        }
    }

    fn with_border(mut self, color: Color) -> Self {
        self.border = color;
        self
    }

    fn with_shadow(mut self, radius: f32, color: Color, ox: f32, oy: f32) -> Self {
        self.shadow = Some((radius, color, ox, oy));
        self
    }

    fn with_gradient(mut self, top: Color, bottom: Color) -> Self {
        self.gradient = Some((top, bottom));
        self
    }

}

fn create_material_definitions() -> Vec<MaterialDef> {
    vec![
        // === Core Glass Variants ===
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
        .with_border(Color::new(1.0, 1.0, 1.0, 0.15)),
        MaterialDef::glass(
            "Black Glass",
            "Luxury dark material with subtle depth",
            {
                let mut config = BackdropConfig::default();
                config.blur_radius = 16.0;
                config.vibrancy = 1.2;
                config.brightness = -0.25;
                config.tint = Color::new(0.05, 0.05, 0.08, 0.92);
                config.noise_intensity = 0.03;
                config
            },
        )
        .with_border(Color::new(1.0, 1.0, 1.0, 0.12))
        .with_shadow(20.0, Color::new(0.0, 0.0, 0.0, 0.5), 0.0, 10.0)
        .with_gradient(
            Color::new(1.0, 1.0, 1.0, 0.08),
            Color::new(1.0, 1.0, 1.0, 0.0),
        ),
        MaterialDef::glass(
            "Smoked Glass",
            "Warm tinted glass with depth gradient",
            {
                let mut config = BackdropConfig::default();
                config.blur_radius = 22.0;
                config.vibrancy = 1.1;
                config.brightness = -0.1;
                config.tint = Color::new(0.12, 0.1, 0.08, 0.85);
                config.noise_intensity = 0.025;
                config
            },
        )
        .with_border(Color::new(0.8, 0.7, 0.6, 0.25))
        .with_gradient(
            Color::new(1.0, 0.95, 0.9, 0.1),
            Color::new(0.0, 0.0, 0.0, 0.05),
        ),
        MaterialDef::glass(
            "Ultra Thin",
            "Nearly invisible overlay like macOS menu bar",
            BackdropConfig::ultra_thin(),
        )
        .with_border(Color::new(1.0, 1.0, 1.0, 0.2))
        .with_shadow(8.0, Color::new(0.0, 0.0, 0.0, 0.15), 0.0, 2.0),
        // === Neon / Sci-Fi ===
        MaterialDef::glass(
            "Neon Cyan",
            "Cyberpunk glowing panel with cyan edge",
            {
                let mut config = BackdropConfig::default();
                config.blur_radius = 16.0;
                config.vibrancy = 1.0;
                config.brightness = -0.3;
                config.tint = Color::new(0.02, 0.08, 0.12, 0.9);
                config
            },
        )
        .with_border(Color::new(0.0, 0.9, 1.0, 0.8))
        .with_shadow(20.0, Color::new(0.0, 0.9, 1.0, 0.4), 0.0, 0.0)
        .with_gradient(
            Color::new(0.0, 0.9, 1.0, 0.2),
            Color::new(0.0, 0.4, 0.6, 0.05),
        ),
        MaterialDef::glass(
            "Neon Magenta",
            "Cyberpunk glowing panel with magenta edge",
            {
                let mut config = BackdropConfig::default();
                config.blur_radius = 16.0;
                config.vibrancy = 1.0;
                config.brightness = -0.3;
                config.tint = Color::new(0.1, 0.02, 0.08, 0.9);
                config
            },
        )
        .with_border(Color::new(1.0, 0.0, 0.8, 0.8))
        .with_shadow(20.0, Color::new(1.0, 0.0, 0.8, 0.4), 0.0, 0.0)
        .with_gradient(
            Color::new(1.0, 0.0, 0.8, 0.2),
            Color::new(0.5, 0.0, 0.4, 0.05),
        ),
        MaterialDef::glass(
            "Hologram",
            "Translucent sci-fi display panel",
            {
                let mut config = BackdropConfig::default();
                config.blur_radius = 8.0;
                config.vibrancy = 1.3;
                config.brightness = 0.0;
                config.tint = Color::new(0.0, 0.3, 0.4, 0.4);
                config
            },
        )
        .with_border(Color::new(0.0, 0.8, 1.0, 0.5))
        .with_shadow(12.0, Color::new(0.0, 0.5, 0.7, 0.3), 0.0, 0.0)
        .with_gradient(
            Color::new(0.0, 0.8, 1.0, 0.15),
            Color::new(0.0, 0.4, 0.6, 0.1),
        ),
        // === Metallic Gradients ===
        MaterialDef::solid(
            "Rose Gold",
            "Warm metallic pink-gold finish",
            Color::new(0.88, 0.72, 0.68, 1.0),
        )
        .with_gradient(
            Color::new(0.95, 0.82, 0.78, 1.0),
            Color::new(0.78, 0.62, 0.58, 1.0),
        )
        .with_border(Color::new(0.6, 0.45, 0.4, 0.4))
        .with_shadow(10.0, Color::new(0.4, 0.2, 0.15, 0.3), 0.0, 4.0),
        MaterialDef::solid(
            "Champagne",
            "Subtle warm gold metallic",
            Color::new(0.9, 0.87, 0.78, 1.0),
        )
        .with_gradient(
            Color::new(0.95, 0.92, 0.85, 1.0),
            Color::new(0.82, 0.78, 0.68, 1.0),
        )
        .with_border(Color::new(0.7, 0.65, 0.5, 0.4))
        .with_shadow(10.0, Color::new(0.3, 0.25, 0.15, 0.25), 0.0, 4.0),
        // === Solid Surfaces ===
        MaterialDef::solid(
            "Obsidian",
            "Deep black with subtle reflections",
            Color::new(0.08, 0.08, 0.1, 1.0),
        )
        .with_gradient(
            Color::new(0.15, 0.15, 0.18, 1.0),
            Color::new(0.04, 0.04, 0.05, 1.0),
        )
        .with_border(Color::new(0.3, 0.3, 0.35, 0.4))
        .with_shadow(16.0, Color::new(0.0, 0.0, 0.0, 0.6), 0.0, 8.0),
        MaterialDef::solid(
            "Elevated Card",
            "Clean white card with subtle shadow",
            Color::new(1.0, 1.0, 1.0, 1.0),
        )
        .with_gradient(
            Color::new(1.0, 1.0, 1.0, 1.0),
            Color::new(0.98, 0.98, 0.99, 1.0),
        )
        .with_border(Color::new(0.0, 0.0, 0.0, 0.08))
        .with_shadow(8.0, Color::new(0.0, 0.0, 0.0, 0.12), 0.0, 4.0),
        MaterialDef::solid(
            "Floating Card",
            "Higher elevation with deeper shadow",
            Color::new(1.0, 1.0, 1.0, 1.0),
        )
        .with_gradient(
            Color::new(1.0, 1.0, 1.0, 1.0),
            Color::new(0.98, 0.98, 0.99, 1.0),
        )
        .with_border(Color::new(0.0, 0.0, 0.0, 0.06))
        .with_shadow(24.0, Color::new(0.0, 0.0, 0.0, 0.18), 0.0, 12.0),
        // === Droppable (nice to have, at the end) ===
        MaterialDef::solid(
            "Neumorphic",
            "Soft UI raised element with dual lighting",
            Color::new(0.91, 0.91, 0.93, 1.0),
        )
        .with_gradient(
            Color::new(0.94, 0.94, 0.96, 1.0),
            Color::new(0.88, 0.88, 0.9, 1.0),
        )
        .with_border(Color::new(0.0, 0.0, 0.0, 0.0)) // No visible border
        .with_shadow(8.0, Color::new(0.0, 0.0, 0.0, 0.12), 4.0, 4.0),
        MaterialDef::glass(
            "Glass Card",
            "Frosted glass with card-like elevation",
            {
                let mut config = BackdropConfig::frosted_glass();
                config.blur_radius = 24.0;
                config.tint = Color::new(1.0, 1.0, 1.0, 0.7);
                config.noise_intensity = 0.04;
                config
            },
        )
        .with_border(Color::new(1.0, 1.0, 1.0, 0.4))
        .with_shadow(16.0, Color::new(0.0, 0.0, 0.0, 0.2), 0.0, 8.0),
    ]
}

// ============================================================================
// Application State
// ============================================================================

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Self {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let surface = instance.create_surface(window).expect("create surface");

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .expect("request adapter");

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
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
        };
        surface.configure(&device, &surface_config);

        Self {
            device,
            queue,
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
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,

    // Interaction state
    mouse_pos: (f32, f32),
    hovered_index: Option<usize>,
    selected_index: Option<usize>,
    scroll_offset: f32,
    scale_factor: f32,
}

impl MaterialGalleryApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            materials: create_material_definitions(),
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            mouse_pos: (0.0, 0.0),
            hovered_index: None,
            selected_index: None,
            scroll_offset: 0.0,
            scale_factor: 1.0,
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg: f64 = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg > 0.0 {
            1.0 / avg
        } else {
            0.0
        }
    }

    fn card_position(&self, index: usize) -> (f32, f32) {
        let col = index % GRID_COLS;
        let row = index / GRID_COLS;
        let x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - self.scroll_offset;
        (x, y)
    }

    fn hit_test(&self, mx: f32, my: f32) -> Option<usize> {
        for (i, _) in self.materials.iter().enumerate() {
            let (x, y) = self.card_position(i);
            if mx >= x && mx <= x + CARD_WIDTH && my >= y && my <= y + CARD_HEIGHT {
                return Some(i);
            }
        }
        None
    }

    fn select_material(&mut self, index: usize) {
        if index < self.materials.len() {
            self.selected_index = Some(index);
            let mat = &self.materials[index];
            println!("\n========================================");
            println!("  {}", mat.name);
            println!("========================================");
            println!("  {}", mat.description);
            println!();
            if mat.uses_blur {
                println!("  Type: Backdrop blur material");
                println!("  Blur radius: {:.1}", mat.config.blur_radius);
                println!("  Vibrancy: {:.2}", mat.config.vibrancy);
                println!("  Brightness: {:.2}", mat.config.brightness);
                println!(
                    "  Tint: rgba({:.2}, {:.2}, {:.2}, {:.2})",
                    mat.config.tint.r, mat.config.tint.g, mat.config.tint.b, mat.config.tint.a
                );
            } else {
                println!("  Type: Solid surface (no blur)");
                println!(
                    "  Fill: rgba({:.2}, {:.2}, {:.2}, {:.2})",
                    mat.fill.r, mat.fill.g, mat.fill.b, mat.fill.a
                );
            }
            if mat.gradient.is_some() {
                println!("  Gradient: Yes");
            }
            if let Some((r, _, _, _)) = mat.shadow {
                println!("  Shadow radius: {:.1}", r);
            }
            println!();
        }
    }
}

// ============================================================================
// Rendering
// ============================================================================

/// Creates a subtle animated background
fn create_background(width: f32, height: f32, time: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(30);

    // Base gradient background
    let gradient_steps = 8;
    let step_height = height / gradient_steps as f32;
    for i in 0..gradient_steps {
        let t = i as f32 / gradient_steps as f32;
        // Subtle blue-purple gradient
        let r = 0.08 + t * 0.04;
        let g = 0.08 + t * 0.02;
        let b = 0.14 + t * 0.06;
        instances.push(
            QuadInstance::new()
                .at(0.0, i as f32 * step_height)
                .size(width, step_height + 1.0)
                .color(Color::new(r, g, b, 1.0)),
        );
    }

    // Slow-moving ambient shapes
    for i in 0..12 {
        let phase = i as f32 * 0.5 + time * 0.08;
        let x = (phase.sin() * 0.4 + 0.5) * width;
        let y = ((phase * 0.7).cos() * 0.4 + 0.5) * height;

        // Muted colors that complement the background
        let hue_offset = i as f32 / 12.0;
        let (r, g, b) = hsl_to_rgb((200.0 + hue_offset * 60.0) % 360.0, 0.3, 0.25);

        let size = 120.0 + (i as f32 * 0.3).sin() * 40.0;
        instances.push(
            QuadInstance::new()
                .at(x - size / 2.0, y - size / 2.0)
                .size(size, size)
                .color(Color::new(r, g, b, 0.4))
                .corner_radii([size / 2.0; 4]),
        );
    }

    // Accent color blobs (for vibrancy testing)
    let accent_colors = [
        (0.9, 0.3, 0.4), // Red
        (0.3, 0.8, 0.5), // Green
        (0.3, 0.5, 0.9), // Blue
        (0.9, 0.7, 0.2), // Yellow
        (0.7, 0.3, 0.9), // Purple
    ];

    for (i, (r, g, b)) in accent_colors.iter().enumerate() {
        let angle = time * 0.05 + i as f32 * std::f32::consts::TAU / 5.0;
        let radius = 250.0;
        let cx = width / 2.0 + angle.cos() * radius;
        let cy = height / 2.0 + angle.sin() * radius;

        instances.push(
            QuadInstance::new()
                .at(cx - 80.0, cy - 80.0)
                .size(160.0, 160.0)
                .color(Color::new(*r, *g, *b, 0.35))
                .corner_radii([80.0; 4]),
        );
    }

    instances
}

/// Creates the material card foreground quads (non-blur cards only)
fn create_foreground_cards(
    materials: &[MaterialDef],
    hovered: Option<usize>,
    selected: Option<usize>,
    scroll_offset: f32,
) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(materials.len() * 3);

    for (i, mat) in materials.iter().enumerate() {
        // Skip blur materials - they're handled via backdrop regions
        if mat.uses_blur {
            continue;
        }

        let col = i % GRID_COLS;
        let row = i / GRID_COLS;
        let x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - scroll_offset;

        let is_hovered = hovered == Some(i);
        let is_selected = selected == Some(i);
        let corner = 16.0;

        // Determine colors based on gradient or fill
        let fill_color = if let Some((top, _bottom)) = mat.gradient {
            top // Use top gradient color as base
        } else {
            mat.fill
        };

        // Card background
        let mut card = QuadInstance::new()
            .at(x, y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(fill_color)
            .corner_radii([corner; 4]);

        // Apply shadow
        if let Some((radius, color, ox, oy)) = mat.shadow {
            card = card.shadow(radius, color, [ox, oy]);
        }

        // Apply border (enhanced on hover/select)
        let border_color = if is_selected {
            Color::new(0.3, 0.6, 1.0, 1.0)
        } else if is_hovered {
            Color::new(1.0, 1.0, 1.0, 0.6)
        } else {
            mat.border
        };
        let border_width = if is_selected {
            2.5
        } else if is_hovered {
            1.5
        } else {
            1.0
        };
        card = card.border(border_width, border_color);

        instances.push(card);

        // Gradient overlay (if specified)
        if let Some((_top, bottom)) = mat.gradient {
            // Bottom half gradient
            instances.push(
                QuadInstance::new()
                    .at(x, y + CARD_HEIGHT * 0.5)
                    .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
                    .color(Color::new(
                        bottom.r - fill_color.r,
                        bottom.g - fill_color.g,
                        bottom.b - fill_color.b,
                        0.5,
                    ))
                    .corner_radii([0.0, 0.0, corner, corner]),
            );
        }

        // Label background
        instances.push(
            QuadInstance::new()
                .at(x + 8.0, y + CARD_HEIGHT - 36.0)
                .size(CARD_WIDTH - 16.0, 28.0)
                .color(Color::new(0.0, 0.0, 0.0, 0.4))
                .corner_radii([6.0; 4]),
        );
    }

    instances
}

/// Creates backdrop regions for blur materials
fn create_backdrop_regions(
    materials: &[MaterialDef],
    hovered: Option<usize>,
    selected: Option<usize>,
    scroll_offset: f32,
) -> Vec<BackdropRegion> {
    let mut regions = Vec::new();

    for (i, mat) in materials.iter().enumerate() {
        if !mat.uses_blur {
            continue;
        }

        let col = i % GRID_COLS;
        let row = i / GRID_COLS;
        let x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - scroll_offset;

        // Skip if completely off-screen
        if y + CARD_HEIGHT < 0.0 || y > WINDOW_HEIGHT as f32 {
            continue;
        }

        let is_hovered = hovered == Some(i);
        let is_selected = selected == Some(i);

        // Modify config based on state
        let mut config = mat.config;
        if is_hovered || is_selected {
            // Slightly increase vibrancy on hover
            config.vibrancy = (config.vibrancy * 1.1).min(2.0);
        }

        regions.push(BackdropRegion::new_rounded(
            x,
            y,
            CARD_WIDTH,
            CARD_HEIGHT,
            [16.0; 4],
            config,
        ));
    }

    regions
}

/// Creates card overlays for blur materials (borders, shadows, labels)
fn create_blur_card_overlays(
    materials: &[MaterialDef],
    hovered: Option<usize>,
    selected: Option<usize>,
    scroll_offset: f32,
) -> Vec<QuadInstance> {
    let mut instances = Vec::new();

    for (i, mat) in materials.iter().enumerate() {
        if !mat.uses_blur {
            continue;
        }

        let col = i % GRID_COLS;
        let row = i / GRID_COLS;
        let x = GRID_MARGIN_X + col as f32 * (CARD_WIDTH + CARD_SPACING);
        let y = GRID_MARGIN_Y + row as f32 * (CARD_HEIGHT + CARD_SPACING) - scroll_offset;

        // Skip if off-screen
        if y + CARD_HEIGHT < 0.0 || y > WINDOW_HEIGHT as f32 {
            continue;
        }

        let is_hovered = hovered == Some(i);
        let is_selected = selected == Some(i);
        let corner = 16.0;

        // Shadow under card (rendered before blur, but we add visual cue)
        if let Some((radius, color, ox, oy)) = mat.shadow {
            instances.push(
                QuadInstance::new()
                    .at(x, y)
                    .size(CARD_WIDTH, CARD_HEIGHT)
                    .color(Color::new(0.0, 0.0, 0.0, 0.0))
                    .corner_radii([corner; 4])
                    .shadow(radius, color, [ox, oy]),
            );
        }

        // Tint overlay (applied after blur via fill)
        if mat.fill.a > 0.0 {
            instances.push(
                QuadInstance::new()
                    .at(x, y)
                    .size(CARD_WIDTH, CARD_HEIGHT)
                    .color(mat.fill)
                    .corner_radii([corner; 4]),
            );
        }

        // Gradient overlay
        if let Some((top, bottom)) = mat.gradient {
            // Top gradient
            instances.push(
                QuadInstance::new()
                    .at(x, y)
                    .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
                    .color(top)
                    .corner_radii([corner, corner, 0.0, 0.0]),
            );
            // Bottom gradient
            instances.push(
                QuadInstance::new()
                    .at(x, y + CARD_HEIGHT * 0.5)
                    .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
                    .color(bottom)
                    .corner_radii([0.0, 0.0, corner, corner]),
            );
        }

        // Border
        let border_color = if is_selected {
            Color::new(0.3, 0.6, 1.0, 1.0)
        } else if is_hovered {
            Color::new(1.0, 1.0, 1.0, 0.6)
        } else {
            mat.border
        };
        let border_width = if is_selected {
            2.5
        } else if is_hovered {
            1.5
        } else {
            1.0
        };

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(CARD_WIDTH, CARD_HEIGHT)
                .color(Color::new(0.0, 0.0, 0.0, 0.0))
                .corner_radii([corner; 4])
                .border(border_width, border_color),
        );

        // Label background
        instances.push(
            QuadInstance::new()
                .at(x + 8.0, y + CARD_HEIGHT - 36.0)
                .size(CARD_WIDTH - 16.0, 28.0)
                .color(Color::new(0.0, 0.0, 0.0, 0.5))
                .corner_radii([6.0; 4]),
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

        let compositor = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::rich()) // Need blur + material pipelines
            .max_backdrop_regions(16) // Gallery has 9 blur materials visible at once
            .with_text() // Enable high-level text API
            .build(&gpu.device, &gpu.queue, gpu.surface_config.format)
            .expect("create compositor");

        self.compositor = Some(compositor);
        self.scale_factor = scale_factor;
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("\n==========================================");
        println!("       Lumina Material Gallery");
        println!("==========================================\n");
        println!("Displaying {} materials:\n", self.materials.len());
        for (i, mat) in self.materials.iter().enumerate() {
            let blur_marker = if mat.uses_blur { "[blur]" } else { "[solid]" };
            println!("  {:2}. {} {}", i + 1, mat.name, blur_marker);
        }
        println!("\nControls:");
        println!("  Mouse hover - Highlight material");
        println!("  Click       - Select and show details");
        println!("  Arrow keys  - Navigate selection");
        println!("  Scroll      - Scroll gallery (if needed)");
        println!("  Q/Esc       - Quit\n");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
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
                            if let Some(i) = self.selected_index {
                                if i > 0 {
                                    self.select_material(i - 1);
                                }
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            let next = self
                                .selected_index
                                .map(|i| i + GRID_COLS)
                                .unwrap_or(0);
                            if next < self.materials.len() {
                                self.select_material(next);
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            if let Some(i) = self.selected_index {
                                if i >= GRID_COLS {
                                    self.select_material(i - GRID_COLS);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                if let Some(window) = &self.window {
                    let scale = window.scale_factor() as f32;
                    self.mouse_pos = (position.x as f32 / scale, position.y as f32 / scale);
                    self.hovered_index = self.hit_test(self.mouse_pos.0, self.mouse_pos.1);
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    if let Some(idx) = self.hovered_index {
                        self.select_material(idx);
                    }
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let scroll_amount = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => -y * 40.0,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => -pos.y as f32,
                };
                let rows = (self.materials.len() + GRID_COLS - 1) / GRID_COLS;
                let max_scroll =
                    (rows as f32 * (CARD_HEIGHT + CARD_SPACING) + GRID_MARGIN_Y * 2.0
                        - WINDOW_HEIGHT as f32)
                        .max(0.0);
                self.scroll_offset = (self.scroll_offset + scroll_amount).clamp(0.0, max_scroll);
            }

            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }

            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                // Collect values before mutable borrows
                let avg_fps = self.avg_fps();
                let scroll_offset = self.scroll_offset;
                let hovered_index = self.hovered_index;
                let selected_index = self.selected_index;
                let time = self.start_time.elapsed().as_secs_f32();

                // Compute card positions for text labels
                let card_positions: Vec<(f32, f32, &str)> = self
                    .materials
                    .iter()
                    .enumerate()
                    .map(|(i, mat)| {
                        let (x, y) = self.card_position(i);
                        (x, y, mat.name)
                    })
                    .collect();

                let Some(gpu) = &mut self.gpu else { return };
                let Some(compositor) = &mut self.compositor else {
                    return;
                };

                let (width, height) = compositor.logical_size();

                // Create scene
                let background = create_background(width, height, time);
                let foreground_cards =
                    create_foreground_cards(&self.materials, hovered_index, selected_index, scroll_offset);
                let backdrop_regions =
                    create_backdrop_regions(&self.materials, hovered_index, selected_index, scroll_offset);
                let blur_overlays =
                    create_blur_card_overlays(&self.materials, hovered_index, selected_index, scroll_offset);

                // Combine foreground elements
                let mut foreground = foreground_cards;
                foreground.extend(blur_overlays);

                // Queue text using high-level API
                // Title
                compositor
                    .text("Material Gallery")
                    .at(GRID_MARGIN_X, 28.0)
                    .size(32.0)
                    .color(Color::WHITE)
                    .queue();

                // Subtitle
                compositor
                    .text("Hover to highlight • Click to select • Arrow keys to navigate")
                    .at(GRID_MARGIN_X, 58.0)
                    .size(14.0)
                    .color(Color::new(1.0, 1.0, 1.0, 0.5))
                    .queue();

                // FPS counter (top right)
                let fps_text = format!("{:.0} FPS", avg_fps);
                compositor
                    .text(&fps_text)
                    .at(width - 80.0, 28.0)
                    .size(14.0)
                    .color(Color::new(0.6, 0.8, 1.0, 0.8))
                    .queue();

                // Material card labels
                for (x, y, name) in &card_positions {
                    // Skip if off-screen
                    if *y + CARD_HEIGHT < 0.0 || *y > height {
                        continue;
                    }

                    // Material name on card
                    compositor
                        .text(name)
                        .at(*x + 16.0, *y + CARD_HEIGHT - 28.0)
                        .size(13.0)
                        .color(Color::WHITE)
                        .queue();
                }

                let output = match gpu.surface.get_current_texture() {
                    Ok(tex) => tex,
                    Err(wgpu::SurfaceError::Lost) => {
                        let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                        gpu.resize(w, h);
                        return;
                    }
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        event_loop.exit();
                        return;
                    }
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
                    r: 0.06,
                    g: 0.06,
                    b: 0.1,
                    a: 1.0,
                };

                // Render with backdrop blur
                compositor
                    .render(
                        &gpu.device,
                        &gpu.queue,
                        RenderRequest {
                            encoder: &mut encoder,
                            output: &view,
                            quads: &background,
                            clear_color,
                            time,
                            damage: None,
                            texture: None,
                            backdrop: Some(BackdropRequest {
                                regions: &backdrop_regions,
                                foreground: &foreground,
                            }),
                        },
                    )
                    .expect("render failed");

                gpu.queue.submit(std::iter::once(encoder.finish()));
                output.present();

                // Track FPS
                let frame_time = frame_start.elapsed().as_secs_f64();
                if self.frame_times.len() >= FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(frame_time);
                self.frame_count += 1;

                if self.frame_count % 300 == 0 {
                    println!("FPS: {:.1}", self.avg_fps());
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    env_logger::init();

    let event_loop = EventLoop::new().expect("create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = MaterialGalleryApp::new();
    event_loop.run_app(&mut app).expect("run app");
}
