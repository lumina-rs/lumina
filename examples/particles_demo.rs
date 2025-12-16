//! Particle system demonstration.
//!
//! This example demonstrates the minimal particle system with various presets:
//! fire, ember, debris, and sparks.
//!
//! Controls:
//! - 1: Fire particles
//! - 2: Ember particles
//! - 3: Debris burst
//! - 4: Spark burst
//! - Click: Move emitter to mouse position
//! - Space: Toggle gravity
//! - Up/Down: Adjust particle rate
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use glam::Vec2;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina_effects::{ParticleEmitter, ParticleSystem};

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

        let instance_capacity = 2048;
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum ParticleMode {
    Fire,
    Ember,
    Debris,
    Spark,
}

struct ParticlesApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    particle_system: ParticleSystem,
    start_time: Instant,
    last_frame: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    // Emitter settings
    emitter_pos: Vec2,
    particle_rate: f32,
    current_mode: ParticleMode,
    gravity_enabled: bool,
    // Rendering buffer
    particle_instances: Vec<QuadInstance>,
}

impl ParticlesApp {
    fn new() -> Self {
        let mut particle_system = ParticleSystem::new(2000);
        particle_system.set_gravity(Vec2::new(0.0, 150.0));

        Self {
            window: None,
            gpu: None,
            compositor: Compositor::new(),
            particle_system,
            start_time: Instant::now(),
            last_frame: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            emitter_pos: Vec2::new(450.0, 400.0),
            particle_rate: 100.0,
            current_mode: ParticleMode::Fire,
            gravity_enabled: true,
            particle_instances: Vec::with_capacity(2000),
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

    fn set_mode(&mut self, mode: ParticleMode) {
        self.current_mode = mode;
        self.particle_system.clear_emitters();

        let emitter = match mode {
            ParticleMode::Fire => ParticleEmitter::fire(self.emitter_pos, self.particle_rate),
            ParticleMode::Ember => ParticleEmitter::ember(self.emitter_pos, self.particle_rate * 0.5),
            ParticleMode::Debris => {
                // Burst emitter for debris
                let mut e = ParticleEmitter::debris(self.emitter_pos, self.particle_rate * 2.0);
                e.lifetime_range = (0.8, 2.0);
                e
            }
            ParticleMode::Spark => {
                // High-rate short-lived sparks
                let mut e = ParticleEmitter::spark(self.emitter_pos, self.particle_rate * 3.0);
                e.velocity_range = (Vec2::new(-200.0, -200.0), Vec2::new(200.0, 100.0));
                e
            }
        };

        self.particle_system.add_emitter(emitter);
        println!("Mode: {:?} | Rate: {:.0} particles/sec", mode, self.particle_rate);
    }

    fn update_emitter_position(&mut self) {
        // Update all emitters to new position
        for idx in 0..self.particle_system.particles().len() {
            // Can't directly modify emitters, so we recreate
            let _ = idx;
        }
        // Recreate the emitter with new position
        self.set_mode(self.current_mode);
    }
}

/// Creates the background (a ground line).
fn create_background(width: f32, height: f32) -> Vec<QuadInstance> {
    vec![
        // Ground line
        QuadInstance {
            position: [0.0, height - 60.0],
            size: [width, 2.0],
            color: [0.3, 0.3, 0.35, 1.0],
            radii: [0.0, 0.0, 0.0, 0.0],
            border_width: 0.0,
            border_color: [0.0, 0.0, 0.0, 0.0],
            shadow_softness: 0.0,
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_offset: [0.0, 0.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        },
        // Emitter base indicator
        QuadInstance {
            position: [0.0, 0.0], // Will be updated
            size: [20.0, 20.0],
            color: [0.5, 0.5, 0.6, 0.8],
            radii: [10.0, 10.0, 10.0, 10.0],
            border_width: 2.0,
            border_color: [0.7, 0.7, 0.8, 1.0],
            shadow_softness: 4.0,
            shadow_color: [0.0, 0.0, 0.0, 0.3],
            shadow_offset: [2.0, 2.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        },
    ]
}

/// Creates UI indicators.
fn create_ui(viewport_height: f32, mode: ParticleMode) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(5);

    // Mode indicators
    let modes = [
        (ParticleMode::Fire, [1.0, 0.6, 0.2, 1.0]),
        (ParticleMode::Ember, [1.0, 0.4, 0.1, 1.0]),
        (ParticleMode::Debris, [0.5, 0.5, 0.5, 1.0]),
        (ParticleMode::Spark, [1.0, 1.0, 0.6, 1.0]),
    ];

    for (i, (m, color)) in modes.iter().enumerate() {
        let selected = *m == mode;
        instances.push(QuadInstance {
            position: [20.0 + i as f32 * 70.0, viewport_height - 50.0],
            size: [60.0, 30.0],
            color: if selected {
                *color
            } else {
                [color[0] * 0.5, color[1] * 0.5, color[2] * 0.5, 0.5]
            },
            radii: [6.0, 6.0, 6.0, 6.0],
            border_width: if selected { 2.0 } else { 1.0 },
            border_color: if selected {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.5, 0.5, 0.5, 0.5]
            },
            shadow_softness: 0.0,
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_offset: [0.0, 0.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            ..QuadInstance::new()
        });
    }

    instances
}

impl ApplicationHandler for ParticlesApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Particles Demo")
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

        // Center emitter
        self.emitter_pos = Vec2::new(w / 2.0, h / 2.0);

        // Initialize with fire mode
        self.set_mode(ParticleMode::Fire);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Lumina Particles Demo");
        println!("=====================");
        println!("Controls:");
        println!("  1: Fire particles");
        println!("  2: Ember particles");
        println!("  3: Debris burst");
        println!("  4: Spark burst");
        println!("  Click: Move emitter position");
        println!("  Space: Toggle gravity");
        println!("  Up/Down: Adjust particle rate");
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
                        PhysicalKey::Code(KeyCode::Digit1) => {
                            self.set_mode(ParticleMode::Fire);
                        }
                        PhysicalKey::Code(KeyCode::Digit2) => {
                            self.set_mode(ParticleMode::Ember);
                        }
                        PhysicalKey::Code(KeyCode::Digit3) => {
                            self.set_mode(ParticleMode::Debris);
                        }
                        PhysicalKey::Code(KeyCode::Digit4) => {
                            self.set_mode(ParticleMode::Spark);
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.gravity_enabled = !self.gravity_enabled;
                            if self.gravity_enabled {
                                self.particle_system.set_gravity(Vec2::new(0.0, 150.0));
                            } else {
                                self.particle_system.set_gravity(Vec2::ZERO);
                            }
                            println!("Gravity: {}", if self.gravity_enabled { "ON" } else { "OFF" });
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.particle_rate = (self.particle_rate + 20.0).min(500.0);
                            self.set_mode(self.current_mode);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.particle_rate = (self.particle_rate - 20.0).max(10.0);
                            self.set_mode(self.current_mode);
                        }
                        _ => {}
                    }
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if state.is_pressed() && button == winit::event::MouseButton::Left {
                    self.update_emitter_position();
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = self.compositor.to_logical(position.x as f32, position.y as f32);
                self.emitter_pos = Vec2::new(x, y);
            }

            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);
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

                // Update particle system
                self.particle_system.update(dt);

                // Build instances
                let mut instances = create_background(width, height);

                // Update emitter indicator position
                if instances.len() > 1 {
                    instances[1].position = [self.emitter_pos.x - 10.0, self.emitter_pos.y - 10.0];
                }

                // Add UI
                instances.extend(create_ui(height, self.current_mode));

                // Add particle instances
                self.particle_instances.clear();
                self.particle_system.to_instances(&mut self.particle_instances);
                instances.extend(self.particle_instances.iter().cloned());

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
                    r: 0.02,
                    g: 0.02,
                    b: 0.04,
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
                    println!(
                        "FPS: {:.1} | Particles: {} | Mode: {:?}",
                        self.avg_fps(),
                        self.particle_system.active_count(),
                        self.current_mode,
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

    let mut app = ParticlesApp::new();
    event_loop.run_app(&mut app).unwrap();
}
