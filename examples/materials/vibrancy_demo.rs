//! Visual Vibrancy Engine Demo
//!
//! Comprehensive showcase of Lumina's Phase 14 material system featuring:
//! - Translucent frosted glass, vibrant dark, ultra-thin, and thick materials
//! - Three blur algorithms: Gaussian (quality), Kawase (balanced), DualFilter (fast)
//! - Vibrancy, brightness, and noise adjustments
//! - Linear color space blending (no dark halos)
//! - Per-element backdrop regions
//! - Reduced transparency accessibility mode
//!
//! This demo uses the high-level `Renderer` API with ViewTree for panels.
//! Backdrop blur is enabled via style properties (`backdrop` and `backdrop_blur`),
//! and algorithm/vibrancy settings are configured via `renderer.compositor_mut()`.
//!
//! Controls:
//!   1/2/3     - Switch blur algorithm (Gaussian/Kawase/DualFilter)
//!   Up/Down   - Adjust blur radius
//!   V/B       - Adjust vibrancy (+/-)
//!   [/]       - Adjust brightness (-/+)
//!   N/M       - Adjust noise intensity (+/-)
//!   L         - Toggle linear color space
//!   R         - Toggle reduced transparency (accessibility)
//!   S         - Print status to console
//!   Space     - Pause/resume animation
//!   Q/Escape  - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::time::Instant;

#[cfg(feature = "text")]
use lumina::RenderLayer;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::{RenderError, Renderer};
use lumina::compositor::{BackdropConfig, BlurAlgorithm};
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Material, Quad, Radius, Space,
    View, ViewTree,
};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 1280;
const WINDOW_HEIGHT: u32 = 800;
const FPS_SAMPLE_COUNT: usize = 120;

/// Material preset with display info.
#[derive(Clone, Copy)]
struct MaterialPreset {
    name: &'static str,
    config: BackdropConfig,
}

impl MaterialPreset {
    fn frosted_glass() -> Self {
        Self {
            name: "Frosted Glass",
            config: BackdropConfig::frosted_glass(),
        }
    }

    fn vibrant_dark() -> Self {
        Self {
            name: "Vibrant Dark",
            config: BackdropConfig::vibrant_dark(),
        }
    }

    fn ultra_thin() -> Self {
        Self {
            name: "Ultra Thin",
            config: BackdropConfig::ultra_thin(),
        }
    }

    fn thick() -> Self {
        Self {
            name: "Thick",
            config: BackdropConfig::thick(),
        }
    }
}

struct VibrancyApp {
    /// Animation clock in visible seconds — advanced by the paced frame
    /// delta, so it freezes automatically while the window is hidden and
    /// (separately) while the user pauses.
    anim_time: f64,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    paused: bool,

    // Current configuration
    blur_algorithm: BlurAlgorithm,
    blur_radius: f32,
    vibrancy: f32,
    brightness: f32,
    noise_intensity: f32,
    linear_space: bool,
    reduced_transparency: bool,

    // Presets for the four panels
    presets: [MaterialPreset; 4],

    // ViewTree for foreground panels
    view_tree: Option<ViewTree>,
}

impl VibrancyApp {
    fn new() -> Self {
        Self {
            anim_time: 0.0,
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            paused: false,

            blur_algorithm: BlurAlgorithm::Kawase,
            blur_radius: 20.0,
            vibrancy: 1.6,
            brightness: 0.0,
            noise_intensity: 0.025,
            linear_space: true,
            reduced_transparency: false,

            presets: [
                MaterialPreset::frosted_glass(),
                MaterialPreset::vibrant_dark(),
                MaterialPreset::ultra_thin(),
                MaterialPreset::thick(),
            ],

            view_tree: None,
        }
    }

    fn effective_preset_config(&self, base: BackdropConfig) -> BackdropConfig {
        let blur_scale = self.blur_radius / 20.0;
        let vibrancy_delta = self.vibrancy - 1.6;
        let noise_delta = self.noise_intensity - 0.025;
        let mut config = base
            .algorithm(self.blur_algorithm)
            .blur_radius((base.blur_radius * blur_scale).clamp(1.0, 60.0))
            .vibrancy((base.vibrancy + vibrancy_delta).clamp(0.0, 3.0))
            .brightness((base.brightness + self.brightness).clamp(-0.5, 0.5))
            .noise_intensity((base.noise_intensity + noise_delta).clamp(0.0, 0.15))
            .filter_space(if self.linear_space {
                lumina::BlendSpace::Linear
            } else {
                lumina::BlendSpace::Srgb
            });
        config.reduced_transparency = self.reduced_transparency;
        config
    }

