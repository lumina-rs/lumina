//! Scalable (SDF) view text demo — raster vs MTSDF under size animation.
//!
//! Two identical labels pulse their font size continuously. The top one is
//! plain raster text: every unique size rasterizes a fresh set of glyph
//! bitmaps, churning the raster atlas and going soft between cached sizes.
//! The bottom one opts into resolution-independent rendering with
//! [`View::text_scalable`]: one MTSDF glyph per character serves every size,
//! staying sharp through the whole pulse.
//!
//! Run with the required `text-sdf` feature:
//!
//! ```bash
//! cargo run --example scalable_text_demo --features text-sdf
//! ```
//!
//! Controls:
//! - Space: pause/resume the pulse
//! - Q/Escape: quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{AlignItems, Color, JustifyContent, Radius, Space, TextTier, View, ViewTree};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const BG: Color = Color::rgb(18, 18, 26);
const CARD: Color = Color::rgb(28, 28, 40);

/// One labeled comparison row: a caption plus the pulsing sample text.
fn row(caption: &str, sample: View) -> View {
    let caption = View::new()
        .text(caption)
        .text_tier(TextTier::Callout)
        .with_style(|s| s.height(20.0).text_color(Color::srgb(0.55, 0.57, 0.66)));

    View::new()
        .with_style(|s| {
            s.column()
                .flex_basis(0.0)
                .flex_grow(1.0)
                .padding(Space::Xl)
                .gap(Space::Md)
                .background(CARD)
                .corner_radius(Radius::Px(16.0))
        })
        .child(caption)
        .child(sample)
}

fn build_footer(font_size: f32, paused: bool) -> View {
    let mut left = View::new()
        .with_style(|s| s.row().align(AlignItems::Center).gap(Space::Md))
        .child(
            View::new()
                .text(format!("Size: {font_size:.1}px"))
                .text_tier(TextTier::Caption)
                .text_color(Color::srgb(0.75, 0.78, 0.88)),
        );

    if paused {
        left = left.child(
            View::new()
                .with_style(|s| {
                    s.padding_vh(Space::Px(2.0), Space::Sm)
                        .background(Color::rgb(217, 119, 6))
                        .corner_radius(Radius::Sm)
                })
                .child(
                    View::new()
                        .text("PAUSED")
                        .text_tier(TextTier::Caption)
                        .text_color(Color::WHITE),
                ),
        );
    }

    View::new()
        .with_style(|s| {
            s.row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
        })
        .child(left)
        .child(
            View::new()
                .text("Space: Pause/Resume  |  Q/Esc: Quit")
                .text_tier(TextTier::Caption)
                .text_color(Color::srgb(0.55, 0.57, 0.66)),
        )
}

fn build_ui(width: f32, height: f32, font_size: f32, paused: bool) -> View {
    // The sample views are identical except for the one flag under test.
    let raster = View::new()
        .text("Grow 123")
        .font_size(font_size)
        .text_color(Color::WHITE)
        .with_style(|s| s.flex_grow(1.0));
    let scalable = View::new()
        .text("Grow 123")
        .font_size(font_size)
        .text_scalable()
        .text_color(Color::WHITE)
        .with_style(|s| s.flex_grow(1.0));

    View::new()
        .with_style(move |s| {
            s.width(width)
                .height(height)
                .column()
                .padding(Space::Xl)
                .gap(Space::Lg)
                .background(BG)
        })
        .child(row("RASTER — re-rasterized per size", raster))
        .child(row("SCALABLE — one MTSDF glyph, any size", scalable))
        .child(build_footer(font_size, paused))
}

#[derive(Default)]
struct ScalableTextApp {
    /// Pulse clock in visible seconds, advanced by the paced frame delta —
    /// frozen while the window is hidden and (separately) while paused.
    anim_time: f64,
    paused: bool,
}

impl App for ScalableTextApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina Scalable Text Demo");
        println!("=========================");
        println!();
        println!("text-sdf ENABLED — the bottom label renders via MTSDF.");
        println!();
        println!("Space: pause/resume    Q/Escape: quit");
        Ok(())
    }

    // The font size pulses continuously; redraw every visible frame while
    // running, and idle when paused. Occlusion still stops rendering.
    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                PhysicalKey::Code(KeyCode::Space) => {
                    self.paused = !self.paused;
                    cx.request_frame();
                }
                _ => {}
            }
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        // frame.dt is paced (already zero across any hidden interval), so
        // gating on `paused` freezes the pulse on both pause and occlusion.
        if !self.paused {
            self.anim_time += f64::from(frame.dt);
        }
        let time = self.anim_time;

        // Pulse between 14px and 58px. Raster text rasterizes a fresh bitmap
        // set at nearly every frame of this sweep; SDF text never does.
        let font_size = 36.0 + 22.0 * (time * 1.2).sin() as f32;

        let ui = build_ui(frame.width, frame.height, font_size, self.paused);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        let clear_color = wgpu::Color {
            r: 0.018,
            g: 0.018,
            b: 0.035,
            a: 1.0,
        };
        // frame().view_tree() renders through the flat path (which also routes
        // scalable text through the SDF lane when the `text-sdf` feature is enabled).
        frame
            .renderer
            .frame(clear_color, time)?
            .view_tree(&mut tree)
            .present()?;
        Ok(())
    }
}

fn main() {
    AppLoop::new("Lumina Scalable Text Demo — raster vs MTSDF")
        .size(720, 480)
        .run(ScalableTextApp::default())
        .expect("event loop failed");
}
