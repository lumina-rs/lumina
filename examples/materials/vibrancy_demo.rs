//! Visual Vibrancy Engine Demo
//!
//! Showcases Lumina's backdrop material system and backdrop-adaptive text:
//! - Translucent frosted glass, vibrant dark, ultra-thin, and thick materials
//! - Three blur algorithms: Gaussian (quality), Kawase (balanced), DualFilter (fast)
//! - Vibrancy, brightness, and noise adjustments
//! - Linear vs sRGB backdrop filtering (no dark halos around bright highlights)
//! - Reduced transparency accessibility mode
//! - Toggleable Vibrant Text mode (`T`): backdrop-adaptive text whose ink tracks
//!   the luminance behind each glyph automatically
//!
//! Controls:
//!   1/2/3     - Switch blur algorithm (Gaussian/Kawase/DualFilter)
//!   Up/Down   - Adjust blur radius
//!   V/B       - Adjust vibrancy (+/-)
//!   [/]       - Adjust brightness (-/+)
//!   N/M       - Adjust noise intensity (+/-)
//!   L         - Toggle linear color space
//!   R         - Toggle reduced transparency (accessibility)
//!   T         - Toggle vibrant text mode
//!   S         - Print status to console
//!   Space     - Pause/resume background animation
//!   Q/Escape  - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::{RenderError, Renderer};
use lumina::compositor::{BackdropConfig, BlurAlgorithm};
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Material, Quad, Radius, Space,
    TextTier, VibrantTextConfig, View, ViewTree,
};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 1280;
const WINDOW_HEIGHT: u32 = 800;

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
    /// Animation clock in visible seconds — advances by paced frame delta so it
    /// freezes while hidden or paused.
    anim_time: f64,
    paused: bool,

    // Current configuration
    blur_algorithm: BlurAlgorithm,
    blur_radius: f32,
    vibrancy: f32,
    brightness: f32,
    noise_intensity: f32,
    linear_space: bool,
    reduced_transparency: bool,
    vibrant_text_mode: bool,

    presets: [MaterialPreset; 4],
    view_tree: Option<ViewTree>,
}

