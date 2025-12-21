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

use lumina::api::Color;
use lumina::Quad;
use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::{
    BackdropConfig, BackdropRegion, BackdropRequest, BlurAlgorithm, Compositor, RenderRequest,
};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// 1.5× the backdrop demo size
const WINDOW_WIDTH: u32 = 1920;
const WINDOW_HEIGHT: u32 = 1080;
const FPS_SAMPLE_COUNT: usize = 120;

/// GPU state for rendering.
struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let surface = instance.create_surface(window)?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .map_err(|_| RenderError::AdapterRequest)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::PUSH_CONSTANTS,
                required_limits: wgpu::Limits { max_push_constant_size: 128, ..wgpu::Limits::default() },
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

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

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }
}

/// Material preset with display info.
#[derive(Clone, Copy)]
struct MaterialPreset {
    #[allow(dead_code)] // Used for documentation/future text rendering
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
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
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
}

impl VibrancyApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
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
        }
    }

    fn update_backdrop_config(&mut self) {
        let config = BackdropConfig {
            algorithm: self.blur_algorithm,
            blur_radius: self.blur_radius,
            vibrancy: self.vibrancy,
            brightness: self.brightness,
            noise_intensity: self.noise_intensity,
            linear_space: self.linear_space,
            reduced_transparency: self.reduced_transparency,
            ..Default::default()
        };
        if let Some(ref mut compositor) = self.compositor {
            compositor.set_backdrop_config(config);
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

/// Creates a rich, colorful animated background to showcase vibrancy effects.
fn create_background_instances(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(200);

    // Gradient background strips
    let strip_count = 12;
    let strip_height = height / strip_count as f32;
    for i in 0..strip_count {
        let hue = (i as f32 / strip_count as f32 + time * 0.05) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.7, 0.4);
        instances.push(
            Quad::new()
                .at(0.0, i as f32 * strip_height)
                .size(width, strip_height + 1.0)
                .color(Color::new(r, g, b, 1.0)),
        );
    }

    // Large orbiting circles (shows vibrancy on saturated colors)
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::TAU / 8.0 + time * 0.4;
        let radius = 280.0;
        let x = width / 2.0 + angle.cos() * radius - 100.0;
        let y = height / 2.0 + angle.sin() * radius - 100.0;

        let hue = (i as f32 / 8.0 + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.95, 0.55);

        instances.push(
            Quad::new()
                .at(x, y)
                .size(200.0, 200.0)
                .color(Color::new(r, g, b, 0.9))
                .corner_radii([100.0, 100.0, 100.0, 100.0])
                .shadow(20.0, Color::new(0.0, 0.0, 0.0, 0.5), [8.0, 8.0]),
        );
    }

    // Smaller floating rectangles with varying saturation (shows vibrancy selective boost)
    for i in 0..40 {
        let phase = i as f32 * 0.25 + time * 0.8;
        let x = (phase.sin() * 0.45 + 0.5) * width - 40.0;
        let y = ((phase * 0.6).cos() * 0.45 + 0.5) * height - 30.0;

        // Vary saturation - vibrancy should boost low-saturation more
        let saturation = 0.2 + (i as f32 / 40.0) * 0.7;
        let hue = ((i as f32 / 40.0) * 2.0 + time * 0.15) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, saturation, 0.5);

        instances.push(
            Quad::new()
                .at(x, y)
                .size(80.0, 60.0)
                .color(Color::new(r, g, b, 0.85))
                .corner_radii([12.0, 12.0, 12.0, 12.0]),
        );
    }

    // High-contrast elements to test linear color space (prevents dark halos)
    for i in 0..6 {
        let x = 100.0 + i as f32 * 300.0;
        let y = height - 150.0 + (time * 2.0 + i as f32).sin() * 30.0;

        // Alternating bright white and deep black
        let brightness = if i % 2 == 0 { 1.0 } else { 0.05 };

        instances.push(
            Quad::new()
                .at(x, y)
                .size(120.0, 80.0)
                .color(Color::new(brightness, brightness, brightness, 1.0))
                .corner_radii([16.0, 16.0, 16.0, 16.0])
                .border(2.0, Color::new(0.5, 0.5, 0.5, 1.0)),
        );
    }

    // Gradient test: subtle gradients to show noise prevents banding
    let gradient_y = 80.0;
    let gradient_width = width - 200.0;
    let gradient_steps = 20;
    let step_width = gradient_width / gradient_steps as f32;
    for i in 0..gradient_steps {
        let t = i as f32 / (gradient_steps - 1) as f32;
        let gray = 0.2 + t * 0.3; // Very subtle gradient
        instances.push(
            Quad::new()
                .at(100.0 + i as f32 * step_width, gradient_y)
                .size(step_width + 1.0, 40.0)
                .color(Color::new(gray, gray, gray + 0.02, 1.0)),
        );
    }

    instances
}

