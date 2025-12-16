//! Magic lamp effect demonstration.
//!
//! This example demonstrates the Compiz-style genie/magic lamp minimize effect.
//! Click the minimize button to see the window pour into the dock.
//!
//! Controls:
//! - Click "Minimize" button: Trigger minimize animation
//! - Click "Restore" button: Trigger restore animation
//! - Up/Down: Adjust animation speed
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
use lumina_effects::{MagicLampConfig, MagicLampEffect};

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

struct MagicLampApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    effect_registry: EffectRegistry,
    start_time: Instant,
    last_frame: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    // Effect parameters
    duration: f32,
    // Window bounds and state
    window_bounds: Rect,
    dock_icon_pos: Vec2,
    minimized: bool,
    // UI bounds
    minimize_button: Rect,
    restore_button: Rect,
    // Mouse position
    mouse_pos: Vec2,
}

impl MagicLampApp {
    fn new() -> Self {
        let duration = 0.5;
        let mut effect_registry = EffectRegistry::new();

        // Register magic lamp effect
        effect_registry.register_effect(move || {
            Box::new(MagicLampEffect::new(MagicLampConfig {
                duration,
                ..Default::default()
            }))
        });

        // Enable the effect
        let config = EffectConfig::new().enable(EffectId::MagicLamp);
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
            duration,
            window_bounds: Rect::new(150.0, 80.0, 500.0, 350.0),
            dock_icon_pos: Vec2::new(450.0, 650.0),
            minimized: false,
            minimize_button: Rect::new(0.0, 0.0, 100.0, 40.0),
            restore_button: Rect::new(0.0, 0.0, 100.0, 40.0),
            mouse_pos: Vec2::ZERO,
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
        let duration = self.duration;
        let mut registry = EffectRegistry::new();

        registry.register_effect(move || {
            Box::new(MagicLampEffect::new(MagicLampConfig {
                duration,
                ..Default::default()
            }))
        });

        let config = EffectConfig::new().enable(EffectId::MagicLamp);
        registry.set_config(config);
        registry.register_window(WindowId(1), self.window_bounds);

        self.effect_registry = registry;
    }

    fn update_button_positions(&mut self, viewport_width: f32, viewport_height: f32) {
        // Position buttons at bottom
        let button_y = viewport_height - 60.0;
        let center_x = viewport_width / 2.0;

        self.minimize_button = Rect::new(center_x - 110.0, button_y, 100.0, 40.0);
        self.restore_button = Rect::new(center_x + 10.0, button_y, 100.0, 40.0);

        // Position dock icon at bottom center
        self.dock_icon_pos = Vec2::new(center_x, viewport_height - 20.0);
    }
}

