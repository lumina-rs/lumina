//! Backdrop blur effect demonstration.
//!
//! This example demonstrates Lumina's real-time background blur and
//! compositing effects. It renders a colorful animated background, then
//! applies a Gaussian blur and overlays translucent panels.
//!
//! **Architecture Note:** This demo shows two rendering patterns:
//! 1. **Procedural rendering** (`create_background_instances`) - Manual QuadInstance
//!    creation for animated/procedural content that can't be expressed declaratively.
//! 2. **ViewTree-first rendering** - The foreground panels use `ViewTree::generate_quads()`
//!    as the single source of truth. This is the recommended pattern for most UIs as it
//!    enables the visual inspector without maintaining parallel representations.
//!
//! Controls:
//! - Space: Toggle blur on/off
//! - Up/Down: Adjust blur strength
//! - F12: Toggle visual inspector (shows layout bounds, padding, margin)
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::{BackdropConfig, Compositor};

// ViewTree is always used for foreground rendering, inspector is optional
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Position, View, ViewTree,
};

#[cfg(feature = "dev-tools")]
use lumina::{Inspector, Key};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const FPS_SAMPLE_COUNT: usize = 120;

/// GPU state for rendering.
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
            // AutoNoVsync prefers Mailbox (low latency) with automatic fallback
            present_mode: wgpu::PresentMode::AutoNoVsync,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        let instance_capacity = 1024;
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

struct BackdropApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    blur_radius: f32,
    /// ViewTree is the single source of truth for foreground panel layout.
    /// This is used both for rendering (via generate_quads()) and for inspector hit-testing.
    view_tree: Option<ViewTree>,
    /// Inspector for debugging layout (only available with dev-tools feature)
    #[cfg(feature = "dev-tools")]
    inspector: Inspector,
    mouse_pos: (f32, f32),
}

impl BackdropApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            blur_radius: 16.0,
            view_tree: None,
            #[cfg(feature = "dev-tools")]
            inspector: Inspector::new(),
            mouse_pos: (0.0, 0.0),
        }
    }

    fn create_compositor(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        scale_factor: f32,
    ) -> Compositor {
        let mut compositor = Compositor::new(device, queue, width, height, format, scale_factor)
            .expect("Failed to create compositor");
        compositor.set_backdrop_config(BackdropConfig {
            blur_radius: 16.0,
            downsample_factor: 0.5,
            tint: [1.0, 1.0, 1.0, 0.9],
            ..Default::default()
        });
        compositor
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
}

