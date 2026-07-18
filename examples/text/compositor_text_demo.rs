//! Example demonstrating the Compositor's high-level text API.
//!
//! This example showcases the simple `compositor.text().at().queue()` API
//! introduced in Phase 1 of the text refactor:
//!
//! - **CompositorBuilder::with_text()**: Enable high-level text support
//! - **compositor.text("...")**: Queue text for rendering
//! - **Fluent API**: `.at()`, `.size()`, `.color()`, `.max_width()`, `.scalable()`, `.queue()`
//! - **has_text_support()**: Check if text API is available
//! - **.scalable()**: Use SDF rendering for resolution-independent text (animated sizes)
//!
//! Controls:
//! - T: Toggle between text enabled and disabled compositor
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::RenderRequest;
use lumina::{Compositor, CompositorBuilder, PipelineSet, Quad};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// GPU State
// ============================================================================

struct GpuState {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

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
                required_features: wgpu::Features::IMMEDIATES,
                required_limits: wgpu::Limits {
                    max_immediate_size: 128,
                    ..wgpu::Limits::default()
                },
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;
        let device = Arc::new(device);
        let queue = Arc::new(queue);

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
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor_with_text: Option<Compositor>,
    compositor_without_text: Option<Compositor>,
    use_text_compositor: bool,
    start_time: Instant,
    scale_factor: f32,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor_with_text: None,
            compositor_without_text: None,
            use_text_compositor: true,
            start_time: Instant::now(),
            scale_factor: 1.0,
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };

        let compositor = if self.use_text_compositor {
            self.compositor_with_text.as_mut()
        } else {
            self.compositor_without_text.as_mut()
        };

        let Some(compositor) = compositor else {
            return Ok(());
        };

        let (w, h) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();
        let has_text = compositor.has_text_support();

        // Build background quads
        let mut quads = Vec::new();

        // Main background
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(w, h)
                .color(Color::srgb(0.08, 0.08, 0.12)),
        );

        // Header panel
        quads.push(
            Quad::new()
                .at(20.0, 20.0)
                .size(w - 40.0, 80.0)
                .color(Color::srgba(0.15, 0.15, 0.2, 0.95))
                .corner_radii([12.0, 12.0, 12.0, 12.0])
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.1)),
        );

        // Status indicator (green if text enabled, red if not)
        let status_color = if has_text {
            Color::srgb(0.2, 0.8, 0.3)
        } else {
            Color::srgb(0.8, 0.2, 0.2)
        };
        quads.push(
            Quad::new()
                .at(40.0, 50.0)
                .size(20.0, 20.0)
                .color(status_color)
                .corner_radii([10.0, 10.0, 10.0, 10.0]),
        );

        // Content panels
        let panel_y = 120.0;
        let panel_height = h - 140.0;

        // Left panel - API showcase
        quads.push(
            Quad::new()
                .at(20.0, panel_y)
                .size(w / 2.0 - 30.0, panel_height)
                .color(Color::srgba(0.12, 0.12, 0.16, 0.9))
                .corner_radii([12.0, 12.0, 12.0, 12.0])
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.08)),
        );

        // Right panel - Animation demo
        quads.push(
            Quad::new()
                .at(w / 2.0 + 10.0, panel_y)
                .size(w / 2.0 - 30.0, panel_height)
                .color(Color::srgba(0.12, 0.12, 0.16, 0.9))
                .corner_radii([12.0, 12.0, 12.0, 12.0])
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.08)),
        );

        // Queue text using the high-level API
        // Note: Text will only render if has_text_support() is true
        if has_text {
            // Header text
            compositor
                .text("Compositor Text API Demo")
                .at(70.0, 45.0)
                .size(28.0)
                .color(Color::WHITE)
                .queue();

            compositor
                .text("Press T to toggle text support")
                .at(70.0, 75.0)
                .size(14.0)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.6))
                .queue();

            // Status text
            let status_text = format!(
                "has_text_support(): {}",
                if has_text { "true" } else { "false" }
            );
            compositor
                .text(&status_text)
                .at(w - 220.0, 55.0)
                .size(14.0)
                .color(status_color)
                .queue();

            // Left panel - API examples
            let left_x = 40.0;
            let mut y = panel_y + 30.0;

            compositor
                .text("High-Level Text API")
                .at(left_x, y)
                .size(20.0)
                .color(Color::srgb(0.6, 0.8, 1.0))
                .queue();
            y += 40.0;

            compositor
                .text("Simple usage:")
                .at(left_x, y)
                .size(14.0)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.7))
                .queue();
            y += 25.0;

            compositor
                .text("compositor.text(\"Hello\")")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.4, 0.9, 0.6))
                .queue();
            y += 20.0;

            compositor
                .text("    .at(100.0, 50.0)")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.4, 0.9, 0.6))
                .queue();
            y += 20.0;

            compositor
                .text("    .size(24.0)")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.4, 0.9, 0.6))
                .queue();
            y += 20.0;

            compositor
                .text("    .color(Color::WHITE)")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.4, 0.9, 0.6))
                .queue();
            y += 20.0;

            compositor
                .text("    .scalable()  // For animated sizes")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.4, 0.9, 0.6))
                .queue();
            y += 20.0;

            compositor
                .text("    .queue();")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.4, 0.9, 0.6))
                .queue();
            y += 40.0;

            compositor
                .text("Enable in builder:")
                .at(left_x, y)
                .size(14.0)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.7))
                .queue();
            y += 25.0;

            compositor
                .text("Compositor::builder()")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.9, 0.7, 0.4))
                .queue();
            y += 20.0;

            compositor
                .text("    .with_text()  // Enable!")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.9, 0.7, 0.4))
                .queue();
            y += 20.0;

            compositor
                .text("    .build(...)?")
                .at(left_x + 20.0, y)
                .size(13.0)
                .color(Color::srgb(0.9, 0.7, 0.4))
                .queue();

            // Right panel - Animated text
            let right_x = w / 2.0 + 30.0;
            y = panel_y + 30.0;

            compositor
                .text("Animated Text")
                .at(right_x, y)
                .size(20.0)
                .color(Color::srgb(1.0, 0.8, 0.6))
                .queue();
            y += 50.0;

            // Bouncing text
            let bounce = (time * 3.0).sin() * 8.0;
            compositor
                .text("Bouncing!")
                .at(right_x, y + bounce)
                .size(18.0)
                .color(Color::srgb(1.0, 0.4, 0.4))
                .queue();
            y += 40.0;

            // Color cycling text
            let r = (time * 2.0).sin() * 0.5 + 0.5;
            let g = (time * 2.0 + 2.0).sin() * 0.5 + 0.5;
            let b = (time * 2.0 + 4.0).sin() * 0.5 + 0.5;
            compositor
                .text("Rainbow colors!")
                .at(right_x, y)
                .size(18.0)
                .color(Color::srgb(r, g, b))
                .queue();
            y += 40.0;

            // Pulsing SIZE using .scalable() for SDF rendering
            // Without .scalable(), each unique font size would cache separate glyphs,
            // exhausting the glyph atlas. SDF text caches each glyph ONCE and scales
            // in the shader, so animated sizes work perfectly.
            let pulse_size = (time * 4.0).sin() * 6.0 + 20.0;
            compositor
                .text("Pulsing size!")
                .at(right_x, y)
                .size(pulse_size) // Animated size - only works with .scalable()!
                .color(Color::srgb(0.6, 0.6, 1.0))
                .scalable() // Use SDF rendering for resolution-independent scaling
                .queue();
            y += 50.0;

            // Queued text count
            let count = compositor.queued_text_count();
            compositor
                .text(&format!("Queued text items: {}", count + 1))
                .at(right_x, y)
                .size(14.0)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.5))
                .queue();

            // Footer text
            compositor
                .text("Q/Escape: Quit  |  T: Toggle text support")
                .at(20.0, h - 25.0)
                .size(12.0)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.4))
                .queue();
        }

        // Get surface texture and render
        let output = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout));
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost));
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(RenderError::SurfaceOccluded);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation));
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

        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color: wgpu::Color::BLACK,
                    time,
                    damage: None,
                    texture: None,
                    textures: None,
                    backdrop: None,
                    cursor: None,
                },
            )
            .expect("render failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }

    fn toggle_text_compositor(&mut self) {
        self.use_text_compositor = !self.use_text_compositor;
        let mode = if self.use_text_compositor {
            "WITH text support (text will render)"
        } else {
            "WITHOUT text support (only quads render)"
        };
        println!("Switched to compositor {}", mode);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Compositor Text API Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 600));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Create compositor WITH text support
        let compositor_with_text = CompositorBuilder::new()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::standard())
            .with_text() // Enable high-level text API
            .glyph_atlas_size(1024)
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor with text");

        // Create compositor WITHOUT text support (for comparison)
        let compositor_without_text = CompositorBuilder::new()
            .size(size.width, size.height)
            .scale(scale_factor)
            .prewarm(PipelineSet::standard())
            // Note: .with_text() NOT called - text API disabled
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor without text");

        println!("Lumina v{}", lumina::VERSION);
        println!("Compositor Text API Demo");
        println!();
        println!("Created two compositors:");
        println!(
            "  - WITH text:    has_text_support() = {}",
            compositor_with_text.has_text_support()
        );
        println!(
            "  - WITHOUT text: has_text_support() = {}",
            compositor_without_text.has_text_support()
        );
        println!();
        println!("Controls:");
        println!("  T - Toggle between compositors");
        println!("  Q/Escape - Quit");
        println!();

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor_with_text = Some(compositor_with_text);
        self.compositor_without_text = Some(compositor_without_text);
        self.use_text_compositor = true;
        self.start_time = Instant::now();
        self.scale_factor = scale_factor;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.toggle_text_compositor();
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                }
                if let Some(ref mut c) = self.compositor_with_text
                    && let Some(ref gpu) = self.gpu
                {
                    c.resize(&gpu.device, size.width, size.height);
                }
                if let Some(ref mut c) = self.compositor_without_text
                    && let Some(ref gpu) = self.gpu
                {
                    c.resize(&gpu.device, size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                match self.render() {
                    Ok(()) => {}
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost)) => {
                        if let Some(ref mut gpu) = self.gpu {
                            let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                            gpu.resize(w, h);
                        }
                    }
                    Err(e) => {
                        if !matches!(e, RenderError::SurfaceOccluded) {
                            eprintln!("Render error: {e}");
                        }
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
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
