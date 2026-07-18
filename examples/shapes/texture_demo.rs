//! Texture loading and real-time update demo.
//!
//! This example demonstrates Lumina's texture API capabilities:
//!
//! - **Loading**: PNG files and raw RGBA data
//! - **Procedural**: Generator function for noise/gradients
//! - **Real-time updates**: Per-frame texture streaming
//! - **Partial updates**: Region-based updates for spectrograms
//! - **Mipmapping**: Quality at varying scales
//! - **Lifecycle**: Resize and remove textures
//!
//! This demo uses `Renderer` which provides integrated texture management via
//! `renderer.textures_mut()` and `frame.with_texture()`.
//!
//! Controls:
//! - Space: Toggle animation
//! - 1-4: Switch demo mode
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::{RenderError, SurfaceFailure};
use lumina::{Quad, Renderer, TextureId, TextureOptions};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Demo Mode
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DemoMode {
    /// Checkerboard with blend levels
    BlendLevels,
    /// Animated procedural noise
    AnimatedNoise,
    /// Scrolling spectrogram (partial updates)
    Spectrogram,
    /// Mipmapping comparison
    Mipmaps,
}

impl DemoMode {
    fn name(&self) -> &'static str {
        match self {
            Self::BlendLevels => "Blend Levels (1)",
            Self::AnimatedNoise => "Animated Noise (2)",
            Self::Spectrogram => "Spectrogram (3)",
            Self::Mipmaps => "Mipmaps (4)",
        }
    }
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    demo_mode: DemoMode,
    animated: bool,
    // Texture IDs
    checkerboard: Option<TextureId>,
    noise: Option<TextureId>,
    spectrogram: Option<TextureId>,
    mipmap_tex: Option<TextureId>,
    no_mipmap_tex: Option<TextureId>,
    // Spectrogram state
    spectrogram_column: u32,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            demo_mode: DemoMode::BlendLevels,
            animated: true,
            checkerboard: None,
            noise: None,
            spectrogram: None,
            mipmap_tex: None,
            no_mipmap_tex: None,
            spectrogram_column: 0,
        }
    }

    fn create_textures(&mut self) {
        let Some(ref mut renderer) = self.renderer else {
            return;
        };

        // Checkerboard pattern (64x64)
        self.checkerboard = renderer.create_procedural_texture(
            64,
            64,
            |x, y| {
                if (x / 8 + y / 8) % 2 == 0 {
                    [255, 255, 255, 255]
                } else {
                    [40, 40, 50, 255]
                }
            },
            Some("Checkerboard"),
        );

        // Animated noise texture (128x128)
        self.noise = renderer.create_procedural_texture(
            128,
            128,
            |x, y| {
                // Initial random-looking pattern
                let v = ((x.wrapping_mul(7).wrapping_add(y.wrapping_mul(13))) % 256) as u8;
                [v, v, v, 255]
            },
            Some("Noise"),
        );

        // Spectrogram texture (256 wide, 128 tall)
        let spec_pixels = [20u8, 20, 30, 255].repeat(256 * 128);
        self.spectrogram = renderer.load_rgba_texture(256, 128, &spec_pixels, Some("Spectrogram"));

        // Mipmapped texture (256x256)
        let gradient_pixels: Vec<u8> = (0..256)
            .flat_map(|y| {
                (0..256).flat_map(move |x| {
                    let r = x as u8;
                    let g = y as u8;
                    let b = ((x + y) / 2) as u8;
                    [r, g, b, 255u8]
                })
            })
            .collect();

        self.mipmap_tex = renderer.load_rgba_texture_with_options(
            256,
            256,
            &gradient_pixels,
            Some("Mipmapped Gradient"),
            TextureOptions { mipmaps: true },
        );

        // Non-mipmapped version for comparison
        self.no_mipmap_tex =
            renderer.load_rgba_texture(256, 256, &gradient_pixels, Some("Non-Mipmapped Gradient"));
    }

    fn update_noise(&self, time: f32) {
        let Some(ref renderer) = self.renderer else {
            return;
        };
        let Some(noise_id) = self.noise else { return };

        // Animated plasma-like noise
        let _ = renderer
            .textures()
            .update_procedural(renderer.queue(), noise_id, |x, y| {
                let fx = x as f32 * 0.05;
                let fy = y as f32 * 0.05;
                let t = time * 2.0;

                let v1 = ((fx + t).sin() * 0.5 + 0.5) * 255.0;
                let v2 = ((fy + t * 0.7).cos() * 0.5 + 0.5) * 255.0;
                let v3 = (((fx + fy) * 0.5 + t * 0.5).sin() * 0.5 + 0.5) * 255.0;

                let r = ((v1 + v2) / 2.0) as u8;
                let g = ((v2 + v3) / 2.0) as u8;
                let b = ((v1 + v3) / 2.0) as u8;

                [r, g, b, 255]
            });
    }

    fn update_spectrogram(&mut self, time: f32) {
        let Some(ref renderer) = self.renderer else {
            return;
        };
        let Some(spec_id) = self.spectrogram else {
            return;
        };

        // Update one column at a time (scrolling spectrogram)
        let column = self.spectrogram_column;

        // Generate frequency data for this column
        let column_data: Vec<u8> = (0..128)
            .flat_map(|y| {
                let freq = y as f32 / 128.0;
                let t = time + column as f32 * 0.02;

                // Simulated frequency content
                let amplitude = ((freq * 10.0 + t * 5.0).sin().abs()
                    * (freq * 3.0 + t * 2.0).cos().abs()
                    * 255.0) as u8;

                // Heat map coloring
                let r = (amplitude as f32 * 1.2).min(255.0) as u8;
                let g = if amplitude > 128 {
                    ((amplitude - 128) as f32 * 2.0) as u8
                } else {
                    0
                };
                let b = if amplitude < 128 { amplitude * 2 } else { 255 };

                [r, g, b, 255u8]
            })
            .collect();

        // Update single column (1 pixel wide, 128 tall)
        let _ = renderer.textures().update_region(
            renderer.queue(),
            spec_id,
            column,
            0,
            1,
            128,
            &column_data,
        );

        // Advance to next column
        self.spectrogram_column = (column + 1) % 256;
    }

    fn create_blend_quads(&self, _width: f32, _height: f32) -> Vec<Quad> {
        let Some(tex_id) = self.checkerboard else {
            return vec![];
        };

        // Show texture blending at different levels: 0%, 25%, 50%, 75%, 100%
        let blend_levels = [0.0, 0.25, 0.5, 0.75, 1.0];

        blend_levels
            .iter()
            .enumerate()
            .map(|(i, &blend)| {
                Quad::new()
                    .at(50.0 + i as f32 * 140.0, 100.0)
                    .size(120.0, 120.0)
                    .color(Color::srgb(0.2, 0.4, 0.8)) // Blue base
                    .with_texture(tex_id, blend)
                    .corner_radius(12.0)
                    .shadow(10.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [4.0, 6.0])
            })
            .collect()
    }

    fn create_noise_quads(&self, time: f32) -> Vec<Quad> {
        let Some(tex_id) = self.noise else {
            return vec![];
        };

        let pulse = (time * 2.0).sin() * 0.1 + 1.0;

        vec![
            // Large animated noise display
            Quad::new()
                .at(100.0, 100.0)
                .size(300.0 * pulse, 300.0 * pulse)
                .with_texture(tex_id, 1.0)
                .corner_radius(20.0)
                .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 10.0]),
            // Smaller tiled version
            Quad::new()
                .at(450.0, 100.0)
                .size(200.0, 200.0)
                .with_texture(tex_id, 1.0)
                .with_texture_scale(3.0, 3.0) // Tile 3x3
                .corner_radius(12.0)
                .border(2.0, Color::srgba(1.0, 1.0, 1.0, 0.3)),
        ]
    }

    fn create_spectrogram_quads(&self) -> Vec<Quad> {
        let Some(tex_id) = self.spectrogram else {
            return vec![];
        };

        vec![
            // Main spectrogram display
            Quad::new()
                .at(50.0, 100.0)
                .size(512.0, 256.0)
                .with_texture(tex_id, 1.0)
                .corner_radius(8.0)
                .border(2.0, Color::srgba(0.5, 0.5, 0.5, 0.5)),
            // Smaller secondary view
            Quad::new()
                .at(580.0, 100.0)
                .size(150.0, 100.0)
                .with_texture(tex_id, 1.0)
                .corner_radius(6.0),
        ]
    }

    fn create_mipmap_quads(&self) -> Vec<Quad> {
        let mip_id = match self.mipmap_tex {
            Some(id) => id,
            None => return vec![],
        };
        let no_mip_id = match self.no_mipmap_tex {
            Some(id) => id,
            None => return vec![],
        };

        let sizes = [200.0, 100.0, 50.0, 25.0, 12.0];

        let mut quads = Vec::new();

        // Mipmapped row
        let mut x = 50.0;
        for size in sizes {
            quads.push(
                Quad::new()
                    .at(x, 80.0)
                    .size(size, size)
                    .with_texture(mip_id, 1.0)
                    .corner_radius(4.0),
            );
            x += size + 20.0;
        }

        // Non-mipmapped row (for comparison - may show aliasing)
        x = 50.0;
        for size in sizes {
            quads.push(
                Quad::new()
                    .at(x, 320.0)
                    .size(size, size)
                    .with_texture(no_mip_id, 1.0)
                    .corner_radius(4.0),
            );
            x += size + 20.0;
        }

        quads
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let time = self.start_time.elapsed().as_secs_f32();

        // Update animated textures if enabled
        if self.animated {
            match self.demo_mode {
                DemoMode::AnimatedNoise => self.update_noise(time),
                DemoMode::Spectrogram => self.update_spectrogram(time),
                _ => {}
            }
        }

        // Get logical size first (short borrow of renderer)
        let (w, h) = match self.renderer {
            Some(ref renderer) => renderer.size(),
            None => return Ok(()),
        };

        // Create quads based on mode (borrows self immutably - no renderer conflict)
        let mut quads = match self.demo_mode {
            DemoMode::BlendLevels => self.create_blend_quads(w, h),
            DemoMode::AnimatedNoise => self.create_noise_quads(time),
            DemoMode::Spectrogram => self.create_spectrogram_quads(),
            DemoMode::Mipmaps => self.create_mipmap_quads(),
        };

        // Add mode label background
        quads.insert(
            0,
            Quad::new()
                .at(10.0, 10.0)
                .size(200.0, 40.0)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.7))
                .corner_radius(8.0),
        );

        // Get active texture for binding
        let texture_id = match self.demo_mode {
            DemoMode::BlendLevels => self.checkerboard,
            DemoMode::AnimatedNoise => self.noise,
            DemoMode::Spectrogram => self.spectrogram,
            DemoMode::Mipmaps => self.mipmap_tex,
        };

        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        // Now borrow renderer mutably for rendering
        let renderer = self.renderer.as_mut().unwrap();

        // Use with_texture_id for deferred bind group lookup (avoids borrow conflict)
        let mut frame = renderer.frame(clear_color, time)?;
        if let Some(id) = texture_id {
            frame = frame.with_texture_id(id);
        }
        frame.quads(&quads).present()?;
        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Texture Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(800, 500));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        // Create renderer - it handles GPU setup and texture management
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        // Create all demo textures
        self.create_textures();

        println!("Lumina v{} - Texture Demo", lumina::VERSION);
        println!();
        println!("Demonstrating texture features:");
        println!("  - Procedural texture generation");
        println!("  - Real-time texture updates (~30-80us per frame)");
        println!("  - Partial region updates (spectrogram scrolling)");
        println!("  - Mipmapping for quality at all scales");
        println!("  - Texture blending with vector graphics");
        println!();
        println!("Controls:");
        println!("  1 - Blend Levels (checkerboard + blue)");
        println!("  2 - Animated Noise (procedural update)");
        println!("  3 - Spectrogram (partial updates)");
        println!("  4 - Mipmaps (size comparison)");
        println!("  Space - Toggle animation");
        println!("  Q/Escape - Quit");
        println!();
        println!("Current mode: {}", self.demo_mode.name());
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.animated = !self.animated;
                        println!("Animation: {}", if self.animated { "ON" } else { "OFF" });
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.demo_mode = DemoMode::BlendLevels;
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.demo_mode = DemoMode::AnimatedNoise;
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.demo_mode = DemoMode::Spectrogram;
                        self.spectrogram_column = 0; // Reset
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit4) => {
                        self.demo_mode = DemoMode::Mipmaps;
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                match self.render() {
                    Ok(()) => {}
                    Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost)) => {
                        // Surface lost, renderer will reconfigure on next frame
                    }
                    Err(e) => {
                        eprintln!("Render error: {e}");
                    }
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
