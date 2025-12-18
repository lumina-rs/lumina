//! Late-latching input demonstration.
//!
//! This example showcases Lumina's P3 late-latching input system:
//! - Lock-free cursor position updates via atomics
//! - Cursor position sampled just before GPU submission
//! - Input-to-display latency reduced from ~16ms to ~1-2ms
//!
//! The demo shows multiple cursor-following elements:
//! - A large circle that follows the cursor with late-latching
//! - A smoothed circle showing traditional approach for comparison
//! - Trailing circles showing cursor history
//!
//! Controls:
//! - Mouse: Move to see late-latching cursor tracking
//! - T: Toggle cursor trail
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::{SdfPipeline, Uniforms};
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::engine::Engine;
use lumina::{Color, LateUniforms};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const TRAIL_LENGTH: usize = 20;
const FPS_SAMPLE_COUNT: usize = 60;

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    sdf_pipeline: SdfPipeline,
    instance_buffer: wgpu::Buffer,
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

        // Use Mailbox for lowest latency when available
        let present_mode = if surface_caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Instance Buffer"),
            size: (512 * std::mem::size_of::<QuadInstance>()) as u64,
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
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }
}

struct LateLatchApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    engine: Engine,

    // Cursor trail history (for visualization)
    cursor_trail: VecDeque<(f32, f32)>,
    show_trail: bool,

    // Smoothed cursor for comparison
    smoothed_cursor: (f32, f32),

    // Timing stats
    frame_times: VecDeque<f64>,
    frame_count: u64,
    last_stats_time: Instant,
    cached_fps: f64,
    start_time: Instant,
}

impl LateLatchApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            engine: Engine::new(240),
            cursor_trail: VecDeque::with_capacity(TRAIL_LENGTH),
            show_trail: true,
            smoothed_cursor: (0.0, 0.0),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            last_stats_time: Instant::now(),
            cached_fps: 0.0,
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        let Some(compositor) = &mut self.compositor else { return };
        let frame_start = Instant::now();

        // Get the latest cursor position using late-latching
        // This reads the atomic cursor position that was updated from input events
        let (cursor_x, cursor_y) = self.engine.cursor().read();

        // Update smoothed cursor (for comparison - this simulates traditional approach)
        let smooth_factor = 0.15;
        self.smoothed_cursor.0 += (cursor_x - self.smoothed_cursor.0) * smooth_factor;
        self.smoothed_cursor.1 += (cursor_y - self.smoothed_cursor.1) * smooth_factor;

        // Update cursor trail
        if self.show_trail {
            self.cursor_trail.push_front((cursor_x, cursor_y));
            while self.cursor_trail.len() > TRAIL_LENGTH {
                self.cursor_trail.pop_back();
            }
        }

        // Build instances - use logical size for layout
        let mut instances = Vec::with_capacity(64);
        let (width, height) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Background gradient quad
        instances.push(
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(width as f32, height as f32)
                .gradient(
                    Color::new(0.1, 0.1, 0.18, 1.0),   // Dark blue-gray
                    Color::new(0.09, 0.13, 0.24, 1.0), // Slightly lighter
                ),
        );

        // Draw cursor trail (older = smaller & more transparent)
        if self.show_trail {
            for (i, &(tx, ty)) in self.cursor_trail.iter().enumerate().skip(1) {
                let age = i as f32 / TRAIL_LENGTH as f32;
                let trail_size = 30.0 * (1.0 - age * 0.8);
                let alpha = 0.6 * (1.0 - age);

                let hue = (time * 60.0 + i as f32 * 15.0) % 360.0;
                let (r, g, b) = hsl_to_rgb(hue, 0.8, 0.5);

                instances.push(
                    QuadInstance::new()
                        .at(tx - trail_size / 2.0, ty - trail_size / 2.0)
                        .size(trail_size, trail_size)
                        .color(Color::new(r, g, b, alpha))
                        .corner_radius(trail_size / 2.0),
                );
            }
        }

        // Smoothed cursor (traditional approach - for comparison)
        let smooth_size = 50.0;
        instances.push(
            QuadInstance::new()
                .at(
                    self.smoothed_cursor.0 - smooth_size / 2.0,
                    self.smoothed_cursor.1 - smooth_size / 2.0,
                )
                .size(smooth_size, smooth_size)
                .color(Color::new(0.3, 0.3, 0.3, 0.5))
                .corner_radius(smooth_size / 2.0)
                .border(2.0, Color::new(0.5, 0.5, 0.5, 0.8)),
        );

        // Late-latched cursor (direct position - minimal latency)
        let cursor_size = 40.0;
        let pulse = (time * 3.0).sin() * 0.1 + 0.9;
        let actual_size = cursor_size * pulse;

        instances.push(
            QuadInstance::new()
                .at(cursor_x - actual_size / 2.0, cursor_y - actual_size / 2.0)
                .size(actual_size, actual_size)
                .color(Color::new(0.0, 0.8, 1.0, 0.9))
                .corner_radius(actual_size / 2.0)
                .shadow(12.0, Color::new(0.0, 0.8, 1.0, 0.4), [0.0, 0.0]),
        );

        // Inner highlight
        let inner_size = actual_size * 0.4;
        instances.push(
            QuadInstance::new()
                .at(cursor_x - inner_size / 2.0, cursor_y - inner_size / 2.0)
                .size(inner_size, inner_size)
                .color(Color::new(1.0, 1.0, 1.0, 0.8))
                .corner_radius(inner_size / 2.0),
        );

        // Info panel background
        let panel_x = 20.0;
        let panel_y = 20.0;
        let panel_w = 320.0;
        let panel_h = 100.0;

        instances.push(
            QuadInstance::new()
                .at(panel_x, panel_y)
                .size(panel_w, panel_h)
                .color(Color::new(0.0, 0.0, 0.0, 0.7))
                .corner_radius(8.0)
                .border(1.0, Color::new(0.3, 0.3, 0.3, 0.8)),
        );

        // Instructions panel at bottom
        let inst_y = height as f32 - 90.0;
        let inst_w = 360.0;
        let inst_h = 70.0;

        instances.push(
            QuadInstance::new()
                .at(panel_x, inst_y)
                .size(inst_w, inst_h)
                .color(Color::new(0.0, 0.0, 0.0, 0.5))
                .corner_radius(8.0),
        );

        // Legend indicators
        let legend_y = inst_y + 20.0;

        // Smoothed cursor indicator (gray circle)
        instances.push(
            QuadInstance::new()
                .at(panel_x + 15.0, legend_y)
                .size(15.0, 15.0)
                .color(Color::new(0.3, 0.3, 0.3, 0.5))
                .corner_radius(7.5)
                .border(1.0, Color::new(0.5, 0.5, 0.5, 0.8)),
        );

        // Late-latched cursor indicator (cyan circle)
        instances.push(
            QuadInstance::new()
                .at(panel_x + 15.0, legend_y + 25.0)
                .size(15.0, 15.0)
                .color(Color::new(0.0, 0.8, 1.0, 0.9))
                .corner_radius(7.5),
        );

        // Get the output texture
        let output = match gpu.surface.get_current_texture() {
            Ok(output) => output,
            Err(wgpu::SurfaceError::Lost) => {
                let (pw, ph) = gpu.size();
                gpu.resize(pw, ph);
                return;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                eprintln!("Out of GPU memory");
                return;
            }
            Err(e) => {
                eprintln!("Surface error: {e:?}");
                return;
            }
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Write instances to buffer
        gpu.queue
            .write_buffer(&gpu.instance_buffer, 0, bytemuck::cast_slice(&instances));

        // Update early uniforms (viewport, time)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        gpu.sdf_pipeline.update_uniforms(&gpu.queue, &uniforms);

        // CRITICAL: Update late uniforms with latest cursor position
        // This is the key to late-latching - we update right before GPU submission
        let late_uniforms = LateUniforms::from_cursor(self.engine.cursor());
        gpu.sdf_pipeline
            .update_late_uniforms(&gpu.queue, &late_uniforms);

        // Create command encoder and render
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Dark background clear color
        let clear_color = wgpu::Color {
            r: 0.1,
            g: 0.1,
            b: 0.15,
            a: 1.0,
        };

        let _ = compositor.render(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.instance_buffer,
            &instances,
            clear_color,
            time,
            None, // No damage region
            None, // No texture
        );

        // Submit and present
        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        // Update timing stats
        self.frame_count += 1;
        let frame_time = frame_start.elapsed().as_secs_f64() * 1000.0;
        self.frame_times.push_back(frame_time);
        if self.frame_times.len() > FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }

        // Update cached stats every second
        let now = Instant::now();
        if now.duration_since(self.last_stats_time).as_secs_f64() >= 1.0 {
            if !self.frame_times.is_empty() {
                let avg_frame_time: f64 =
                    self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
                self.cached_fps = 1000.0 / avg_frame_time;
            }
            self.last_stats_time = now;
        }

        // Request redraw
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

