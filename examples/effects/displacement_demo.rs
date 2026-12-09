//! Displacement Effects Demo
//!
//! Showcases Lumina's UV displacement effects for optical distortion:
//!
//! - **ConvexLens**: Center magnifies, edges compress (refractive lens)
//! - **ConcaveLens**: Center shrinks, edges expand (fisheye)
//! - **Ripple**: Animated concentric waves (water surface)
//! - **HeatHaze**: Animated noise shimmer (heat distortion)
//! - **Swirl**: Rotational vortex (portal effects)
//!
//! Unlike surface effects (color overlays), displacement effects actually
//! distort the UV coordinates used to sample the backdrop, creating
//! realistic refraction like looking through glass or water.
//!
//! Controls:
//! - **Q/Escape**: Quit
//! - **Space**: Pause/resume animation

use std::sync::Arc;

use web_time::Instant;

use lumina::api::Color;
use lumina::backend::pipelines::PipelineSet;
use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::{AutoBackdropRequest, BackdropConfig, Compositor};
use lumina::{DecideInputs, DisplacementShape, FramePacer, Material, Pace, Quad};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 900;
const WINDOW_HEIGHT: u32 = 600;

// ============================================================================
// GPU State
// ============================================================================

struct GpuState {
    surface: wgpu::Surface<'static>,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let surface = instance.create_surface(window).expect("create surface");

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .expect("request adapter");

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
            .await
            .expect("request device");

        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        let present_mode = PresentationMode::Vsync.select_best(&surface_caps);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        Self {
            surface,
            device: Arc::new(device),
            queue: Arc::new(queue),
            surface_config,
        }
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
// Displacement Effect Configuration
// ============================================================================

struct DisplacementConfig {
    title: &'static str,
    shape: DisplacementShape,
    strength: f32,
    ior: f32,
    color: Color,
}

fn create_displacement_configs() -> Vec<DisplacementConfig> {
    vec![
        DisplacementConfig {
            title: "Convex Lens",
            shape: DisplacementShape::ConvexLens,
            strength: 0.3,
            ior: 1.5,
            color: Color::srgba(0.3, 0.6, 1.0, 0.3),
        },
        DisplacementConfig {
            title: "Concave Lens",
            shape: DisplacementShape::ConcaveLens,
            strength: 0.3,
            ior: 1.5,
            color: Color::srgba(1.0, 0.5, 0.3, 0.3),
        },
        DisplacementConfig {
            title: "Ripple",
            shape: DisplacementShape::Ripple,
            strength: 0.1,
            ior: 2.0, // wave frequency
            color: Color::srgba(0.2, 0.7, 0.9, 0.3),
        },
        DisplacementConfig {
            title: "Heat Haze",
            shape: DisplacementShape::HeatHaze,
            strength: 0.05,
            ior: 1.5, // noise scale
            color: Color::srgba(1.0, 0.6, 0.2, 0.3),
        },
        DisplacementConfig {
            title: "Swirl",
            shape: DisplacementShape::Swirl,
            strength: 0.8,
            ior: 2.0, // falloff
            color: Color::srgba(0.6, 0.3, 0.9, 0.3),
        },
    ]
}

// ============================================================================
// Application State
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    configs: Vec<DisplacementConfig>,
    /// Occlusion-aware pacer; created once the window exists so its clock
    /// starts at reveal, not at process launch.
    pacer: Option<FramePacer>,
    paused: bool,
    /// Visible-seconds value at the instant animation was paused. Held as
    /// the frozen clock while `paused`.
    pause_started_at: f64,
    /// Total visible seconds spent paused, subtracted from live time so the
    /// animation resumes exactly where it stopped.
    pause_offset: f64,
    scale_factor: f32,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            configs: create_displacement_configs(),
            pacer: None,
            paused: false,
            pause_started_at: 0.0,
            pause_offset: 0.0,
            scale_factor: 1.0,
        }
    }

    /// Animation clock in visible seconds: live pacer time minus paused
    /// intervals, frozen at the pause instant while paused. Sourcing from
    /// the pacer (rather than a raw `Instant`) freezes the animation while
    /// the window is hidden.
    fn animation_time(&self, visible_seconds: f64) -> f64 {
        if self.paused {
            self.pause_started_at - self.pause_offset
        } else {
            visible_seconds - self.pause_offset
        }
    }

    fn toggle_pause(&mut self, visible_seconds: f64) {
        if self.paused {
            self.pause_offset += visible_seconds - self.pause_started_at;
            self.paused = false;
        } else {
            self.pause_started_at = visible_seconds;
            self.paused = true;
        }
    }

    fn render(&mut self) {
        let now = Instant::now();
        let time = match self.pacer.as_ref() {
            Some(pacer) => self.animation_time(pacer.time(now)),
            None => return,
        };

        let Some(gpu) = self.gpu.as_ref() else { return };
        if gpu.surface_config.width == 0 || gpu.surface_config.height == 0 {
            return;
        }

        // Acquire the surface as a `Result` so the pacer can infer window
        // visibility: a `SurfaceOccluded`/timeout acquire is how hidden
        // windows are detected on platforms without an occlusion event.
        let acquired: Result<wgpu::SurfaceTexture, RenderError> =
            match gpu.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Ok(frame),
                wgpu::CurrentSurfaceTexture::Timeout => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout))
                }
                wgpu::CurrentSurfaceTexture::Outdated => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated))
                }
                wgpu::CurrentSurfaceTexture::Lost => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost))
                }
                wgpu::CurrentSurfaceTexture::Occluded => Err(RenderError::SurfaceOccluded),
                wgpu::CurrentSurfaceTexture::Validation => {
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation))
                }
            };

        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_frame_result(&acquired, now);
        }

        // Occluded/transient acquire: skip this frame. The pacer has
        // recorded the visibility change and will idle until a reveal.
        let output = match acquired {
            Ok(frame) => frame,
            Err(_) => return,
        };

        let Some(compositor) = self.compositor.as_mut() else {
            return;
        };

        let view = output.texture.create_view(&Default::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Build quads
        let mut quads = Vec::new();

        let w = gpu.surface_config.width as f32 / self.scale_factor;
        let h = gpu.surface_config.height as f32 / self.scale_factor;

        // === Background with colorful stripes to show displacement ===

        // Base dark background
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(w, h)
                .color(Color::srgba(0.08, 0.08, 0.12, 1.0)),
        );

        // Vertical stripes
        let v_stripes = (w / 20.0).ceil() as usize + 1;
        for i in 0..v_stripes {
            let x = i as f32 * 20.0;
            let color = if i % 2 == 0 {
                Color::srgba(0.3, 0.5, 0.8, 1.0)
            } else {
                Color::srgba(0.8, 0.5, 0.3, 1.0)
            };
            quads.push(Quad::new().at(x, 0.0).size(10.0, h).color(color));
        }

        // Horizontal stripes (semi-transparent)
        let h_stripes = (h / 20.0).ceil() as usize + 1;
        for i in 0..h_stripes {
            let y = i as f32 * 20.0;
            let color = if i % 2 == 0 {
                Color::srgba(0.2, 0.7, 0.3, 0.4)
            } else {
                Color::srgba(0.7, 0.2, 0.6, 0.4)
            };
            quads.push(Quad::new().at(0.0, y).size(w, 10.0).color(color));
        }

        // === Displacement effect panels ===
        let panel_width = 150.0;
        let panel_height = 150.0;
        let gap = 20.0;
        let start_x = (w - (5.0 * panel_width + 4.0 * gap)) / 2.0;
        let panel_y = (h - panel_height) / 2.0;

        for (i, config) in self.configs.iter().enumerate() {
            let x = start_x + i as f32 * (panel_width + gap);

            // Create backdrop config with displacement
            let mut backdrop_config = BackdropConfig::default().blur_radius(8.0).vibrancy(1.1);
            backdrop_config.displacement_shape = config.shape as u32;
            backdrop_config.displacement_strength = config.strength;
            backdrop_config.displacement_ior = config.ior;
            // Use continuous-curvature squircle corners (0.6) for lens effects
            // This provides G2+ continuous curvature, eliminating diagonal artifacts
            if config.shape == DisplacementShape::ConvexLens
                || config.shape == DisplacementShape::ConcaveLens
            {
                backdrop_config.corner_smoothing = 0.6;
            }

            // Panel with backdrop blur and displacement
            let material = Material::new()
                .backdrop_blur(backdrop_config)
                .specular(0.3, 20.0)
                .border(1.0, Color::WHITE.with_alpha(0.2))
                .build()
                .expect("displacement material has no shadows");

            let material_id = compositor
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(material);

            quads.push(
                Quad::new()
                    .at(x, panel_y)
                    .size(panel_width, panel_height)
                    .color(config.color)
                    .corner_radius(16.0)
                    .material(material_id),
            );

            // Panel label pill sits above the backdrop z (0.0) so auto-backdrop keeps it sharp.
            #[cfg(feature = "text")]
            {
                let label_y = panel_y + panel_height + 10.0;
                quads.push(
                    Quad::new()
                        .at(x, label_y)
                        .size(panel_width, 28.0)
                        .z(2.0)
                        .color(Color::srgba(0.06, 0.06, 0.10, 0.85))
                        .corner_radius(8.0),
                );
                compositor
                    .text(config.title)
                    .at(x + 12.0, label_y + 6.0)
                    .size(14.0)
                    .color(Color::WHITE)
                    .z(3.0)
                    .queue();
            }
        }

        // === HUD header and footer ===
        #[cfg(feature = "text")]
        {
            quads.push(
                Quad::new()
                    .at(0.0, 0.0)
                    .size(w, 42.0)
                    .z(2.0)
                    .color(Color::srgba(0.06, 0.06, 0.10, 0.85)),
            );
            compositor
                .text("UV Displacement Effects")
                .at(16.0, 11.0)
                .size(18.0)
                .color(Color::WHITE)
                .z(3.0)
                .queue();

            if self.paused {
                compositor
                    .text("PAUSED")
                    .at(w - 84.0, 13.0)
                    .size(14.0)
                    .color(Color::srgba(1.0, 0.78, 0.3, 1.0))
                    .z(3.0)
                    .queue();
            }

            quads.push(
                Quad::new()
                    .at(0.0, h - 34.0)
                    .size(w, 34.0)
                    .z(2.0)
                    .color(Color::srgba(0.06, 0.06, 0.10, 0.85)),
            );
            compositor
                .text("Space: Pause/Resume  |  Q/Esc: Quit")
                .at(16.0, h - 24.0)
                .size(13.0)
                .color(Color::WHITE.with_alpha(0.85))
                .z(3.0)
                .queue();
        }

        // === Render with auto-backdrop ===
        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        compositor
            .render_with_auto_backdrop(
                &gpu.device,
                &gpu.queue,
                AutoBackdropRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color,
                    time,
                    texture: None,
                    textures: None,
                    cursor: None,
                },
            )
            .expect("render failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(output);
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - UV Displacement Effects Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        self.scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height));

        let compositor = Compositor::builder()
            .size(size.width, size.height)
            .scale(self.scale_factor)
            .prewarm(PipelineSet::rich())
            .max_backdrop_regions(8)
            .with_text()
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("create compositor");

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.pacer = Some(FramePacer::new(Instant::now()));

        println!("UV Displacement Effects Demo");
        println!("============================");
        println!("Controls:");
        println!("  Space - Pause/Resume animation");
        println!("  Q/Esc - Quit");
        println!();
        println!("Effects shown (left to right):");
        for config in &self.configs {
            println!(
                "  - {}: shape={:?}, strength={:.2}, ior={:.1}",
                config.title, config.shape, config.strength, config.ior
            );
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyQ) | PhysicalKey::Code(KeyCode::Escape) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        if let Some(pacer) = self.pacer.as_ref() {
                            let visible_seconds = pacer.time(now);
                            self.toggle_pause(visible_seconds);
                        }
                        println!(
                            "Animation {}",
                            if self.paused { "PAUSED" } else { "RESUMED" }
                        );
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width > 0
                    && new_size.height > 0
                    && let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor)
                {
                    gpu.resize(new_size.width, new_size.height);
                    if let Err(e) = compositor.resize(&gpu.device, new_size.width, new_size.height)
                    {
                        eprintln!("Resize skipped: {e}");
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor as f32;
                if let Some(compositor) = self.compositor.as_mut() {
                    compositor.set_scale_factor(self.scale_factor);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            return;
        };
        // The demo animates continuously except while paused; occlusion
        // still overrides this, so a hidden window renders nothing.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: !self.paused,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new();
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("Event loop error: {e}");
    }
}
