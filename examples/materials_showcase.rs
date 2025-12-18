//! Material Showcase Demo
//!
//! Demonstrates Apple-style materials with animated content behind frosted panels.
//! Each panel uses a different material preset, showing the visual differences
//! between frosted glass, vibrant dark, ultra-thin, and thick materials.
//!
//! The demo features:
//! - Four distinct material presets
//! - Colorful animated background to showcase vibrancy
//! - Real-time parameter adjustment
//! - Performance monitoring
//!
//! Controls:
//!   1-4       - Cycle through quality presets (Performance/Balanced/Quality/Ultra)
//!   G/K/D     - Switch algorithm (Gaussian/Kawase/DualFilter)
//!   Up/Down   - Adjust blur radius
//!   Space     - Pause/resume animation
//!   Q/Escape  - Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::{PipelineSet, SdfPipeline};
use lumina::backend::RenderError;
use lumina::compositor::{BackdropConfig, BlurAlgorithm, Compositor, MaterialQuality};
use lumina::engine::DamageTracker;

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1920;
const WINDOW_HEIGHT: u32 = 1080;
const FPS_SAMPLE_COUNT: usize = 60;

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

struct MaterialsApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    damage_tracker: DamageTracker,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    paused: bool,
    pause_time: f32,

    quality: MaterialQuality,
    algorithm: BlurAlgorithm,
    blur_radius: f32,
}

impl MaterialsApp {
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

            quality: MaterialQuality::Balanced,
            algorithm: BlurAlgorithm::Kawase,
            blur_radius: 20.0,
        }
    }

    fn update_config(&mut self) {
        let mut config = BackdropConfig::with_quality(self.quality);
        config.algorithm = self.algorithm;
        config.blur_radius = self.blur_radius;
        if let Some(ref mut compositor) = self.compositor {
            compositor.set_backdrop_config(config);
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg: f64 = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg > 0.0 { 1.0 / avg } else { 0.0 }
    }

    fn quality_name(&self) -> &'static str {
        match self.quality {
            MaterialQuality::Performance => "Performance",
            MaterialQuality::Balanced => "Balanced",
            MaterialQuality::Quality => "Quality",
            MaterialQuality::Ultra => "Ultra",
        }
    }

    fn algorithm_name(&self) -> &'static str {
        match self.algorithm {
            BlurAlgorithm::Gaussian => "Gaussian",
            BlurAlgorithm::Kawase => "Kawase",
            BlurAlgorithm::DualFilter => "DualFilter",
        }
    }
}

/// Creates a vibrant, colorful animated background.
fn create_background(width: f32, height: f32, time: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(150);

    // Animated color gradient strips
    let strip_count = 16;
    let strip_height = height / strip_count as f32;
    for i in 0..strip_count {
        let hue = (i as f32 / strip_count as f32 + time * 0.03) % 1.0;
        let wave = (time * 1.5 + i as f32 * 0.3).sin() * 0.15;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.75 + wave, 0.45);
        instances.push(
            QuadInstance::new()
                .at(0.0, i as f32 * strip_height)
                .size(width, strip_height + 1.0)
                .color(Color::new(r, g, b, 1.0)),
        );
    }

    // Large orbiting shapes (saturated colors for vibrancy testing)
    for i in 0..12 {
        let angle = i as f32 * std::f32::consts::TAU / 12.0 + time * 0.3;
        let radius = 350.0 + (i as f32 * 0.5).sin() * 50.0;
        let x = width / 2.0 + angle.cos() * radius - 80.0;
        let y = height / 2.0 + angle.sin() * radius - 80.0;

        let hue = (i as f32 / 12.0) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.9, 0.5);

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(160.0, 160.0)
                .color(Color::new(r, g, b, 0.95))
                .corner_radii([80.0, 80.0, 80.0, 80.0])
                .shadow(16.0, Color::new(0.0, 0.0, 0.0, 0.4), [4.0, 4.0]),
        );
    }

    // Smaller floating rectangles with varying saturation
    for i in 0..60 {
        let phase = i as f32 * 0.2 + time * 0.6;
        let x = (phase.sin() * 0.48 + 0.5) * width - 35.0;
        let y = ((phase * 0.7).cos() * 0.48 + 0.5) * height - 25.0;

        // Saturation varies - vibrancy should boost low-saturation more
        let saturation = 0.15 + (i as f32 / 60.0) * 0.75;
        let hue = ((i as f32 / 60.0) * 3.0 + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, saturation, 0.55);

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(70.0, 50.0)
                .color(Color::new(r, g, b, 0.9))
                .corner_radii([10.0, 10.0, 10.0, 10.0]),
        );
    }

    // High-contrast black/white shapes (tests linear color space - no dark halos)
    for i in 0..8 {
        let x = 150.0 + i as f32 * 220.0;
        let y = height - 120.0 + (time * 2.5 + i as f32 * 0.8).sin() * 25.0;
        let brightness = if i % 2 == 0 { 1.0 } else { 0.02 };

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(100.0, 60.0)
                .color(Color::new(brightness, brightness, brightness, 1.0))
                .corner_radii([12.0, 12.0, 12.0, 12.0])
                .border(2.0, Color::new(0.5, 0.5, 0.5, 0.8)),
        );
    }

    instances
}

