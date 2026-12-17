//! Alpha mask demo - smooth SDF-based content masking.
//!
//! Demonstrates alpha masks that clip children through offscreen rendering (RTT)
//! with smooth SDF falloff, unlike stencil-based clipping which produces hard edges.
//!
//! Showcase:
//! - **Elliptical mask**: Circular content reveal with smooth anti-aliased edge
//! - **Soft rounded rect**: Large feather for gradient-like edge fade
//! - **Hexagonal mask**: Non-rectangular mask shape
//! - **Star mask**: Complex polygon with feathered edges
//! - **High feather**: Dramatic vignette-style edge softness
//! - **Comparison**: clip_shape (hard) vs alpha_mask (soft) side by side
//!
//! Controls:
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{AlignItems, Color, Overflow, Radius, Shape, Space, TextTier, View, ViewTree};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: Color,
    card: Color,
    red: Color,
    orange: Color,
    green: Color,
    blue: Color,
    purple: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.07, 0.07, 0.10, 1.0),
            card: Color::srgba(0.12, 0.12, 0.16, 1.0),
            red: Color::srgba(0.90, 0.30, 0.30, 1.0),
            orange: Color::srgba(0.95, 0.60, 0.20, 1.0),
            green: Color::srgba(0.30, 0.80, 0.45, 1.0),
            blue: Color::srgba(0.30, 0.50, 0.95, 1.0),
            purple: Color::srgba(0.60, 0.35, 0.90, 1.0),
        }
    }
}

// ============================================================================
// Content builders
// ============================================================================

/// Creates colorful horizontal stripes as content to be masked.
fn color_stripes(theme: &Theme, size: f32) -> View {
    let stripe_h = size / 5.0;
    let colors = [
        theme.red,
        theme.orange,
        theme.green,
        theme.blue,
        theme.purple,
    ];

    let mut container = View::new().with_style(|s| s.size(size, size).column().gap(Space::Px(0.0)));

    for &color in &colors {
        container = container.child(
            View::new().with_style(move |s| s.width(size).height(stripe_h).background(color)),
        );
    }
    container
}

/// A labeled card containing a demo.
fn demo_card(theme: &Theme, label: &str, content: View) -> View {
    View::new()
        .with_style(|s| {
            s.background(theme.card)
                .corner_radius(Radius::Px(16.0))
                .padding(Space::Lg)
                .column()
                .gap(Space::Lg)
                .flex_grow(1.0)
                .align(AlignItems::Center)
        })
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Callout)
                .text_color(Color::srgba(0.65, 0.65, 0.72, 1.0)),
        )
        .child(
            View::new()
                .with_style(|s| s.flex_grow(1.0).center())
                .child(content),
        )
}

// ============================================================================
// Demo panels
// ============================================================================

/// Elliptical alpha mask — smooth circular content reveal.
fn ellipse_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(2.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Ellipse (feather: 2px)", masked)
}

/// Rounded rect with large feather — gradient-like edge fade.
fn soft_rect_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .corner_radius(Radius::Px(20.0))
                .alpha_mask(Shape::RoundedRect)
                .alpha_mask_feather(16.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Rounded Rect (feather: 16px)", masked)
}

/// Hexagonal alpha mask.
fn hexagon_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::hexagon())
                .alpha_mask_feather(2.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Hexagon (feather: 2px)", masked)
}

/// Star alpha mask with feathered edge.
fn star_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::star(5, lumina::CLASSIC_STAR_RATIO))
                .alpha_mask_feather(4.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Star (feather: 4px)", masked)
}

/// Very high feather — vignette effect.
fn vignette_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::RoundedRect)
                .alpha_mask_feather(40.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Vignette (feather: 40px)", masked)
}

/// Side-by-side: hard clip_shape vs soft alpha_mask.
fn comparison_demo(theme: &Theme) -> View {
    let hard = View::new()
        .with_style(|s| {
            s.size(100.0, 100.0)
                .clip_shape(Shape::Ellipse)
                .overflow(Overflow::Hidden)
        })
        .child(color_stripes(theme, 100.0));

    let soft = View::new()
        .with_style(|s| {
            s.size(100.0, 100.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(8.0)
        })
        .child(color_stripes(theme, 100.0));

    let content = View::new()
        .with_style(|s| s.row().gap(Space::Lg).center())
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Sm).align(AlignItems::Center))
                .child(hard)
                .child(
                    View::new()
                        .text("clip_shape")
                        .text_tier(TextTier::Footnote)
                        .text_color(Color::srgba(0.5, 0.5, 0.55, 1.0)),
                ),
        )
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Sm).align(AlignItems::Center))
                .child(soft)
                .child(
                    View::new()
                        .text("alpha_mask (8px)")
                        .text_tier(TextTier::Footnote)
                        .text_color(Color::srgba(0.5, 0.5, 0.55, 1.0)),
                ),
        );

    demo_card(theme, "Hard vs Soft Comparison", content)
}

// ============================================================================
// Root layout
// ============================================================================

fn build_ui(_w: f32, _h: f32) -> View {
    let theme = Theme::dark();

    View::new()
        .with_style(|s| {
            s.background(theme.bg)
                .padding(Space::Xl)
                .column()
                .gap(Space::Lg)
                .center()
                .align(AlignItems::Stretch)
                .flex_grow(1.0)
        })
        // Row 1: Basic shape masks
        .child(
            View::new()
                .with_style(|s| s.row().gap(Space::Lg).flex_grow(1.0))
                .child(ellipse_mask_demo(&theme))
                .child(soft_rect_demo(&theme))
                .child(hexagon_mask_demo(&theme)),
        )
        // Row 2: Advanced masks
        .child(
            View::new()
                .with_style(|s| s.row().gap(Space::Lg).flex_grow(1.0))
                .child(star_mask_demo(&theme))
                .child(vignette_demo(&theme))
                .child(comparison_demo(&theme)),
        )
}

// ============================================================================
// App
// ============================================================================

/// Static demo — the alpha masks don't animate, so the runner renders once
/// and then idles until an event (like a resize) arrives.
struct AlphaMaskApp;

impl App for AlphaMaskApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} - Alpha Mask Demo", lumina::VERSION);
        println!("Press Q or Escape to quit");
        println!();
        println!("Row 1: Ellipse, Soft Rounded Rect, Hexagon");
        println!("Row 2: Star, Vignette, Hard vs Soft Comparison");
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
        // Build and layout the view tree for the current window size.
        let ui = build_ui(frame.width, frame.height);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        frame
            .renderer
            .layout_view_tree(&mut tree, frame.width, frame.height, frame.dt)
            .expect("layout failed");

        // Render using clipped path (stencil + alpha mask + scissor).
        let clear = wgpu::Color {
            r: 0.07,
            g: 0.07,
            b: 0.10,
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
    AppLoop::new("Lumina - Alpha Mask Demo")
        .size(900, 600)
        .run(AlphaMaskApp)
        .expect("event loop failed");
}
