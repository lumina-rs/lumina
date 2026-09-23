//! Complete Application Demo - Task Manager
//!
//! This example demonstrates building a real application UI using Lumina:
//!
//! - **View/Style API**: Declarative UI construction
//! - **ViewTree**: Automatic layout computation via Taffy (flexbox)
//! - **Compositor**: Multi-pass rendering with HiDPI support
//! - **Reactive State**: Signal/Computed for data binding
//! - **Integrated Text**: Text as part of the View tree
//! - **Mouse Interaction**: Buttons with hover states
//!
//! ## Architecture Overview
//!
//! 1. **State Layer**: Signals hold application data, Computed derives values
//! 2. **View Layer**: `build_ui()` creates a View tree from current state
//! 3. **Layout Layer**: ViewTree computes positions with text measurement
//! 4. **Render Layer**: Compositor renders quads and text in a single pass
//!
//! ## Key API Patterns
//!
//! ```ignore
//! // 1. Build declarative UI with text content
//! let ui = View::new()
//!     .text("Task Manager")
//!     .text_tier(TextTier::Title)
//!     .text_color(theme.text);
//!
//! // 2. Compute layout with text measurement
//! let mut tree = ViewTree::new(ui)?;
//! tree.compute_layout_with_text(w, h, compositor.text_renderer_mut().unwrap())?;
//!
//! // 3. Generate quads and text
//! let quads = tree.generate_quads();
//! let text = tree.generate_positioned_text();
//!
//! // 4. Queue and render
//! compositor.queue_positioned_text(text.to_vec());
//! compositor.render(..., &quads, ...)?;
//! ```
//!
//! Controls:
//! - Click tasks to toggle completion
//! - Press 1-4 to toggle specific tasks
//! - Press A to add a task, D to delete
//! - Press T to toggle theme
//! - Press Q/Escape to quit

use std::sync::Arc;

use web_time::Instant;

use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::{Compositor, CompositorBuilder, RenderRequest};
use lumina::{
    AlignItems, Color, Computed, DecideInputs, FramePacer, JustifyContent, Pace, Radius, Signal,
    Space, TextTier, View, ViewTree,
};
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
        Self {
            id,
            title: title.to_string(),
            completed: false,
        }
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

        Self {
            tasks,
            dark_mode,
            next_id,
            completed_count,
            total_count,
        }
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
        self.tasks.update(|tasks| {
            tasks.pop();
        });
    }

    fn toggle_theme(&self) {
        self.dark_mode.update(|v| *v = !*v);
    }
}

// ============================================================================
// Theme
// ============================================================================

#[derive(Clone)]
struct Theme {
    bg: Color,
    card: Color,
    card_hover: Color,
    text: Color,
    text_dim: Color,
    accent: Color,
    success: Color,
    border: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.07, 0.07, 0.10, 1.0),
            card: Color::srgba(0.12, 0.12, 0.16, 1.0),
            card_hover: Color::srgba(0.15, 0.15, 0.19, 1.0),
            text: Color::srgba(0.95, 0.95, 0.97, 1.0),
            text_dim: Color::srgba(0.55, 0.55, 0.62, 1.0),
            accent: Color::srgba(0.35, 0.55, 0.95, 1.0),
            success: Color::srgba(0.30, 0.75, 0.45, 1.0),
            border: Color::srgba(0.25, 0.25, 0.30, 1.0),
        }
    }

    fn light() -> Self {
        Self {
            bg: Color::srgba(0.96, 0.96, 0.98, 1.0),
            card: Color::srgba(1.0, 1.0, 1.0, 1.0),
            card_hover: Color::srgba(0.97, 0.97, 0.99, 1.0),
            text: Color::srgba(0.10, 0.10, 0.12, 1.0),
            text_dim: Color::srgba(0.50, 0.50, 0.55, 1.0),
            accent: Color::srgba(0.25, 0.45, 0.85, 1.0),
            success: Color::srgba(0.20, 0.65, 0.35, 1.0),
            border: Color::srgba(0.82, 0.82, 0.85, 1.0),
        }
    }
}

// ============================================================================
// Layout Constants
// ============================================================================

// Measures, not steps: the button hit areas are rebuilt from these by hand,
// so the layout must use exactly the same numbers.
const PADDING: f32 = 24.0;
const HEADER_H: f32 = 60.0;
const CARD_H: f32 = 64.0;
const CARD_GAP: f32 = 12.0;
const CHECKBOX_SIZE: f32 = 20.0;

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
// View Builders
// ============================================================================