impl VibrancyApp {
    fn new() -> Self {
        Self {
            anim_time: 0.0,
            paused: false,

            blur_algorithm: BlurAlgorithm::Kawase,
            blur_radius: 20.0,
            vibrancy: 1.6,
            brightness: 0.0,
            noise_intensity: 0.025,
            linear_space: true,
            reduced_transparency: false,
            vibrant_text_mode: false,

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

    fn algo_label(&self) -> &'static str {
        match self.blur_algorithm {
            BlurAlgorithm::Gaussian => "Gaussian",
            BlurAlgorithm::Kawase => "Kawase",
            BlurAlgorithm::DualFilter => "DualFilter",
            _ => "Custom",
        }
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
            .tint(Color::srgba(0.08, 0.09, 0.14, 0.82));
        self.view_tree = Some(self.create_panel_view_tree(w, h, &configs, info_cfg));
    }

    fn create_panel_view_tree(
        &self,
        width: f32,
        height: f32,
        configs: &[BackdropConfig; 4],
        info_cfg: BackdropConfig,
    ) -> ViewTree {
        let layout = compute_panel_layout(width, height);

        let panels: Vec<View> = layout
            .positions
            .iter()
            .enumerate()
            .map(|(i, (x, y))| {
                let preset = &self.presets[i];
                let cfg = configs[i];
                let params = format!(
                    "Blur {:.0} px  ·  Vibrancy {:.1}  ·  Brightness {:+.2}  ·  Strength {:.0}%",
                    cfg.blur_radius,
                    cfg.vibrancy,
                    cfg.brightness,
                    cfg.effect_strength * 100.0,
                );

                let mut panel = View::new().label(preset.name).with_style(|mut s| {
                    s.width = Dimension::Px(layout.panel_w);
                    s.height = Dimension::Px(layout.panel_h);
                    s.background = Color::TRANSPARENT;
                    s.flex_direction = FlexDirection::Column;
                    s.absolute()
                        .left(*x)
                        .top(*y)
                        .padding(Space::Lg)
                        .gap(Space::Sm)
                        .corner_radius(Radius::Xl)
                        .with_material(
                            Material::new()
                                .backdrop_blur(cfg)
                                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.3))
                                .shadow(16.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0]),
                        )
                });

                if self.vibrant_text_mode {
                    let tinted = VibrantTextConfig::with_colors(
                        [0.05, 0.16, 0.48, 1.0],
                        [0.85, 0.94, 1.0, 1.0],
                    );
                    panel = panel
                        .child(
                            View::new()
                                .text(preset.name)
                                .text_tier(TextTier::Subtitle)
                                .text_vibrant_auto(),
                        )
                        .child(
                            View::new()
                                .text("Adaptive Ink over Live Backdrop")
                                .text_tier(TextTier::Body)
                                .text_vibrant_auto(),
                        )
                        .child(
                            View::new()
                                .text("Tinted Contrast Sampling Across Light & Dark")
                                .text_tier(TextTier::Callout)
                                .text_vibrant(tinted),
                        )
                        .child(
                            View::new()
                                .text(params)
                                .text_tier(TextTier::Footnote)
                                .text_vibrant_auto(),
                        );
                } else {
                    panel = panel
                        .child(
                            View::new()
                                .text(preset.name)
                                .text_tier(TextTier::Subtitle)
                                .text_color(Color::WHITE),
                        )
                        .child(
                            View::new()
                                .text(params)
                                .text_tier(TextTier::Caption)
                                .text_color(Color::srgba(0.86, 0.90, 0.96, 0.90)),
                        )
                        .child(View::new().with_style(|mut s| {
                            s.background = Color::srgba(1.0, 1.0, 1.0, 0.08);
                            s.width = Dimension::Percent(100.0);
                            s.flex_grow = 1.0;
                            s.corner_radius(Radius::Lg)
                        }))
                        .child(View::new().with_style(|mut s| {
                            s.background = Color::srgba(1.0, 1.0, 1.0, 0.08);
                            s.width = Dimension::Percent(100.0);
                            s.flex_grow = 1.0;
                            s.corner_radius(Radius::Lg)
                        }));
                }

                panel
            })
            .collect();

        let title = if self.paused {
            "Visual Vibrancy Engine (Paused)"
        } else if self.vibrant_text_mode {
            "Visual Vibrancy Engine — Vibrant Text Active"
        } else {
            "Visual Vibrancy Engine"
        };

        let status_line_1 = format!(
            "Algorithm: {}  ·  Blur: {:.0} px  ·  Vibrancy: {:.2}  ·  Brightness: {:+.2}",
            self.algo_label(),
            self.blur_radius,
            self.vibrancy,
            self.brightness
        );
        let status_line_2 = format!(
            "Noise: {:.3}  ·  Blending: {}  ·  Reduced Transparency: {}  ·  Vibrant Text: {}",
            self.noise_intensity,
            if self.linear_space { "Linear" } else { "sRGB" },
            if self.reduced_transparency {
                "On"
            } else {
                "Off"
            },
            if self.vibrant_text_mode { "On" } else { "Off" }
        );

        let info_panel = View::new()
            .label("Controls & Status")
            .with_style(|mut s| {
                s.width = Dimension::Px(layout.info_w);
                s.background = Color::TRANSPARENT;
                s.flex_direction = FlexDirection::Column;
                s.absolute()
                    .left(layout.info_x)
                    .top(layout.info_y)
                    .padding(Space::Lg)
                    .gap(Space::Xs)
                    .corner_radius(Radius::Xl)
                    .with_material(
                        Material::new()
                            .backdrop_blur(info_cfg)
                            .border(2.0, Color::srgba(1.0, 1.0, 1.0, 0.35))
                            .shadow(24.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [0.0, 12.0]),
                    )
            })
            .child(
                View::new()
                    .text(title)
                    .text_tier(TextTier::Subtitle)
                    .text_color(Color::WHITE),
            )
            .child(
                View::new()
                    .text(status_line_1)
                    .text_tier(TextTier::Caption)
                    .text_color(Color::srgba(0.92, 0.95, 1.0, 0.95)),
            )
            .child(
                View::new()
                    .text(status_line_2)
                    .text_tier(TextTier::Caption)
                    .text_color(Color::srgba(0.86, 0.91, 0.98, 0.92)),
            )
            .child(
                View::new()
                    .text("1-3: Blur Mode  ·  Up/Down: Blur  ·  V/B: Vibrancy  ·  [/]: Brightness  ·  N/M: Noise")
                    .text_tier(TextTier::Footnote)
                    .text_color(Color::srgba(0.75, 0.80, 0.90, 0.92)),
            )
            .child(
                View::new()
                    .text("L: Linear Space  ·  R: Reduced Transparency  ·  T: Vibrant Text  ·  Space: Pause  ·  Q/Esc: Quit")
                    .text_tier(TextTier::Footnote)
                    .text_color(Color::srgba(0.75, 0.80, 0.90, 0.92)),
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
            .children(panels)
            .child(info_panel);

        let mut tree = ViewTree::new(root).expect("failed to create view tree");
        tree.compute_layout(width, height).expect("layout failed");
        tree
    }

    fn print_status(&self) {
        println!("\n--- Current Settings ---");
        println!("Algorithm: {}", self.algo_label());
        println!("Blur Radius: {:.1}", self.blur_radius);
        println!("Vibrancy: {:.2}", self.vibrancy);
        println!("Brightness: {:.2}", self.brightness);
        println!("Noise: {:.3}", self.noise_intensity);
        println!("Linear Space: {}", self.linear_space);
        println!("Reduced Transparency: {}", self.reduced_transparency);
        println!("Vibrant Text Mode: {}", self.vibrant_text_mode);
        println!("------------------------\n");
    }
}

