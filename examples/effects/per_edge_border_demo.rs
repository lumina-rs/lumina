//! Example: Per-edge borders demonstration.
//!
//! Shows Lumina's per-edge border support in a live window:
//! - Uniform border (all edges, rendered via SDF)
//! - Bottom-only border (underlined text field style)
//! - Left-only border (callout/accent style)
//! - Mixed per-edge borders (different colors per edge)
//!
//! Controls:
//! - Q/Escape: Quit
//!
//! Run with: cargo run --example per_edge_border_demo

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::Quad;
use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

fn create_quads(w: f32, _h: f32) -> Vec<Quad> {
    let accent = Color::srgba(0.25, 0.48, 0.85, 1.0);
    let red = Color::srgba(0.85, 0.25, 0.25, 1.0);
    let green = Color::srgba(0.25, 0.72, 0.45, 1.0);
    let yellow = Color::srgba(0.9, 0.7, 0.15, 1.0);
    let dark = Color::srgba(0.15, 0.15, 0.2, 1.0);
    let white = Color::srgba(1.0, 1.0, 1.0, 1.0);
    let card_bg = Color::srgba(0.96, 0.96, 0.96, 1.0);

    let col_w = (w - 80.0) / 3.0;
    let gap = 20.0;
    let x0 = 20.0;
    let x1 = x0 + col_w + gap;
    let x2 = x1 + col_w + gap;

    let mut quads = vec![
        // === Row 1 (y=20): Uniform vs per-edge ===

        // 1. Uniform border (SDF path)
        Quad::new()
            .at(x0, 20.0)
            .size(col_w, 60.0)
            .color(white)
            .corner_radius(8.0)
            .border(2.0, accent),
        // 2. Bottom-only border (underlined text field)
        Quad::new()
            .at(x1, 20.0)
            .size(col_w, 60.0)
            .color(card_bg)
            .border_bottom(2.0, accent),
        // 3. Left-only border (callout/blockquote)
        Quad::new()
            .at(x2, 20.0)
            .size(col_w, 60.0)
            .color(Color::srgba(0.93, 0.95, 1.0, 1.0))
            .border_left(3.0, accent),
        // === Row 2 (y=110): Multi-edge combinations ===

        // 4. Top + bottom borders (section divider)
        Quad::new()
            .at(x0, 110.0)
            .size(col_w, 60.0)
            .color(white)
            .border_top(1.0, Color::srgba(0.75, 0.75, 0.75, 1.0))
            .border_bottom(1.0, Color::srgba(0.75, 0.75, 0.75, 1.0)),
        // 5. Left + bottom (L-shaped)
        Quad::new()
            .at(x1, 110.0)
            .size(col_w, 60.0)
            .color(Color::srgba(0.97, 0.97, 0.97, 1.0))
            .border_left(3.0, accent)
            .border_bottom(1.0, Color::srgba(0.7, 0.7, 0.7, 1.0)),
    ];

    // 6. 3D bevel effect (4 different edge colors)
    let light = Color::srgba(0.9, 0.9, 0.95, 1.0);
    let shadow_c = Color::srgba(0.5, 0.5, 0.55, 1.0);
    quads.push(
        Quad::new()
            .at(x2, 110.0)
            .size(col_w, 60.0)
            .color(Color::srgba(0.75, 0.75, 0.8, 1.0))
            .border_top(2.0, light)
            .border_left(2.0, light)
            .border_bottom(2.0, shadow_c)
            .border_right(2.0, shadow_c),
    );

    // === Row 3 (y=200): Practical UI patterns ===

    let col4_w = (w - 100.0) / 4.0;
    let gap4 = 20.0;
    let c0 = 20.0;
    let c1 = c0 + col4_w + gap4;
    let c2 = c1 + col4_w + gap4;
    let c3 = c2 + col4_w + gap4;

    // 7. Active tab indicator
    quads.push(
        Quad::new()
            .at(c0, 200.0)
            .size(col4_w, 45.0)
            .color(white)
            .border_bottom(3.0, accent),
    );

    // 8. Error state
    quads.push(
        Quad::new()
            .at(c1, 200.0)
            .size(col4_w, 45.0)
            .color(Color::srgba(1.0, 0.97, 0.97, 1.0))
            .border_bottom(2.0, red),
    );

    // 9. Success state
    quads.push(
        Quad::new()
            .at(c2, 200.0)
            .size(col4_w, 45.0)
            .color(Color::srgba(0.97, 1.0, 0.97, 1.0))
            .border_bottom(2.0, green),
    );

    // 10. Warning callout
    quads.push(
        Quad::new()
            .at(c3, 200.0)
            .size(col4_w, 45.0)
            .color(Color::srgba(1.0, 0.98, 0.93, 1.0))
            .border_left(4.0, yellow)
            .border_top(1.0, Color::srgba(0.9, 0.85, 0.7, 1.0)),
    );

    // === Row 4 (y=280): Varying bottom border widths ===
    for (i, width) in [1.0_f32, 2.0, 3.0, 5.0].iter().enumerate() {
        quads.push(
            Quad::new()
                .at(c0 + i as f32 * (col4_w + gap4), 280.0)
                .size(col4_w, 50.0)
                .color(white)
                .border_bottom(*width, dark),
        );
    }

    quads
}

/// Static demo — no per-frame animation, so the runner renders once and
/// then idles until an event arrives.
struct PerEdgeBorderApp;

impl App for PerEdgeBorderApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Per-Edge Border Demo");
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
        let quads = create_quads(frame.width, frame.height);
        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.95,
                    g: 0.95,
                    b: 0.97,
                    a: 1.0,
                },
                0.0,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina — Per-Edge Border Demo")
        .size(800, 380)
        .run(PerEdgeBorderApp)
        .expect("event loop failed");
}
