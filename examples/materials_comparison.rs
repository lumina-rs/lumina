//! Materials Comparison Demo
//!
//! Demonstrates side-by-side comparison of different blur algorithms and material
//! configurations using region-specific backdrop rendering.
//!
//! Each quadrant of the screen uses a different BackdropConfig, allowing direct
//! visual comparison of:
//! - Gaussian vs Kawase vs DualFilter blur algorithms
//! - Different vibrancy and brightness levels
//! - Various material presets (frosted glass, vibrant dark, etc.)
//!
//! This demo leverages scissor rect support for efficient per-region compositing.
//!
//! Controls:
//!   1-4       - Change comparison mode
//!   Space     - Pause/resume animation
//!   Q/Escape  - Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::{PipelineSet, SdfPipeline};
use lumina::backend::RenderError;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm, Compositor};
use lumina::engine::DamageTracker;
use lumina::Color;

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1600;
const WINDOW_HEIGHT: u32 = 900;
const FPS_SAMPLE_COUNT: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ComparisonMode {
    /// Compare blur algorithms: Gaussian, Kawase, DualFilter, and No Blur
    BlurAlgorithms,
    /// Compare material presets: Frosted Glass, Vibrant Dark, Ultra Thin, Thick
    MaterialPresets,
    /// Compare vibrancy levels: 0.0, 0.8, 1.6, 2.4
    VibrancyLevels,
    /// Compare blur radii: 5, 15, 30, 50
    BlurRadii,
}

impl ComparisonMode {
    fn name(&self) -> &'static str {
        match self {
            Self::BlurAlgorithms => "Blur Algorithms",
            Self::MaterialPresets => "Material Presets",
            Self::VibrancyLevels => "Vibrancy Levels",
            Self::BlurRadii => "Blur Radii",
        }
    }

    fn labels(&self) -> [&'static str; 4] {
        match self {
            Self::BlurAlgorithms => ["Gaussian", "Kawase", "DualFilter", "No Blur"],
            Self::MaterialPresets => ["Frosted Glass", "Vibrant Dark", "Ultra Thin", "Thick"],
            Self::VibrancyLevels => ["Vibrancy: 0.0", "Vibrancy: 0.8", "Vibrancy: 1.6", "Vibrancy: 2.4"],
            Self::BlurRadii => ["Radius: 5", "Radius: 15", "Radius: 30", "Radius: 50"],
        }
    }
}

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    sdf_pipeline: SdfPipeline,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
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
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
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
            present_mode: wgpu::PresentMode::AutoNoVsync,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        let instance_capacity = 2048;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Instance Buffer"),
            size: (instance_capacity * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            sdf_pipeline,
            instance_buffer,
            instance_capacity,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    fn ensure_capacity(&mut self, count: usize) {
        if count > self.instance_capacity {
            let new_capacity = count.next_power_of_two();
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_capacity;
        }
    }
}

struct ComparisonApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    damage_tracker: DamageTracker,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    paused: bool,
    pause_time: f32,
    mode: ComparisonMode,
}

impl ComparisonApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            damage_tracker: DamageTracker::new(WINDOW_WIDTH, WINDOW_HEIGHT),
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            paused: false,
            pause_time: 0.0,
            mode: ComparisonMode::BlurAlgorithms,
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg: f64 = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg > 0.0 { 1.0 / avg } else { 0.0 }
    }

}

/// Creates a vibrant animated background for testing blur and vibrancy.
fn create_background(width: f32, height: f32, time: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(100);

    // Animated gradient strips
    let strip_count = 12;
    let strip_height = height / strip_count as f32;
    for i in 0..strip_count {
        let hue = (i as f32 / strip_count as f32 + time * 0.05) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.8, 0.5);
        instances.push(
            QuadInstance::new()
                .at(0.0, i as f32 * strip_height)
                .size(width, strip_height + 1.0)
                .color(Color::from_rgba(r, g, b, 1.0)),
        );
    }

    // Orbiting circles
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::TAU / 8.0 + time * 0.4;
        let radius = 250.0;
        let x = width / 2.0 + angle.cos() * radius - 60.0;
        let y = height / 2.0 + angle.sin() * radius - 60.0;
        let hue = (i as f32 / 8.0) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.9, 0.55);

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(120.0, 120.0)
                .color(Color::from_rgba(r, g, b, 0.95))
                .corner_radii([60.0, 60.0, 60.0, 60.0]),
        );
    }

    // Floating rectangles with varying saturation (tests vibrancy boost)
    for i in 0..30 {
        let phase = i as f32 * 0.3 + time * 0.5;
        let x = (phase.sin() * 0.45 + 0.5) * width - 30.0;
        let y = ((phase * 0.6).cos() * 0.45 + 0.5) * height - 20.0;
        let saturation = 0.2 + (i as f32 / 30.0) * 0.7;
        let hue = ((i as f32 / 30.0) * 2.0 + time * 0.08) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, saturation, 0.5);

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(60.0, 40.0)
                .color(Color::from_rgba(r, g, b, 0.85))
                .corner_radii([8.0, 8.0, 8.0, 8.0]),
        );
    }

    // High-contrast black/white stripes (tests linear color space blending)
    for i in 0..6 {
        let x = 100.0 + i as f32 * 250.0;
        let y = height - 80.0 + (time * 2.0 + i as f32 * 0.5).sin() * 15.0;
        let brightness = if i % 2 == 0 { 1.0 } else { 0.0 };

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(80.0, 50.0)
                .color(Color::from_rgba(brightness, brightness, brightness, 1.0))
                .corner_radii([8.0, 8.0, 8.0, 8.0]),
        );
    }

    instances
}

