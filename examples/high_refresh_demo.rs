//! High-refresh rendering demonstration.
//!
//! This example showcases Lumina's Phase 6 features:
//! - Mailbox presentation mode for lowest latency
//! - Decoupled simulation (240Hz) and render loops
//! - State interpolation for smooth 120fps+ rendering
//! - Damage tracking for efficient partial redraws
//!
//! Controls:
//! - Space: Toggle interpolation on/off (see the difference!)
//! - M: Cycle through presentation modes
//! - D: Toggle damage tracking visualization
//! - Up/Down: Adjust simulation tick rate
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::{QuadInstance, TextInstance};
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::Compositor;
use lumina::engine::{DamageTracker, Engine, InterpolatedState, QuadState};
use lumina::text::{GlyphAtlas, TextRenderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const BALL_COUNT: usize = 20;
const FPS_SAMPLE_COUNT: usize = 120;

/// A bouncing ball with physics state.
struct Ball {
    velocity: [f32; 2],
    color: [f32; 4],
    radius: f32,
}

/// GPU state for rendering.
struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    surface_caps: wgpu::SurfaceCapabilities,
    sdf_pipeline: SdfPipeline,
    sdf_instance_buffer: wgpu::Buffer,
    text_instance_buffer: wgpu::Buffer,
    presentation_mode: PresentationMode,
}

impl GpuState {
    async fn new(
        window: Arc<Window>,
        width: u32,
        height: u32,
        presentation_mode: PresentationMode,
    ) -> Result<Self, RenderError> {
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

        // Select the best available present mode
        let actual_present_mode = select_present_mode(presentation_mode, &surface_caps);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: actual_present_mode,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        let sdf_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Instance Buffer"),
            size: (1024 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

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
            surface_caps,
            sdf_pipeline,
            sdf_instance_buffer,
            text_instance_buffer,
            presentation_mode,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }

    fn set_presentation_mode(&mut self, mode: PresentationMode) {
        self.presentation_mode = mode;
        self.surface_config.present_mode = select_present_mode(mode, &self.surface_caps);
        self.surface.configure(&self.device, &self.surface_config);
    }

    fn actual_present_mode(&self) -> wgpu::PresentMode {
        self.surface_config.present_mode
    }
}

fn select_present_mode(
    mode: PresentationMode,
    caps: &wgpu::SurfaceCapabilities,
) -> wgpu::PresentMode {
    let desired = match mode {
        PresentationMode::Vsync => wgpu::PresentMode::AutoVsync,
        PresentationMode::Mailbox => wgpu::PresentMode::Mailbox,
        PresentationMode::Immediate => wgpu::PresentMode::Immediate,
        PresentationMode::FifoRelaxed => wgpu::PresentMode::FifoRelaxed,
    };

    if caps.present_modes.contains(&desired) {
        desired
    } else {
        wgpu::PresentMode::Fifo
    }
}

struct HighRefreshApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,

    // Engine and state
    engine: Engine,
    interpolated_state: InterpolatedState,
    damage_tracker: DamageTracker,
    balls: Vec<Ball>,

    // Display settings
    interpolation_enabled: bool,
    show_damage: bool,
    presentation_mode_index: usize,

    // Timing stats
    frame_times: VecDeque<f64>,
    frame_count: u64,
    tick_count: u64,
    ticks_this_second: u64,
    last_stats_time: Instant,
    cached_fps: f64,
    cached_frame_time: f64,
    cached_tps: u64,
}

