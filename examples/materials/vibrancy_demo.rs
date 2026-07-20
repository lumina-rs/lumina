//! Visual Vibrancy Engine Demo
//!
//! Comprehensive showcase of Lumina's Phase 14 material system featuring:
//! - Apple-style frosted glass, vibrant dark, ultra-thin, and thick materials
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
//!   N/M       - Adjust noise intensity (+/-)
//!   L         - Toggle linear color space
//!   R         - Toggle reduced transparency (accessibility)
//!   Space     - Pause/resume animation
//!   Q/Escape  - Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::{RenderError, SurfaceFailure};
use lumina::compositor::{BackdropConfig, BlurAlgorithm};
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Position, Quad, Renderer, View,
    ViewTree,
};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1920;
const WINDOW_HEIGHT: u32 = 1080;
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
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    paused: bool,
    pause_time: f32,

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
            window: None,
            renderer: None,
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            paused: false,
            pause_time: 0.0,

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

    fn update_backdrop_config(&mut self) {
        let config = BackdropConfig {
            algorithm: self.blur_algorithm,
            blur_radius: self.blur_radius,
            vibrancy: self.vibrancy,
            brightness: self.brightness,
            noise_intensity: self.noise_intensity,
            filter_space: if self.linear_space {
                lumina::BlendSpace::Linear
            } else {
                lumina::BlendSpace::Srgb
            },
            reduced_transparency: self.reduced_transparency,
            ..Default::default()
        };
        if let Some(ref mut renderer) = self.renderer {
            renderer.compositor_mut().set_backdrop_config(config);
        }
    }

    fn rebuild_view_tree(&mut self) {
        if let Some(renderer) = &self.renderer {
            let (w, h) = renderer.size();
            self.view_tree = Some(create_panel_view_tree(
                w,
                h,
                self.blur_radius,
                &self.presets,
            ));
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

    fn print_status(&self) {
        let algo_name = match self.blur_algorithm {
            BlurAlgorithm::Gaussian => "Gaussian (Quality)",
            BlurAlgorithm::Kawase => "Kawase (Balanced)",
            BlurAlgorithm::DualFilter => "DualFilter (Fast)",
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

/// Creates a ViewTree with the four material showcase panels and central info panel.
fn create_panel_view_tree(
    width: f32,
    height: f32,
    blur_radius: f32,
    presets: &[MaterialPreset; 4],
) -> ViewTree {
    let panel_width = 380.0;
    let panel_height = 280.0;
    let margin = 40.0;
    let top_margin = 180.0;

    // Calculate positions for 2x2 grid
    let positions = [
        (margin, top_margin),                                           // Top-left
        (width - panel_width - margin, top_margin),                     // Top-right
        (margin, height - panel_height - margin),                       // Bottom-left
        (width - panel_width - margin, height - panel_height - margin), // Bottom-right
    ];

    // Create the four material panels
    let panels: Vec<View> = positions
        .iter()
        .zip(presets.iter())
        .map(|((x, y), preset)| {
            let tint = preset.config.tint;

            // Inner content areas
            let inner_views: Vec<View> = (0..3)
                .map(|_| {
                    View::new().with_style(|mut s| {
                        s.background = Color::srgba(1.0, 1.0, 1.0, 0.08);
                        s.width = Dimension::Percent(100.0);
                        s.height = Dimension::Px(50.0);
                        s.corner_radii = [12.0, 12.0, 12.0, 12.0];
                        s
                    })
                })
                .collect();

            View::new()
                .label(preset.name)
                .with_style(|mut s| {
                    s.position = Position::Absolute;
                    s.inset_left = Dimension::Px(*x);
                    s.inset_top = Dimension::Px(*y);
                    s.width = Dimension::Px(panel_width);
                    s.height = Dimension::Px(panel_height);
                    s.background = tint;
                    s.corner_radii = [24.0, 24.0, 24.0, 24.0];
                    let bc = Color::srgba(1.0, 1.0, 1.0, 0.3);
                    s.border_top = Some((1.0, bc));
                    s.border_right = Some((1.0, bc));
                    s.border_bottom = Some((1.0, bc));
                    s.border_left = Some((1.0, bc));
                    s.box_shadows = vec![lumina::Shadow {
                        offset: [0.0, 8.0],
                        blur: 16.0,
                        spread: 0.0,
                        color: Color::srgba(0.0, 0.0, 0.0, 0.4),
                        inset: false,
                    }];
                    s.flex_direction = FlexDirection::Column;
                    s.padding = [70.0, 20.0, 20.0, 20.0]; // Extra top padding for label space
                    s.gap = 10.0;
                    // Enable backdrop blur
                    s.backdrop = true;
                    s.backdrop_blur = blur_radius;
                    s
                })
                .children(inner_views)
        })
        .collect();

    // Central info panel
    let info_width = 500.0;
    let info_height = 100.0;
    let info_x = (width - info_width) / 2.0;
    let info_y = (height - info_height) / 2.0;

    let info_panel = View::new().label("Algorithm Info").with_style(|mut s| {
        s.position = Position::Absolute;
        s.inset_left = Dimension::Px(info_x);
        s.inset_top = Dimension::Px(info_y);
        s.width = Dimension::Px(info_width);
        s.height = Dimension::Px(info_height);
        s.background = Color::srgba(0.1, 0.1, 0.15, 0.85);
        s.corner_radii = [20.0, 20.0, 20.0, 20.0];
        let bc = Color::srgba(1.0, 1.0, 1.0, 0.4);
        s.border_top = Some((2.0, bc));
        s.border_right = Some((2.0, bc));
        s.border_bottom = Some((2.0, bc));
        s.border_left = Some((2.0, bc));
        s.box_shadows = vec![lumina::Shadow {
            offset: [0.0, 12.0],
            blur: 24.0,
            spread: 0.0,
            color: Color::srgba(0.0, 0.0, 0.0, 0.5),
            inset: false,
        }];
        // Enable backdrop blur for info panel too
        s.backdrop = true;
        s.backdrop_blur = blur_radius;
        s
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
fn create_background_instances(width: f32, height: f32, time: f32) -> Vec<Quad> {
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
        let phase = i as f32 * 0.25 + time * 0.8;
        let x = (phase.sin() * 0.45 + 0.5) * width - 40.0;
        let y = ((phase * 0.6).cos() * 0.45 + 0.5) * height - 30.0;

        let saturation = 0.2 + (i as f32 / 40.0) * 0.5;
        let hue = ((i as f32 / 40.0) * 2.0 + time * 0.15) % 1.0;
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
        let y = height - 150.0 + (time * 2.0 + i as f32).sin() * 30.0;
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

impl ApplicationHandler for VibrancyApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Visual Vibrancy Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        // Create renderer - handles all GPU setup internally
        let mut renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        // Enable all blur algorithms since this demo lets users switch between them
        renderer
            .enable_all_blur_algorithms()
            .expect("Failed to enable blur algorithms");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        // Apply initial config and build view tree
        self.update_backdrop_config();
        self.rebuild_view_tree();

        println!("\n========================================");
        println!("   Lumina Visual Vibrancy Demo");
        println!("========================================\n");
        println!("Showcasing Phase 14 Material System:\n");
        println!("  - Apple-style materials (frosted glass, vibrant dark, etc.)");
        println!("  - Three blur algorithms with different performance profiles");
        println!("  - Vibrancy: selective saturation boost for muted colors");
        println!("  - Linear color space blending (no dark halos)");
        println!("  - Noise dithering for anti-banding\n");
        println!("Controls:");
        println!("  1/2/3     - Blur algorithm (Gaussian/Kawase/DualFilter)");
        println!("  Up/Down   - Blur radius");
        println!("  V/B       - Vibrancy (+/-)");
        println!("  N/M       - Noise (+/-)");
        println!("  L         - Toggle linear color space");
        println!("  R         - Toggle reduced transparency (a11y)");
        println!("  Space     - Pause animation");
        println!("  Q/Escape  - Quit\n");

        self.print_status();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize and scale factor
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.paused = !self.paused;
                            if self.paused {
                                self.pause_time = self.start_time.elapsed().as_secs_f32();
                            } else {
                                self.start_time = Instant::now()
                                    - std::time::Duration::from_secs_f32(self.pause_time);
                            }
                            println!(
                                "Animation: {}",
                                if self.paused { "PAUSED" } else { "RUNNING" }
                            );
                        }

                        // Algorithm selection
                        PhysicalKey::Code(KeyCode::Digit1) => {
                            self.blur_algorithm = BlurAlgorithm::Gaussian;
                            self.update_backdrop_config();
                            println!("Algorithm: Gaussian (highest quality, ~2.1ms @ 1080p)");
                        }
                        PhysicalKey::Code(KeyCode::Digit2) => {
                            self.blur_algorithm = BlurAlgorithm::Kawase;
                            self.update_backdrop_config();
                            println!("Algorithm: Kawase (balanced, ~0.3ms @ 1080p)");
                        }
                        PhysicalKey::Code(KeyCode::Digit3) => {
                            self.blur_algorithm = BlurAlgorithm::DualFilter;
                            self.update_backdrop_config();
                            println!("Algorithm: DualFilter (fastest, ~0.15ms @ 1080p)");
                        }

                        // Blur radius
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.blur_radius = (self.blur_radius + 2.0).min(60.0);
                            self.update_backdrop_config();
                            self.rebuild_view_tree();
                            println!("Blur radius: {:.1}", self.blur_radius);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                            self.update_backdrop_config();
                            self.rebuild_view_tree();
                            println!("Blur radius: {:.1}", self.blur_radius);
                        }

                        // Vibrancy
                        PhysicalKey::Code(KeyCode::KeyV) => {
                            self.vibrancy = (self.vibrancy + 0.1).min(2.5);
                            self.update_backdrop_config();
                            println!("Vibrancy: {:.2}", self.vibrancy);
                        }
                        PhysicalKey::Code(KeyCode::KeyB) => {
                            self.vibrancy = (self.vibrancy - 0.1).max(0.0);
                            self.update_backdrop_config();
                            println!("Vibrancy: {:.2}", self.vibrancy);
                        }

                        // Noise
                        PhysicalKey::Code(KeyCode::KeyN) => {
                            self.noise_intensity = (self.noise_intensity + 0.005).min(0.1);
                            self.update_backdrop_config();
                            println!("Noise: {:.3}", self.noise_intensity);
                        }
                        PhysicalKey::Code(KeyCode::KeyM) => {
                            self.noise_intensity = (self.noise_intensity - 0.005).max(0.0);
                            self.update_backdrop_config();
                            println!("Noise: {:.3}", self.noise_intensity);
                        }

                        // Linear color space
                        PhysicalKey::Code(KeyCode::KeyL) => {
                            self.linear_space = !self.linear_space;
                            self.update_backdrop_config();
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
                            self.update_backdrop_config();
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
            }
            WindowEvent::Resized(_) => {
                // Renderer already handled resize above
                self.rebuild_view_tree();
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let time = if self.paused {
                    self.pause_time
                } else {
                    self.start_time.elapsed().as_secs_f32()
                };

                let (width, height) = renderer.size();

                // Background: Animated procedural content
                let background = create_background_instances(width, height, time);

                // Foreground: Static panels from ViewTree (with backdrop blur in style)
                let foreground = self
                    .view_tree
                    .as_ref()
                    .map(|tree| tree.generate_quads())
                    .unwrap_or_default();

                // Combine all quads - auto-backdrop detection sees the backdrop flag
                let all_quads: Vec<_> = background.into_iter().chain(foreground).collect();

                let clear_color = wgpu::Color {
                    r: 0.08,
                    g: 0.08,
                    b: 0.12,
                    a: 1.0,
                };

                // Renderer handles everything: surface, encoding, backdrop detection, present
                let rendered = renderer
                    .frame(clear_color, time)
                    .and_then(|frame| frame.quads(&all_quads).present());
                if let Err(e) = rendered {
                    match e {
                        // Transient: window hidden or surface reconfiguring —
                        // skip this frame and render on the next redraw.
                        RenderError::SurfaceOccluded
                        | RenderError::SurfaceAcquire(
                            SurfaceFailure::Lost | SurfaceFailure::Outdated,
                        ) => {}
                        e => {
                            eprintln!("Render error: {e}");
                        }
                    }
                }

                // Track frame time
                let frame_time = frame_start.elapsed().as_secs_f64();
                if self.frame_times.len() >= FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(frame_time);
                self.frame_count += 1;

                // Print stats every 180 frames (~3 seconds at 60fps)
                if self.frame_count.is_multiple_of(180) {
                    let algo = match self.blur_algorithm {
                        BlurAlgorithm::Gaussian => "Gaussian",
                        BlurAlgorithm::Kawase => "Kawase",
                        BlurAlgorithm::DualFilter => "DualFilter",
                    };
                    println!(
                        "FPS: {:.1} | {} | Radius: {:.0} | Vibrancy: {:.1}",
                        self.avg_fps(),
                        algo,
                        self.blur_radius,
                        self.vibrancy
                    );
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = VibrancyApp::new();
    event_loop.run_app(&mut app).unwrap();
}
