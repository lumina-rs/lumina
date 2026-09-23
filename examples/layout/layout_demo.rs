//! Layout demonstration using View hierarchy and Taffy.
//!
//! This example demonstrates Lumina's flexbox layout system
//! with nested views that automatically position themselves.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;

use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::{
    AlignItems, Color, Compositor, CompositorBuilder, DecideInputs, FramePacer, JustifyContent,
    Pace, Radius, RenderRequest, Space, View, ViewTree,
};
use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// GPU state for rendering.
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
            present_mode: PresentationMode::default().select_best(&surface_caps),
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
}

/// Creates the demo UI hierarchy.
fn create_ui() -> View {
    // Root container - full size, column layout
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Xl)
                .gap(Space::Xl)
                .background(Color::srgb(0.1, 0.1, 0.15))
        })
        // Header
        .child(
            View::new()
                .with_style(|s| {
                    s.height(60.0)
                        .width_percent(100.0)
                        .row()
                        .align(AlignItems::Center)
                        .justify(JustifyContent::SpaceBetween)
                        .padding(Space::Lg)
                        .corner_radius(Radius::Xl)
                        .background(Color::srgba(0.2, 0.2, 0.3, 1.0))
                        .shadow(10.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [2.0, 2.0])
                })
                // Logo area
                .child(View::new().with_style(|s| {
                    s.size(40.0, 40.0)
                        .corner_radius(Radius::Lg)
                        .background(Color::srgb(0.4, 0.6, 1.0))
                }))
                // Nav items
                .child(
                    View::new()
                        .with_style(|s| s.row().gap(Space::Lg))
                        .child(View::new().with_style(|s| {
                            s.size(80.0, 32.0)
                                .corner_radius(Radius::Md)
                                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        }))
                        .child(View::new().with_style(|s| {
                            s.size(80.0, 32.0)
                                .corner_radius(Radius::Md)
                                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        }))
                        .child(View::new().with_style(|s| {
                            s.size(80.0, 32.0)
                                .corner_radius(Radius::Md)
                                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        })),
                ),
        )
        // Main content area
        .child(
            View::new()
                .with_style(|s| s.flex_grow(1.0).row().gap(Space::Xl))
                // Sidebar
                .child(
                    View::new()
                        .with_style(|s| {
                            s.width(200.0)
                                .column()
                                .padding(Space::Lg)
                                .gap(Space::Lg)
                                .corner_radius(Radius::Xl)
                                .background(Color::srgba(0.15, 0.15, 0.2, 1.0))
                        })
                        // Sidebar items
                        .child(View::new().with_style(|s| {
                            s.height(40.0)
                                .corner_radius(Radius::Lg)
                                .background(Color::srgba(0.4, 0.6, 1.0, 0.8))
                        }))
                        .child(View::new().with_style(|s| {
                            s.height(40.0)
                                .corner_radius(Radius::Lg)
                                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        }))
                        .child(View::new().with_style(|s| {
                            s.height(40.0)
                                .corner_radius(Radius::Lg)
                                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        }))
                        .child(View::new().with_style(|s| {
                            s.height(40.0)
                                .corner_radius(Radius::Lg)
                                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        })),
                )
                // Content area
                .child(
                    View::new()
                        .with_style(|s| {
                            s.flex_grow(1.0)
                                .column()
                                .padding(Space::Xl)
                                .gap(Space::Lg)
                                .corner_radius(Radius::Xl)
                                .background(Color::srgba(0.15, 0.15, 0.2, 1.0))
                        })
                        // Content cards in a row
                        .child(
                            View::new()
                                .with_style(|s| s.row().gap(Space::Lg))
                                .child(View::new().with_style(|s| {
                                    s.flex_grow(1.0)
                                        .height(120.0)
                                        .corner_radius(Radius::Lg)
                                        .background(Color::srgba(0.9, 0.4, 0.4, 0.8))
                                }))
                                .child(View::new().with_style(|s| {
                                    s.flex_grow(1.0)
                                        .height(120.0)
                                        .corner_radius(Radius::Lg)
                                        .background(Color::srgba(0.4, 0.9, 0.4, 0.8))
                                }))
                                .child(View::new().with_style(|s| {
                                    s.flex_grow(1.0)
                                        .height(120.0)
                                        .corner_radius(Radius::Lg)
                                        .background(Color::srgba(0.4, 0.4, 0.9, 0.8))
                                })),
                        )
                        // Main content area
                        .child(View::new().with_style(|s| {
                            s.flex_grow(1.0)
                                .corner_radius(Radius::Lg)
                                .background(Color::srgba(0.1, 0.1, 0.15, 1.0))
                                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.1))
                        })),
                ),
        )
        // Footer
        .child(View::new().with_style(|s| {
            s.height(40.0)
                .row()
                .center()
                .corner_radius(Radius::Lg)
                .background(Color::srgba(0.15, 0.15, 0.2, 1.0))
        }))
}

/// Application state.
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    view_tree: Option<ViewTree>,
    /// Occlusion-aware pacer: gates redraws so the demo renders once and
    /// then idles, and stops entirely while the window is hidden.
    pacer: Option<FramePacer>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            view_tree: None,
            pacer: None,
        }
    }

    fn render(&mut self, now: Instant) -> Result<(), RenderError> {
        // Visible-time clock: frozen while hidden. This layout demo is
        // static, but sourcing the compositor's `time` from the pacer keeps
        // the frame deterministic and hidden-safe.
        let time = self.pacer.as_ref().map_or(0.0, |pacer| pacer.time(now));

        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };
        let Some(ref mut view_tree) = self.view_tree else {
            return Ok(());
        };

        let (width, height) = gpu.size();

        // Compute layout for current window size
        view_tree
            .compute_layout(width as f32, height as f32)
            .expect("layout computation failed");

        // Generate quads from the view tree
        let quads = view_tree.generate_quads();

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

        // Render using compositor
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Layout Demo Encoder"),
            });

        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest::new(
                    &mut encoder,
                    &view,
                    &quads,
                    wgpu::Color {
                        r: 0.05,
                        g: 0.05,
                        b: 0.08,
                        a: 1.0,
                    },
                    time,
                ),
            )
            .map_err(RenderError::Compositor)?;

        gpu.queue.submit(std::iter::once(encoder.finish()));

        // Present
        gpu.queue.present(output);

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Layout Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1000, 700));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Create compositor for rendering
        let compositor = CompositorBuilder::new()
            .size(size.width, size.height)
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor");

        // Create the view tree with our UI
        let view_tree = ViewTree::new(create_ui()).expect("failed to create view tree");

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.view_tree = Some(view_tree);
        self.pacer = Some(FramePacer::new(Instant::now()));

        println!("Lumina Layout Demo");
        println!("Demonstrating flexbox layout with nested views");
        println!("Try resizing the window!");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed()
                    && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
                {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let result = self.render(now);
                // A failed surface acquire (occlusion/timeout) is how a
                // hidden window is inferred — feed the result back so the
                // pacer can stop driving frames while hidden.
                if let Some(pacer) = self.pacer.as_mut() {
                    pacer.observe_frame_result(&result, now);
                }
                if let Err(e) = result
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
        // Static demo: no continuous animation, so once the initial frame
        // and any resize/reveal frames are drawn the pacer sleeps until the
        // next window event.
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

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
