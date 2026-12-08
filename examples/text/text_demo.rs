//! Text rendering demonstration.
//!
//! This example demonstrates Lumina's high-level text API using the
//! `compositor.text().at().queue()` pattern: wrapping, line height,
//! letter spacing, and font weights and styles.
//!
//! For resolution-independent (SDF) text under animated sizes, see
//! `scalable_text_demo` and `styled_text_demo --features text-sdf`.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;

use web_time::Instant;

use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::RenderRequest;
use lumina::{Color, Compositor, CompositorBuilder, DecideInputs, FramePacer, Pace, Quad};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// GPU state for rendering.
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
                apply_limit_buckets: false,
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
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        Ok(Self {
            device: Arc::new(device),
            queue: Arc::new(queue),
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

/// Application state.
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    /// Occlusion-aware pacer; created once the window exists so its clock
    /// starts at reveal, not at process launch.
    pacer: Option<FramePacer>,
    last_frame_time: Option<f64>,
    frame_time_ms: f64,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            pacer: None,
            last_frame_time: None,
            frame_time_ms: 0.0,
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        // Visible-seconds clock: frozen while the window is hidden so the
        // animated readout resumes in place rather than jumping ahead.
        let now = Instant::now();
        let time = match self.pacer.as_ref() {
            Some(pacer) => pacer.time(now),
            None => return Ok(()),
        };

        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };

        // Acquire the surface as a `Result` so the pacer can infer window
        // visibility: a `SurfaceOccluded`/timeout acquire is how hidden
        // windows are detected on platforms without an occlusion event.
        let acquired: Result<wgpu::SurfaceTexture, RenderError> =
            match gpu.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Ok(frame),
                wgpu::CurrentSurfaceTexture::Timeout => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout))
                }
                wgpu::CurrentSurfaceTexture::Outdated => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated))
                }
                wgpu::CurrentSurfaceTexture::Lost => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost))
                }
                wgpu::CurrentSurfaceTexture::Occluded => Err(RenderError::SurfaceOccluded),
                wgpu::CurrentSurfaceTexture::Validation => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation))
                }
            };

        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_frame_result(&acquired, now);
        }

        // Occluded/transient acquire: skip this frame. Text is queued only
        // after a successful acquire, so a skipped frame never leaves stale
        // glyphs queued for the next one.
        let output = acquired?;

        let dt_ms = match self.last_frame_time.replace(time) {
            Some(prev) => ((time - prev) * 1000.0).max(0.0),
            None => 0.0,
        };
        if dt_ms > 0.0 && dt_ms < 250.0 {
            self.frame_time_ms = if self.frame_time_ms == 0.0 {
                dt_ms
            } else {
                self.frame_time_ms * 0.9 + dt_ms * 0.1
            };
        }

        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };

        let (width, height) = compositor.logical_size();

        // Create background panels
        let bg_instances = vec![
            // Main background panel
            Quad::new()
                .at(40.0, 40.0)
                .size(width - 80.0, height - 80.0)
                .color(Color::srgba(0.15, 0.15, 0.2, 1.0))
                .corner_radii([16.0; 4])
                .border(2.0, Color::srgba(0.3, 0.3, 0.4, 1.0))
                .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]),
            // Accent bar
            Quad::new()
                .at(60.0, 60.0)
                .size(width - 120.0, 6.0)
                .color(Color::srgba(0.4, 0.6, 1.0, 1.0))
                .corner_radii([3.0; 4]),
        ];

        // Queue text using the high-level API
        let text_width = width - 160.0;

        // Title
        compositor
            .text("Lumina Text Rendering")
            .at(80.0, 90.0)
            .size(48.0)
            .max_width(text_width)
            .color(Color::WHITE)
            .queue();

        // Subtitle
        compositor
            .text("High-performance GPU-accelerated text with cosmic-text")
            .at(80.0, 150.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.7, 0.7, 0.8, 1.0))
            .queue();

        // Body text
        let body_text = "Lumina uses a GPU texture atlas to cache rasterized glyphs.\n\
            This enables efficient rendering of thousands of characters\n\
            in a single draw call using instanced rendering.\n\n\
            Features:\n\
            - Native text shaping via cosmic-text\n\
            - Per-glyph positioning for complex scripts\n\
            - Subpixel anti-aliasing";

        compositor
            .text(body_text)
            .at(80.0, 200.0)
            .size(18.0)
            .line_height(26.0)
            .max_width(text_width)
            .color(Color::srgba(0.85, 0.85, 0.9, 1.0))
            .queue();

        // Letter spacing comparison
        compositor
            .text("TIGHT TRACKING")
            .at(80.0, 440.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.7, 0.5, 1.0))
            .letter_spacing(-1.0)
            .queue();

        compositor
            .text("Default tracking")
            .at(80.0, 475.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.7, 0.8, 0.9, 1.0))
            .queue();

        compositor
            .text("L O O S E   T R A C K I N G")
            .at(80.0, 510.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.6, 0.9, 0.7, 1.0))
            .letter_spacing(3.0)
            .queue();

        compositor
            .text("Extra wide spacing for dramatic effect")
            .at(80.0, 545.0)
            .size(16.0)
            .max_width(text_width)
            .color(Color::srgba(0.8, 0.8, 0.6, 0.7))
            .letter_spacing(6.0)
            .queue();

        // Font weight comparison
        compositor
            .text("Thin weight (100)")
            .at(80.0, 590.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(100)
            .queue();

        compositor
            .text("Light weight (300)")
            .at(80.0, 620.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(300)
            .queue();

        compositor
            .text("Normal weight (400)")
            .at(80.0, 650.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .queue();

        compositor
            .text("SemiBold weight (600)")
            .at(80.0, 680.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(600)
            .queue();

        compositor
            .text("Bold weight (700)")
            .at(80.0, 710.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(700)
            .queue();

        compositor
            .text("Black weight (900)")
            .at(80.0, 740.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(900)
            .queue();

        // Font style comparison (right column bounded by panel's inner right edge)
        let right_col_width = (width - 480.0 - 80.0).max(100.0);

        compositor
            .text("Normal style")
            .at(480.0, 590.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .queue();

        compositor
            .text("Italic style — true italic typeface")
            .at(480.0, 620.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .font_style(lumina::FontStyle::Italic)
            .queue();

        compositor
            .text("Oblique style — slanted variant")
            .at(480.0, 650.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .font_style(lumina::FontStyle::Oblique)
            .queue();

        compositor
            .text("Bold + Italic combined")
            .at(480.0, 680.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .font_weight(700)
            .font_style(lumina::FontStyle::Italic)
            .queue();

        // Animated frame-time readout and controls hint
        let animated_hue = (time * 0.5).sin() as f32 * 0.5 + 0.5;
        let animated_color = hsv_to_rgb(animated_hue, 0.7, 1.0);

        compositor
            .text(&format!("Frame time: {:.1}ms", self.frame_time_ms))
            .at(80.0, height - 80.0)
            .size(16.0)
            .color(Color::srgba(
                animated_color.0,
                animated_color.1,
                animated_color.2,
                1.0,
            ))
            .queue();

        compositor
            .text("Q/Esc: Quit")
            .at(width - 175.0, height - 80.0)
            .size(14.0)
            .color(Color::srgba(0.6, 0.6, 0.7, 1.0))
            .queue();

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Render everything (quads + queued text) with single render() call
        compositor.render(
            &gpu.device,
            &gpu.queue,
            RenderRequest::new(
                &mut encoder,
                &view,
                &bg_instances,
                wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
                time,
            ),
        )?;

        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(output);

        Ok(())
    }
}

/// Convert HSV to RGB (h: 0-1, s: 0-1, v: 0-1)
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let c = v * s;
    let h_prime = h * 6.0;
    let x = c * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let m = v - c;

    let (r, g, b) = match h_prime as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Text Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 880));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Create compositor with high-level text API enabled
        let compositor = CompositorBuilder::new()
            .size(size.width, size.height)
            .scale(scale_factor)
            .with_text() // Enable high-level text API
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor");

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.pacer = Some(FramePacer::new(Instant::now()));

        println!("Lumina Text Rendering Demo");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed()
                    && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
                {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor
                        .resize(&gpu.device, size.width, size.height)
                        .expect("the window fits the device's textures");
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render()
                    && !matches!(e, RenderError::SurfaceOccluded)
                {
                    eprintln!("Render error: {e}");
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            return;
        };
        // The animated frame-time readout ticks every visible frame;
        // occlusion still overrides this, so a hidden window renders nothing.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: true,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