/// Creates animated background quads.
fn create_background_instances(width: f32, height: f32, time: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(100);

    // Animated colorful rectangles as background content
    for i in 0..50 {
        let phase = i as f32 * 0.3 + time;
        let x = (phase.sin() * 0.4 + 0.5) * width - 60.0;
        let y = ((phase * 0.7).cos() * 0.4 + 0.5) * height - 40.0;

        let hue = ((i as f32 / 50.0) + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.9, 0.6);

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(120.0, 80.0)
                .color(r, g, b, 1.0)
                .corner_radii([16.0, 16.0, 16.0, 16.0])
                .shadow(8.0, [0.0, 0.0, 0.0, 0.4], [4.0, 4.0]),
        );
    }

    // Add some larger shapes orbiting the center
    for i in 0..10 {
        let angle = i as f32 * std::f32::consts::TAU / 10.0 + time * 0.3;
        let radius = 200.0;
        let x = width / 2.0 + angle.cos() * radius - 75.0;
        let y = height / 2.0 + angle.sin() * radius - 50.0;

        instances.push(
            QuadInstance::new()
                .at(x, y)
                .size(150.0, 100.0)
                .color(0.2, 0.5, 0.9, 0.9)
                .corner_radii([20.0, 20.0, 20.0, 20.0])
                .border(2.0, 0.4, 0.7, 1.0, 1.0)
                .shadow(12.0, [0.0, 0.0, 0.0, 0.5], [6.0, 6.0]),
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

/// Creates the ViewTree for foreground panels.
///
/// This is the **single source of truth** for foreground panel layout. The ViewTree:
/// 1. Defines the UI structure using proper flexbox layout
/// 2. Generates QuadInstances for rendering via `generate_quads()`
/// 3. Enables inspector hit-testing when dev-tools feature is enabled
///
/// This approach eliminates the need to maintain parallel representations
/// (manual QuadInstances + ViewTree) and ensures they stay in sync.
///
/// ## Layout Structure
/// - Root: Full viewport, centers its content
/// - Central Panel: 400x300, column layout with padding and gap
///   - 3 Inner Panels: 100% width, 60px height each
/// - Status Indicator: Absolutely positioned top-right corner
fn create_panel_view_tree(width: f32, height: f32) -> ViewTree {
    let panel_width = 400.0;
    let panel_height = 300.0;

    // Inner content panels using proper flexbox layout.
    // No margin needed - the parent's padding and gap handle all spacing.
    let inner_views: Vec<View> = (0..3)
        .map(|i| {
            View::new()
                .with_style(|mut s| {
                    s.background = Color::from_rgba(1.0, 1.0, 1.0, 0.1);
                    // Use percentage width to fill parent's content area
                    s.width = Dimension::Percent(100.0);
                    s.height = Dimension::Px(60.0);
                    s.corner_radii = [12.0, 12.0, 12.0, 12.0];
                    // No margin - gap handles inter-element spacing
                    s
                })
                .label(format!("Inner Panel {}", i + 1))
        })
        .collect();

    // Central panel uses column flexbox with padding and gap.
    // Padding creates space between the panel edge and content.
    // Gap creates space between child elements.
    let central_panel = View::new()
        .with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 1.0, 1.0, 0.15);
            s.width = Dimension::Px(panel_width);
            s.height = Dimension::Px(panel_height);
            s.corner_radii = [24.0, 24.0, 24.0, 24.0];
            s.border_width = 1.0;
            s.border_color = Color::from_rgba(1.0, 1.0, 1.0, 0.3);
            // Column layout for vertical stacking
            s.flex_direction = FlexDirection::Column;
            // Padding: 40px top/bottom, 30px left/right (matches create_foreground_panels)
            s.padding = [40.0, 30.0, 40.0, 30.0];
            // Gap between inner panels (replaces the margin-based spacing)
            s.gap = 20.0;
            s
        })
        .label("Central Panel")
        .children(inner_views);

    // Status indicator using absolute positioning.
    // Positioned in top-right corner: 20px from top, 20px from right.
    let status_indicator = View::new()
        .with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_top = Some(20.0);
            s.inset_right = Some(20.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(40.0);
            s.background = Color::from_rgba(0.2, 0.8, 0.4, 0.9);
            s.corner_radii = [8.0, 8.0, 8.0, 8.0];
            s.border_width = 2.0;
            s.border_color = Color::from_rgba(0.4, 1.0, 0.6, 1.0);
            s
        })
        .label("Status Indicator");

    // Root view centers its children using flexbox.
    // This is the proper way to center content - not margin hacks.
    let root = View::new()
        .label("Root")
        .with_style(|mut s| {
            s.width = Dimension::Px(width);
            s.height = Dimension::Px(height);
            // Center children both horizontally and vertically
            s.justify_content = JustifyContent::Center;
            s.align_items = AlignItems::Center;
            s
        })
        .child(central_panel)
        .child(status_indicator);

    let mut tree = ViewTree::new(root);
    tree.compute_layout(width, height).unwrap();
    tree
}

/// Converts winit KeyCode to lumina Key
#[cfg(feature = "dev-tools")]
fn keycode_to_key(keycode: KeyCode) -> Option<Key> {
    match keycode {
        KeyCode::F12 => Some(Key::F12),
        KeyCode::F11 => Some(Key::F11),
        KeyCode::F5 => Some(Key::F5),
        KeyCode::Escape => Some(Key::Escape),
        KeyCode::Space => Some(Key::Space),
        _ => None,
    }
}

