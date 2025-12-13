//! Complete Application Demo - Task Manager
//!
//! This example demonstrates a real application UI using Lumina's features:
//!
//! - **HiDPI Support**: Automatic scaling via `set_scale_factor()`
//! - **Logical Coordinates**: All layout uses logical pixels (24.0 = 24px on any display)
//! - **Text Rendering**: TextRenderer with GlyphAtlas
//! - **Reactive State**: Signal/Computed for data binding
//! - **Mouse Interaction**: Buttons with hover states
//!
//! ## Key API Patterns Demonstrated
//!
//! ```ignore
//! // 1. Setup: Set scale factor once on both compositor and text_renderer
//! compositor.set_scale_factor(window.scale_factor() as f32);
//! text_renderer.set_scale_factor(window.scale_factor() as f32);
//!
//! // 2. Layout: Use compositor.logical_size() for viewport
//! let (w, h) = compositor.logical_size();  // No manual division!
//!
//! // 3. Mouse: Use compositor.to_logical() for hit testing
//! let (mx, my) = compositor.to_logical(physical_x, physical_y);
//!
//! // 4. Render: Pass logical coordinates - compositor handles scaling
//! compositor.render_simple(..., &quads, ...);  // quads in logical pixels
//! compositor.render_text(..., &text_instances, ...);  // auto-scaled
//! ```
//!
//! Controls:
//! - Click tasks to toggle completion
//! - Press 1-4 to toggle specific tasks
//! - Press A to add a task, D to delete
//! - Press T to toggle theme
//! - Press Q/Escape to quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::{QuadInstance, TextInstance};
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::text::{GlyphAtlas, TextRenderer};
use lumina::{Computed, Signal};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Data Model
// ============================================================================

#[derive(Clone, PartialEq)]
struct Task {
    id: u32,
    title: String,
    completed: bool,
}

impl Task {
    fn new(id: u32, title: &str) -> Self {
        Self { id, title: title.to_string(), completed: false }
    }
}

// ============================================================================
// Reactive State
// ============================================================================

struct AppState {
    tasks: Signal<Vec<Task>>,
    dark_mode: Signal<bool>,
    next_id: Signal<u32>,
    completed_count: Computed<usize>,
    total_count: Computed<usize>,
}

impl AppState {
    fn new() -> Self {
        let tasks = Signal::new(vec![
            Task::new(1, "Learn Lumina's HiDPI API"),
            Task::new(2, "Build responsive layouts"),
            Task::new(3, "Add reactive state"),
            Task::new(4, "Ship the app"),
        ]);
        let dark_mode = Signal::new(true);
        let next_id = Signal::new(5);

        let completed_count = Computed::new({
            let tasks = tasks.clone();
            move || tasks.get().iter().filter(|t| t.completed).count()
        });

        let total_count = Computed::new({
            let tasks = tasks.clone();
            move || tasks.get().len()
        });

        Self { tasks, dark_mode, next_id, completed_count, total_count }
    }

    fn toggle_task(&self, id: u32) {
        self.tasks.update(|tasks| {
            if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
                t.completed = !t.completed;
            }
        });
    }

    fn add_task(&self, title: &str) {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        self.tasks.update(|tasks| tasks.push(Task::new(id, title)));
    }

    fn delete_last(&self) {
        self.tasks.update(|tasks| { tasks.pop(); });
    }

    fn toggle_theme(&self) {
        self.dark_mode.update(|v| *v = !*v);
    }
}

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: [f32; 4],
    card: [f32; 4],
    text: [f32; 4],
    text_dim: [f32; 4],
    accent: [f32; 4],
    success: [f32; 4],
    border: [f32; 4],
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: [0.07, 0.07, 0.10, 1.0],
            card: [0.12, 0.12, 0.16, 1.0],
            text: [0.95, 0.95, 0.97, 1.0],
            text_dim: [0.55, 0.55, 0.62, 1.0],
            accent: [0.35, 0.55, 0.95, 1.0],
            success: [0.30, 0.75, 0.45, 1.0],
            border: [0.25, 0.25, 0.30, 1.0],
        }
    }

    fn light() -> Self {
        Self {
            bg: [0.96, 0.96, 0.98, 1.0],
            card: [1.0, 1.0, 1.0, 1.0],
            text: [0.10, 0.10, 0.12, 1.0],
            text_dim: [0.50, 0.50, 0.55, 1.0],
            accent: [0.25, 0.45, 0.85, 1.0],
            success: [0.20, 0.65, 0.35, 1.0],
            border: [0.82, 0.82, 0.85, 1.0],
        }
    }
}