impl HighRefreshApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: Compositor::new(),
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            engine: Engine::new(240), // 240Hz physics simulation
            interpolated_state: InterpolatedState::with_capacity(BALL_COUNT),
            damage_tracker: DamageTracker::new(1280, 720),
            balls: Vec::with_capacity(BALL_COUNT),
            interpolation_enabled: true,
            show_damage: false,
            presentation_mode_index: 1, // Start with Mailbox
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            tick_count: 0,
            ticks_this_second: 0,
            last_stats_time: Instant::now(),
            cached_fps: 0.0,
            cached_frame_time: 0.0,
            cached_tps: 0,
        }
    }

    fn init_balls(&mut self, width: f32, height: f32) {
        self.balls.clear();
        self.interpolated_state.clear();

        for i in 0..BALL_COUNT {
            let angle = (i as f32 / BALL_COUNT as f32) * std::f32::consts::TAU;
            let speed = 100.0 + (i % 5) as f32 * 50.0;

            let ball = Ball {
                velocity: [angle.cos() * speed, angle.sin() * speed],
                color: hsl_to_rgba((i as f32 / BALL_COUNT as f32) * 360.0, 0.8, 0.6),
                radius: 20.0 + (i % 4) as f32 * 10.0,
            };

            let x = width / 2.0 + (i as f32 * 30.0 - BALL_COUNT as f32 * 15.0);
            let y = height / 2.0 + (i as f32 * 20.0 - BALL_COUNT as f32 * 10.0);

            let initial_state = QuadState::new(
                [x.clamp(0.0, width - ball.radius * 2.0), y.clamp(0.0, height - ball.radius * 2.0)],
                [ball.radius * 2.0, ball.radius * 2.0],
                1.0,
                0.0,
            );

            let base_instance = QuadInstance {
                position: [0.0, 0.0],
                size: [ball.radius * 2.0, ball.radius * 2.0],
                color: ball.color,
                radii: [ball.radius, ball.radius, ball.radius, ball.radius],
                border_width: 2.0,
                border_color: [1.0, 1.0, 1.0, 0.3],
                shadow_softness: 8.0,
                shadow_color: [0.0, 0.0, 0.0, 0.4],
                shadow_offset: [3.0, 4.0],
                transform_style: [0.0, 0.0, 0.0, 0.0],
                ..QuadInstance::new()
            };

            self.interpolated_state.push(base_instance, initial_state);
            self.balls.push(ball);
        }
    }

    fn run_physics_tick(&mut self, width: f32, height: f32) {
        let dt = 1.0 / self.engine.tick_rate_hz() as f32;

        self.interpolated_state.advance_all(|i, current_state| {
            let ball = &mut self.balls[i];
            let mut pos = current_state.position;
            let size = current_state.size;

            pos[0] += ball.velocity[0] * dt;
            pos[1] += ball.velocity[1] * dt;

            if pos[0] < 0.0 {
                pos[0] = 0.0;
                ball.velocity[0] = ball.velocity[0].abs();
            } else if pos[0] + size[0] > width {
                pos[0] = width - size[0];
                ball.velocity[0] = -ball.velocity[0].abs();
            }

            if pos[1] < 0.0 {
                pos[1] = 0.0;
                ball.velocity[1] = ball.velocity[1].abs();
            } else if pos[1] + size[1] > height {
                pos[1] = height - size[1];
                ball.velocity[1] = -ball.velocity[1].abs();
            }

            self.damage_tracker.mark_quad_damaged(
                current_state.position[0],
                current_state.position[1],
                size[0],
                size[1],
                12.0,
            );
            self.damage_tracker
                .mark_quad_damaged(pos[0], pos[1], size[0], size[1], 12.0);

            QuadState::new(pos, size, 1.0, 0.0)
        });

        self.tick_count += 1;
        self.ticks_this_second += 1;
    }

    fn presentation_mode_name(&self) -> &'static str {
        match self.presentation_mode_index {
            0 => "VSync",
            1 => "Mailbox",
            2 => "Immediate",
            3 => "FIFO Relaxed",
            _ => "Unknown",
        }
    }

    fn cycle_presentation_mode(&mut self) {
        let modes = [
            PresentationMode::Vsync,
            PresentationMode::Mailbox,
            PresentationMode::Immediate,
            PresentationMode::FifoRelaxed,
        ];

        self.presentation_mode_index = (self.presentation_mode_index + 1) % modes.len();

        if let Some(gpu) = &mut self.gpu {
            gpu.set_presentation_mode(modes[self.presentation_mode_index]);
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg: f64 = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg > 0.0 {
            1.0 / avg
        } else {
            0.0
        }
    }

    fn avg_frame_time_ms(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        (self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64) * 1000.0
    }

    fn render(&mut self) -> Result<(), RenderError> {
        if self.gpu.is_none() || self.glyph_atlas.is_none() {
            return Ok(());
        }

        // Use logical size for layout - compositor will scale to physical
        let (width, height) = self.compositor.logical_size();

        // Update engine timing and run physics ticks
        let (ticks, alpha) = self.engine.update();
        for _ in 0..ticks {
            self.run_physics_tick(width, height);
        }

        // Render with interpolation
        let render_alpha = if self.interpolation_enabled { alpha } else { 1.0 };
        let ball_instances = self.interpolated_state.render(render_alpha);

        // Build all quad instances
        let mut all_quads: Vec<QuadInstance> = ball_instances.to_vec();

        // Add damage visualization if enabled
        if self.show_damage && !self.damage_tracker.needs_full_redraw() {
            let scissor = self.damage_tracker.compute_scissor_region();
            all_quads.push(QuadInstance {
                position: [scissor.x as f32, scissor.y as f32],
                size: [scissor.width as f32, scissor.height as f32],
                color: [1.0, 0.0, 0.0, 0.1],
                radii: [0.0; 4],
                border_width: 2.0,
                border_color: [1.0, 0.0, 0.0, 0.5],
                shadow_softness: 0.0,
                shadow_color: [0.0; 4],
                shadow_offset: [0.0; 2],
                transform_style: [0.0; 4],
                ..QuadInstance::new()
            });
        }

        // Add HUD background panel
        let hud_height = 140.0;
        all_quads.push(QuadInstance {
            position: [10.0, 10.0],
            size: [320.0, hud_height],
            color: [0.0, 0.0, 0.0, 0.7],
            radii: [8.0; 4],
            border_width: 1.0,
            border_color: [0.3, 0.3, 0.4, 0.8],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            ..QuadInstance::new()
        });

        // Capture values for text rendering before borrowing glyph_atlas
        let cached_fps = self.cached_fps;
        let cached_frame_time = self.cached_frame_time;
        let tick_rate_hz = self.engine.tick_rate_hz();
        let cached_tps = self.cached_tps;
        let presentation_mode_index = self.presentation_mode_index;
        let presentation_mode_name = self.presentation_mode_name();
        let interpolation_enabled = self.interpolation_enabled;
        let show_damage = self.show_damage;

        // Now borrow gpu and glyph_atlas for text rendering
        let gpu = self.gpu.as_ref().unwrap();
        let glyph_atlas = self.glyph_atlas.as_mut().unwrap();

        // Build text instances for HUD
        let mut text_instances: Vec<TextInstance> = Vec::new();
        let text_x = 20.0;
        let mut text_y = 24.0;
        let line_height = 20.0;

        // Title
        let title_buf = self.text_renderer.create_buffer("High-Refresh Demo", 16.0, 20.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &title_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            [1.0, 1.0, 1.0, 1.0],
        ));
        text_y += line_height + 4.0;

        // FPS line
        let fps_text = format!("FPS: {:.1}  Frame: {:.2}ms", cached_fps, cached_frame_time);
        let fps_buf = self.text_renderer.create_buffer(&fps_text, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &fps_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            [0.5, 1.0, 0.5, 1.0],
        ));
        text_y += line_height;

        // Ticks per second
        let tps_text = format!("Physics: {}Hz ({} ticks/s)", tick_rate_hz, cached_tps);
        let tps_buf = self.text_renderer.create_buffer(&tps_text, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &tps_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            [0.5, 0.8, 1.0, 1.0],
        ));
        text_y += line_height;

        // Presentation mode with indicator
        let mode_color = match presentation_mode_index {
            1 => [0.2, 1.0, 0.2, 1.0], // Mailbox - green
            2 => [1.0, 0.8, 0.2, 1.0], // Immediate - yellow
            _ => [0.8, 0.8, 0.8, 1.0], // Others - gray
        };
        let mode_text = format!("[M] Mode: {}", presentation_mode_name);
        let mode_buf = self.text_renderer.create_buffer(&mode_text, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &mode_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            mode_color,
        ));
        text_y += line_height;

        // Interpolation status with indicator
        let interp_color = if interpolation_enabled {
            [0.2, 1.0, 0.2, 1.0] // Green when ON
        } else {
            [1.0, 0.3, 0.3, 1.0] // Red when OFF
        };
        let interp_text = format!(
            "[Space] Interpolation: {}",
            if interpolation_enabled { "ON" } else { "OFF" }
        );
        let interp_buf = self.text_renderer.create_buffer(&interp_text, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &interp_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            interp_color,
        ));
        text_y += line_height;

        // Damage tracking status
        let damage_color = if show_damage {
            [1.0, 0.5, 0.5, 1.0] // Reddish when showing
        } else {
            [0.6, 0.6, 0.6, 1.0] // Gray when off
        };
        let damage_text = format!("[D] Damage viz: {}", if show_damage { "ON" } else { "OFF" });
        let damage_buf = self.text_renderer.create_buffer(&damage_text, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &damage_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            damage_color,
        ));

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Render quads (balls + HUD background)
        self.compositor.render_simple(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.sdf_instance_buffer,
            &all_quads,
            wgpu::Color {
                r: 0.05,
                g: 0.05,
                b: 0.08,
                a: 1.0,
            },
            0.0,
            None, // texture bind group
        ).expect("render_simple failed");

        // Render text on top
        self.compositor.render_text(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &view,
            glyph_atlas.texture_view(),
            &gpu.text_instance_buffer,
            &text_instances,
        ).expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        // Clear damage for next frame
        self.damage_tracker.clear();

        Ok(())
    }
}

