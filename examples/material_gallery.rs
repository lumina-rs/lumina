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
use lumina::backend::gradients::Gradient;
use lumina::backend::PresentationMode;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::{AutoBackdropRequest, BackdropConfig, Compositor};
use lumina::Material;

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
    /// Backdrop blur config (for glass materials)
    config: BackdropConfig,
    /// Card fill color (for non-blur materials)
    fill: Color,
    /// Border color
    border: Color,
    /// Shadow settings: (radius, color, offset_x, offset_y)
    shadow: Option<(f32, Color, f32, f32)>,
    /// Whether this material uses backdrop blur
    uses_blur: bool,
    /// Gradient overlay: (top_color, bottom_color)
    gradient: Option<(Color, Color)>,
    /// Registered material ID - includes all effects (shadow, border, gradient, blur)
    material_id: u32,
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
            material_id: 0,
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
            material_id: 0,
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

    /// Converts this MaterialDef to a Material with all effects.
    /// For blur materials, includes backdrop_blur config.
    /// For solid materials, includes shadow/border/gradient.
    fn to_material(&self) -> lumina::backend::materials::QuadMaterial {
        let mut mat = Material::new();

        // Add backdrop blur for glass materials
        if self.uses_blur {
            mat = mat.backdrop_blur(self.config);
        }

        // Add border if specified
        if self.border.a > 0.0 {
            mat = mat.border(1.0, self.border);
        }

        // Add shadow if specified
        if let Some((softness, color, ox, oy)) = self.shadow {
            mat = mat.shadow(softness, color, [ox, oy]);
        }

        // Add gradient if specified (90 degrees = top to bottom)
        if let Some((top, bottom)) = self.gradient {
            mat = mat.gradient(top, bottom, 90.0);
        }

        mat.build()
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
        MaterialDef::glass("Black Glass", "Luxury dark material with subtle depth", {
            let mut config = BackdropConfig::default();
            config.blur_radius = 16.0;
            config.vibrancy = 1.2;
            config.brightness = -0.25;
            config.tint = Color::new(0.05, 0.05, 0.08, 0.92);
            config.noise_intensity = 0.03;
            config
        })
        .with_border(Color::new(1.0, 1.0, 1.0, 0.12))
        .with_shadow(20.0, Color::new(0.0, 0.0, 0.0, 0.5), 0.0, 10.0)
        .with_gradient(
            Color::new(1.0, 1.0, 1.0, 0.08),
            Color::new(1.0, 1.0, 1.0, 0.0),
        ),
        MaterialDef::glass("Smoked Glass", "Warm tinted glass with depth gradient", {
            let mut config = BackdropConfig::default();
            config.blur_radius = 22.0;
            config.vibrancy = 1.1;
            config.brightness = -0.1;
            config.tint = Color::new(0.12, 0.1, 0.08, 0.85);
            config.noise_intensity = 0.025;
            config
        })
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
        MaterialDef::glass("Neon Cyan", "Cyberpunk glowing panel with cyan edge", {
            let mut config = BackdropConfig::default();
            config.blur_radius = 16.0;
            config.vibrancy = 1.0;
            config.brightness = -0.3;
            config.tint = Color::new(0.02, 0.08, 0.12, 0.9);
            config
        })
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
        MaterialDef::glass("Hologram", "Translucent sci-fi display panel", {
            let mut config = BackdropConfig::default();
            config.blur_radius = 8.0;
            config.vibrancy = 1.3;
            config.brightness = 0.0;
            config.tint = Color::new(0.0, 0.3, 0.4, 0.4);
            config
        })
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
        MaterialDef::glass("Glass Card", "Frosted glass with card-like elevation", {
            let mut config = BackdropConfig::frosted_glass();
            config.blur_radius = 24.0;
            config.tint = Color::new(1.0, 1.0, 1.0, 0.7);
            config.noise_intensity = 0.04;
            config
        })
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

    // Material IDs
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
            start_time: Instant::now(),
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

/// Creates a single-quad background using a gradient material.
fn create_background(width: f32, height: f32, material_id: u32) -> Vec<QuadInstance> {
    vec![QuadInstance::new()
        .at(0.0, 0.0)
        .size(width, height)
        .color(Color::WHITE) // Base color (gradient is applied on top)
        .material(material_id)]
}

/// Creates all material cards (both blur and solid).
///
/// With the unified material API, blur cards have their BackdropConfig embedded
/// in their material. The compositor automatically extracts backdrop regions
/// from quads with backdrop materials via `render_with_auto_backdrop`.
fn create_all_cards(
    materials: &[MaterialDef],
    hovered: Option<usize>,
    selected: Option<usize>,
    scroll_offset: f32,
    hover_border_material: u32,
    selected_border_material: u32,
) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(materials.len() * 5);

    for (i, mat) in materials.iter().enumerate() {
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

        // Determine fill color
        let fill_color = if let Some((top, _bottom)) = mat.gradient {
            top // Use top gradient color as base
        } else {
            mat.fill
        };

        // Card with material (shadow, border, gradient, and backdrop blur if applicable)
        let card = QuadInstance::new()
            .at(x, y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(fill_color)
            .corner_radii([corner; 4])
            .material(mat.material_id);

        instances.push(card);

        // Selection/hover indicator using a border material overlay
        if is_selected || is_hovered {
            let border_material = if is_selected {
                selected_border_material
            } else {
                hover_border_material
            };
            instances.push(
                QuadInstance::new()
                    .at(x, y)
                    .size(CARD_WIDTH, CARD_HEIGHT)
                    .color(Color::TRANSPARENT)
                    .corner_radii([corner; 4])
                    .material(border_material),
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

        let mut compositor = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::rich()) // Need blur + material pipelines
            .max_backdrop_regions(16) // Gallery has 9 blur materials visible at once
            .with_text() // Enable high-level text API
            .build(&gpu.device, &gpu.queue, gpu.surface_config.format)
            .expect("create compositor");

        // Create vibrant multi-stop background gradient using advanced gradient API
        // Rich purple-to-teal with Oklab interpolation for smooth, vibrant colors
        let bg_gradient_id = compositor
            .gradients_mut()
            .expect("compositor initialized")
            .add(
                Gradient::linear(135.0) // Diagonal: top-left to bottom-right
                    .stop(Color::new(0.12, 0.08, 0.22, 1.0), 0.0)   // Deep purple
                    .stop(Color::new(0.18, 0.06, 0.28, 1.0), 0.25)  // Rich violet
                    .stop(Color::new(0.08, 0.14, 0.26, 1.0), 0.55)  // Deep blue-teal
                    .stop(Color::new(0.04, 0.10, 0.18, 1.0), 0.8)   // Dark teal
                    .stop(Color::new(0.02, 0.06, 0.12, 1.0), 1.0)   // Near black
                    .oklab() // Perceptual interpolation for vibrant transitions
                    .build(),
            );

        let bg_material_id = compositor
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(Material::new().advanced_gradient(bg_gradient_id).build());
        self.background_material_id = Some(bg_material_id);

        // Create hover/selected border overlay materials with glow effects
        // Hover: Bright cyan glow for high visibility
        let hover_border_id = compositor
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(
                Material::new()
                    .border(2.0, Color::new(0.4, 0.9, 1.0, 0.9)) // Bright cyan border
                    .shadow(12.0, Color::new(0.2, 0.8, 1.0, 0.5), [0.0, 0.0]) // Cyan glow
                    .build(),
            );
        self.hover_border_material_id = Some(hover_border_id);

        // Selected: Vibrant magenta/pink glow for clear selection state
        let selected_border_id = compositor
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(
                Material::new()
                    .border(3.0, Color::new(1.0, 0.4, 0.8, 1.0)) // Bright magenta border
                    .shadow(16.0, Color::new(1.0, 0.3, 0.7, 0.6), [0.0, 0.0]) // Magenta glow
                    .build(),
            );
        self.selected_border_material_id = Some(selected_border_id);

        // Register materials for each card
        // Unified materials include all effects (shadow, border, gradient, backdrop blur)
        {
            let materials_cache = compositor.materials_mut().expect("compositor initialized");
            for mat_def in &mut self.materials {
                mat_def.material_id = materials_cache.get_or_insert(mat_def.to_material());
            }
        }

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
                            let next = self.selected_index.map(|i| i + GRID_COLS).unwrap_or(0);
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
                let max_scroll = (rows as f32 * (CARD_HEIGHT + CARD_SPACING) + GRID_MARGIN_Y * 2.0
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
                let bg_material_id = self.background_material_id.unwrap_or(0);
                let hover_border_id = self.hover_border_material_id.unwrap_or(0);
                let selected_border_id = self.selected_border_material_id.unwrap_or(0);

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

                // Create scene - unified API handles backdrop extraction automatically
                let mut quads = create_background(width, height, bg_material_id);
                let cards = create_all_cards(
                    &self.materials,
                    hovered_index,
                    selected_index,
                    scroll_offset,
                    hover_border_id,
                    selected_border_id,
                );
                quads.extend(cards);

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
                    r: 0.02,
                    g: 0.06,
                    b: 0.12,
                    a: 1.0,
                };

                // Render with automatic backdrop extraction
                // The compositor scans quads for materials with backdrop_blur enabled
                // and automatically extracts BackdropRegions from them
                compositor.render_with_auto_backdrop(
                    &gpu.device,
                    &gpu.queue,
                    AutoBackdropRequest {
                        encoder: &mut encoder,
                        output: &view,
                        quads: &quads,
                        clear_color,
                        time,
                        texture: None,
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