impl ApplicationHandler for LateLatchApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Late-Latching Input Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Initialize compositor with pre-warmed pipelines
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

        // Set scale factor on engine for automatic cursor coordinate conversion
        self.engine.set_scale_factor(scale_factor);

        // Initialize cursor at center (logical coordinates)
        self.engine.update_cursor(640.0, 360.0);
        self.smoothed_cursor = (640.0, 360.0);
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
                        PhysicalKey::Code(KeyCode::KeyT) => {
                            self.show_trail = !self.show_trail;
                            if !self.show_trail {
                                self.cursor_trail.clear();
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // LATE-LATCHING: Update cursor position atomically
                // This can be read from the render thread just before GPU submission
                // Engine handles physical-to-logical coordinate conversion automatically
                self.engine
                    .update_cursor_physical(position.x as f32, position.y as f32);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                // Update both engine and compositor when scale factor changes
                self.engine.set_scale_factor(scale_factor as f32);
                if let Some(compositor) = &mut self.compositor {
                    compositor.set_scale_factor(scale_factor as f32);
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

/// Converts HSL to RGB (helper function).
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as i32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = LateLatchApp::new();

    println!("=== Lumina Late-Latching Input Demo ===");
    println!();
    println!("This demo shows the P3 late-latching input system:");
    println!("  - Cyan circle: Late-latched cursor (minimal latency)");
    println!("  - Gray circle: Smoothed cursor (simulates traditional approach)");
    println!("  - Trail: Shows cursor history with rainbow colors");
    println!();
    println!("Controls:");
    println!("  Mouse - Move to see cursor tracking");
    println!("  T     - Toggle cursor trail");
    println!("  Q/Esc - Quit");
    println!();
    println!("Notice how the cyan circle follows your cursor more precisely");
    println!("than the gray smoothed circle - that's late-latching in action!");

    event_loop.run_app(&mut app).unwrap();
}