    fn global_backdrop_config(&self) -> BackdropConfig {
        let mut config = BackdropConfig::default()
            .algorithm(self.blur_algorithm)
            .blur_radius(self.blur_radius)
            .vibrancy(self.vibrancy)
            .brightness(self.brightness)
            .noise_intensity(self.noise_intensity)
            .filter_space(if self.linear_space {
                lumina::BlendSpace::Linear
            } else {
                lumina::BlendSpace::Srgb
            });
        config.reduced_transparency = self.reduced_transparency;
        config
    }

    fn sync_materials(&mut self, renderer: &mut Renderer) {
        renderer
            .compositor_mut()
            .set_backdrop_config(self.global_backdrop_config());
        self.rebuild_view_tree(renderer);
    }

    fn rebuild_view_tree(&mut self, renderer: &Renderer) {
        let (w, h) = renderer.size();
        let configs = self.presets.map(|p| self.effective_preset_config(p.config));
        let global_cfg = self.global_backdrop_config();
        let info_cfg = global_cfg
            .blur_radius((self.blur_radius * 0.8).clamp(1.0, 60.0))
            .tint(Color::srgba(0.08, 0.09, 0.14, 0.86));
        self.view_tree = Some(create_panel_view_tree(
            w,
            h,
            &self.presets,
            &configs,
            info_cfg,
        ));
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

    fn print_status(&self) {
        let algo_name = match self.blur_algorithm {
            BlurAlgorithm::Gaussian => "Gaussian (Quality)",
            BlurAlgorithm::Kawase => "Kawase (Balanced)",
            BlurAlgorithm::DualFilter => "DualFilter (Fast)",
            _ => "Other",
        };
        println!("\n--- Current Settings ---");
        println!("Algorithm: {}", algo_name);
        println!("Blur Radius: {:.1}", self.blur_radius);
        println!("Vibrancy: {:.2}", self.vibrancy);
        println!("Brightness: {:.2}", self.brightness);
        println!("Noise: {:.3}", self.noise_intensity);
        println!("Linear Space: {}", self.linear_space);
        println!("Reduced Transparency: {}", self.reduced_transparency);
        println!("------------------------\n");
    }
}

/// Non-overlapping layout geometry for the four corner preset panels and the
/// centered info card, shared between ViewTree building and text placement.
struct PanelLayout {
    panel_w: f32,
    panel_h: f32,
    positions: [(f32, f32); 4],
    info_x: f32,
    info_y: f32,
    info_w: f32,
    info_h: f32,
}

fn compute_panel_layout(width: f32, height: f32) -> PanelLayout {
    let margin = 32.0;
    let top_margin = 100.0;
    let panel_w = ((width - margin * 2.0) * 0.28).clamp(240.0, 360.0);
    let panel_h = ((height - top_margin - margin) * 0.38).clamp(180.0, 260.0);

    let positions = [
        (margin, top_margin),
        (width - panel_w - margin, top_margin),
        (margin, height - panel_h - margin),
        (width - panel_w - margin, height - panel_h - margin),
    ];

    let available_center_w = (width - panel_w * 2.0 - margin * 2.0 - 32.0).max(360.0);
    let info_w = available_center_w.min(500.0);
    let info_h = 136.0;
    let info_x = (width - info_w) / 2.0;
    let info_y = (height - info_h) / 2.0;

    PanelLayout {
        panel_w,
        panel_h,
        positions,
        info_x,
        info_y,
        info_w,
        info_h,
    }
}

/// Creates a ViewTree with the four material showcase panels and central info panel.
fn create_panel_view_tree(
    width: f32,
    height: f32,
    presets: &[MaterialPreset; 4],
    configs: &[BackdropConfig; 4],
    info_cfg: BackdropConfig,
) -> ViewTree {
    let layout = compute_panel_layout(width, height);

    // Create the four material panels, each carrying its own BackdropConfig material
    let panels: Vec<View> = layout
        .positions
        .iter()
        .enumerate()
        .map(|(i, (x, y))| {
            let preset = &presets[i];
            let cfg = configs[i];

            // Inner content areas
            let inner_views: Vec<View> = (0..2)
                .map(|_| {
                    View::new().with_style(|mut s| {
                        s.background = Color::srgba(1.0, 1.0, 1.0, 0.08);
                        s.width = Dimension::Percent(100.0);
                        s.height = Dimension::Px(42.0);
                        s.corner_radius(Radius::Xl)
                    })
                })
                .collect();

            View::new()
                .label(preset.name)
                .with_style(|mut s| {
                    s.width = Dimension::Px(layout.panel_w);
                    s.height = Dimension::Px(layout.panel_h);
                    s.background = Color::TRANSPARENT;
                    s.flex_direction = FlexDirection::Column;
                    // Leave room at the top for the preset title & parameter subtitle.
                    s.absolute()
                        .left(*x)
                        .top(*y)
                        .padding_edges(Space::Px(64.0), Space::Lg, Space::Lg, Space::Lg)
                        .gap(Space::Sm)
                        .corner_radius(Radius::Px(24.0))
                        .with_material(
                            Material::new()
                                .backdrop_blur(cfg)
                                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.3))
                                .shadow(16.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0]),
                        )
                })
                .children(inner_views)
        })
        .collect();

    let info_panel = View::new().label("Algorithm Info").with_style(|mut s| {
        s.width = Dimension::Px(layout.info_w);
        s.height = Dimension::Px(layout.info_h);
        s.background = Color::TRANSPARENT;
        s.absolute()
            .left(layout.info_x)
            .top(layout.info_y)
            .corner_radius(Radius::Px(20.0))
            .with_material(
                Material::new()
                    .backdrop_blur(info_cfg)
                    .border(2.0, Color::srgba(1.0, 1.0, 1.0, 0.35))
                    .shadow(24.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [0.0, 12.0]),
            )
    });

    // Root view
    let root = View::new()
        .label("Root")
        .with_style(|mut s| {
            s.width = Dimension::Px(width);
            s.height = Dimension::Px(height);
            s.justify_content = JustifyContent::Center;
            s.align_items = AlignItems::Center;
            s
        })
        .children(panels)
        .child(info_panel);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(width, height).unwrap();
    tree
}