/// Builds the header view with title, progress, and theme button.
fn build_header(theme: &Theme, w: f32, progress: &str, button_label: &str) -> View {
    View::new()
        .with_style(|s| {
            s.width(w)
                .height(HEADER_H)
                .background(theme.card)
                .row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding_vh(Space::Px(0.0), Space::Px(PADDING))
                .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.15), [0.0, 2.0])
        })
        // Title
        .child(
            View::new()
                .text("Task Manager")
                .text_tier(TextTier::Title)
                .text_color(theme.text),
        )
        // Right side: progress + button
        .child(
            View::new()
                .with_style(|s| s.row().align(AlignItems::Center).gap(Space::Lg))
                // Progress indicator
                .child(
                    View::new()
                        .text(progress)
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_dim),
                )
                // Theme button
                .child(
                    View::new()
                        .with_style(|s| {
                            s.width(70.0)
                                .height(30.0)
                                .background(theme.accent)
                                .corner_radius(Radius::Md)
                                .center()
                        })
                        .child(
                            View::new()
                                .text(button_label)
                                .text_tier(TextTier::Control)
                                .text_color(Color::WHITE),
                        ),
                ),
        )
}

/// Builds a checkbox view.
fn build_checkbox(theme: &Theme, checked: bool) -> View {
    let mut checkbox = View::new().with_style(|s| {
        let style = s
            .size(CHECKBOX_SIZE, CHECKBOX_SIZE)
            .corner_radius(Radius::Md)
            .margin_edges(0.0, 0.0, 0.0, 16.0)
            .center();

        if checked {
            style.background(theme.success)
        } else {
            style.background(theme.bg).border(2.0, theme.border)
        }
    });

    // Checkmark (inner square)
    if checked {
        checkbox = checkbox.child(View::new().with_style(|s| {
            s.size(10.0, 10.0)
                .background(Color::WHITE)
                .corner_radius(Radius::Sm)
        }));
    }

    checkbox
}

/// Builds a task card view with title and status.
fn build_task_card(theme: &Theme, w: f32, task: &Task, is_hovered: bool) -> View {
    let bg = if is_hovered {
        theme.card_hover
    } else {
        theme.card
    };
    let shadow_size = if is_hovered { 12.0 } else { 6.0 };
    let shadow_offset = if is_hovered { 4.0 } else { 2.0 };

    let title_color = if task.completed {
        theme.text_dim
    } else {
        theme.text
    };

    let status = if task.completed {
        "Completed"
    } else {
        "Pending"
    };

    View::new()
        .with_style(|s| {
            let mut style = s
                .width(w - PADDING * 2.0)
                .height(CARD_H)
                .background(bg)
                .corner_radius(Radius::Xl)
                .row()
                .gap(Space::Lg)
                .align(AlignItems::Center)
                .shadow(
                    shadow_size,
                    Color::srgba(0.0, 0.0, 0.0, 0.12),
                    [0.0, shadow_offset],
                );

            if task.completed {
                style = style.border(2.0, theme.success);
            }
            style
        })
        // Checkbox
        .child(build_checkbox(theme, task.completed))
        // Text content (title + status in a column)
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Sm))
                .child(
                    View::new()
                        .text(&task.title)
                        .text_tier(TextTier::Subheading)
                        .text_color(title_color),
                )
                .child(
                    View::new()
                        .text(status)
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_dim),
                ),
        )
}

/// Builds the content area with task cards.
fn build_content(theme: &Theme, w: f32, tasks: &[Task], hovered_id: Option<u32>) -> View {
    let mut content = View::new().with_style(|s| {
        s.width(w)
            .flex_grow(1.0)
            .column()
            .gap(Space::Px(CARD_GAP))
            .padding(Space::Px(PADDING))
    });

    for task in tasks {
        let is_hovered = hovered_id == Some(task.id);
        content = content.child(build_task_card(theme, w, task, is_hovered));
    }

    content
}

/// Builds the footer view with keyboard hints.
fn build_footer(theme: &Theme, w: f32) -> View {
    View::new()
        .with_style(|s| {
            s.width(w - PADDING * 2.0)
                .height(32.0)
                .margin_edges(0.0, PADDING, PADDING, PADDING)
                .align(AlignItems::Center)
        })
        .child(
            View::new()
                .text("1-4: Toggle | A: Add | D: Delete | T: Theme | Q: Quit")
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_dim),
        )
}

