//! Wobbly windows effect demonstration.
//!
//! This example demonstrates the Compiz-style wobbly windows effect.
//! Drag the window content to see it wobble and settle back.
//!
//! Controls:
//! - Left-click and drag: Wobble the window
//! - Up/Down: Adjust spring stiffness
//! - Left/Right: Adjust damping
//! - R: Reset effect
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use glam::Vec2;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::effects::{
    EffectConfig, EffectId, EffectRegistry, EffectTrigger, WindowId,
};
use lumina::Rect;
use lumina_effects::{WobblyConfig, WobblyEffect};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId as WinitWindowId};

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

struct WobblyApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    effect_registry: EffectRegistry,
    start_time: Instant,
    last_frame: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    // Drag state
    dragging: bool,
    last_mouse_pos: Vec2,
    last_mouse_time: Instant,
    // Effect parameters (for live tuning)
    spring_k: f32,
    damping: f32,
    // Window bounds
    window_bounds: Rect,
}

impl WobblyApp {
    fn new() -> Self {
        let mut effect_registry = EffectRegistry::new();

        // Configure wobbly effect
        let spring_k = 8.0;
        let damping = 4.0;

        // Register effect factory
        effect_registry.register_effect(move || {
            Box::new(WobblyEffect::new(WobblyConfig {
                spring_k,
                damping,
                ..Default::default()
            }))
        });

        // Enable the wobbly effect
        let config = EffectConfig::new().enable(EffectId::Wobbly);
        effect_registry.set_config(config);

        Self {
            window: None,
            gpu: None,
            compositor: Compositor::new(),
            effect_registry,
            start_time: Instant::now(),
            last_frame: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            dragging: false,
            last_mouse_pos: Vec2::ZERO,
            last_mouse_time: Instant::now(),
            spring_k,
            damping,
            window_bounds: Rect::new(100.0, 100.0, 600.0, 400.0),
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

    fn rebuild_effect(&mut self) {
        // Re-create registry with new parameters
        let mut registry = EffectRegistry::new();
        let spring_k = self.spring_k;
        let damping = self.damping;

        registry.register_effect(move || {
            Box::new(WobblyEffect::new(WobblyConfig {
                spring_k,
                damping,
                ..Default::default()
            }))
        });

        let config = EffectConfig::new().enable(EffectId::Wobbly);
        registry.set_config(config);

        // Re-register the window
        registry.register_window(WindowId(1), self.window_bounds);

        self.effect_registry = registry;
    }
}

/// Creates the base window instances (a panel with some content).
fn create_window_instances(bounds: Rect) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(10);

    // Main window background
    instances.push(QuadInstance {
        position: [bounds.x, bounds.y],
        size: [bounds.width, bounds.height],
        color: [0.2, 0.25, 0.35, 1.0],
        radii: [12.0, 12.0, 12.0, 12.0],
        border_width: 2.0,
        border_color: [0.4, 0.5, 0.6, 1.0],
        shadow_softness: 20.0,
        shadow_color: [0.0, 0.0, 0.0, 0.5],
        shadow_offset: [8.0, 8.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    // Title bar
    instances.push(QuadInstance {
        position: [bounds.x + 10.0, bounds.y + 10.0],
        size: [bounds.width - 20.0, 40.0],
        color: [0.3, 0.35, 0.45, 1.0],
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 0.0,
        border_color: [0.0, 0.0, 0.0, 0.0],
        shadow_softness: 0.0,
        shadow_color: [0.0, 0.0, 0.0, 0.0],
        shadow_offset: [0.0, 0.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    // Content panels (colorful rectangles)
    let colors = [
        [0.8, 0.3, 0.3, 1.0], // Red
        [0.3, 0.7, 0.3, 1.0], // Green
        [0.3, 0.4, 0.8, 1.0], // Blue
        [0.8, 0.6, 0.2, 1.0], // Orange
    ];

    for (i, color) in colors.iter().enumerate() {
        let row = i / 2;
        let col = i % 2;
        let panel_w = (bounds.width - 40.0) / 2.0 - 5.0;
        let panel_h = 120.0;
        let x = bounds.x + 15.0 + col as f32 * (panel_w + 10.0);
        let y = bounds.y + 60.0 + row as f32 * (panel_h + 10.0);

        instances.push(QuadInstance {
            position: [x, y],
            size: [panel_w, panel_h],
            color: *color,
            radii: [8.0, 8.0, 8.0, 8.0],
            border_width: 1.0,
            border_color: [1.0, 1.0, 1.0, 0.3],
            shadow_softness: 4.0,
            shadow_color: [0.0, 0.0, 0.0, 0.3],
            shadow_offset: [2.0, 2.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        });
    }

    instances
}

impl ApplicationHandler for WobblyApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Wobbly Windows Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 700));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        self.compositor.initialize(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
        );
        self.compositor.set_scale_factor(scale_factor);

        // Center the window bounds
        let (w, h) = (
            size.width as f32 / scale_factor,
            size.height as f32 / scale_factor,
        );
        self.window_bounds = Rect::new(
            (w - 600.0) / 2.0,
            (h - 400.0) / 2.0,
            600.0,
            400.0,
        );

        // Register the window with effect system
        self.effect_registry.register_window(WindowId(1), self.window_bounds);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Lumina Wobbly Windows Demo");
        println!("==========================");
        println!("Controls:");
        println!("  Click and drag: Wobble the window");
        println!("  Up/Down: Adjust spring stiffness (current: {:.1})", self.spring_k);
        println!("  Left/Right: Adjust damping (current: {:.1})", self.damping);
        println!("  R: Reset effect");
        println!("  Q/Escape: Quit");
        println!();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WinitWindowId, event: WindowEvent) {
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
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.spring_k = (self.spring_k + 1.0).min(30.0);
                            self.rebuild_effect();
                            println!("Spring stiffness: {:.1}", self.spring_k);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.spring_k = (self.spring_k - 1.0).max(1.0);
                            self.rebuild_effect();
                            println!("Spring stiffness: {:.1}", self.spring_k);
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            self.damping = (self.damping + 0.5).min(20.0);
                            self.rebuild_effect();
                            println!("Damping: {:.1}", self.damping);
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft) => {
                            self.damping = (self.damping - 0.5).max(0.5);
                            self.rebuild_effect();
                            println!("Damping: {:.1}", self.damping);
                        }
                        PhysicalKey::Code(KeyCode::KeyR) => {
                            self.rebuild_effect();
                            println!("Effect reset");
                        }
                        _ => {}
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = self.compositor.to_logical(position.x as f32, position.y as f32);
                let current_pos = Vec2::new(x, y);
                let current_time = Instant::now();

                if self.dragging {
                    // Calculate velocity from movement
                    let dt = current_time.duration_since(self.last_mouse_time).as_secs_f32();
                    let velocity = if dt > 0.001 {
                        (current_pos - self.last_mouse_pos) / dt
                    } else {
                        Vec2::ZERO
                    };

                    // Dispatch drag move trigger
                    self.effect_registry.dispatch(
                        WindowId(1),
                        EffectTrigger::DragMove { position: current_pos, velocity },
                    );
                }

                self.last_mouse_pos = current_pos;
                self.last_mouse_time = current_time;
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if button == winit::event::MouseButton::Left {
                    if state.is_pressed() {
                        // Check if click is within window bounds
                        if self.window_bounds.contains(self.last_mouse_pos.x, self.last_mouse_pos.y) {
                            self.dragging = true;
                            self.effect_registry.dispatch(
                                WindowId(1),
                                EffectTrigger::DragStart { position: self.last_mouse_pos },
                            );
                        }
                    } else if self.dragging {
                        self.dragging = false;
                        self.effect_registry.dispatch(
                            WindowId(1),
                            EffectTrigger::DragEnd { position: self.last_mouse_pos },
                        );
                    }
                }
            }

            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);

                    // Recenter window bounds
                    let (w, h) = self.compositor.logical_size();
                    self.window_bounds = Rect::new(
                        (w - 600.0) / 2.0,
                        (h - 400.0) / 2.0,
                        600.0,
                        400.0,
                    );
                    self.effect_registry.update_window_bounds(WindowId(1), self.window_bounds);
                }
            }

            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();
                let dt = frame_start.duration_since(self.last_frame).as_secs_f32();
                self.last_frame = frame_start;