// ============================================================================
// Button Hit Area
// ============================================================================

struct Button {
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Button {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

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
    text_buffer: wgpu::Buffer,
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
        let format = caps.formats.iter().find(|f| f.is_srgb()).copied()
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

        let quad_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Quad Buffer"),
            size: (1024 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let text_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Buffer"),
            size: (4096 * std::mem::size_of::<TextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self { device, queue, surface, surface_config, sdf_pipeline, quad_buffer, text_buffer })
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
    compositor: Compositor,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    state: AppState,
    start_time: Instant,
    mouse_pos: (f32, f32),  // Logical coordinates
    hovered_task: Option<u32>,
    buttons: Vec<Button>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: Compositor::new(),
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            state: AppState::new(),
            start_time: Instant::now(),
            mouse_pos: (0.0, 0.0),
            hovered_task: None,
            buttons: Vec::new(),
        }
    }

    fn update_hover(&mut self) {
        let (mx, my) = self.mouse_pos;
        self.hovered_task = self.buttons.iter()
            .find(|b| b.contains(mx, my))
            .map(|b| b.id);
    }

    fn handle_click(&mut self) {
        if let Some(id) = self.hovered_task {
            self.state.toggle_task(id);
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else { return Ok(()); };
        let Some(ref mut atlas) = self.glyph_atlas else { return Ok(()); };

        // =====================================================================
        // KEY API: Use compositor.logical_size() - no manual division!
        // =====================================================================
        let (w, h) = self.compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Get reactive state
        let is_dark = self.state.dark_mode.get();
        let theme = if is_dark { Theme::dark() } else { Theme::light() };
        let tasks = self.state.tasks.get();
        let completed = self.state.completed_count.get();
        let total = self.state.total_count.get();

        let mut quads = Vec::new();
        let mut text = Vec::new();
        self.buttons.clear();

        // Layout constants - all in logical pixels!
        let padding = 24.0;
        let header_h = 60.0;
        let card_h = 64.0;
        let card_gap = 12.0;

        // Header background
        quads.push(QuadInstance {
            position: [0.0, 0.0],
            size: [w, header_h],
            color: theme.card,
            shadow_softness: 4.0,
            shadow_color: [0.0, 0.0, 0.0, 0.15],
            shadow_offset: [0.0, 2.0],
            ..QuadInstance::new()
        });

        // Title
        let title_buf = self.text_renderer.create_buffer("Task Manager", 24.0, 32.0);
        text.extend(self.text_renderer.prepare_buffer(
            &title_buf, atlas, &gpu.queue,
            [padding, (header_h - 24.0) / 2.0],
            theme.text,
        ));

        // Progress indicator
        let progress_text = format!("{}/{} done", completed, total);
        let progress_buf = self.text_renderer.create_buffer(&progress_text, 14.0, 20.0);
        text.extend(self.text_renderer.prepare_buffer(
            &progress_buf, atlas, &gpu.queue,
            [w - padding - 100.0, (header_h - 14.0) / 2.0],
            theme.text_dim,
        ));

        // Theme toggle button
        let theme_btn_w = 70.0;
        let theme_btn_x = w - padding - 180.0;
        quads.push(QuadInstance {
            position: [theme_btn_x, 15.0],
            size: [theme_btn_w, 30.0],
            color: theme.accent,
            radii: [6.0; 4],
            ..QuadInstance::new()
        });
        let label = if is_dark { "Light" } else { "Dark" };
        let btn_buf = self.text_renderer.create_buffer(label, 12.0, 16.0);
        text.extend(self.text_renderer.prepare_buffer(
            &btn_buf, atlas, &gpu.queue,
            [theme_btn_x + 18.0, 22.0],
            [1.0, 1.0, 1.0, 1.0],
        ));

        // Task cards
        let content_y = header_h + padding;
        for (i, task) in tasks.iter().enumerate() {
            let card_y = content_y + i as f32 * (card_h + card_gap);
            if card_y + card_h > h { break; }

            let is_hovered = self.hovered_task == Some(task.id);

            // Card background
            quads.push(QuadInstance {
                position: [padding, card_y],
                size: [w - padding * 2.0, card_h],
                color: if is_hovered {
                    [theme.card[0] + 0.03, theme.card[1] + 0.03, theme.card[2] + 0.03, 1.0]
                } else {
                    theme.card
                },
                radii: [10.0; 4],
                shadow_softness: if is_hovered { 12.0 } else { 6.0 },
                shadow_color: [0.0, 0.0, 0.0, 0.12],
                shadow_offset: [0.0, if is_hovered { 4.0 } else { 2.0 }],
                border_width: if task.completed { 2.0 } else { 0.0 },
                border_color: theme.success,
                ..QuadInstance::new()
            });

            // Register button for hit testing
            self.buttons.push(Button {
                id: task.id,
                x: padding,
                y: card_y,
                w: w - padding * 2.0,
                h: card_h,
            });

            // Checkbox
            let checkbox_x = padding + 16.0;
            let checkbox_y = card_y + (card_h - 20.0) / 2.0;
            quads.push(QuadInstance {
                position: [checkbox_x, checkbox_y],
                size: [20.0, 20.0],
                color: if task.completed { theme.success } else { theme.bg },
                radii: [5.0; 4],
                border_width: if task.completed { 0.0 } else { 2.0 },
                border_color: theme.border,
                ..QuadInstance::new()
            });

            // Checkmark (simple square)
            if task.completed {
                quads.push(QuadInstance {
                    position: [checkbox_x + 5.0, checkbox_y + 5.0],
                    size: [10.0, 10.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    radii: [2.0; 4],
                    ..QuadInstance::new()
                });
            }

            // Task title
            let title_color = if task.completed { theme.text_dim } else { theme.text };
            let task_buf = self.text_renderer.create_buffer(&task.title, 16.0, 22.0);
            text.extend(self.text_renderer.prepare_buffer(
                &task_buf, atlas, &gpu.queue,
                [checkbox_x + 32.0, card_y + 14.0],
                title_color,
            ));

            // Status
            let status = if task.completed { "Completed" } else { "Pending" };
            let status_buf = self.text_renderer.create_buffer(status, 12.0, 16.0);
            text.extend(self.text_renderer.prepare_buffer(
                &status_buf, atlas, &gpu.queue,
                [checkbox_x + 32.0, card_y + 38.0],
                theme.text_dim,
            ));
        }

        // Footer with keyboard hints
        let footer = "1-4: Toggle | A: Add | D: Delete | T: Theme | Q: Quit";
        let footer_buf = self.text_renderer.create_buffer(footer, 11.0, 16.0);
        text.extend(self.text_renderer.prepare_buffer(
            &footer_buf, atlas, &gpu.queue,
            [padding, h - 24.0],
            theme.text_dim,
        ));

        // Render
        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });

        // =====================================================================
        // KEY API: render_simple takes logical coordinates - scaling is automatic
        // =====================================================================
        self.compositor.render_simple(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.quad_buffer,
            &quads,
            wgpu::Color { r: theme.bg[0] as f64, g: theme.bg[1] as f64, b: theme.bg[2] as f64, a: 1.0 },
            time,
            None, // texture bind group
        ).expect("render_simple failed");

        // =====================================================================
        // KEY API: render_text also takes logical coordinates
        // =====================================================================
        self.compositor.render_text(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &view,
            atlas.texture_view(),
            &gpu.text_buffer,
            &text,
        ).expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina App Demo - Task Manager")
            .with_inner_size(winit::dpi::LogicalSize::new(800, 600));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // =====================================================================
        // KEY API: Set scale factor once on both compositor and text_renderer
        // =====================================================================
        self.compositor.initialize(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
        );
        self.compositor.set_scale_factor(scale_factor);
        self.text_renderer.set_scale_factor(scale_factor);

        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("Lumina App Demo - Task Manager");
        println!("Scale factor: {:.1}x", scale_factor);
        println!();
        println!("All coordinates are in logical pixels.");
        println!("HiDPI scaling is handled automatically.");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            // =====================================================================
            // KEY API: Use compositor.to_logical() to convert mouse coordinates
            // =====================================================================
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = self.compositor.to_logical(position.x as f32, position.y as f32);
                self.update_hover();
            }

            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                self.handle_click();
            }

            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::KeyT) => self.state.toggle_theme(),
                    PhysicalKey::Code(KeyCode::KeyA) => self.state.add_task("New task"),
                    PhysicalKey::Code(KeyCode::KeyD) => self.state.delete_last(),
                    PhysicalKey::Code(KeyCode::Digit1) => self.state.toggle_task(1),
                    PhysicalKey::Code(KeyCode::Digit2) => self.state.toggle_task(2),
                    PhysicalKey::Code(KeyCode::Digit3) => self.state.toggle_task(3),
                    PhysicalKey::Code(KeyCode::Digit4) => self.state.toggle_task(4),
                    _ => {}
                }
            }

            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);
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

// ============================================================================
// Main
// ============================================================================

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