struct PanelLayout {
    panel_w: f32,
    panel_h: f32,
    positions: [(f32, f32); 4],
    info_x: f32,
    info_y: f32,
    info_w: f32,
}

fn compute_panel_layout(width: f32, height: f32) -> PanelLayout {
    let margin = 32.0;
    let top_margin = 100.0;
    let panel_w = ((width - margin * 2.0) * 0.28).clamp(260.0, 380.0);
    let panel_h = ((height - top_margin - margin) * 0.36).clamp(180.0, 250.0);

    let positions = [
        (margin, top_margin),
        (width - panel_w - margin, top_margin),
        (margin, height - panel_h - margin),
        (width - panel_w - margin, height - panel_h - margin),
    ];

    let available_center_w = (width - panel_w * 2.0 - margin * 2.0 - 32.0).max(400.0);
    let info_w = available_center_w.min(540.0);
    let info_x = (width - info_w) / 2.0;
    let info_y = (height - 170.0) / 2.0;

    PanelLayout {
        panel_w,
        panel_h,
        positions,
        info_x,
        info_y,
        info_w,
    }
}

fn create_background_instances(width: f32, height: f32, time: f64) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(80);

    instances.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .gradient(Color::srgb(0.18, 0.20, 0.28), Color::srgb(0.25, 0.20, 0.22))
            .gradient_angle_degrees(150.0),
    );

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

    // High-contrast light/dark blocks highlight linear filtering vs halos.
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
        renderer.enable_all_blur_algorithms()?;
        self.sync_materials(renderer);

        println!("Lumina Visual Vibrancy Demo");
        println!("Controls:");
        println!("  1/2/3     - Blur algorithm (Gaussian/Kawase/DualFilter)");
        println!("  Up/Down   - Blur radius");
        println!("  V/B       - Vibrancy (+/-)");
        println!("  [/]       - Brightness (-/+)");
        println!("  N/M       - Noise (+/-)");
        println!("  L         - Toggle linear color space");
        println!("  R         - Toggle reduced transparency");
        println!("  T         - Toggle vibrant adaptive text mode");
        println!("  S         - Print full status");
        println!("  Space     - Pause animation");
        println!("  Q/Escape  - Quit");

        self.print_status();
        Ok(())
    }

    fn is_animating(&self) -> bool {
        !self.paused
    }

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
                        self.rebuild_view_tree(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.blur_algorithm = BlurAlgorithm::Gaussian;
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.blur_algorithm = BlurAlgorithm::Kawase;
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.blur_algorithm = BlurAlgorithm::DualFilter;
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.blur_radius = (self.blur_radius + 2.0).min(60.0);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyV) => {
                        self.vibrancy = (self.vibrancy + 0.1).min(2.5);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        self.vibrancy = (self.vibrancy - 0.1).max(0.0);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::BracketRight) => {
                        self.brightness = (self.brightness + 0.05).min(0.4);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::BracketLeft) => {
                        self.brightness = (self.brightness - 0.05).max(-0.4);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyN) => {
                        self.noise_intensity = (self.noise_intensity + 0.005).min(0.1);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyM) => {
                        self.noise_intensity = (self.noise_intensity - 0.005).max(0.0);
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyL) => {
                        self.linear_space = !self.linear_space;
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.reduced_transparency = !self.reduced_transparency;
                        self.sync_materials(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.vibrant_text_mode = !self.vibrant_text_mode;
                        self.rebuild_view_tree(cx.renderer);
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyS) => {
                        self.print_status();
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
        if !self.paused {
            self.anim_time += f64::from(frame.dt);
        }
        let time = self.anim_time;
        let (width, height) = (frame.width, frame.height);

        let background = create_background_instances(width, height, time);
        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        let mut render_frame = frame.renderer.frame(clear_color, time)?;
        render_frame = render_frame.quads(&background);
        if let Some(tree) = self.view_tree.as_mut() {
            render_frame = render_frame.animated_view_tree(tree);
        }
        render_frame.present()?;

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