/// Creates the four material showcase panels.
fn create_material_panels(width: f32, height: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(32);

    let panel_w = 420.0;
    let panel_h = 320.0;
    let h_margin = (width - panel_w * 2.0) / 3.0;
    let v_margin = (height - panel_h * 2.0) / 3.0;

    // Panel configurations: [name, tint, vibrancy hint]
    let panels = [
        ("Frosted Glass", [1.0f32, 1.0, 1.0, 0.72], 24.0),  // Top-left
        ("Vibrant Dark", [0.15, 0.15, 0.15, 0.85], 24.0),   // Top-right
        ("Ultra Thin", [1.0, 1.0, 1.0, 0.4], 20.0),         // Bottom-left
        ("Thick", [0.9, 0.9, 0.92, 0.9], 20.0),             // Bottom-right
    ];

    let positions = [
        (h_margin, v_margin),
        (h_margin * 2.0 + panel_w, v_margin),
        (h_margin, v_margin * 2.0 + panel_h),
        (h_margin * 2.0 + panel_w, v_margin * 2.0 + panel_h),
    ];

    for (i, (pos, (_, tint, corner))) in positions.iter().zip(panels.iter()).enumerate() {
        // Main panel
        instances.push(
            QuadInstance::new()
                .at(pos.0, pos.1)
                .size(panel_w, panel_h)
                .color(Color::new(tint[0], tint[1], tint[2], tint[3]))
                .corner_radii([*corner, *corner, *corner, *corner])
                .border(1.0, Color::new(1.0, 1.0, 1.0, 0.35))
                .shadow(20.0, Color::new(0.0, 0.0, 0.0, 0.4), [0.0, 10.0]),
        );

        // Inner content bars
        let inner_color = if i == 1 {
            [1.0, 1.0, 1.0, 0.08] // Light on dark
        } else {
            [0.0, 0.0, 0.0, 0.06] // Dark on light
        };

        for j in 0..4 {
            let bar_y = pos.1 + 80.0 + j as f32 * 55.0;
            instances.push(
                QuadInstance::new()
                    .at(pos.0 + 25.0, bar_y)
                    .size(panel_w - 50.0, 45.0)
                    .color(Color::new(inner_color[0], inner_color[1], inner_color[2], inner_color[3]))
                    .corner_radii([10.0, 10.0, 10.0, 10.0]),
            );
        }
    }

    // Central floating panel (layered blur demo)
    let center_w = 300.0;
    let center_h = 180.0;
    let center_x = (width - center_w) / 2.0;
    let center_y = (height - center_h) / 2.0;

    instances.push(
        QuadInstance::new()
            .at(center_x, center_y)
            .size(center_w, center_h)
            .color(Color::new(0.98, 0.98, 1.0, 0.88))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .border(2.0, Color::new(1.0, 1.0, 1.0, 0.5))
            .shadow(30.0, Color::new(0.0, 0.0, 0.0, 0.5), [0.0, 15.0]),
    );

    // Decorative inner elements in center panel
    for j in 0..2 {
        instances.push(
            QuadInstance::new()
                .at(center_x + 20.0, center_y + 60.0 + j as f32 * 50.0)
                .size(center_w - 40.0, 40.0)
                .color(Color::new(0.0, 0.0, 0.0, 0.05))
                .corner_radii([8.0, 8.0, 8.0, 8.0]),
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

impl ApplicationHandler for MaterialsApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Materials Showcase")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Pre-warm ALL pipelines since this demo supports switching blur algorithms
        // and uses material effects (vibrancy, brightness)
        let compositor = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::all())
            .build(&gpu.device, &gpu.queue, gpu.surface_config.format)
            .expect("Failed to create compositor");
        self.compositor = Some(compositor);
        self.update_config();

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("\n==========================================");
        println!("     Lumina Materials Showcase Demo");
        println!("==========================================\n");
        println!("Displaying four Apple-style materials:");
        println!("  Top-Left:     Frosted Glass (bright, translucent)");
        println!("  Top-Right:    Vibrant Dark (dark mode sidebar)");
        println!("  Bottom-Left:  Ultra Thin (menu bar style)");
        println!("  Bottom-Right: Thick (sidebar style)\n");
        println!("Controls:");
        println!("  1/2/3/4 - Quality preset (Performance/Balanced/Quality/Ultra)");
        println!("  G/K/D   - Blur algorithm (Gaussian/Kawase/DualFilter)");
        println!("  Up/Down - Blur radius");
        println!("  Space   - Pause animation");
        println!("  Q/Esc   - Quit\n");
        println!("Current: {} quality, {} algorithm, radius {:.0}",
            self.quality_name(), self.algorithm_name(), self.blur_radius);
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

                        // Quality presets
                        PhysicalKey::Code(KeyCode::Digit1) => {
                            self.quality = MaterialQuality::Performance;
                            self.update_config();
                            println!("Quality: Performance (fast, lower quality)");
                        }
                        PhysicalKey::Code(KeyCode::Digit2) => {
                            self.quality = MaterialQuality::Balanced;
                            self.update_config();
                            println!("Quality: Balanced (default)");
                        }
                        PhysicalKey::Code(KeyCode::Digit3) => {
                            self.quality = MaterialQuality::Quality;
                            self.update_config();
                            println!("Quality: Quality (higher blur radius)");
                        }
                        PhysicalKey::Code(KeyCode::Digit4) => {
                            self.quality = MaterialQuality::Ultra;
                            self.update_config();
                            println!("Quality: Ultra (Gaussian blur, maximum quality)");
                        }

                        // Algorithm selection
                        PhysicalKey::Code(KeyCode::KeyG) => {
                            self.algorithm = BlurAlgorithm::Gaussian;
                            self.update_config();
                            println!("Algorithm: Gaussian (highest quality)");
                        }
                        PhysicalKey::Code(KeyCode::KeyK) => {
                            self.algorithm = BlurAlgorithm::Kawase;
                            self.update_config();
                            println!("Algorithm: Kawase (balanced)");
                        }
                        PhysicalKey::Code(KeyCode::KeyD) => {
                            self.algorithm = BlurAlgorithm::DualFilter;
                            self.update_config();
                            println!("Algorithm: DualFilter (fastest)");
                        }

                        // Blur radius
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.blur_radius = (self.blur_radius + 2.0).min(60.0);
                            self.update_config();
                            println!("Blur radius: {:.1}", self.blur_radius);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                            self.update_config();
                            println!("Blur radius: {:.1}", self.blur_radius);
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

                let Some(gpu) = &mut self.gpu else { return };
                let Some(compositor) = &mut self.compositor else { return };

                let time = if self.paused {
                    self.pause_time
                } else {
                    self.start_time.elapsed().as_secs_f32()
                };

                let (width, height) = compositor.logical_size();

                // Damage tracking: when animation is running, everything changes
                // so request full redraw. When paused, nothing changes.
                self.damage_tracker.clear();
                if !self.paused {
                    // Animation running - full viewport is damaged
                    self.damage_tracker.request_full_redraw();
                }
                let damage = self.damage_tracker.compute_scissor_region();

                let background = create_background(width, height, time);
                let foreground = create_material_panels(width, height);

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

                let clear_color = wgpu::Color { r: 0.06, g: 0.06, b: 0.1, a: 1.0 };

                compositor
                    .render_with_backdrop(
                        &mut encoder,
                        &gpu.device,
                        &gpu.queue,
                        &view,
                        &gpu.sdf_pipeline,
                        &gpu.instance_buffer,
                        &background,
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

                if self.frame_count % 120 == 0 {
                    println!(
                        "FPS: {:.1} | {} | {} | Radius: {:.0}",
                        self.avg_fps(),
                        self.quality_name(),
                        self.algorithm_name(),
                        self.blur_radius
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

    let mut app = MaterialsApp::new();
    event_loop.run_app(&mut app).unwrap();
}