/// Creates dock bar instances (simulated taskbar at bottom).
fn create_dock_instances(width: f32, height: f32, dock_icon_pos: Vec2) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(3);

    // Dock bar background
    instances.push(QuadInstance {
        position: [0.0, height - 50.0],
        size: [width, 50.0],
        color: [0.15, 0.15, 0.2, 0.95],
        radii: [0.0, 0.0, 0.0, 0.0],
        border_width: 0.0,
        border_color: [0.0, 0.0, 0.0, 0.0],
        shadow_softness: 10.0,
        shadow_color: [0.0, 0.0, 0.0, 0.5],
        shadow_offset: [0.0, -4.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    // Dock icon (target for minimize)
    instances.push(QuadInstance {
        position: [dock_icon_pos.x - 20.0, height - 45.0],
        size: [40.0, 40.0],
        color: [0.3, 0.5, 0.8, 1.0],
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 2.0,
        border_color: [0.5, 0.7, 1.0, 1.0],
        shadow_softness: 0.0,
        shadow_color: [0.0, 0.0, 0.0, 0.0],
        shadow_offset: [0.0, 0.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    instances
}

/// Creates button instances.
fn create_button_instances(
    minimize_button: Rect,
    restore_button: Rect,
    minimized: bool,
    mouse_pos: Vec2,
) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(2);

    // Minimize button
    let min_hovered = minimize_button.contains(mouse_pos.x, mouse_pos.y);
    let min_color = if minimized {
        [0.3, 0.3, 0.35, 0.5]
    } else if min_hovered {
        [0.4, 0.6, 0.9, 1.0]
    } else {
        [0.3, 0.5, 0.8, 1.0]
    };

    instances.push(QuadInstance {
        position: [minimize_button.x, minimize_button.y],
        size: [minimize_button.width, minimize_button.height],
        color: min_color,
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 2.0,
        border_color: [0.5, 0.7, 1.0, 1.0],
        shadow_softness: 4.0,
        shadow_color: [0.0, 0.0, 0.0, 0.3],
        shadow_offset: [2.0, 2.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    // Restore button
    let rest_hovered = restore_button.contains(mouse_pos.x, mouse_pos.y);
    let rest_color = if !minimized {
        [0.3, 0.3, 0.35, 0.5]
    } else if rest_hovered {
        [0.5, 0.8, 0.5, 1.0]
    } else {
        [0.3, 0.7, 0.4, 1.0]
    };

    instances.push(QuadInstance {
        position: [restore_button.x, restore_button.y],
        size: [restore_button.width, restore_button.height],
        color: rest_color,
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 2.0,
        border_color: [0.5, 0.9, 0.6, 1.0],
        shadow_softness: 4.0,
        shadow_color: [0.0, 0.0, 0.0, 0.3],
        shadow_offset: [2.0, 2.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    instances
}

/// Creates the window content instances.
fn create_window_instances(bounds: Rect) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(6);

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
        size: [bounds.width - 20.0, 36.0],
        color: [0.3, 0.35, 0.45, 1.0],
        radii: [6.0, 6.0, 6.0, 6.0],
        border_width: 0.0,
        border_color: [0.0, 0.0, 0.0, 0.0],
        shadow_softness: 0.0,
        shadow_color: [0.0, 0.0, 0.0, 0.0],
        shadow_offset: [0.0, 0.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        ..QuadInstance::new()
    });

    // Content panels
    let colors = [
        [0.8, 0.4, 0.3, 1.0],
        [0.4, 0.7, 0.4, 1.0],
        [0.4, 0.5, 0.8, 1.0],
    ];

    for (i, color) in colors.iter().enumerate() {
        let panel_h = 80.0;
        let y = bounds.y + 56.0 + i as f32 * (panel_h + 10.0);

        instances.push(QuadInstance {
            position: [bounds.x + 15.0, y],
            size: [bounds.width - 30.0, panel_h],
            color: *color,
            radii: [6.0, 6.0, 6.0, 6.0],
            border_width: 1.0,
            border_color: [1.0, 1.0, 1.0, 0.3],
            shadow_softness: 0.0,
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_offset: [0.0, 0.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        });
    }

    instances
}

impl ApplicationHandler for MagicLampApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Magic Lamp Demo")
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

        let (w, h) = (
            size.width as f32 / scale_factor,
            size.height as f32 / scale_factor,
        );

        // Center window bounds
        self.window_bounds = Rect::new(
            (w - 500.0) / 2.0,
            (h - 400.0) / 2.0 - 50.0,
            500.0,
            350.0,
        );

        // Update UI positions
        self.update_button_positions(w, h);

        // Register window
        self.effect_registry.register_window(WindowId(1), self.window_bounds);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Lumina Magic Lamp Demo");
        println!("======================");
        println!("Controls:");
        println!("  Click 'Minimize' button: Genie animation to dock");
        println!("  Click 'Restore' button: Restore from dock");
        println!("  Up/Down: Adjust animation duration (current: {:.2}s)", self.duration);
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
                            self.duration = (self.duration + 0.1).min(2.0);
                            self.rebuild_effect();
                            println!("Animation duration: {:.2}s", self.duration);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.duration = (self.duration - 0.1).max(0.1);
                            self.rebuild_effect();
                            println!("Animation duration: {:.2}s", self.duration);
                        }
                        _ => {}
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = self.compositor.to_logical(position.x as f32, position.y as f32);
                self.mouse_pos = Vec2::new(x, y);
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if state.is_pressed() && button == winit::event::MouseButton::Left {
                    // Check minimize button
                    if !self.minimized
                        && self.minimize_button.contains(self.mouse_pos.x, self.mouse_pos.y)
                        && !self.effect_registry.has_active_effects(WindowId(1))
                    {
                        self.effect_registry.dispatch(
                            WindowId(1),
                            EffectTrigger::Minimize {
                                target: self.dock_icon_pos,
                            },
                        );
                        self.minimized = true;
                        println!("Minimizing...");
                    }
                    // Check restore button
                    else if self.minimized
                        && self.restore_button.contains(self.mouse_pos.x, self.mouse_pos.y)
                        && !self.effect_registry.has_active_effects(WindowId(1))
                    {
                        self.effect_registry.dispatch(
                            WindowId(1),
                            EffectTrigger::Unminimize {
                                from: self.dock_icon_pos,
                            },
                        );
                        self.minimized = false;
                        println!("Restoring...");
                    }
                }
            }

            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);

                    let (w, h) = self.compositor.logical_size();
                    self.window_bounds = Rect::new(
                        (w - 500.0) / 2.0,
                        (h - 400.0) / 2.0 - 50.0,
                        500.0,
                        350.0,
                    );
                    self.update_button_positions(w, h);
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
                let (width, height) = self.compositor.logical_size();

                // Update effects
                self.effect_registry.update(dt);

                // Collect all instances
                let mut instances = Vec::new();

                // Dock bar (always visible)
                instances.extend(create_dock_instances(width, height, self.dock_icon_pos));

                // Window (only when not fully minimized or during animation)
                let effect_active = self.effect_registry.has_active_effects(WindowId(1));
                if !self.minimized || effect_active {
                    let window_instances = create_window_instances(self.window_bounds);

                    // Apply magic lamp effect to window instances
                    let effect_output = self.effect_registry.render(WindowId(1), &window_instances);
                    instances.extend(effect_output.instances.iter().cloned());
                }

                // Buttons (on top, not affected by effects)
                instances.extend(create_button_instances(
                    self.minimize_button,
                    self.restore_button,
                    self.minimized,
                    self.mouse_pos,
                ));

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

                // Print stats
                if self.frame_count.is_multiple_of(120) {
                    let active = self.effect_registry.has_active_effects(WindowId(1));
                    println!(
                        "FPS: {:.1} | Effect active: {} | Minimized: {}",
                        self.avg_fps(),
                        active,
                        self.minimized,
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

    let mut app = MagicLampApp::new();
    event_loop.run_app(&mut app).unwrap();
}