/// Creates semi-transparent panels overlaying each quadrant.
fn create_foreground_panels(width: f32, height: f32, labels: [&str; 4]) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(20);

    let margin = 10.0;
    let half_w = (width - margin * 3.0) / 2.0;
    let half_h = (height - margin * 3.0) / 2.0;

    let positions = [
        (margin, margin),
        (margin * 2.0 + half_w, margin),
        (margin, margin * 2.0 + half_h),
        (margin * 2.0 + half_w, margin * 2.0 + half_h),
    ];

    for (i, (x, y)) in positions.iter().enumerate() {
        // Panel background (rendered on top of the blurred backdrop)
        instances.push(
            QuadInstance::new()
                .at(*x, *y)
                .size(half_w, half_h)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.15))
                .corner_radii([16.0, 16.0, 16.0, 16.0])
                .border(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.3)),
        );

        // Label background bar at top
        instances.push(
            QuadInstance::new()
                .at(*x + 10.0, *y + 10.0)
                .size(half_w - 20.0, 36.0)
                .color(Color::from_rgba(0.0, 0.0, 0.0, 0.4))
                .corner_radii([8.0, 8.0, 8.0, 8.0]),
        );

        // Content placeholder bars
        for j in 0..3 {
            instances.push(
                QuadInstance::new()
                    .at(*x + 20.0, *y + 70.0 + j as f32 * 50.0)
                    .size(half_w - 40.0, 40.0)
                    .color(Color::from_rgba(0.0, 0.0, 0.0, 0.08))
                    .corner_radii([6.0, 6.0, 6.0, 6.0]),
            );
        }

        // We can't render text directly, but we show which quadrant is which
        // through the label bar and via console output
        let _ = labels[i]; // Labels are printed in console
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

/// Creates backdrop regions based on comparison mode
fn create_regions_for_mode(mode: ComparisonMode, width: f32, height: f32) -> Vec<BackdropRegion> {
    let margin = 10.0;
    let half_w = (width - margin * 3.0) / 2.0;
    let half_h = (height - margin * 3.0) / 2.0;

    // Quadrant positions: top-left, top-right, bottom-left, bottom-right
    let positions = [
        (margin, margin),
        (margin * 2.0 + half_w, margin),
        (margin, margin * 2.0 + half_h),
        (margin * 2.0 + half_w, margin * 2.0 + half_h),
    ];

    let configs = match mode {
        ComparisonMode::BlurAlgorithms => {
            let base = BackdropConfig::default();
            [
                BackdropConfig { algorithm: BlurAlgorithm::Gaussian, ..base },
                BackdropConfig { algorithm: BlurAlgorithm::Kawase, ..base },
                BackdropConfig { algorithm: BlurAlgorithm::DualFilter, ..base },
                BackdropConfig { blur_radius: 0.0, vibrancy: 0.0, ..base }, // No blur
            ]
        }
        ComparisonMode::MaterialPresets => [
            BackdropConfig::frosted_glass(),
            BackdropConfig::vibrant_dark(),
            BackdropConfig::ultra_thin(),
            BackdropConfig::thick(),
        ],
        ComparisonMode::VibrancyLevels => {
            let base = BackdropConfig::default();
            [
                BackdropConfig { vibrancy: 0.0, ..base },
                BackdropConfig { vibrancy: 0.8, ..base },
                BackdropConfig { vibrancy: 1.6, ..base },
                BackdropConfig { vibrancy: 2.4, ..base },
            ]
        }
        ComparisonMode::BlurRadii => {
            let base = BackdropConfig::default();
            [
                BackdropConfig { blur_radius: 5.0, ..base },
                BackdropConfig { blur_radius: 15.0, ..base },
                BackdropConfig { blur_radius: 30.0, ..base },
                BackdropConfig { blur_radius: 50.0, ..base },
            ]
        }
    };

    // Use corner radius matching the foreground panels (16.0)
    let corner_radius = 16.0;

    positions
        .iter()
        .zip(configs.iter())
        .map(|((x, y), config)| {
            BackdropRegion::new(*x, *y, half_w, half_h, *config)
                .with_corner_radius(corner_radius)
        })
        .collect()
}

