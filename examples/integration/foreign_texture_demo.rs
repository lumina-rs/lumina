//! Foreign texture compositing demo — embedding external GPU content in a Lumina shell.
//!
//! This demonstrates how an application shell (browser, terminal, IDE) can embed
//! content rendered by a foreign engine into a Lumina UI. The foreign renderer
//! and Lumina share the same `wgpu::Device` — compositing is a single GPU blit
//! with zero CPU copies.
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────┐
//! │  Lumina Shell (toolbar, status bar)              │
//! │  ┌───────────────────────────────────────────┐   │
//! │  │  Foreign Texture (simulated web content)  │   │
//! │  │  Rendered by external code → shared GPU   │   │
//! │  └───────────────────────────────────────────┘   │
//! │  Status: Foreign texture compositing active      │
//! └─────────────────────────────────────────────────┘
//! ```
//!
//! # Running
//!
//! ```bash
//! cargo run --example foreign_texture_demo
//! ```
//!
//! Controls: Q/Escape to quit.

use std::sync::Arc;

use lumina::api::Color;
use lumina::{ForeignTextureId, Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// Simulates a foreign renderer (e.g., a web engine or terminal).
///
/// In a real application, this would be Servo, WebRender, a PDF renderer, etc.
/// The key insight: it shares the same `wgpu::Device` as Lumina.
struct ForeignRenderer {
    texture: wgpu::Texture,
    view: Arc<wgpu::TextureView>,
    width: u32,
    height: u32,
    time: f32,
}

impl ForeignRenderer {
    fn new(device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Foreign Content Texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = Arc::new(texture.create_view(&Default::default()));

        Self {
            texture,
            view,
            width,
            height,
            time: 0.0,
        }
    }

    /// Simulates foreign content by clearing to an animated color.
    ///
    /// A real foreign renderer would encode complex render passes here
    /// (web page rendering, terminal grid, game viewport, etc.).
    fn render(&self, device: &wgpu::Device, _queue: &wgpu::Queue) -> wgpu::CommandBuffer {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Foreign Renderer Encoder"),
        });

        // Animated gradient-like color (simulating changing web content)
        let r = (self.time * 0.3).sin() * 0.3 + 0.4;
        let g = (self.time * 0.5 + 1.0).sin() * 0.2 + 0.5;
        let b = (self.time * 0.7 + 2.0).sin() * 0.3 + 0.6;

        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Foreign Content Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: r as f64,
                        g: g as f64,
                        b: b as f64,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        encoder.finish()
    }

    fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) {
        self.texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Foreign Content Texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        self.view = Arc::new(self.texture.create_view(&Default::default()));
        self.width = width;
        self.height = height;
    }
}

const TOOLBAR_HEIGHT: f32 = 48.0;
const STATUS_HEIGHT: f32 = 28.0;

