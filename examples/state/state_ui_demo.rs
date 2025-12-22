//! Reactive State UI Demo
//!
//! Demonstrates Lumina's reactive state management integrated with the rendering system.
//! This example shows how Signal/Effect/Computed can drive a live UI.
//!
//! Controls:
//! - Up/Down: Adjust counter
//! - Left/Right: Adjust temperature
//! - Space: Toggle dark/light mode
//! - R: Reset all values
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::text::{GlyphAtlas, TextRenderer};
use lumina::{Color, Computed, Quad, Signal, TextInstance};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// GPU state for rendering.
struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    text_instance_buffer: wgpu::Buffer,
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

        // Buffer for text instances (still needed for render_text)
        let text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Instance Buffer"),
            size: (4096 * std::mem::size_of::<TextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            text_instance_buffer,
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

/// Reactive application state using Signals.
struct ReactiveState {
    // Primary signals (user-controlled)
    counter: Signal<i32>,
    temperature: Signal<f32>,
    dark_mode: Signal<bool>,

    // Computed values (derived from signals)
    counter_doubled: Computed<i32>,
    temp_status: Computed<String>,
}

impl ReactiveState {
    fn new() -> Self {
        let counter = Signal::new(0);
        let temperature = Signal::new(22.0_f32);
        let dark_mode = Signal::new(true);

        // Computed: counter doubled
        let counter_doubled = Computed::new({
            let c = counter.clone();
            move || c.get() * 2
        });

        // Computed: temperature status
        let temp_status = Computed::new({
            let t = temperature.clone();
            move || {
                let temp = t.get();
                if temp < 10.0 {
                    "Freezing".to_string()
                } else if temp < 18.0 {
                    "Cold".to_string()
                } else if temp < 24.0 {
                    "Comfortable".to_string()
                } else if temp < 30.0 {
                    "Warm".to_string()
                } else {
                    "Hot!".to_string()
                }
            }
        });

        Self {
            counter,
            temperature,
            dark_mode,
            counter_doubled,
            temp_status,
        }
    }

    fn reset(&self) {
        self.counter.set(0);
        self.temperature.set(22.0);
        self.dark_mode.set(true);
    }
}

/// Application state.
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    state: ReactiveState,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            state: ReactiveState::new(),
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
        let Some(ref mut atlas) = self.glyph_atlas else {
            return Ok(());
        };

        // Use logical size for layout - compositor will scale to physical
        let (w, h) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Read reactive state
        let is_dark = self.state.dark_mode.get();
        let counter = self.state.counter.get();
        let counter_doubled = self.state.counter_doubled.get();
        let temperature = self.state.temperature.get();
        let temp_status = self.state.temp_status.get();

        // Theme colors
        let (bg_color, card_color, text_color, muted_color) = if is_dark {
            (
                Color::new(0.06, 0.06, 0.09, 1.0),
                Color::new(0.12, 0.12, 0.16, 1.0),
                [0.95, 0.95, 0.97, 1.0],
                [0.55, 0.55, 0.6, 1.0],
            )
        } else {
            (
                Color::new(0.94, 0.94, 0.96, 1.0),
                Color::new(1.0, 1.0, 1.0, 1.0),
                [0.1, 0.1, 0.12, 1.0],
                [0.5, 0.5, 0.55, 1.0],
            )
        };

        // Layout constants
        let margin = 32.0;
        let card_gap = 20.0;
        let card_width = (w - margin * 2.0 - card_gap * 2.0) / 3.0;
        let card_height = 180.0;
        let card_y = (h - card_height) / 2.0;

        let mut quads = Vec::new();
        let mut text_instances = Vec::new();

        // === Card 1: Counter ===
        let card1_x = margin;
        quads.push(
            Quad::new()
                .at(card1_x, card_y)
                .size(card_width, card_height)
                .color(card_color)
                .corner_radius(16.0)
                .shadow(
                    20.0,
                    Color::new(0.0, 0.0, 0.0, if is_dark { 0.5 } else { 0.12 }),
                    [0.0, 4.0],
                ),
        );

        // Counter label
        let label = self.text_renderer.create_buffer("COUNTER", 11.0, 16.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &label,
            atlas,
            &gpu.queue,
            [card1_x + 24.0, card_y + 24.0],
            muted_color,
        ));

        // Counter value (large)
        let value = self
            .text_renderer
            .create_buffer(&format!("{}", counter), 64.0, 72.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &value,
            atlas,
            &gpu.queue,
            [card1_x + 24.0, card_y + 50.0],
            text_color,
        ));

        // Doubled value
        let doubled = self
            .text_renderer
            .create_buffer(&format!("x2 = {}", counter_doubled), 16.0, 22.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &doubled,
            atlas,
            &gpu.queue,
            [card1_x + 24.0, card_y + 130.0],
            [0.4, 0.65, 1.0, 1.0],
        ));

        // Hint
        let hint = self.text_renderer.create_buffer("Up / Down", 12.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &hint,
            atlas,
            &gpu.queue,
            [card1_x + 24.0, card_y + 155.0],
            muted_color,
        ));

        // === Card 2: Temperature ===
        let card2_x = margin + card_width + card_gap;
        quads.push(
            Quad::new()
                .at(card2_x, card_y)
                .size(card_width, card_height)
                .color(card_color)
                .corner_radius(16.0)
                .shadow(
                    20.0,
                    Color::new(0.0, 0.0, 0.0, if is_dark { 0.5 } else { 0.12 }),
                    [0.0, 4.0],
                ),
        );

        // Temp label
        let label = self.text_renderer.create_buffer("TEMPERATURE", 11.0, 16.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &label,
            atlas,
            &gpu.queue,
            [card2_x + 24.0, card_y + 24.0],
            muted_color,
        ));

        // Temp value
        let value = self
            .text_renderer
            .create_buffer(&format!("{:.0}°C", temperature), 64.0, 72.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &value,
            atlas,
            &gpu.queue,
            [card2_x + 24.0, card_y + 50.0],
            text_color,
        ));

        // Status (computed)
        let status_color = match temp_status.as_str() {
            "Freezing" => [0.4, 0.7, 1.0, 1.0],
            "Cold" => [0.5, 0.8, 0.9, 1.0],
            "Comfortable" => [0.4, 0.85, 0.5, 1.0],
            "Warm" => [1.0, 0.7, 0.3, 1.0],
            _ => [1.0, 0.4, 0.3, 1.0],
        };
        let status = self.text_renderer.create_buffer(&temp_status, 16.0, 22.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &status,
            atlas,
            &gpu.queue,
            [card2_x + 24.0, card_y + 130.0],
            status_color,
        ));

        // Hint
        let hint = self.text_renderer.create_buffer("Left / Right", 12.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &hint,
            atlas,
            &gpu.queue,
            [card2_x + 24.0, card_y + 155.0],
            muted_color,
        ));

        // === Card 3: Theme ===
        let card3_x = margin + (card_width + card_gap) * 2.0;
        quads.push(
            Quad::new()
                .at(card3_x, card_y)
                .size(card_width, card_height)
                .color(card_color)
                .corner_radius(16.0)
                .shadow(
                    20.0,
                    Color::new(0.0, 0.0, 0.0, if is_dark { 0.5 } else { 0.12 }),
                    [0.0, 4.0],
                ),
        );

        // Theme label
        let label = self.text_renderer.create_buffer("THEME", 11.0, 16.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &label,
            atlas,
            &gpu.queue,
            [card3_x + 24.0, card_y + 24.0],
            muted_color,
        ));

        // Theme icon/indicator
        let indicator_size = 48.0;
        let indicator_x = card3_x + 24.0;
        let indicator_y = card_y + 60.0;
        quads.push(
            Quad::new()
                .at(indicator_x, indicator_y)
                .size(indicator_size, indicator_size)
                .color(if is_dark {
                    Color::new(0.2, 0.2, 0.35, 1.0)
                } else {
                    Color::new(1.0, 0.85, 0.3, 1.0)
                })
                .corner_radius(24.0),
        );

        // Theme name
        let theme_text = if is_dark { "Dark" } else { "Light" };
        let name = self.text_renderer.create_buffer(theme_text, 28.0, 36.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &name,
            atlas,
            &gpu.queue,
            [indicator_x + indicator_size + 16.0, indicator_y + 8.0],
            text_color,
        ));

        // Hint
        let hint = self.text_renderer.create_buffer("Space", 12.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &hint,
            atlas,
            &gpu.queue,
            [card3_x + 24.0, card_y + 155.0],
            muted_color,
        ));

        // === Title at top ===
        let title = self
            .text_renderer
            .create_buffer("Reactive State Demo", 28.0, 36.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &title,
            atlas,
            &gpu.queue,
            [margin, margin],
            text_color,
        ));

        // === Footer ===
        let footer = self.text_renderer.create_buffer(
            "Signal + Computed values update the UI reactively  |  R: Reset  Q: Quit",
            13.0,
            18.0,
        );
        text_instances.extend(self.text_renderer.prepare_buffer(
            &footer,
            atlas,
            &gpu.queue,
            [margin, h - margin - 14.0],
            muted_color,
        ));

        // === Render ===
        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Render quads using the unified RenderRequest API
        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color: wgpu::Color {
                        r: bg_color.r as f64,
                        g: bg_color.g as f64,
                        b: bg_color.b as f64,
                        a: 1.0,
                    },
                    time,
                    damage: None,
                    texture: None,
                    backdrop: None,
                cursor: None,
                },
            )
            .expect("render failed");

        // Render text on top
        compositor
            .render_text(
                &mut encoder,
                &gpu.device,
                &gpu.queue,
                &view,
                atlas.texture_view(),
                &gpu.text_instance_buffer,
                &text_instances,
                None,
            )
            .expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Reactive State Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(960, 400));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Create compositor with pre-warmed pipelines (modern API)
        let compositor = Compositor::new(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
            scale_factor,
        )
        .expect("Failed to create compositor");

        // Set scale factor on text renderer for HiDPI
        self.text_renderer.set_scale_factor(scale_factor);

        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.start_time = Instant::now();

        println!("Lumina Reactive State UI Demo");
        println!("==============================");
        println!("Up/Down    - Adjust counter");
        println!("Left/Right - Adjust temperature");
        println!("Space      - Toggle dark/light mode");
        println!("R          - Reset all values");
        println!("Q/Escape   - Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.state.counter.update(|v| *v += 1);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.state.counter.update(|v| *v -= 1);
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            self.state.temperature.update(|v| *v += 1.0);
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft) => {
                            self.state.temperature.update(|v| *v -= 1.0);
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.state.dark_mode.update(|v| *v = !*v);
                        }
                        PhysicalKey::Code(KeyCode::KeyR) => {
                            self.state.reset();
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
                if let Err(e) = self.render() {
                    eprintln!("Render error: {e}");
                }
                if let Some(ref window) = self.window {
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
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