impl ApplicationHandler for ComparisonApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Materials Comparison")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Pre-warm ALL pipelines since this demo compares different blur algorithms
        let compositor = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::all())
            .build(&gpu.device, &gpu.queue, gpu.surface_config.format)
            .expect("Failed to create compositor");

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.start_time = Instant::now();

        println!("\n==========================================");
        println!("   Lumina Materials Comparison Demo");
        println!("==========================================\n");
        println!("This demo uses region-specific backdrop rendering");
        println!("to show side-by-side comparisons of different effects.\n");
        println!("Controls:");
        println!("  1 - Compare blur algorithms (Gaussian/Kawase/DualFilter/None)");
        println!("  2 - Compare material presets (Frosted/Dark/Thin/Thick)");
        println!("  3 - Compare vibrancy levels (0.0/0.8/1.6/2.4)");
        println!("  4 - Compare blur radii (5/15/30/50)");
        println!("  Space - Pause animation");
        println!("  Q/Esc - Quit\n");
        self.print_mode_info();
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
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.paused = !self.paused;
                            if self.paused {
                                self.pause_time = self.start_time.elapsed().as_secs_f32();
                            } else {
                                self.start_time = Instant::now()
                                    - std::time::Duration::from_secs_f32(self.pause_time);
                            }
                            println!("Animation: {}", if self.paused { "PAUSED" } else { "RUNNING" });
                        }
                        PhysicalKey::Code(KeyCode::Digit1) => {
                            self.mode = ComparisonMode::BlurAlgorithms;
                            self.print_mode_info();
                        }
                        PhysicalKey::Code(KeyCode::Digit2) => {
                            self.mode = ComparisonMode::MaterialPresets;
                            self.print_mode_info();
                        }
                        PhysicalKey::Code(KeyCode::Digit3) => {
                            self.mode = ComparisonMode::VibrancyLevels;
                            self.print_mode_info();
                        }
                        PhysicalKey::Code(KeyCode::Digit4) => {
                            self.mode = ComparisonMode::BlurRadii;
                            self.print_mode_info();
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                    self.damage_tracker.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                // Capture mode before mutable borrows
                let mode = self.mode;
                let paused = self.paused;
                let pause_time = self.pause_time;

                let Some(gpu) = &mut self.gpu else { return };
                let Some(compositor) = &mut self.compositor else { return };

                let time = if paused {
                    pause_time
                } else {
                    self.start_time.elapsed().as_secs_f32()
                };

                let (width, height) = compositor.logical_size();

                // Damage tracking: when animation is running, everything changes
                // so request full redraw. When paused, nothing changes.
                self.damage_tracker.clear();
                if !paused {
                    // Animation running - full viewport is damaged
                    self.damage_tracker.request_full_redraw();
                }
                let damage = self.damage_tracker.compute_scissor_region();

                let background = create_background(width, height, time);
                let regions = create_regions_for_mode(mode, width, height);
                let foreground = create_foreground_panels(width, height, mode.labels());

                let max_count = background.len().max(foreground.len());
                gpu.ensure_capacity(max_count);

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

                let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());
                let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Render Encoder"),
                });

                let clear_color = wgpu::Color { r: 0.05, g: 0.05, b: 0.08, a: 1.0 };

                // Use render_with_backdrop_regions for per-region effects
                compositor
                    .render_with_backdrop_regions(
                        &mut encoder,
                        &gpu.device,
                        &gpu.queue,
                        &view,
                        &gpu.sdf_pipeline,
                        &gpu.instance_buffer,
                        &background,
                        &regions,
                        &foreground,
                        clear_color,
                        time,
                        Some(&damage),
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

                if self.frame_count.is_multiple_of(120) {
                    println!("FPS: {:.1} | Mode: {}", self.avg_fps(), self.mode.name());
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

impl ComparisonApp {
    fn print_mode_info(&self) {
        let labels = self.mode.labels();
        println!("\n--- {} ---", self.mode.name());
        println!("  Top-Left:     {}", labels[0]);
        println!("  Top-Right:    {}", labels[1]);
        println!("  Bottom-Left:  {}", labels[2]);
        println!("  Bottom-Right: {}", labels[3]);
    }
}

fn main() {
    env_logger::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = ComparisonApp::new();
    event_loop.run_app(&mut app).unwrap();
}