fn hsl_to_rgba(h: f32, s: f32, l: f32) -> [f32; 4] {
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

    [r + m, g + m, b + m, 1.0]
}

impl ApplicationHandler for HighRefreshApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina High-Refresh Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(
            window.clone(),
            size.width,
            size.height,
            PresentationMode::Mailbox,
        ))
        .expect("Failed to create GPU state");

        println!("Lumina High-Refresh Demo");
        println!("========================");
        println!(
            "Presentation mode: Mailbox (actual: {:?})",
            gpu.actual_present_mode()
        );
        println!("Simulation: {}Hz", self.engine.tick_rate_hz());
        println!();
        println!("Controls shown on screen. Press Q or Escape to quit.");

        // Initialize compositor and set scale factor for HiDPI
        self.compositor.initialize(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
        );
        self.compositor.set_scale_factor(scale_factor);
        self.text_renderer.set_scale_factor(scale_factor);

        // Create glyph atlas
        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));

        // Use logical size for layout
        let (lw, lh) = self.compositor.logical_size();
        self.damage_tracker.resize(size.width, size.height);
        self.init_balls(lw, lh);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.engine.reset();
        self.last_stats_time = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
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
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.interpolation_enabled = !self.interpolation_enabled;
                        }
                        PhysicalKey::Code(KeyCode::KeyM) => {
                            self.cycle_presentation_mode();
                        }
                        PhysicalKey::Code(KeyCode::KeyD) => {
                            self.show_damage = !self.show_damage;
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            let new_rate = (self.engine.tick_rate_hz() + 30).min(480);
                            self.engine = Engine::new(new_rate);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            let new_rate = self.engine.tick_rate_hz().saturating_sub(30).max(30);
                            self.engine = Engine::new(new_rate);
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);
                    self.damage_tracker.resize(size.width, size.height);
                    // Use logical size for layout
                    let (lw, lh) = self.compositor.logical_size();
                    self.init_balls(lw, lh);
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                if let Err(e) = self.render() {
                    match e {
                        RenderError::Surface(wgpu::SurfaceError::Lost) => {
                            if let Some(gpu) = &mut self.gpu {
                                let (w, h) = gpu.size();
                                gpu.resize(w, h);
                            }
                        }
                        RenderError::Surface(wgpu::SurfaceError::OutOfMemory) => {
                            eprintln!("Out of GPU memory!");
                            event_loop.exit();
                        }
                        _ => {
                            eprintln!("Render error: {e}");
                        }
                    }
                }

                // Track frame time
                let frame_time = frame_start.elapsed().as_secs_f64();
                if self.frame_times.len() >= FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(frame_time);
                self.frame_count += 1;

                // Update cached stats every second
                if self.last_stats_time.elapsed().as_secs_f32() >= 1.0 {
                    self.cached_fps = self.avg_fps();
                    self.cached_frame_time = self.avg_frame_time_ms();
                    self.cached_tps = self.ticks_this_second;
                    self.ticks_this_second = 0;
                    self.last_stats_time = Instant::now();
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

    let mut app = HighRefreshApp::new();
    event_loop.run_app(&mut app).unwrap();
}
