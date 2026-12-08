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
//! - B: Toggle ball count / compact partial-damage cluster (20 vs 3 balls)
//! - Up/Down: Adjust simulation tick rate
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;

use web_time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::InstanceRenderRequest;
use lumina::engine::{DamageTracker, Engine, InterpolatedState, QuadState};
use lumina::{Color, Compositor, CompositorBuilder, DecideInputs, FramePacer, Pace, Quad};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const FULL_BALL_COUNT: usize = 20;
const COMPACT_BALL_COUNT: usize = 3;
const HUD_WIDTH: f32 = 380.0;
const HUD_HEIGHT: f32 = 196.0;
const FPS_SAMPLE_COUNT: usize = 120;

/// A bouncing ball with physics state.
struct Ball {
    velocity: [f32; 2],
    color: [f32; 4],
    radius: f32,
}

/// GPU state for rendering.
struct GpuState {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    surface_caps: wgpu::SurfaceCapabilities,
    presentation_mode: PresentationMode,
}

impl GpuState {
    async fn new(
        window: Arc<Window>,
        width: u32,
        height: u32,
        presentation_mode: PresentationMode,
    ) -> Result<Self, RenderError> {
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
            present_mode: presentation_mode.select_best(&surface_caps),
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
            surface_caps,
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
        self.surface_config.present_mode = mode.select_best(&self.surface_caps);
        self.surface.configure(&self.device, &self.surface_config);
    }

    fn actual_present_mode(&self) -> wgpu::PresentMode {
        self.surface_config.present_mode
    }
}

