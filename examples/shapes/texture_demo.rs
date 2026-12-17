//! Texture creation, blending, and real-time update demo.
//!
//! This example demonstrates Lumina's texture API capabilities:
//!
//! - **Raw RGBA upload**: Uploading RGBA pixel buffers with optional mipmaps
//! - **Procedural generation**: Generator closures for checkerboard and noise textures
//! - **Real-time updates**: Per-frame procedural texture streaming via `renderer.textures().update_procedural()`
//! - **Partial updates**: Single-column region updates for a scrolling spectrogram via `update_region()`
//! - **Mipmapping**: Trilinear mipmap comparison across multiple display scales
//!
//! This demo uses `Renderer` for integrated texture management via
//! `renderer.create_procedural_texture()`, `renderer.load_rgba_texture()`,
//! `renderer.textures()`, and `frame.with_texture_id()`.
//!
//! Controls:
//! - 1-4: Switch demo mode
//! - Space: Pause/resume animation
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Quad, TextureId, TextureOptions};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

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

/// The phase, in radians within one turn, of something turning at `rate`
/// radians per second `time` seconds in.
fn phase(time: f64, rate: f64) -> f32 {
    (time * rate).rem_euclid(std::f64::consts::TAU) as f32
}

struct TextureApp {
    /// Animation clock in visible seconds, advanced by the paced frame
    /// delta only while animation is enabled — frozen while paused or hidden.
    anim_time: f64,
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

impl TextureApp {
    fn new() -> Self {
        Self {
            anim_time: 0.0,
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

    fn create_textures(&mut self, renderer: &mut lumina::Renderer) {
        // Checkerboard pattern (64x64)
        self.checkerboard = renderer
            .create_procedural_texture(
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
            )
            .map(|texture| texture.expect("a 64 px texture fits every device"));

        // Animated noise texture (128x128)
        self.noise = renderer
            .create_procedural_texture(
                128,
                128,
                |x, y| {
                    // Initial random-looking pattern
                    let v = ((x.wrapping_mul(7).wrapping_add(y.wrapping_mul(13))) % 256) as u8;
                    [v, v, v, 255]
                },
                Some("Noise"),
            )
            .map(|texture| texture.expect("a 128 px texture fits every device"));

        // Spectrogram texture (256 wide, 128 tall)
        let spec_pixels = [20u8, 20, 30, 255].repeat(256 * 128);
        self.spectrogram = renderer
            .load_rgba_texture(256, 128, &spec_pixels, Some("Spectrogram"))
            .map(|texture| texture.expect("256 x 128 RGBA pixels"));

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

        self.mipmap_tex = renderer
            .load_rgba_texture_with_options(
                256,
                256,
                &gradient_pixels,
                Some("Mipmapped Gradient"),
                TextureOptions {
                    mipmaps: lumina::Mipmaps::Trilinear,
                },
            )
            .map(|texture| texture.expect("256 x 256 RGBA pixels"));

        // Non-mipmapped version for comparison
        self.no_mipmap_tex = renderer
            .load_rgba_texture(256, 256, &gradient_pixels, Some("Non-Mipmapped Gradient"))
            .map(|texture| texture.expect("256 x 256 RGBA pixels"));
    }

    fn update_noise(&self, renderer: &lumina::Renderer, time: f64) {
        let Some(noise_id) = self.noise else { return };

        // Each rate's phase is reduced in f64 once per frame: summed into f32
        // per pixel, hours of seconds would move the plasma in coarse steps.
        let (p1, p2, p3) = (phase(time, 2.0), phase(time, 1.4), phase(time, 1.0));

        // Animated plasma-like noise
        let _ = renderer
            .textures()
            .update_procedural(renderer.queue(), noise_id, |x, y| {
                let fx = x as f32 * 0.05;
                let fy = y as f32 * 0.05;

                let v1 = ((fx + p1).sin() * 0.5 + 0.5) * 255.0;
                let v2 = ((fy + p2).cos() * 0.5 + 0.5) * 255.0;
                let v3 = (((fx + fy) * 0.5 + p3).sin() * 0.5 + 0.5) * 255.0;

                let r = ((v1 + v2) / 2.0) as u8;
                let g = ((v2 + v3) / 2.0) as u8;
                let b = ((v1 + v3) / 2.0) as u8;

                [r, g, b, 255]
            });
    }

    fn update_spectrogram(&mut self, renderer: &lumina::Renderer, time: f64) {
        let Some(spec_id) = self.spectrogram else {
            return;
        };

        // Update one column at a time (scrolling spectrogram)
        let column = self.spectrogram_column;
        let t = time + column as f64 * 0.02;
        let (p5, p2) = (phase(t, 5.0), phase(t, 2.0));

        // Generate frequency data for this column
        let column_data: Vec<u8> = (0..128)
            .flat_map(|y| {
                let freq = y as f32 / 128.0;

                // Simulated frequency content
                let amplitude =
                    ((freq * 10.0 + p5).sin().abs() * (freq * 3.0 + p2).cos().abs() * 255.0) as u8;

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

    fn create_blend_quads(&self) -> Vec<Quad> {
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
                    .at(50.0 + i as f32 * 140.0, 110.0)
                    .size(120.0, 120.0)
                    .color(Color::srgb(0.2, 0.4, 0.8)) // Blue base
                    .with_texture(tex_id, blend)
                    .corner_radius(12.0)
                    .shadow(10.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [4.0, 6.0])
            })
            .collect()
    }

    fn create_noise_quads(&self, time: f64) -> Vec<Quad> {
        let Some(tex_id) = self.noise else {
            return vec![];
        };

        let pulse = phase(time, 2.0).sin() * 0.1 + 1.0;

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

        let sizes = [180.0, 100.0, 50.0, 25.0, 12.0];

        let mut quads = Vec::new();

        // Mipmapped row
        let mut x = 50.0;
        for size in sizes {
            quads.push(
                Quad::new()
                    .at(x, 86.0)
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
                    .at(x, 312.0)
                    .size(size, size)
                    .with_texture(no_mip_id, 1.0)
                    .corner_radius(4.0),
            );
            x += size + 20.0;
        }

        quads
    }

    #[cfg(feature = "text")]
    fn queue_labels(&self, renderer: &mut lumina::Renderer, width: f32) {
        let mode_label = if !self.animated {
            format!("Mode: {}  [PAUSED]", self.demo_mode.name())
        } else {
            format!("Mode: {}", self.demo_mode.name())
        };
        renderer
            .text(&mode_label)
            .at(28.0, 22.0)
            .size(14.0)
            .color(Color::WHITE)
            .queue();

        renderer
            .text("1-4: Mode  |  Space: Pause  |  Q/Esc: Quit")
            .at((width - 310.0).max(320.0), 22.0)
            .size(13.0)
            .color(Color::srgba(0.7, 0.75, 0.85, 1.0))
            .queue();

        match self.demo_mode {
            DemoMode::BlendLevels => {
                renderer
                    .text("Checkerboard texture blended over a solid blue quad:")
                    .at(50.0, 78.0)
                    .size(14.0)
                    .color(Color::srgba(0.75, 0.8, 0.9, 1.0))
                    .queue();

                for (i, label) in ["0%", "25%", "50%", "75%", "100%"].iter().enumerate() {
                    renderer
                        .text(label)
                        .at(50.0 + i as f32 * 140.0 + 44.0, 244.0)
                        .size(14.0)
                        .color(Color::srgba(0.85, 0.9, 0.95, 1.0))
                        .queue();
                }
            }
            DemoMode::AnimatedNoise => {
                renderer
                    .text("Procedural plasma (128x128 updated per frame)")
                    .at(100.0, 74.0)
                    .size(13.0)
                    .color(Color::srgba(0.75, 0.8, 0.9, 1.0))
                    .queue();
                renderer
                    .text("3x3 tiled (texture_scale)")
                    .at(450.0, 74.0)
                    .size(13.0)
                    .color(Color::srgba(0.75, 0.8, 0.9, 1.0))
                    .queue();
            }
            DemoMode::Spectrogram => {
                renderer
                    .text("Scrolling spectrogram (1px column partial update per frame)")
                    .at(50.0, 74.0)
                    .size(13.0)
                    .color(Color::srgba(0.75, 0.8, 0.9, 1.0))
                    .queue();
                renderer
                    .text("Secondary view")
                    .at(580.0, 74.0)
                    .size(13.0)
                    .color(Color::srgba(0.75, 0.8, 0.9, 1.0))
                    .queue();
            }
            DemoMode::Mipmaps => {
                renderer
                    .text("Mipmapped (Trilinear)")
                    .at(50.0, 62.0)
                    .size(14.0)
                    .color(Color::srgba(0.8, 0.9, 1.0, 1.0))
                    .queue();
                renderer
                    .text("Non-mipmapped (compare smaller sizes)")
                    .at(50.0, 288.0)
                    .size(14.0)
                    .color(Color::srgba(0.8, 0.9, 1.0, 1.0))
                    .queue();
            }
        }
    }
}

impl App for TextureApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // Create all demo textures
        self.create_textures(renderer);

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
        Ok(())
    }

    // Continuous redraw only for the modes that stream texture data, and
    // only while animation is enabled; static modes idle after one frame.
    fn is_animating(&self) -> bool {
        self.animated
            && matches!(
                self.demo_mode,
                DemoMode::AnimatedNoise | DemoMode::Spectrogram
            )
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                    cx.exit();
                }
                PhysicalKey::Code(KeyCode::Space) => {
                    self.animated = !self.animated;
                    println!("Animation: {}", if self.animated { "ON" } else { "OFF" });
                    cx.request_frame();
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
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        // Advance the animation clock only while enabled, so pausing (and
        // window occlusion) truly freezes the streamed textures.
        if self.animated {
            self.anim_time += f64::from(frame.dt);
        }
        let time = self.anim_time;

        // Update animated textures if enabled
        if self.animated {
            match self.demo_mode {
                DemoMode::AnimatedNoise => self.update_noise(frame.renderer, time),
                DemoMode::Spectrogram => self.update_spectrogram(frame.renderer, time),
                _ => {}
            }
        }

        // Create quads based on mode (borrows self immutably - no renderer conflict)
        let quads = match self.demo_mode {
            DemoMode::BlendLevels => self.create_blend_quads(),
            DemoMode::AnimatedNoise => self.create_noise_quads(time),
            DemoMode::Spectrogram => self.create_spectrogram_quads(),
            DemoMode::Mipmaps => self.create_mipmap_quads(),
        };

        #[cfg(feature = "text")]
        let quads = {
            let w = frame.width;
            self.queue_labels(frame.renderer, w);
            let mut q = quads;
            q.insert(
                0,
                Quad::new()
                    .at(16.0, 12.0)
                    .size((w - 32.0).max(200.0), 36.0)
                    .color(Color::srgba(0.0, 0.0, 0.0, 0.65))
                    .corner_radius(8.0),
            );
            q
        };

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

        // Use with_texture_id for deferred bind group lookup (avoids borrow conflict)
        let mut chain = frame.renderer.frame(clear_color, time)?;
        if let Some(id) = texture_id {
            chain = chain.with_texture_id(id);
        }
        chain.quads(&quads).present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina - Texture Demo")
        .size(800, 540)
        .run(TextureApp::new())
        .expect("event loop failed");
}
