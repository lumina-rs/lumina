//! Backdrop blur effect demonstration.
//!
//! This example demonstrates Lumina's real-time background blur and
//! compositing effects. It renders a colorful animated background, then
//! applies a Gaussian blur and overlays translucent panels.
//!
//! Controls:
//! - Space: Toggle blur on/off
//! - Up/Down: Adjust blur strength
//! - F12: Toggle visual inspector
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::{BackdropConfig, Compositor};

#[cfg(feature = "dev-tools")]
use lumina::{
    AlignItems, Color, Dimension, FlexDirection, Inspector, JustifyContent, Key, Position, View,
    ViewTree,
};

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
            present_mode: wgpu::PresentMode::AutoVsync,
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
    compositor: Compositor,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    blur_sigma: f32,
    // Inspector support
    #[cfg(feature = "dev-tools")]
    inspector: Inspector,
    #[cfg(feature = "dev-tools")]
    view_tree: Option<ViewTree>,
    mouse_pos: (f32, f32),
}

impl BackdropApp {
    fn new() -> Self {
        let mut compositor = Compositor::new();
        compositor.set_backdrop_config(BackdropConfig {
            blur_sigma: 16.0,
            downsample_factor: 0.5,
            tint: [1.0, 1.0, 1.0, 0.9],
        });

        Self {
            window: None,
            gpu: None,
            compositor,
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            blur_sigma: 16.0,
            #[cfg(feature = "dev-tools")]
            inspector: Inspector::new(),
            #[cfg(feature = "dev-tools")]
            view_tree: None,
            mouse_pos: (0.0, 0.0),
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

        instances.push(QuadInstance {
            position: [x, y],
            size: [120.0, 80.0],
            color: [r, g, b, 1.0],
            radii: [16.0, 16.0, 16.0, 16.0],
            border_width: 0.0,
            border_color: [0.0, 0.0, 0.0, 0.0],
            shadow_softness: 8.0,
            shadow_color: [0.0, 0.0, 0.0, 0.4],
            shadow_offset: [4.0, 4.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        });
    }

    // Add some larger shapes orbiting the center
    for i in 0..10 {
        let angle = i as f32 * std::f32::consts::TAU / 10.0 + time * 0.3;
        let radius = 200.0;
        let x = width / 2.0 + angle.cos() * radius - 75.0;
        let y = height / 2.0 + angle.sin() * radius - 50.0;

        instances.push(QuadInstance {
            position: [x, y],
            size: [150.0, 100.0],
            color: [0.2, 0.5, 0.9, 0.9],
            radii: [20.0, 20.0, 20.0, 20.0],
            border_width: 2.0,
            border_color: [0.4, 0.7, 1.0, 1.0],
            shadow_softness: 12.0,
            shadow_color: [0.0, 0.0, 0.0, 0.5],
            shadow_offset: [6.0, 6.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        });
    }

    instances
}

/// Creates the panel overlays (foreground).
fn create_foreground_panels(width: f32, height: f32, time: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(5);

    // Central panel
    let panel_width = 400.0;
    let panel_height = 300.0;
    let x = (width - panel_width) / 2.0;
    let y = (height - panel_height) / 2.0;

    instances.push(QuadInstance {
        position: [x, y],
        size: [panel_width, panel_height],
        color: [1.0, 1.0, 1.0, 0.15],
        radii: [24.0, 24.0, 24.0, 24.0],
        border_width: 1.0,
        border_color: [1.0, 1.0, 1.0, 0.3],
        shadow_softness: 0.0,
        shadow_color: [0.0, 0.0, 0.0, 0.0],
        shadow_offset: [0.0, 0.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    // Inner content indicators
    for i in 0..3 {
        let inner_y = y + 40.0 + i as f32 * 80.0;
        instances.push(QuadInstance {
            position: [x + 30.0, inner_y],
            size: [panel_width - 60.0, 60.0],
            color: [1.0, 1.0, 1.0, 0.1],
            radii: [12.0, 12.0, 12.0, 12.0],
            border_width: 0.0,
            border_color: [0.0, 0.0, 0.0, 0.0],
            shadow_softness: 0.0,
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_offset: [0.0, 0.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        });
    }

    // Floating indicator
    let pulse = (time * 3.0).sin() * 0.1 + 0.9;
    instances.push(QuadInstance {
        position: [width - 120.0, 20.0],
        size: [100.0, 40.0],
        color: [0.2, 0.8, 0.4, pulse],
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 2.0,
        border_color: [0.4, 1.0, 0.6, 1.0],
        shadow_softness: 4.0,
        shadow_color: [0.0, 0.0, 0.0, 0.3],
        shadow_offset: [2.0, 2.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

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

/// Creates a ViewTree representing the foreground panels for inspector hit-testing.
///
/// This uses proper flexbox layout instead of margin-based positioning hacks.
/// The root centers its content, and the central panel uses column layout with
/// gap for spacing between inner panels.
///
/// The status indicator uses absolute positioning to place it in the top-right
/// corner without affecting the layout of other elements.
#[cfg(feature = "dev-tools")]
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

        // Initialize compositor with GPU resources and set scale factor for HiDPI
        self.compositor.initialize(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
        );
        self.compositor.set_scale_factor(scale_factor);

        // Initialize ViewTree for inspector
        #[cfg(feature = "dev-tools")]
        {
            let (w, h) = (
                size.width as f32 / scale_factor,
                size.height as f32 / scale_factor,
            );
            self.view_tree = Some(create_panel_view_tree(w, h));
        }

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("Lumina Backdrop Blur Demo");
        println!("=========================");
        println!("Controls:");
        println!("  Space: Toggle blur on/off");
        println!("  Up/Down: Adjust blur strength (sigma)");
        #[cfg(feature = "dev-tools")]
        println!("  F12: Toggle visual inspector");
        println!("  Q/Escape: Quit");
        println!();
        println!("Blur sigma: {:.1}", self.blur_sigma);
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
                            if self.inspector.handle_key(key) {
                                // Key was consumed by inspector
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
                            let enabled = !self.compositor.backdrop_enabled();
                            self.compositor.set_backdrop_enabled(enabled);
                            println!(
                                "Backdrop blur: {}",
                                if enabled { "ENABLED" } else { "DISABLED" }
                            );
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.blur_sigma = (self.blur_sigma + 2.0).min(50.0);
                            let mut config = *self.compositor.backdrop_config();
                            config.blur_sigma = self.blur_sigma;
                            self.compositor.set_backdrop_config(config);
                            println!("Blur sigma: {:.1}", self.blur_sigma);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.blur_sigma = (self.blur_sigma - 2.0).max(1.0);
                            let mut config = *self.compositor.backdrop_config();
                            config.blur_sigma = self.blur_sigma;
                            self.compositor.set_backdrop_config(config);
                            println!("Blur sigma: {:.1}", self.blur_sigma);
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Convert to logical coordinates
                let (x, y) = self.compositor.to_logical(position.x as f32, position.y as f32);
                self.mouse_pos = (x, y);

                // Update inspector hover
                #[cfg(feature = "dev-tools")]
                if let Some(view_tree) = &self.view_tree {
                    self.inspector.update_hover(x, y, view_tree);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state.is_pressed() && button == winit::event::MouseButton::Left {
                    // Handle inspector click
                    #[cfg(feature = "dev-tools")]
                    if self.inspector.is_enabled() {
                        if let Some(view_tree) = &self.view_tree {
                            self.inspector.handle_click(view_tree);
                        }
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);

                    // Rebuild ViewTree on resize
                    #[cfg(feature = "dev-tools")]
                    {
                        let (w, h) = self.compositor.logical_size();
                        self.view_tree = Some(create_panel_view_tree(w, h));
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                let Some(gpu) = &mut self.gpu else {
                    return;
                };

                let time = self.start_time.elapsed().as_secs_f32();
                // Use logical size for layout - compositor will scale to physical
                let (width, height) = self.compositor.logical_size();

                // Create instances in logical coordinates
                let background = create_background_instances(width, height, time);
                let foreground = create_foreground_panels(width, height, time);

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

                if self.compositor.backdrop_enabled() && self.compositor.is_initialized() {
                    // Multi-pass rendering with blur
                    self.compositor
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
                        )
                        .expect("render_with_backdrop failed");
                } else {
                    // Single-pass rendering (no backdrop blur)
                    let all_instances: Vec<_> = background
                        .into_iter()
                        .chain(foreground.into_iter())
                        .collect();
                    self.compositor
                        .render(
                            &mut encoder,
                            &gpu.queue,
                            &view,
                            &gpu.sdf_pipeline,
                            &gpu.instance_buffer,
                            &all_instances,
                            clear_color,
                            time,
                            None,
                        )
                        .expect("render failed");
                }

                // Render inspector overlay if enabled
                #[cfg(feature = "dev-tools")]
                if self.inspector.is_enabled() {
                    if let Some(view_tree) = &self.view_tree {
                        let inspector_quads = self.inspector.render(view_tree);
                        if !inspector_quads.is_empty() {
                            gpu.ensure_capacity(inspector_quads.len());
                            self.compositor
                                .render_overlay(
                                    &mut encoder,
                                    &gpu.queue,
                                    &view,
                                    &gpu.sdf_pipeline,
                                    &gpu.instance_buffer,
                                    &inspector_quads,
                                    time,
                                    None,
                                )
                                .expect("inspector overlay render failed");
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
                    println!(
                        "FPS: {:.1} | Backdrop blur: {}",
                        self.avg_fps(),
                        self.compositor.backdrop_enabled()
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