impl ApplicationHandler for BackdropApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Backdrop Blur Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Initialize compositor with GPU resources and pre-warmed pipelines
        let compositor = Self::create_compositor(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
            scale_factor,
        );

        // Initialize ViewTree - this is the single source of truth for foreground panels.
        // Used for both rendering (via generate_quads()) and inspector hit-testing.
        let (w, h) = (
            size.width as f32 / scale_factor,
            size.height as f32 / scale_factor,
        );
        self.view_tree = Some(create_panel_view_tree(w, h));

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.start_time = Instant::now();

        println!("Lumina Backdrop Blur Demo");
        println!("=========================");
        println!("Controls:");
        println!("  Space: Toggle blur on/off");
        println!("  Up/Down: Adjust blur strength (sigma)");
        #[cfg(feature = "dev-tools")]
        {
            println!("  F12: Toggle visual inspector");
            println!("       Hover: highlight element (blue=bounds, green=padding, orange=margin)");
            println!("       Click: select element and print details to console");
        }
        println!("  Q/Escape: Quit");
        println!();
        println!("Blur radius: {:.1}", self.blur_radius);
        #[cfg(feature = "dev-tools")]
        println!("Inspector: DISABLED (press F12 to enable)");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    // Try inspector first (F12)
                    #[cfg(feature = "dev-tools")]
                    if let PhysicalKey::Code(keycode) = event.physical_key {
                        if let Some(key) = keycode_to_key(keycode) {
                            let was_enabled = self.inspector.is_enabled();
                            if self.inspector.handle_key(key) {
                                // Key was consumed by inspector
                                if self.inspector.is_enabled() != was_enabled {
                                    println!(
                                        "Inspector: {}",
                                        if self.inspector.is_enabled() {
                                            "ENABLED - hover to highlight, click to select"
                                        } else {
                                            "DISABLED"
                                        }
                                    );
                                }
                                if let Some(window) = &self.window {
                                    window.request_redraw();
                                }
                                return;
                            }
                        }
                    }

                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            if let Some(compositor) = &mut self.compositor {
                                let enabled = !compositor.backdrop_enabled();
                                compositor.set_backdrop_enabled(enabled);
                                println!(
                                    "Backdrop blur: {}",
                                    if enabled { "ENABLED" } else { "DISABLED" }
                                );
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            if let Some(compositor) = &mut self.compositor {
                                self.blur_radius = (self.blur_radius + 2.0).min(50.0);
                                let mut config = *compositor.backdrop_config();
                                config.blur_radius = self.blur_radius;
                                compositor.set_backdrop_config(config);
                                println!("Blur radius: {:.1}", self.blur_radius);
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            if let Some(compositor) = &mut self.compositor {
                                self.blur_radius = (self.blur_radius - 2.0).max(1.0);
                                let mut config = *compositor.backdrop_config();
                                config.blur_radius = self.blur_radius;
                                compositor.set_backdrop_config(config);
                                println!("Blur radius: {:.1}", self.blur_radius);
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Convert to logical coordinates
                if let Some(compositor) = &self.compositor {
                    let (x, y) = compositor.to_logical(position.x as f32, position.y as f32);
                    self.mouse_pos = (x, y);

                    // Update inspector hover
                    #[cfg(feature = "dev-tools")]
                    if let Some(view_tree) = &self.view_tree {
                        self.inspector.update_hover(x, y, view_tree);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state.is_pressed() && button == winit::event::MouseButton::Left {
                    // Handle inspector click - select element and print info
                    #[cfg(feature = "dev-tools")]
                    if self.inspector.is_enabled() {
                        if let Some(view_tree) = &self.view_tree {
                            self.inspector.handle_click(view_tree);
                            // Print element info directly (in addition to log output)
                            if let Some(data) = self.inspector.inspect_selected(view_tree) {
                                println!("--- Selected: {} ---", data.display_label);
                                println!(
                                    "  Position: ({:.0}, {:.0})  Size: {:.0}×{:.0}",
                                    data.bounds.x, data.bounds.y,
                                    data.bounds.width, data.bounds.height
                                );
                                if data.padding.iter().any(|&p| p > 0.0) {
                                    println!(
                                        "  Padding: [{:.0}, {:.0}, {:.0}, {:.0}]",
                                        data.padding[0], data.padding[1],
                                        data.padding[2], data.padding[3]
                                    );
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);

                    // Rebuild ViewTree on resize - it's the source of truth for panel layout
                    let (w, h) = compositor.logical_size();
                    self.view_tree = Some(create_panel_view_tree(w, h));
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                let Some(gpu) = &mut self.gpu else {
                    return;
                };
                let Some(compositor) = &mut self.compositor else {
                    return;
                };

                let time = self.start_time.elapsed().as_secs_f32();
                // Use logical size for layout - compositor will scale to physical
                let (width, height) = compositor.logical_size();

                // Background: Procedural animated content (manual QuadInstance creation)
                // This is the appropriate pattern for animated/procedural content.
                let background = create_background_instances(width, height, time);

                // Foreground: Static panels from ViewTree (single source of truth)
                // This is the recommended pattern for most UI - enables inspector support.
                let foreground = self
                    .view_tree
                    .as_ref()
                    .map(|tree| tree.generate_quads())
                    .unwrap_or_default();

                // Ensure buffer capacity
                let max_count = background.len().max(foreground.len());
                gpu.ensure_capacity(max_count);

                // Get surface texture
                let output = match gpu.surface.get_current_texture() {
                    Ok(tex) => tex,
                    Err(wgpu::SurfaceError::Lost) => {
                        let (pw, ph) = (gpu.surface_config.width, gpu.surface_config.height);
                        gpu.resize(pw, ph);
                        return;
                    }
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        eprintln!("Out of GPU memory!");
                        event_loop.exit();
                        return;
                    }
                    Err(e) => {
                        eprintln!("Surface error: {e}");
                        return;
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

                let clear_color = wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                };

                if compositor.backdrop_enabled() && compositor.is_initialized() {
                    // Multi-pass rendering with blur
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
                            None, // damage
                        )
                        .expect("render_with_backdrop failed");
                } else {
                    // Single-pass rendering (no backdrop blur)
                    let all_instances: Vec<_> = background
                        .into_iter()
                        .chain(foreground.into_iter())
                        .collect();
                    compositor
                        .render(
                            &mut encoder,
                            &gpu.queue,
                            &view,
                            &gpu.sdf_pipeline,
                            &gpu.instance_buffer,
                            &all_instances,
                            clear_color,
                            time,
                            None, // damage
                            None,
                        )
                        .expect("render failed");
                }

                // Render inspector overlay if enabled (includes badge and help panel)
                #[cfg(feature = "dev-tools")]
                if let Some(view_tree) = &self.view_tree {
                    // Ensure buffer has capacity for inspector quads
                    gpu.ensure_capacity(64);
                    let rendered = compositor
                        .render_inspector_overlay(
                            &mut encoder,
                            &gpu.queue,
                            &view,
                            &gpu.sdf_pipeline,
                            &gpu.instance_buffer,
                            view_tree,
                            &self.inspector,
                            time,
                        )
                        .expect("inspector overlay render failed");

                    // Log selected element info when clicked
                    if rendered > 0 {
                        if let Some(data) = self.inspector.inspect_hovered(view_tree) {
                            // The display_label now shows inferred labels!
                            // Check console output when you click on elements
                            let _ = data; // Used by handle_click -> log_node_info
                        }
                    }
                }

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
                    let backdrop_enabled = compositor.backdrop_enabled();
                    println!(
                        "FPS: {:.1} | Backdrop blur: {}",
                        self.avg_fps(),
                        backdrop_enabled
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

    let mut app = BackdropApp::new();
    event_loop.run_app(&mut app).unwrap();
}
