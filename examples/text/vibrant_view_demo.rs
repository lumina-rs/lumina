//! Vibrant text through the View API.
//!
//! A label styled with [`View::text_vibrant_auto`] picks its color per pixel
//! from the luminance behind it: light over dark backdrops, dark over light
//! ones. One label can straddle a boundary and stay readable on both sides,
//! which is what a plain text color cannot do.
//!
//! Showcase:
//! - **Straddling label**: one label across a dark/light split
//! - **Luminance ramp**: where the default thresholds flip the color
//! - **Custom palette**: [`VibrantTextConfig::with_colors`] for a tinted pair
//! - **Comparison**: plain white text beside a vibrant label on the same split
//!
//! Controls:
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Radius, Space, TextTier, VibrantTextConfig, View, ViewTree};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

fn dark() -> Color {
    Color::srgb(0.08, 0.08, 0.12)
}

fn light() -> Color {
    Color::srgb(0.93, 0.92, 0.88)
}

/// A card whose left half is dark and right half is light.
fn split_card(width: f32, height: f32) -> View {
    View::new()
        .with_style(move |s| {
            s.row()
                .gap(Space::Px(0.0))
                .width(width)
                .height(height)
                .corner_radius(Radius::Xl)
        })
        .child(
            View::new().with_style(move |s| s.width(width / 2.0).height(height).background(dark())),
        )
        .child(
            View::new()
                .with_style(move |s| s.width(width / 2.0).height(height).background(light())),
        )
}

/// A label placed over its parent at `(x, y)`.
fn overlay_label(text: &str, x: f32, y: f32, size: f32) -> View {
    View::new()
        .with_style(move |s| s.absolute().left(x).top(y).height(size * 1.4))
        .text(text)
        .font_size(size)
}

fn straddling_section(width: f32) -> View {
    let height = 120.0;
    View::new()
        .with_style(move |s| s.width(width).height(height))
        .child(split_card(width, height))
        .child(
            overlay_label("One label, both halves readable", 24.0, 40.0, 36.0).text_vibrant_auto(),
        )
}

fn ramp_section(width: f32) -> View {
    let height = 90.0;
    let steps = 12;
    let mut ramp =
        View::new().with_style(move |s| s.row().gap(Space::Px(0.0)).width(width).height(height));
    for i in 0..steps {
        let l = 0.02 + 0.96 * i as f32 / (steps - 1) as f32;
        ramp = ramp.child(View::new().with_style(move |s| {
            s.width(width / steps as f32)
                .height(height)
                .background(Color::srgb(l, l, l))
        }));
    }
    View::new()
        .with_style(move |s| s.width(width).height(height))
        .child(ramp)
        .child(
            overlay_label(
                "Luminance ramp: the default palette flips between 0.3 and 0.7",
                24.0,
                30.0,
                26.0,
            )
            .text_vibrant_auto(),
        )
}

fn palette_section(width: f32) -> View {
    let height = 100.0;
    let tinted = VibrantTextConfig::with_colors([0.85, 0.93, 1.0, 1.0], [0.02, 0.15, 0.35, 1.0]);
    let cards = [
        Color::srgb(0.18, 0.32, 0.75),
        Color::srgb(0.93, 0.64, 0.22),
        dark(),
        light(),
    ];
    // The card width is derived from the gap, so the gap is a measure.
    let gap = 16.0;
    let mut row =
        View::new().with_style(move |s| s.row().gap(Space::Px(gap)).width(width).height(height));
    let card_w = (width - gap * 3.0) / 4.0;
    for color in cards {
        row = row.child(
            View::new()
                .with_style(move |s| {
                    s.width(card_w)
                        .height(height)
                        .corner_radius(Radius::Xl)
                        .background(color)
                })
                .child(overlay_label("Tinted pair", 16.0, 36.0, 22.0).text_vibrant(tinted)),
        );
    }
    row
}

fn comparison_section(width: f32) -> View {
    let height = 100.0;
    View::new()
        .with_style(move |s| s.width(width).height(height))
        .child(split_card(width, height))
        .child(
            overlay_label(
                "Plain white text vanishes on the light half",
                width * 0.3,
                14.0,
                24.0,
            )
            .with_style(|s| s.text_color(Color::WHITE)),
        )
        .child(
            overlay_label(
                "Vibrant text stays readable on both",
                width * 0.3,
                54.0,
                24.0,
            )
            .text_vibrant_auto(),
        )
}

fn build_ui(width: f32, height: f32) -> View {
    let pad = 24.0;
    let inner = width - pad * 2.0;
    View::new()
        .with_style(move |s| {
            s.column()
                .gap(Space::Xl)
                .padding(Space::Px(pad))
                .width(width)
                .height(height)
        })
        .child(
            View::new()
                .with_style(|s| s.height(40.0).text_color(Color::WHITE))
                .text("Vibrant text · View API")
                .text_tier(TextTier::Title),
        )
        .child(straddling_section(inner))
        .child(ramp_section(inner))
        .child(palette_section(inner))
        .child(comparison_section(inner))
}

/// Static demo — nothing animates, so the runner renders once and idles.
struct VibrantViewApp;

impl App for VibrantViewApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} - Vibrant View Demo", lumina::VERSION);
        println!("Press Q or Escape to quit");
        Ok(())
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
            && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
        {
            cx.exit();
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let ui = build_ui(frame.width, frame.height);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");
        frame
            .renderer
            .layout_view_tree(&mut tree, frame.width, frame.height, frame.dt)
            .expect("layout failed");
        let clear = wgpu::Color {
            r: 0.03,
            g: 0.03,
            b: 0.05,
            a: 1.0,
        };
        frame
            .renderer
            .frame(clear, frame.time)?
            .animated_clipped_view_tree(&mut tree, 0.0)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina - Vibrant View Demo")
        .size(960, 640)
        .run(VibrantViewApp)
        .expect("event loop failed");
}
