//! Foreign texture compositing demo — embedding external GPU content in a Lumina shell.
//!
//! This demonstrates how an application shell (browser, terminal, IDE) can embed
//! content rendered by a foreign engine into a Lumina UI. The foreign renderer
//! and Lumina share the same `wgpu::Device`; the foreign texture is drawn as a
//! quad's image, with no copy of its pixels, so it takes rounded corners and
//! sits under the shell's floating badge like any other quad.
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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{ForeignTextureId, Quad};

/// The foreign renderer's texture format. Lumina samples any sRGB or float
/// format in linear light, independent of what it renders to.
const FOREIGN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

/// Simulates a foreign renderer (e.g., a web engine or terminal).
///
/// In a real application, this would be Servo, WebRender, a PDF renderer, etc.
/// The key insight: it shares the same `wgpu::Device` as Lumina.
struct ForeignRenderer {
    texture: wgpu::Texture,
    view: Arc<wgpu::TextureView>,
    time: f64,
}

impl ForeignRenderer {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let texture = Self::create_texture(device, width, height);
        let view = Arc::new(texture.create_view(&Default::default()));

        Self {
            texture,
            view,
            time: 0.0,
        }
    }

    fn create_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Foreign Content Texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FOREIGN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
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
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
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

    fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.texture = Self::create_texture(device, width, height);
        self.view = Arc::new(self.texture.create_view(&Default::default()));
    }
}

const TOOLBAR_HEIGHT: f32 = 48.0;
const STATUS_HEIGHT: f32 = 28.0;
const VIEWPORT_PADDING: f32 = 10.0;

/// The foreign viewport's rect `[x, y, width, height]` in logical pixels.
fn viewport_rect(width: f32, height: f32) -> [f32; 4] {
    [
        VIEWPORT_PADDING,
        TOOLBAR_HEIGHT + VIEWPORT_PADDING,
        (width - VIEWPORT_PADDING * 2.0).max(1.0),
        (height - TOOLBAR_HEIGHT - STATUS_HEIGHT - VIEWPORT_PADDING * 2.0).max(1.0),
    ]
}

/// The viewport's size in physical pixels, for a 1:1 foreign texture.
fn viewport_physical_size(renderer: &lumina::Renderer) -> (u32, u32) {
    let (logical_w, logical_h) = renderer.size();
    let (physical_w, _) = renderer.physical_size();
    let scale = physical_w as f32 / logical_w;
    let [_, _, w, h] = viewport_rect(logical_w, logical_h);
    (((w * scale) as u32).max(1), ((h * scale) as u32).max(1))
}

fn create_shell_quads(width: f32, height: f32, time: f64, viewport: ForeignTextureId) -> Vec<Quad> {
    let mut quads = Vec::new();

    // The foreign content, rounded like any quad.
    let [x, y, w, h] = viewport_rect(width, height);
    quads.push(
        Quad::new()
            .at(x, y)
            .size(w, h)
            .foreign_texture(viewport)
            .corner_radii([10.0; 4]),
    );

    // A badge floating over the foreign content.
    quads.push(
        Quad::new()
            .at(x + w - 132.0, y + 12.0)
            .size(120.0, 28.0)
            .color(Color::srgba(0.1, 0.1, 0.14, 0.85))
            .corner_radii([14.0; 4])
            .z(1.0),
    );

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
    let pulse = (time * 3.0).sin() as f32 * 0.3 + 0.7;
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

#[derive(Default)]
struct ForeignTextureApp {
    foreign_renderer: Option<ForeignRenderer>,
    foreign_id: Option<ForeignTextureId>,
}

impl App for ForeignTextureApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // The foreign renderer draws on the same device, into a texture sized
        // to the viewport's physical pixels, which Lumina then samples 1:1.
        let (vp_w, vp_h) = viewport_physical_size(renderer);
        let foreign = ForeignRenderer::new(renderer.device(), vp_w, vp_h);
        let foreign_id = renderer
            .register_foreign_texture(foreign.view.clone())
            .expect("Failed to register foreign texture");

        println!("Lumina v{} - Foreign Texture Compositing", lumina::VERSION);
        println!("Foreign texture: {vp_w}x{vp_h} {FOREIGN_FORMAT:?}");
        println!("Press Q or Escape to quit");

        self.foreign_renderer = Some(foreign);
        self.foreign_id = Some(foreign_id);
        Ok(())
    }

    // Foreign content and the status pulse animate continuously; redraw
    // every visible frame.
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                    cx.exit();
                }
            }
            WindowEvent::Resized(_) => {
                // The runner already forwarded the resize to the renderer;
                // the foreign renderer recreates its texture at the new
                // physical viewport size and hands Lumina the new view.
                if let (Some(foreign), Some(foreign_id)) =
                    (&mut self.foreign_renderer, self.foreign_id)
                {
                    let (vp_w, vp_h) = viewport_physical_size(cx.renderer);
                    foreign.resize(cx.renderer.device(), vp_w, vp_h);
                    if let Err(e) = cx
                        .renderer
                        .update_foreign_texture(foreign_id, foreign.view.clone())
                    {
                        eprintln!("Foreign texture update failed: {e}");
                    }
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let time = frame.time;

        // Foreign renderer produces its content into the shared texture.
        if let Some(foreign) = &mut self.foreign_renderer {
            foreign.time = time;
            let foreign_cmds = foreign.render(frame.renderer.device(), frame.renderer.queue());
            frame.renderer.queue().submit(std::iter::once(foreign_cmds));
        }

        let Some(viewport) = self.foreign_id else {
            return Ok(());
        };
        let quads = create_shell_quads(frame.width, frame.height, time, viewport);

        #[cfg(feature = "text")]
        {
            let [vx, vy, vw, _vh] = viewport_rect(frame.width, frame.height);
            let (vp_w, vp_h) = viewport_physical_size(frame.renderer);

            // Floating badge over the foreign texture
            frame
                .renderer
                .text("Foreign GPU")
                .at(vx + vw - 114.0, vy + 18.0)
                .size(13.0)
                .color(Color::srgba(0.92, 0.96, 1.0, 0.95))
                .z(2.0)
                .queue();

            // URL bar label
            frame
                .renderer
                .text("lumina://foreign-texture — Shared wgpu::Device Viewport")
                .at(112.0, 16.0)
                .size(13.0)
                .color(Color::srgba(0.84, 0.87, 0.94, 0.95))
                .z(12.0)
                .queue();

            // Status bar text & quit hint
            let status_y = frame.height - STATUS_HEIGHT + 7.0;
            let status_text = format!(
                "Status: Foreign texture compositing active ({vp_w}x{vp_h} {FOREIGN_FORMAT:?})"
            );
            frame
                .renderer
                .text(&status_text)
                .at(28.0, status_y)
                .size(12.0)
                .color(Color::srgba(0.82, 0.86, 0.92, 0.92))
                .z(12.0)
                .queue();

            frame
                .renderer
                .text("Q/Esc: Quit")
                .at((frame.width - 88.0).max(360.0), status_y)
                .size(12.0)
                .color(Color::srgba(0.7, 0.75, 0.85, 0.85))
                .z(12.0)
                .queue();
        }

        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.08,
                    g: 0.08,
                    b: 0.12,
                    a: 1.0,
                },
                time,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina - Foreign Texture Compositing")
        .size(800, 600)
        .run(ForeignTextureApp::default())
        .expect("event loop failed");
}
