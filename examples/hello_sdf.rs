//! Basic example demonstrating SDF rendering with rounded rectangles, shadows, and borders.
//!
//! This example showcases Lumina's core rendering capabilities:
//!
//! - **Compositor**: Multi-pass rendering with HiDPI support
//! - **Quad**: Fluent API for styled shapes with auto-material registration
//! - **Animations**: Bobbing, rotation effects
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::RenderRequest;
use lumina::{Compositor, Quad};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// GPU State
// ============================================================================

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
            present_mode: PresentationMode::default().select_best(&caps),
            alpha_mode: caps.alpha_modes[0],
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

// ============================================================================
// Demo Shapes - using Quad's fluent API with auto-material registration
// ============================================================================

fn create_quads(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Background card with shadow and subtle border
    quads.push(
        Quad::new()
            .at(50.0, 50.0)
            .size(width - 100.0, height - 100.0)
            .color(Color::new(0.1, 0.1, 0.15, 1.0))
            .corner_radii([24.0, 24.0, 24.0, 24.0])
            .border(1.0, Color::new(1.0, 1.0, 1.0, 0.1))
            .shadow(30.0, Color::new(0.0, 0.0, 0.0, 0.5), [0.0, 10.0]),
    );

    // Animated floating card (position animated)
    let bob = (time * 2.0).sin() * 10.0;
    quads.push(
        Quad::new()
            .at(100.0, 120.0 + bob)
            .size(200.0, 150.0)
            .color(Color::new(0.4, 0.2, 0.8, 1.0))
            .corner_radii([16.0, 16.0, 16.0, 16.0])
            .border(2.0, Color::new(1.0, 1.0, 1.0, 0.3))
            .shadow(20.0, Color::new(0.2, 0.0, 0.4, 0.4), [5.0, 8.0]),
    );

    // Skewed card (slanted geometry)
    quads.push(
        Quad::new()
            .at(350.0, 120.0)
            .size(180.0, 140.0)
            .color(Color::new(0.2, 0.6, 0.4, 1.0))
            .corner_radii([12.0, 12.0, 12.0, 12.0])
            .shadow(15.0, Color::new(0.0, 0.2, 0.1, 0.3), [4.0, 6.0])
            .skew(0.2),
    );

    // Rotating card - uses 3D rotation via Style
    let rotation_deg = time * 0.5 * 180.0 / std::f32::consts::PI;
    quads.push(
        Quad::new()
            .at(580.0, 140.0)
            .size(120.0, 120.0)
            .color(Color::new(0.8, 0.4, 0.2, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .border(3.0, Color::new(1.0, 0.8, 0.6, 0.5))
            .shadow(12.0, Color::new(0.3, 0.1, 0.0, 0.3), [3.0, 5.0])
            .rotate_degrees(rotation_deg)
            .transform_origin(0.5, 0.5),
    );

    // Wobbly/distorted card
    quads.push(
        Quad::new()
            .at(100.0, 320.0)
            .size(220.0, 160.0)
            .color(Color::new(0.6, 0.3, 0.5, 1.0))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .border(2.0, Color::new(1.0, 0.6, 0.8, 0.4))
            .shadow(18.0, Color::new(0.2, 0.0, 0.1, 0.3), [4.0, 7.0])
            .distortion(5.0),
    );

    // Pills/buttons row
    let colors = [
        Color::new(0.9, 0.3, 0.3, 1.0),
        Color::new(0.3, 0.9, 0.3, 1.0),
        Color::new(0.3, 0.3, 0.9, 1.0),
        Color::new(0.9, 0.9, 0.3, 1.0),
    ];
    for (i, color) in colors.iter().enumerate() {
        quads.push(
            Quad::new()
                .at(370.0 + (i as f32 * 70.0), 350.0)
                .size(60.0, 36.0)
                .color(*color)
                .corner_radii([18.0, 18.0, 18.0, 18.0])
                .shadow(8.0, Color::new(0.0, 0.0, 0.0, 0.2), [2.0, 3.0]),
        );
    }

    // Mixed corner radii card
    quads.push(
        Quad::new()
            .at(370.0, 420.0)
            .size(260.0, 80.0)
            .color(Color::new(0.15, 0.15, 0.2, 1.0))
            .corner_radii([0.0, 40.0, 0.0, 40.0])
            .border(2.0, Color::new(0.5, 0.5, 0.6, 0.5))
            .shadow(10.0, Color::new(0.0, 0.0, 0.0, 0.25), [0.0, 4.0]),
    );

    quads
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };

        // Use compositor's logical size for layout (handles HiDPI automatically)
        let (w, h) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Create Quads with fluent API - materials are auto-registered by compositor
        let quads = create_quads(w, h, time);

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

        // Render via compositor (handles scaling automatically)
        let clear_color = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };

        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color,
                    time,
                    damage: None,
                    texture: None,
                    backdrop: None,
                cursor: None,
                },
            )
            .expect("render failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Hello SDF")
            .with_inner_size(winit::dpi::LogicalSize::new(800, 600));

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

        println!("Lumina v{}", lumina::VERSION);
        println!("Hello SDF - Signed Distance Field Rendering Demo");
        println!("Scale factor: {:.1}x", scale_factor);
        println!();
        println!("Features demonstrated:");
        println!("  - Rounded corners (uniform and per-corner)");
        println!("  - Drop shadows with offset");
        println!("  - Borders");
        println!("  - Transforms: rotation, skew, distortion");
        println!("  - Animation");
        println!();
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                    event_loop.exit();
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

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