fn create_shell_quads(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Toolbar background
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, TOOLBAR_HEIGHT)
            .color(Color::srgba(0.15, 0.15, 0.2, 1.0))
            .z(10.0),
    );

    // Toolbar "buttons"
    let button_colors = [
        Color::srgba(0.9, 0.3, 0.3, 1.0),
        Color::srgba(0.9, 0.7, 0.2, 1.0),
        Color::srgba(0.3, 0.8, 0.4, 1.0),
    ];
    for (i, color) in button_colors.iter().enumerate() {
        quads.push(
            Quad::new()
                .at(12.0 + i as f32 * 24.0, 14.0)
                .size(16.0, 16.0)
                .color(*color)
                .corner_radii([8.0; 4])
                .z(11.0),
        );
    }

    // "URL bar"
    quads.push(
        Quad::new()
            .at(100.0, 10.0)
            .size(width - 120.0, 28.0)
            .color(Color::srgba(0.1, 0.1, 0.14, 1.0))
            .corner_radii([6.0; 4])
            .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.1))
            .z(11.0),
    );

    // Status bar background
    quads.push(
        Quad::new()
            .at(0.0, height - STATUS_HEIGHT)
            .size(width, STATUS_HEIGHT)
            .color(Color::srgba(0.12, 0.12, 0.16, 1.0))
            .z(10.0),
    );

    // Pulsing activity indicator in status bar
    let pulse = (time * 3.0).sin() * 0.3 + 0.7;
    quads.push(
        Quad::new()
            .at(8.0, height - STATUS_HEIGHT + 8.0)
            .size(12.0, 12.0)
            .color(Color::srgba(0.3, 0.8, 0.4, pulse))
            .corner_radii([6.0; 4])
            .z(11.0),
    );

    quads
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    foreign_renderer: Option<ForeignRenderer>,
    foreign_id: Option<ForeignTextureId>,
    start_time: std::time::Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            foreign_renderer: None,
            foreign_id: None,
            start_time: std::time::Instant::now(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina - Foreign Texture Compositing")
                        .with_inner_size(winit::dpi::LogicalSize::new(800, 600)),
                )
                .unwrap(),
        );
        let size = window.inner_size();

        let mut renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        // === Foreign texture setup ===
        // Step 1: Query the format the foreign texture must use
        let format = renderer.render_target_format();
        let device = renderer.device_arc();

        // Step 2: Compute viewport in logical pixels (for layout positioning)
        // and physical pixels (for GPU texture creation)
        let (logical_w, logical_h) = renderer.size();
        let padding = 10.0;
        let vp_logical_w = (logical_w - padding * 2.0).max(1.0);
        let vp_logical_h = (logical_h - TOOLBAR_HEIGHT - STATUS_HEIGHT - padding * 2.0).max(1.0);

        // Physical pixel dimensions for the actual GPU texture
        let (phys_w, _phys_h) = renderer.physical_size();
        let scale = phys_w as f32 / logical_w;
        let vp_phys_w = (vp_logical_w * scale) as u32;
        let vp_phys_h = (vp_logical_h * scale) as u32;

        // Step 3: Create foreign renderer on the SAME device (physical pixels)
        let foreign = ForeignRenderer::new(&device, vp_phys_w.max(1), vp_phys_h.max(1), format);

        // Step 4: Register the foreign texture with Lumina
        let foreign_id = renderer
            .register_foreign_texture(
                foreign.view.clone(),
                (foreign.width, foreign.height),
                format,
            )
            .expect("Failed to register foreign texture");

        // Step 5: Set where the foreign texture appears on screen (logical pixels)
        renderer.set_foreign_texture_dest(
            foreign_id,
            [
                padding,
                TOOLBAR_HEIGHT + padding,
                vp_logical_w,
                vp_logical_h,
            ],
            1.0,
            0.0,
        );

        // Step 6: Register pre-render callback for frame synchronization
        // (In this demo we render inline, but real apps would use this)
        // renderer.on_pre_render(move |device, queue| { foreign.render(device, queue) });

        println!("Lumina v{} - Foreign Texture Compositing", lumina::VERSION);
        println!("Format: {:?}", format);
        println!(
            "Viewport: {:.0}x{:.0} logical, {}x{} physical",
            vp_logical_w, vp_logical_h, vp_phys_w, vp_phys_h
        );
        println!("Press Q or Escape to quit");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.foreign_renderer = Some(foreign);
        self.foreign_id = Some(foreign_id);
        self.start_time = std::time::Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(renderer), Some(foreign), Some(foreign_id)) = (
                    &mut self.renderer,
                    &mut self.foreign_renderer,
                    self.foreign_id,
                ) {
                    renderer.resize(size.width, size.height);
                    let format = renderer.render_target_format();
                    let device = renderer.device_arc();

                    // Recompute viewport in logical and physical pixels
                    let (lw, lh) = renderer.size();
                    let padding = 10.0;
                    let vp_lw = (lw - padding * 2.0).max(1.0);
                    let vp_lh = (lh - TOOLBAR_HEIGHT - STATUS_HEIGHT - padding * 2.0).max(1.0);

                    let (pw, _ph) = renderer.physical_size();
                    let scale = pw as f32 / lw;
                    let vp_pw = ((vp_lw * scale) as u32).max(1);
                    let vp_ph = ((vp_lh * scale) as u32).max(1);

                    // Recreate foreign texture at new physical size
                    foreign.resize(&device, vp_pw, vp_ph, format);

                    // Update registration with new view
                    let _ = renderer.update_foreign_texture(
                        foreign_id,
                        foreign.view.clone(),
                        (vp_pw, vp_ph),
                        format,
                    );

                    // Update logical dest rect
                    renderer.set_foreign_texture_dest(
                        foreign_id,
                        [padding, TOOLBAR_HEIGHT + padding, vp_lw, vp_lh],
                        1.0,
                        0.0,
                    );
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let Some(foreign) = &mut self.foreign_renderer else {
                    return;
                };

                let time = self.start_time.elapsed().as_secs_f32();
                foreign.time = time;

                // Foreign renderer produces its content
                let foreign_cmds = foreign.render(renderer.device(), renderer.queue());
                renderer.queue().submit(std::iter::once(foreign_cmds));

                // Lumina renders the shell + composites the foreign texture
                let (w, h) = renderer.size();
                let quads = create_shell_quads(w, h, time);

                if let Err(e) = renderer
                    .frame(
                        wgpu::Color {
                            r: 0.08,
                            g: 0.08,
                            b: 0.12,
                            a: 1.0,
                        },
                        time,
                    )
                    .map(|f| f.quads(&quads).present())
                {
                    eprintln!("Render error: {e}");
                }
            }
            _ => {}
        }

        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