/// Builds the complete UI tree.
fn build_ui(
    theme: &Theme,
    w: f32,
    h: f32,
    tasks: &[Task],
    hovered_id: Option<u32>,
    progress: &str,
    button_label: &str,
) -> View {
    View::new()
        .with_style(|s| {
            s.width(w)
                .height(h)
                .column()
                .gap(Space::Px(0.0))
                .background(theme.bg)
        })
        .child(build_header(theme, w, progress, button_label))
        .child(build_content(theme, w, tasks, hovered_id))
        .child(build_footer(theme, w))
}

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

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    pacer: Option<FramePacer>,
    state: AppState,
    start_time: Instant,
    mouse_pos: (f32, f32),
    hovered_task: Option<u32>,
    buttons: Vec<Button>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            pacer: None,
            state: AppState::new(),
            start_time: Instant::now(),
            mouse_pos: (0.0, 0.0),
            hovered_task: None,
            buttons: Vec::new(),
        }
    }

    fn update_hover(&mut self) {
        let (mx, my) = self.mouse_pos;
        self.hovered_task = self
            .buttons
            .iter()
            .find(|b| b.contains(mx, my))
            .map(|b| b.id);
    }

    fn handle_click(&mut self) {
        if let Some(id) = self.hovered_task {
            self.state.toggle_task(id);
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };

        let (w, h) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Get reactive state
        let is_dark = self.state.dark_mode.get();
        let theme = if is_dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        let tasks = self.state.tasks.get();
        let completed = self.state.completed_count.get();
        let total = self.state.total_count.get();

        // Build progress and button text
        let progress = format!("{}/{} done", completed, total);
        let button_label = if is_dark { "Light" } else { "Dark" };

        // =====================================================================
        // Build UI with text integrated into the View tree
        // =====================================================================
        let ui = build_ui(
            &theme,
            w,
            h,
            &tasks,
            self.hovered_task,
            &progress,
            button_label,
        );
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        // =====================================================================
        // Layout with text measurement via compositor's TextRenderer
        // =====================================================================
        #[cfg(feature = "text")]
        {
            let text_renderer = compositor
                .text_renderer_mut()
                .expect("compositor should have text support");
            tree.compute_layout_with_text(w, h, text_renderer)
                .expect("layout computation failed");
        }
        #[cfg(not(feature = "text"))]
        tree.compute_layout(w, h)
            .expect("layout computation failed");

        let quads = tree.generate_quads();

        // Build button hit areas from layout
        self.buttons.clear();
        let content_y = HEADER_H + PADDING;
        for (i, task) in tasks.iter().enumerate() {
            let card_y = content_y + i as f32 * (CARD_H + CARD_GAP);
            if card_y + CARD_H > h - PADDING - 32.0 {
                break;
            }
            self.buttons.push(Button {
                id: task.id,
                x: PADDING,
                y: card_y,
                w: w - PADDING * 2.0,
                h: CARD_H,
            });
        }

        // =====================================================================
        // Queue positioned text - it will be rendered automatically
        // =====================================================================
        #[cfg(feature = "text")]
        compositor.queue_positioned_text(tree.generate_positioned_text(None));

        // Render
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

        // =====================================================================
        // Single render call - quads AND text rendered together
        // =====================================================================
        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest::new(
                    &mut encoder,
                    &view,
                    &quads,
                    wgpu::Color {
                        r: theme.bg.r as f64,
                        g: theme.bg.g as f64,
                        b: theme.bg.b as f64,
                        a: 1.0,
                    },
                    time,
                ),
            )
            .expect("render failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(output);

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
        // Create compositor with integrated text support
        // =====================================================================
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

        self.compositor = Some(compositor);
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.pacer = Some(FramePacer::new(Instant::now()));
        self.start_time = Instant::now();

        println!("Lumina App Demo - Task Manager");
        println!("===============================");
        println!("Scale factor: {:.1}x", scale_factor);
        println!();
        println!("This demo uses integrated View + Text API:");
        println!();
        println!("  View::new()");
        println!("      .text(\"Task Manager\")");
        println!("      .text_tier(TextTier::Title)");
        println!("      .text_color(theme.text)");
        println!();
        println!("  tree.compute_layout_with_text(w, h, text_renderer)?;");
        println!("  compositor.queue_positioned_text(&tree.generate_positioned_text());");
        println!();
        println!("Controls:");
        println!("  Click tasks to toggle completion");
        println!("  1-4: Toggle specific tasks");
        println!("  A: Add task | D: Delete last");
        println!("  T: Toggle theme | Q: Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::CursorMoved { position, .. } => {
                if let Some(ref compositor) = self.compositor {
                    self.mouse_pos = compositor.to_logical(position.x as f32, position.y as f32);
                    self.update_hover();
                }
            }

            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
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
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }

            WindowEvent::RedrawRequested => {
                let result = self.render();
                if let Some(pacer) = self.pacer.as_mut() {
                    pacer.observe_frame_result(&result, now);
                }
                if let Err(e) = &result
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
        // Input-driven task manager: no continuous animation, so the pacer
        // sleeps until an event (or a hidden-window probe) needs a frame.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: false,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