/// Creates animated background quads for vibrancy showcase.
fn create_background_instances(width: f32, height: f32, time: f64) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(80);

    // Gradient background (muted blue-gray to warm gray)
    instances.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .gradient(Color::srgb(0.18, 0.20, 0.28), Color::srgb(0.25, 0.20, 0.22))
            .gradient_angle_degrees(150.0),
    );

    // Floating rectangles with varying saturation (shows vibrancy selective boost)
    for i in 0..40 {
        let phase = f64::from(i) * 0.25 + time * 0.8;
        let x = (phase.sin() * 0.45 + 0.5) as f32 * width - 40.0;
        let y = ((phase * 0.6).cos() * 0.45 + 0.5) as f32 * height - 30.0;

        let saturation = 0.2 + (i as f32 / 40.0) * 0.5;
        let hue = ((f64::from(i) / 40.0 * 2.0 + time * 0.15) % 1.0) as f32;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, saturation, 0.42);

        instances.push(
            Quad::new()
                .at(x, y)
                .size(80.0, 60.0)
                .color(Color::srgba(r, g, b, 0.85))
                .corner_radii([12.0, 12.0, 12.0, 12.0]),
        );
    }

    // High-contrast elements to test linear color space (prevents dark halos)
    for i in 0..6 {
        let x = 100.0 + i as f32 * 300.0;
        let y = height - 150.0 + (time * 2.0 + f64::from(i)).sin() as f32 * 30.0;
        let brightness = if i % 2 == 0 { 1.0 } else { 0.05 };

        instances.push(
            Quad::new()
                .at(x, y)
                .size(120.0, 80.0)
                .color(Color::srgba(brightness, brightness, brightness, 1.0))
                .corner_radii([16.0, 16.0, 16.0, 16.0])
                .border(2.0, Color::srgba(0.5, 0.5, 0.5, 1.0)),
        );
    }

    // Gradient test: subtle gradients to show noise prevents banding
    let gradient_y = 80.0;
    let gradient_width = width - 200.0;
    let gradient_steps = 20;
    let step_width = gradient_width / gradient_steps as f32;
    for i in 0..gradient_steps {
        let t = i as f32 / (gradient_steps - 1) as f32;
        let gray = 0.2 + t * 0.3;
        instances.push(
            Quad::new()
                .at(100.0 + i as f32 * step_width, gradient_y)
                .size(step_width + 1.0, 40.0)
                .color(Color::srgba(gray, gray, gray + 0.02, 1.0)),
        );
    }

    instances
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

impl App for VibrancyApp {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        // This demo lets users switch algorithms live, so enable all of them.
        renderer.enable_all_blur_algorithms()?;

        // Sync backdrop config and build the panel view tree with per-preset materials.
        self.sync_materials(renderer);