struct HighRefreshApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    pacer: Option<FramePacer>,

    // Engine and state
    engine: Engine,
    interpolated_state: InterpolatedState,
    damage_tracker: DamageTracker,
    balls: Vec<Ball>,

    // Display settings
    interpolation_enabled: bool,
    show_damage: bool,
    compact_cluster: bool,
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
            compositor: None,
            pacer: None,
            engine: Engine::new(240), // 240Hz physics simulation
            interpolated_state: InterpolatedState::with_capacity(FULL_BALL_COUNT),
            damage_tracker: DamageTracker::new(1280, 720),
            balls: Vec::with_capacity(FULL_BALL_COUNT),
            interpolation_enabled: true,
            show_damage: false,
            compact_cluster: false,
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

    /// Arena bounds for the bouncing balls: full viewport in normal mode, or a
    /// compact corner box in compact mode so damage stays well under 50%.
    fn arena_bounds(&self, width: f32, height: f32) -> (f32, f32, f32, f32) {
        if self.compact_cluster {
            let max_x = (HUD_WIDTH + 40.0).min(width);
            let max_y = (HUD_HEIGHT + 220.0).min(height);
            (10.0, HUD_HEIGHT + 20.0, max_x, max_y)
        } else {
            (0.0, 0.0, width, height)
        }
    }

    fn init_balls(
        balls: &mut Vec<Ball>,
        interpolated_state: &mut InterpolatedState,
        width: f32,
        height: f32,
        compact_cluster: bool,
        compositor: &mut Compositor,
    ) {
        balls.clear();
        interpolated_state.clear();

        let count = if compact_cluster {
            COMPACT_BALL_COUNT
        } else {
            FULL_BALL_COUNT
        };
        let (min_x, min_y, max_x, max_y) = if compact_cluster {
            (
                10.0,
                HUD_HEIGHT + 20.0,
                (HUD_WIDTH + 40.0).min(width),
                (HUD_HEIGHT + 220.0).min(height),
            )
        } else {
            (0.0, 0.0, width, height)
        };
        let cx = (min_x + max_x) * 0.5;
        let cy = (min_y + max_y) * 0.5;

        for i in 0..count {
            let angle = (i as f32 / count as f32) * std::f32::consts::TAU;
            let speed = 100.0 + (i % 5) as f32 * 50.0;
            let radius = if compact_cluster {
                18.0 + (i % 3) as f32 * 4.0
            } else {
                20.0 + (i % 4) as f32 * 10.0
            };

            let ball = Ball {
                velocity: [angle.cos() * speed, angle.sin() * speed],
                color: hsl_to_rgba((i as f32 / count as f32) * 360.0, 0.8, 0.6),
                radius,
            };

            let x = cx + (i as f32 * 30.0 - count as f32 * 15.0);
            let y = cy + (i as f32 * 20.0 - count as f32 * 10.0);

            let initial_state = QuadState::new(
                [
                    x.clamp(min_x, (max_x - ball.radius * 2.0).max(min_x)),
                    y.clamp(min_y, (max_y - ball.radius * 2.0).max(min_y)),
                ],
                [ball.radius * 2.0, ball.radius * 2.0],
                1.0,
                0.0,
            );

            let base_instance = Quad::new()
                .at(0.0, 0.0)
                .size(ball.radius * 2.0, ball.radius * 2.0)
                .color(Color::srgba(
                    ball.color[0],
                    ball.color[1],
                    ball.color[2],
                    ball.color[3],
                ))
                .corner_radii([ball.radius, ball.radius, ball.radius, ball.radius])
                .border(2.0, Color::srgba(1.0, 1.0, 1.0, 0.3))
                .shadow(8.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [3.0, 4.0])
                .to_instance(compositor);

            interpolated_state.push(base_instance, initial_state);
            balls.push(ball);
        }
    }

    fn run_physics_tick(&mut self, width: f32, height: f32) {
        let dt = 1.0 / self.engine.tick_rate_hz() as f32;
        let (min_x, min_y, max_x, max_y) = self.arena_bounds(width, height);

        self.interpolated_state.advance_all(|i, current_state| {
            let ball = &mut self.balls[i];
            let mut pos = current_state.position;
            let size = current_state.size;

            pos[0] += ball.velocity[0] * dt;
            pos[1] += ball.velocity[1] * dt;

            if pos[0] < min_x {
                pos[0] = min_x;
                ball.velocity[0] = ball.velocity[0].abs();
            } else if pos[0] + size[0] > max_x {
                pos[0] = (max_x - size[0]).max(min_x);
                ball.velocity[0] = -ball.velocity[0].abs();
            }

            if pos[1] < min_y {
                pos[1] = min_y;
                ball.velocity[1] = ball.velocity[1].abs();
            } else if pos[1] + size[1] > max_y {
                pos[1] = (max_y - size[1]).max(min_y);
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

    fn requested_mode_name(&self) -> &'static str {
        match self.presentation_mode_index {
            0 => "Fifo",
            1 => "Mailbox",
            2 => "Immediate",
            3 => "FifoRelaxed",
            _ => "Unknown",
        }
    }

    fn present_mode_label(&self) -> String {
        let requested = self.requested_mode_name();
        let Some(gpu) = &self.gpu else {
            return requested.to_string();
        };
        let actual = format!("{:?}", gpu.actual_present_mode());
        if actual == requested {
            actual
        } else {
            format!("{actual} (req: {requested})")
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
        println!("Presentation mode: {}", self.present_mode_label());
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg: f64 = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg > 0.0 { 1.0 / avg } else { 0.0 }
    }

    fn avg_frame_time_ms(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        (self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64) * 1000.0
    }

    fn render(&mut self) -> Result<(), RenderError> {
        if self.gpu.is_none() || self.compositor.is_none() {
            return Ok(());
        }

        // Get logical size from compositor (brief borrow)
        let (width, height) = self.compositor.as_ref().unwrap().logical_size();

        // Update engine timing and run physics ticks
        let (ticks, alpha) = self.engine.update();
        for _ in 0..ticks {
            self.run_physics_tick(width, height);
        }

        // Render with interpolation
        let render_alpha = if self.interpolation_enabled {
            alpha
        } else {
            1.0
        };
        let ball_instances = self.interpolated_state.render(render_alpha);

        // Build all quad instances - start with interpolated ball instances
        let mut all_instances: Vec<QuadInstance> = ball_instances.to_vec();

        // Mark HUD panel as damaged (it updates every frame)
        self.damage_tracker
            .mark_quad_damaged(10.0, 10.0, HUD_WIDTH, HUD_HEIGHT, 2.0);

        // Compute damage region before we use it for visualization
        let damage = self.damage_tracker.compute_scissor_region();
        let full_redraw = self.damage_tracker.needs_full_redraw();
        let damage_regions: Vec<_> = self.damage_tracker.regions().copied().collect();
        #[cfg(feature = "text")]
        let damage_pct = self.damage_tracker.area_fraction() * 100.0;

        // Hoisted above the `compositor` borrow: the HUD block below cannot
        // read `self` while that borrow is live.
        #[cfg(feature = "text")]
        let fps_text = format!(
            "FPS: {:.1}  Frame: {:.2}ms",
            self.cached_fps, self.cached_frame_time
        );
        #[cfg(feature = "text")]
        let tps_text = format!(
            "[Up/Down] Physics: {}Hz ({} ticks/s)",
            self.engine.tick_rate_hz(),
            self.cached_tps
        );
        #[cfg(feature = "text")]
        let mode_text = format!("[M] Present: {}", self.present_mode_label());
        #[cfg(feature = "text")]
        let interp_text = format!(
            "[Space] Interpolation: {}",
            if self.interpolation_enabled {
                "ON"
            } else {
                "OFF"
            }
        );
        #[cfg(feature = "text")]
        let damage_text = if !self.show_damage {
            "[D] Damage viz: OFF".to_string()
        } else if full_redraw {
            "[D] Damage: FULL REDRAW (>50% area)".to_string()
        } else {
            format!(
                "[D] Damage: PARTIAL ({} rects, {:.0}%)",
                damage_regions.len(),
                damage_pct
            )
        };
        #[cfg(feature = "text")]
        let balls_text = format!(
            "[B] Balls: {} ({})   [Q/Esc] Quit",
            self.balls.len(),
            if self.compact_cluster {
                "compact"
            } else {
                "full"
            }
        );

        #[cfg(feature = "text")]
        let actual_mode = self.gpu.as_ref().map(GpuState::actual_present_mode);
        #[cfg(feature = "text")]
        let mode_color = match actual_mode {
            Some(wgpu::PresentMode::Mailbox) => Color::srgba(0.2, 1.0, 0.2, 1.0),
            Some(wgpu::PresentMode::Immediate) => Color::srgba(1.0, 0.8, 0.2, 1.0),
            _ => Color::srgba(0.85, 0.88, 0.95, 1.0),
        };
        #[cfg(feature = "text")]
        let interp_color = if self.interpolation_enabled {
            Color::srgba(0.2, 1.0, 0.2, 1.0) // Green when ON
        } else {
            Color::srgba(1.0, 0.3, 0.3, 1.0) // Red when OFF
        };
        #[cfg(feature = "text")]
        let damage_viz_color = if !self.show_damage {
            Color::srgba(0.6, 0.6, 0.6, 1.0)
        } else if full_redraw {
            Color::srgba(1.0, 0.72, 0.25, 1.0) // Amber for full redraw
        } else {
            Color::srgba(0.3, 1.0, 0.6, 1.0) // Green for partial damage
        };

        // Snapshot ball bounds for per-ball dirty-rect visualization when
        // full-redraw cleared the tracker's individual region list.
        let ball_rects: Vec<([f32; 2], [f32; 2])> = if self.show_damage && full_redraw {
            all_instances
                .iter()
                .map(|inst| ([inst.position[0], inst.position[1]], inst.size))
                .collect()
        } else {
            Vec::new()
        };

        // Get gpu and compositor references for rendering
        let gpu = self.gpu.as_ref().unwrap();
        let compositor = self.compositor.as_mut().unwrap();

        // Add damage visualization if enabled
        if self.show_damage {
            if full_redraw {
                // Full-viewport amber frame when damage exceeds the 50% merge threshold.
                all_instances.push(
                    Quad::new()
                        .at(2.0, 2.0)
                        .size((width - 4.0).max(1.0), (height - 4.0).max(1.0))
                        .color(Color::srgba(1.0, 0.65, 0.1, 0.06))
                        .border(3.0, Color::srgba(1.0, 0.65, 0.1, 0.85))
                        .to_instance(compositor),
                );
                for (pos, size) in &ball_rects {
                    all_instances.push(
                        Quad::new()
                            .at(pos[0] - 12.0, pos[1] - 12.0)
                            .size(size[0] + 24.0, size[1] + 24.0)
                            .color(Color::srgba(1.0, 0.35, 0.2, 0.10))
                            .border(1.0, Color::srgba(1.0, 0.45, 0.25, 0.65))
                            .to_instance(compositor),
                    );
                }
            } else {
                // Individual tracked dirty rects
                for r in &damage_regions {
                    all_instances.push(
                        Quad::new()
                            .at(r.x as f32, r.y as f32)
                            .size(r.width as f32, r.height as f32)
                            .color(Color::srgba(1.0, 0.25, 0.25, 0.12))
                            .border(1.0, Color::srgba(1.0, 0.35, 0.35, 0.7))
                            .to_instance(compositor),
                    );
                }
                // Merged scissor bounding box
                all_instances.push(
                    Quad::new()
                        .at(damage.x as f32, damage.y as f32)
                        .size(damage.width as f32, damage.height as f32)
                        .color(Color::srgba(0.2, 1.0, 0.5, 0.08))
                        .border(2.0, Color::srgba(0.2, 1.0, 0.5, 0.9))
                        .to_instance(compositor),
                );
            }
        }

        // Add HUD background panel
        all_instances.push(
            Quad::new()
                .at(10.0, 10.0)
                .size(HUD_WIDTH, HUD_HEIGHT)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.75))
                .corner_radius(8.0)
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.15))
                .to_instance(compositor),
        );

        #[cfg(feature = "text")]
        {
            let text_x = 22.0;
            let mut text_y = 22.0;
            let line_height = 23.0;

            compositor
                .text("High-Refresh Demo")
                .at(text_x, text_y)
                .size(16.0)
                .color(Color::WHITE)
                .queue();
            text_y += line_height + 3.0;

            compositor
                .text(&fps_text)
                .at(text_x, text_y)
                .size(13.5)
                .color(Color::srgba(0.5, 1.0, 0.5, 1.0))
                .queue();
            text_y += line_height;

            compositor
                .text(&tps_text)
                .at(text_x, text_y)
                .size(13.5)
                .color(Color::srgba(0.5, 0.8, 1.0, 1.0))
                .queue();
            text_y += line_height;

            compositor
                .text(&mode_text)
                .at(text_x, text_y)
                .size(13.5)
                .color(mode_color)
                .queue();
            text_y += line_height;

            compositor
                .text(&interp_text)
                .at(text_x, text_y)
                .size(13.5)
                .color(interp_color)
                .queue();
            text_y += line_height;

            compositor
                .text(&damage_text)
                .at(text_x, text_y)
                .size(13.5)
                .color(damage_viz_color)
                .queue();
            text_y += line_height;

            compositor
                .text(&balls_text)
                .at(text_x, text_y)
                .size(12.5)
                .color(Color::srgba(0.75, 0.8, 0.9, 0.9))
                .queue();
        }

        // Get surface texture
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

        // Render quads (balls + HUD background) with damage-aware scissoring
        // Text is rendered automatically via render_instances -> render_queued_text
        compositor.render_instances(
            &gpu.device,
            &gpu.queue,
            InstanceRenderRequest {
                encoder: &mut encoder,
                output: &view,
                instances: &all_instances,
                clear_color: wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
                time: 0.0,
                damage: Some(&damage),
                texture: None,
                textures: None,
                backdrop: None,
            },
        )?;

        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(output);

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

        // Create compositor with high-level text API enabled
        let builder = CompositorBuilder::new()
            .size(size.width, size.height)
            .scale(scale_factor);
        #[cfg(feature = "text")]
        let builder = builder.with_text();
        let mut compositor = builder
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor");

        // Use logical size for layout and logical-space damage tracking
        let (lw, lh) = compositor.logical_size();
        self.damage_tracker
            .resize((lw.ceil() as u32).max(1), (lh.ceil() as u32).max(1));
        Self::init_balls(
            &mut self.balls,
            &mut self.interpolated_state,
            lw,
            lh,
            self.compact_cluster,
            &mut compositor,
        );
        self.compositor = Some(compositor);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.pacer = Some(FramePacer::new(Instant::now()));
        self.engine.reset();
        self.last_stats_time = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = &mut self.pacer {
            pacer.observe_window_event(&event, now);
        }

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
                            self.damage_tracker.request_full_redraw();
                        }
                        PhysicalKey::Code(KeyCode::KeyB) => {
                            self.compact_cluster = !self.compact_cluster;
                            if let Some(compositor) = &mut self.compositor {
                                let (lw, lh) = compositor.logical_size();
                                Self::init_balls(
                                    &mut self.balls,
                                    &mut self.interpolated_state,
                                    lw,
                                    lh,
                                    self.compact_cluster,
                                    compositor,
                                );
                                self.damage_tracker.request_full_redraw();
                            }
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
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor
                        .resize(&gpu.device, size.width, size.height)
                        .expect("the window fits the device's textures");
                    // Use logical size for layout and logical-space damage tracking
                    let (lw, lh) = compositor.logical_size();
                    self.damage_tracker
                        .resize((lw.ceil() as u32).max(1), (lh.ceil() as u32).max(1));
                    Self::init_balls(
                        &mut self.balls,
                        &mut self.interpolated_state,
                        lw,
                        lh,
                        self.compact_cluster,
                        compositor,
                    );
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                let result = self.render();
                if let Some(pacer) = &mut self.pacer {
                    pacer.observe_frame_result(&result, now);
                }
                if let Err(e) = result {
                    match e {
                        RenderError::SurfaceAcquire(SurfaceFailure::Lost) => {
                            if let Some(gpu) = &mut self.gpu {
                                let (w, h) = gpu.size();
                                gpu.resize(w, h);
                            }
                        }
                        RenderError::SurfaceOccluded => {}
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
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            return;
        };
        // The bouncing balls animate continuously, so a visible window wants
        // a frame every cycle; the pacer gates that on window visibility and
        // freezes it while hidden.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: true,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => {
                event_loop.set_control_flow(ControlFlow::Wait);
                window.request_redraw();
            }
            Pace::WakeAt(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = HighRefreshApp::new();
    event_loop.run_app(&mut app).unwrap();
}