                let Some(gpu) = &mut self.gpu else {
                    return;
                };

                let time = self.start_time.elapsed().as_secs_f32();

                // Update effects
                self.effect_registry.update(dt);

                // Create base window instances
                let base_instances = create_window_instances(self.window_bounds);

                // Apply effects - render() returns modified instances if effect is active
                let effect_output = self.effect_registry.render(WindowId(1), &base_instances);

                // Debug: show when effect modifies instance count
                if effect_output.active && self.frame_count.is_multiple_of(30) {
                    println!(
                        "Effect animating: {} base -> {} output instances",
                        base_instances.len(),
                        effect_output.instances.len()
                    );
                }

                // Copy instances to own them (avoids lifetime issues with compositor)
                let instances: Vec<QuadInstance> = effect_output.instances.to_vec();

                gpu.ensure_capacity(instances.len());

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
                    r: 0.08,
                    g: 0.08,
                    b: 0.12,
                    a: 1.0,
                };

                self.compositor
                    .render(
                        &mut encoder,
                        &gpu.queue,
                        &view,
                        &gpu.sdf_pipeline,
                        &gpu.instance_buffer,
                        &instances,
                        clear_color,
                        time,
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
                if self.frame_count.is_multiple_of(120) {
                    let active = self.effect_registry.has_active_effects(WindowId(1));
                    println!(
                        "FPS: {:.1} | Effect active: {} | Spring K: {:.1} | Damping: {:.1}",
                        self.avg_fps(),
                        active,
                        self.spring_k,
                        self.damping,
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

    let mut app = WobblyApp::new();
    event_loop.run_app(&mut app).unwrap();
}