/// Creates the four material showcase panels.
fn create_foreground_panels(
    width: f32,
    height: f32,
    presets: &[MaterialPreset; 4],
    active_config: &BackdropConfig,
) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(20);

    let panel_width = 380.0;
    let panel_height = 280.0;
    let margin = 40.0;
    let top_margin = 180.0;

    // Calculate positions for 2x2 grid
    let positions = [
        (margin, top_margin),                                    // Top-left: Frosted Glass
        (width - panel_width - margin, top_margin),              // Top-right: Vibrant Dark
        (margin, height - panel_height - margin),                // Bottom-left: Ultra Thin
        (width - panel_width - margin, height - panel_height - margin), // Bottom-right: Thick
    ];

    for (i, (x, y)) in positions.iter().enumerate() {
        let preset = &presets[i];

        // Main panel
        let tint = preset.config.tint;
        instances.push(
            Quad::new()
                .at(*x, *y)
                .size(panel_width, panel_height)
                .color(tint)
                .corner_radii([24.0, 24.0, 24.0, 24.0])
                .border(1.0, Color::new(1.0, 1.0, 1.0, 0.3))
                .shadow(16.0, Color::new(0.0, 0.0, 0.0, 0.4), [0.0, 8.0]),
        );

        // Inner content areas to show layered effect
        let inner_margin = 20.0;
        for j in 0..3 {
            let inner_y = *y + inner_margin + 70.0 + j as f32 * 60.0;
            instances.push(
                Quad::new()
                    .at(*x + inner_margin, inner_y)
                    .size(panel_width - inner_margin * 2.0, 50.0)
                    .color(Color::new(1.0, 1.0, 1.0, 0.08))
                    .corner_radii([12.0, 12.0, 12.0, 12.0]),
            );
        }
    }

    // Central info panel showing current algorithm
    let info_width = 500.0;
    let info_height = 100.0;
    let info_x = (width - info_width) / 2.0;
    let info_y = (height - info_height) / 2.0;

    // Use current active config tint
    let info_tint = active_config.tint;
    instances.push(
        Quad::new()
            .at(info_x, info_y)
            .size(info_width, info_height)
            .color(Color::new(info_tint.r, info_tint.g, info_tint.b, info_tint.a * 0.95))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .border(2.0, Color::new(1.0, 1.0, 1.0, 0.4))
            .shadow(24.0, Color::new(0.0, 0.0, 0.0, 0.5), [0.0, 12.0]),
    );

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
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        self.compositor = Some(
            Compositor::new(
                &gpu.device,
                &gpu.queue,
                size.width,
                size.height,
                gpu.surface_config.format,
                scale_factor,
            )
            .expect("Failed to create compositor"),
        );
        self.update_backdrop_config();

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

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
                            println!("Blur radius: {:.1}", self.blur_radius);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                            self.update_backdrop_config();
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
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                let Some(gpu) = &mut self.gpu else {
                    return;
                };
                let Some(compositor) = &mut self.compositor else {
                    return;
                };

                let time = if self.paused {
                    self.pause_time
                } else {
                    self.start_time.elapsed().as_secs_f32()
                };

                let (width, height) = compositor.logical_size();

                // Background: Rich animated content
                let background = create_background_instances(width, height, time);

                // Foreground: Material showcase panels
                let foreground = create_foreground_panels(
                    width,
                    height,
                    &self.presets,
                    compositor.backdrop_config(),
                );

                // Get surface texture
                let output = match gpu.surface.get_current_texture() {
                    Ok(tex) => tex,
                    Err(wgpu::SurfaceError::Lost) => {
                        let (pw, ph) = (gpu.surface_config.width, gpu.surface_config.height);
                        gpu.resize(pw, ph);
                        return;
                    }
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        eprintln!("Out of GPU memory!");
                        event_loop.exit();
                        return;
                    }
                    Err(e) => {
                        eprintln!("Surface error: {e}");
                        return;
                    }
                };

                let view = output
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());

                let mut encoder = gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("Render Encoder"),
                    });

                let clear_color = wgpu::Color {
                    r: 0.08,
                    g: 0.08,
                    b: 0.12,
                    a: 1.0,
                };

                if compositor.backdrop_enabled() && compositor.is_initialized() {
                    // Multi-pass rendering with blur - only blur under the panels
                    let backdrop_config = *compositor.backdrop_config();

                    // Create backdrop regions for each panel so the background
                    // is visible and sharp outside the panels
                    let panel_width = 380.0;
                    let panel_height = 280.0;
                    let margin = 40.0;
                    let top_margin = 180.0;

                    let positions = [
                        (margin, top_margin),
                        (width - panel_width - margin, top_margin),
                        (margin, height - panel_height - margin),
                        (width - panel_width - margin, height - panel_height - margin),
                    ];

                    // Central info panel
                    let info_width = 500.0;
                    let info_height = 100.0;
                    let info_x = (width - info_width) / 2.0;
                    let info_y = (height - info_height) / 2.0;

                    let regions: Vec<_> = positions
                        .iter()
                        .map(|(x, y)| BackdropRegion::new(*x, *y, panel_width, panel_height, backdrop_config))
                        .chain(std::iter::once(BackdropRegion::new(
                            info_x, info_y, info_width, info_height, backdrop_config,
                        )))
                        .collect();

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
                                    regions: &regions,
                                    foreground: &foreground,
                                }),
                                cursor: None,
                            },
                        )
                        .expect("render_with_backdrop failed");
                } else {
                    // Single-pass rendering (no backdrop blur)
                    let all_instances: Vec<_> =
                        background.into_iter().chain(foreground.into_iter()).collect();
                    compositor
                        .render(
                            &gpu.device,
                            &gpu.queue,
                            RenderRequest {
                                encoder: &mut encoder,
                                output: &view,
                                quads: &all_instances,
                                clear_color,
                                time,
                                damage: None,
                                texture: None,
                                backdrop: None,
                                cursor: None,
                            },
                        )
                        .expect("render failed");
                }

                gpu.queue.submit(std::iter::once(encoder.finish()));
                output.present();

                // Track frame time
                let frame_time = frame_start.elapsed().as_secs_f64();
                if self.frame_times.len() >= FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(frame_time);
                self.frame_count += 1;

                // Print stats every 180 frames (~3 seconds at 60fps)
                if self.frame_count % 180 == 0 {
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
    env_logger::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = VibrancyApp::new();
    event_loop.run_app(&mut app).unwrap();
}
