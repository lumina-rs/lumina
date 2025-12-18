//! Stress test rendering 10,000+ quads at high framerates.
//!
//! This benchmark demonstrates Lumina's instance batching performance:
//!
//! - **Compositor**: Multi-pass rendering with HiDPI support
//! - **Instance Batching**: Single draw call for thousands of shapes
//! - **Performance Stats**: FPS, frame time min/max/avg
//!
//! Target: 10,000 animated quads at 60fps (16.6ms frame time).
//!
//! Controls:
//! - Space: Pause/Resume animation
//! - Up/Down: Adjust quad count
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::{Compositor, QuadInstance};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const QUAD_COUNT: usize = 10_000;
const FPS_SAMPLE_COUNT: usize = 120;

// ============================================================================
// GPU State
// ============================================================================

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    sdf_pipeline: SdfPipeline,
    quad_buffer: wgpu::Buffer,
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

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, format);

        // Large buffer for many quads
        let quad_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Quad Buffer"),
            size: (100_000 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            sdf_pipeline,
            quad_buffer,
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

// ============================================================================
// Benchmark Quad Generation
// ============================================================================

fn create_benchmark_instances(width: f32, height: f32, time: f32, count: usize) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(count);

    // Grid layout with animation
    let cols = (count as f32).sqrt().ceil() as usize;
    let rows = (count + cols - 1) / cols;

    let padding = 4.0;
    let quad_width = (width - padding * 2.0) / cols as f32 - padding;
    let quad_height = (height - padding * 2.0) / rows as f32 - padding;
    let size = quad_width.min(quad_height).max(4.0);

    for i in 0..count {
        let col = i % cols;
        let row = i / cols;

        // Base position
        let base_x = padding + col as f32 * (size + padding);
        let base_y = padding + row as f32 * (size + padding);

        // Animated offset (wave pattern)
        let phase = (col as f32 * 0.3 + row as f32 * 0.2 + time * 2.0).sin();
        let offset_x = phase * 3.0;
        let offset_y = (phase * 1.5 + time).cos() * 2.0;

        // Color based on position and time (HSL-like)
        let hue = ((i as f32 / count as f32) + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.8, 0.5);

        // Varying corner radius
        let radius = (size * 0.3) * ((i % 5) as f32 / 4.0);

        // Some quads have shadows (every 10th)
        let has_shadow = i % 10 == 0;
        let shadow_softness = if has_shadow { 6.0 } else { 0.0 };
        let shadow_alpha = if has_shadow { 0.3 } else { 0.0 };

        // Some quads have borders (every 7th)
        let has_border = i % 7 == 0;
        let border_width = if has_border { 1.0 } else { 0.0 };

        // Some quads are skewed (every 13th)
        let skew = if i % 13 == 0 { 0.1 } else { 0.0 };

        // Some quads rotate (every 17th)
        let rotation = if i % 17 == 0 { time * 0.5 } else { 0.0 };

        instances.push(
            QuadInstance::new()
                .at(base_x + offset_x, base_y + offset_y)
                .size(size, size)
                .color(r, g, b, 1.0)
                .corner_radii([radius, radius, radius, radius])
                .border_rgba(border_width, [1.0, 1.0, 1.0, 0.5])
                .shadow(shadow_softness, [0.0, 0.0, 0.0, shadow_alpha], [2.0, 3.0])
                .skew(skew)
                .rotation(rotation),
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
// Application
// ============================================================================

struct BenchmarkApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    last_frame: Instant,
    frame_count: u64,
    quad_count: usize,
    paused: bool,
}

impl BenchmarkApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            last_frame: Instant::now(),
            frame_count: 0,
            quad_count: QUAD_COUNT,
            paused: false,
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

    fn avg_frame_time_ms(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        (self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64) * 1000.0
    }

    fn min_frame_time_ms(&self) -> f64 {
        self.frame_times
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
            * 1000.0
    }

    fn max_frame_time_ms(&self) -> f64 {
        self.frame_times.iter().copied().fold(0.0, f64::max) * 1000.0
    }

    fn print_final_stats(&self) {
        println!();
        println!("Final Statistics");
        println!("================");
        println!("Total frames: {}", self.frame_count);
        println!("Average FPS: {:.1}", self.avg_fps());
        println!("Average frame time: {:.2}ms", self.avg_frame_time_ms());
        println!("Min frame time: {:.2}ms", self.min_frame_time_ms());
        println!("Max frame time: {:.2}ms", self.max_frame_time_ms());
        println!("Quad count: {}", self.quad_count);

        let target_met = self.avg_fps() >= 60.0;
        println!();
        if target_met {
            println!("✓ TARGET MET: 60fps with {} quads", self.quad_count);
        } else {
            println!(
                "✗ Target not met (need 60fps, got {:.1}fps)",
                self.avg_fps()
            );
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let frame_start = Instant::now();

        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };

        let time = if self.paused {
            0.0
        } else {
            self.start_time.elapsed().as_secs_f32()
        };

        // Use compositor's logical size for layout (handles HiDPI automatically)
        let (width, height) = compositor.logical_size();
        let instances = create_benchmark_instances(width, height, time, self.quad_count);

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let clear_color = wgpu::Color {
            r: 0.02,
            g: 0.02,
            b: 0.03,
            a: 1.0,
        };

        compositor
            .render(
                &mut encoder,
                &gpu.queue,
                &view,
                &gpu.sdf_pipeline,
                &gpu.quad_buffer,
                &instances,
                clear_color,
                time,
                None, // damage
                None,
            )
            .expect("render failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        // Track frame time
        let frame_time = frame_start.elapsed().as_secs_f64();
        if self.frame_times.len() >= FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }
        self.frame_times.push_back(frame_time);
        self.frame_count += 1;

        // Print stats every 120 frames
        if self.frame_count % 120 == 0 {
            println!(
                "FPS: {:.1} | Frame: {:.2}ms (min: {:.2}ms, max: {:.2}ms) | Quads: {}",
                self.avg_fps(),
                self.avg_frame_time_ms(),
                self.min_frame_time_ms(),
                self.max_frame_time_ms(),
                self.quad_count,
            );
        }

        Ok(())
    }
}

impl ApplicationHandler for BenchmarkApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Benchmark - 10,000 Quads")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Initialize compositor with HiDPI support and pre-warmed pipelines
        let compositor = Compositor::new(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
            scale_factor,
        )
        .expect("Failed to create compositor");

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Lumina Benchmark Started");
        println!("========================");
        println!("Scale factor: {:.1}x", scale_factor);
        println!("Quads: {}", self.quad_count);
        println!();
        println!("Controls:");
        println!("  Space: Pause/Resume animation");
        println!("  Up/Down: Adjust quad count");
        println!("  Q/Escape: Quit");
        println!();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.print_final_stats();
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            self.print_final_stats();
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.paused = !self.paused;
                            println!("{}", if self.paused { "Paused" } else { "Resumed" });
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.quad_count = (self.quad_count + 1000).min(100_000);
                            println!("Quad count: {}", self.quad_count);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.quad_count = self.quad_count.saturating_sub(1000).max(100);
                            println!("Quad count: {}", self.quad_count);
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
                match self.render() {
                    Ok(()) => {}
                    Err(RenderError::Surface(wgpu::SurfaceError::Lost)) => {
                        if let Some(ref mut gpu) = self.gpu {
                            let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                            gpu.resize(w, h);
                        }
                    }
                    Err(RenderError::Surface(wgpu::SurfaceError::OutOfMemory)) => {
                        eprintln!("Out of GPU memory!");
                        event_loop.exit();
                    }
                    Err(e) => {
                        eprintln!("Render error: {e}");
                    }
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    env_logger::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = BenchmarkApp::new();
    event_loop.run_app(&mut app).unwrap();
}