        println!("\n========================================");
        println!("   Lumina Visual Vibrancy Demo");
        println!("========================================\n");
        println!("Showcasing Phase 14 Material System:\n");
        println!("  - Translucent materials (frosted glass, vibrant dark, ultra thin, thick)");
        println!("  - Three blur algorithms with different performance profiles");
        println!("  - Vibrancy: selective saturation boost for muted colors");
        println!("  - Linear color space blending (no dark halos)");
        println!("  - Noise dithering for anti-banding\n");
        println!("Controls:");
        println!("  1/2/3     - Blur algorithm (Gaussian/Kawase/DualFilter)");
        println!("  Up/Down   - Blur radius");
        println!("  V/B       - Vibrancy (+/-)");
        println!("  [/]       - Brightness (-/+)");
        println!("  N/M       - Noise (+/-)");
        println!("  L         - Toggle linear color space");
        println!("  R         - Toggle reduced transparency (a11y)");
        println!("  S         - Print full status");
        println!("  Space     - Pause animation");
        println!("  Q/Escape  - Quit\n");

        self.print_status();
        Ok(())
    }

    // Animate continuously while visible and running; idle when paused.
    // Occlusion still stops rendering regardless of this flag.
    fn is_animating(&self) -> bool {
        !self.paused
    }

    // Opts into the runner's F12 inspector (with --features devtools).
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
                        self.paused = !self.paused;
                        println!(
                            "Animation: {}",
                            if self.paused { "PAUSED" } else { "RUNNING" }
                        );
                    }

                    // Algorithm selection
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.blur_algorithm = BlurAlgorithm::Gaussian;
                        self.sync_materials(cx.renderer);
                        println!("Algorithm: Gaussian (highest quality, ~2.1ms @ 1080p)");
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.blur_algorithm = BlurAlgorithm::Kawase;
                        self.sync_materials(cx.renderer);
                        println!("Algorithm: Kawase (balanced, ~0.3ms @ 1080p)");
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.blur_algorithm = BlurAlgorithm::DualFilter;
                        self.sync_materials(cx.renderer);
                        println!("Algorithm: DualFilter (fastest, ~0.15ms @ 1080p)");
                    }

                    // Blur radius
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.blur_radius = (self.blur_radius + 2.0).min(60.0);
                        self.sync_materials(cx.renderer);
                        println!("Blur radius: {:.1}", self.blur_radius);
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                        self.sync_materials(cx.renderer);
                        println!("Blur radius: {:.1}", self.blur_radius);
                    }

                    // Vibrancy
                    PhysicalKey::Code(KeyCode::KeyV) => {
                        self.vibrancy = (self.vibrancy + 0.1).min(2.5);
                        self.sync_materials(cx.renderer);
                        println!("Vibrancy: {:.2}", self.vibrancy);
                    }
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        self.vibrancy = (self.vibrancy - 0.1).max(0.0);
                        self.sync_materials(cx.renderer);
                        println!("Vibrancy: {:.2}", self.vibrancy);
                    }

                    // Brightness
                    PhysicalKey::Code(KeyCode::BracketRight) => {
                        self.brightness = (self.brightness + 0.05).min(0.4);
                        self.sync_materials(cx.renderer);
                        println!("Brightness: {:+.2}", self.brightness);
                    }
                    PhysicalKey::Code(KeyCode::BracketLeft) => {
                        self.brightness = (self.brightness - 0.05).max(-0.4);
                        self.sync_materials(cx.renderer);
                        println!("Brightness: {:+.2}", self.brightness);
                    }

                    // Noise
                    PhysicalKey::Code(KeyCode::KeyN) => {
                        self.noise_intensity = (self.noise_intensity + 0.005).min(0.1);
                        self.sync_materials(cx.renderer);
                        println!("Noise: {:.3}", self.noise_intensity);
                    }
                    PhysicalKey::Code(KeyCode::KeyM) => {
                        self.noise_intensity = (self.noise_intensity - 0.005).max(0.0);
                        self.sync_materials(cx.renderer);
                        println!("Noise: {:.3}", self.noise_intensity);
                    }

                    // Linear color space
                    PhysicalKey::Code(KeyCode::KeyL) => {
                        self.linear_space = !self.linear_space;
                        self.sync_materials(cx.renderer);
                        println!(
                            "Linear color space: {} ({})",
                            self.linear_space,
                            if self.linear_space {
                                "prevents dark halos"
                            } else {
                                "may show halos around bright objects"
                            }
                        );
                    }

                    // Reduced transparency (accessibility)
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.reduced_transparency = !self.reduced_transparency;
                        self.sync_materials(cx.renderer);
                        println!(
                            "Reduced transparency: {} (accessibility mode)",
                            self.reduced_transparency
                        );
                    }

                    // Print full status
                    PhysicalKey::Code(KeyCode::KeyS) => {
                        self.print_status();
                    }

                    _ => {}
                }
            }
            WindowEvent::Resized(_) => {
                // The runner already forwarded the resize to the renderer;
                // rebuild the view tree for the new dimensions.
                self.rebuild_view_tree(cx.renderer);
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
        let (width, height) = (frame.width, frame.height);

        // Background: animated procedural content.
        let background = create_background_instances(width, height, time);

        // Foreground: static panels from the ViewTree (backdrop blur in style).
        let foreground = self
            .view_tree
            .as_ref()
            .map(|tree| tree.generate_quads())
            .unwrap_or_default();

        // Combine all quads — auto-backdrop detection sees the backdrop flag.
        let all_quads: Vec<_> = background.into_iter().chain(foreground).collect();

        #[cfg(feature = "text")]
        {
            let layout = compute_panel_layout(width, height);
            for ((x, y), preset) in layout.positions.iter().zip(self.presets.iter()) {
                let eff = self.effective_preset_config(preset.config);
                frame
                    .renderer
                    .text(preset.name)
                    .at(*x + 18.0, *y + 16.0)
                    .size(18.0)
                    .color(Color::WHITE)
                    .layer(RenderLayer::Overlay)
                    .queue();
                let params = format!(
                    "blur {:.0}px · vib {:.1} · bright {:+.2} · str {:.0}%",
                    eff.blur_radius,
                    eff.vibrancy,
                    eff.brightness,
                    eff.effect_strength * 100.0,
                );
                frame
                    .renderer
                    .text(&params)
                    .at(*x + 18.0, *y + 40.0)
                    .size(12.0)
                    .color(Color::srgba(0.86, 0.90, 0.96, 0.88))
                    .layer(RenderLayer::Overlay)
                    .queue();
            }

            // Central Algorithm Info box
            let algo = match self.blur_algorithm {
                BlurAlgorithm::Gaussian => "Gaussian",
                BlurAlgorithm::Kawase => "Kawase",
                BlurAlgorithm::DualFilter => "DualFilter",
                _ => "Other",
            };
            let title = if self.paused {
                "Visual Vibrancy Engine (PAUSED)"
            } else {
                "Visual Vibrancy Engine"
            };
            let line1 = format!(
                "Algo: {algo} | Blur: {:.0}px | Vib: {:.2} | Bright: {:+.2}",
                self.blur_radius, self.vibrancy, self.brightness
            );
            let line2 = format!(
                "Noise: {:.3} | Space: {} | Reduced Transp: {}",
                self.noise_intensity,
                if self.linear_space { "Linear" } else { "sRGB" },
                if self.reduced_transparency {
                    "ON"
                } else {
                    "OFF"
                }
            );
            frame
                .renderer
                .text(title)
                .at(layout.info_x + 18.0, layout.info_y + 14.0)
                .size(16.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text(&line1)
                .at(layout.info_x + 18.0, layout.info_y + 39.0)
                .size(13.0)
                .color(Color::srgba(0.92, 0.95, 1.0, 0.95))
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text(&line2)
                .at(layout.info_x + 18.0, layout.info_y + 59.0)
                .size(13.0)
                .color(Color::srgba(0.85, 0.90, 0.98, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text("1-3: Algo | Up/Down: Blur | V/B: Vib | [/]: Bright | N/M: Noise")
                .at(layout.info_x + 18.0, layout.info_y + 86.0)
                .size(11.5)
                .color(Color::srgba(0.72, 0.78, 0.88, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text("L: Linear | R: A11y | S: Status | Space: Pause | Q/Esc: Quit")
                .at(layout.info_x + 18.0, layout.info_y + 105.0)
                .size(11.5)
                .color(Color::srgba(0.72, 0.78, 0.88, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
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

        if self.frame_count.is_multiple_of(180) {
            let algo = match self.blur_algorithm {
                BlurAlgorithm::Gaussian => "Gaussian",
                BlurAlgorithm::Kawase => "Kawase",
                BlurAlgorithm::DualFilter => "DualFilter",
                _ => "Other",
            };
            println!(
                "FPS: {:.1} | {} | Radius: {:.0} | Vibrancy: {:.1}",
                self.avg_fps(),
                algo,
                self.blur_radius,
                self.vibrancy
            );
        }

        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina Visual Vibrancy Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(VibrancyApp::new())
        .expect("event loop failed");
}
