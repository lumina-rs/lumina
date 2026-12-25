//! Shape Clipping & Alpha Mask Demo
//!
//! Demonstrates stencil path clipping (`clip_shape`) and smooth SDF-based
//! content masking (`alpha_mask`) side by side:
//! - Row 1 (Soft Alpha Masks): Ellipse (feather 2 px), Soft Rounded Card
//!   (feather 16 px), Hexagon (feather 2 px), and Starburst (feather 4 px).
//! - Row 2 (Vignette & Stencil Clips): Heavy Vignette (feather 40 px),
//!   Triangle Stencil, Nested Rounded + Ellipse Clip, and Hard Stencil vs Soft Mask.
//!
//! Controls:
//! - Q / Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, Overflow, Radius, Shape, Space, TextTier, TriangleDirection, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

struct Theme {
    bg: Color,
    card: Color,
    label: Color,
    subtle: Color,
    red: Color,
    orange: Color,
    yellow: Color,
    green: Color,
    blue: Color,
    purple: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.07, 0.07, 0.10, 1.0),
            card: Color::srgba(0.12, 0.12, 0.16, 1.0),
            label: Color::srgba(0.82, 0.84, 0.90, 1.0),
            subtle: Color::srgba(0.62, 0.64, 0.72, 1.0),
            red: Color::srgba(0.90, 0.30, 0.30, 1.0),
            orange: Color::srgba(0.95, 0.60, 0.20, 1.0),
            yellow: Color::srgba(0.95, 0.82, 0.24, 1.0),
            green: Color::srgba(0.30, 0.80, 0.45, 1.0),
            blue: Color::srgba(0.30, 0.50, 0.95, 1.0),
            purple: Color::srgba(0.60, 0.35, 0.90, 1.0),
        }
    }
}

fn color_stripes(theme: &Theme, size: f32) -> View {
    let stripe_h = size / 5.0;
    let colors = [
        theme.red,
        theme.orange,
        theme.green,
        theme.blue,
        theme.purple,
    ];

    let mut container = View::new().with_style(|s| s.size(size, size).column().gap(Space::None));
    for &color in &colors {
        container = container.child(
            View::new().with_style(move |s| s.width(size).height(stripe_h).background(color)),
        );
    }
    container
}

fn demo_card(theme: &Theme, label: &str, content: View) -> View {
    View::new()
        .with_style(|s| {
            s.background(theme.card)
                .corner_radius(Radius::Xl)
                .padding(Space::Lg)
                .column()
                .gap(Space::Md)
                .flex_grow(1.0)
                .align(AlignItems::Center)
        })
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Callout)
                .text_color(theme.label),
        )
        .child(
            View::new()
                .with_style(|s| s.flex_grow(1.0).center())
                .child(content),
        )
}

fn ellipse_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(132.0, 132.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(2.0)
        })
        .child(color_stripes(theme, 132.0));

    demo_card(theme, "Ellipse Mask (Feather 2 px)", masked)
}

fn soft_rect_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(132.0, 132.0)
                .corner_radius(Radius::Xl)
                .alpha_mask(Shape::RoundedRect)
                .alpha_mask_feather(16.0)
        })
        .child(color_stripes(theme, 132.0));

    demo_card(theme, "Soft Rounded Card (16 px)", masked)
}

fn hexagon_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(132.0, 132.0)
                .alpha_mask(Shape::hexagon())
                .alpha_mask_feather(2.0)
        })
        .child(color_stripes(theme, 132.0));

    demo_card(theme, "Hexagon Mask (Feather 2 px)", masked)
}

fn star_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(132.0, 132.0)
                .alpha_mask(Shape::star(5, lumina::CLASSIC_STAR_RATIO))
                .alpha_mask_feather(4.0)
        })
        .child(color_stripes(theme, 132.0));

    demo_card(theme, "Star Mask (Feather 4 px)", masked)
}

fn vignette_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(132.0, 132.0)
                .alpha_mask(Shape::RoundedRect)
                .alpha_mask_feather(36.0)
        })
        .child(color_stripes(theme, 132.0));

    demo_card(theme, "Vignette Fade (36 px)", masked)
}

fn triangle_stencil_demo(theme: &Theme) -> View {
    let clipped = View::new()
        .with_style(|s| {
            s.size(132.0, 126.0)
                .clip_shape(Shape::triangle(TriangleDirection::Up))
                .overflow(Overflow::Hidden)
        })
        .child(color_stripes(theme, 132.0));

    demo_card(theme, "Triangle Stencil Clip", clipped)
}

fn nested_clip_demo(theme: &Theme) -> View {
    let nested =
        View::new()
            .with_style(|s| {
                s.size(144.0, 114.0)
                    .corner_radius(Radius::Lg)
                    .overflow(Overflow::Hidden)
                    .background(Color::srgba(0.18, 0.20, 0.28, 1.0))
                    .center()
            })
            .child(
                View::new()
                    .with_style(|s| {
                        s.size(110.0, 92.0)
                            .clip_shape(Shape::Ellipse)
                            .overflow(Overflow::Hidden)
                    })
                    .child(
                        View::new()
                            .with_style(|s| s.size(110.0, 92.0).column().gap(Space::None))
                            .child(View::new().with_style(|s| {
                                s.width(110.0).flex_grow(1.0).background(theme.blue)
                            }))
                            .child(View::new().with_style(|s| {
                                s.width(110.0).flex_grow(1.0).background(theme.yellow)
                            }))
                            .child(View::new().with_style(|s| {
                                s.width(110.0).flex_grow(1.0).background(theme.green)
                            })),
                    ),
            );

    demo_card(theme, "Nested Shape Clip", nested)
}

fn comparison_demo(theme: &Theme) -> View {
    let hard = View::new()
        .with_style(|s| {
            s.size(92.0, 92.0)
                .clip_shape(Shape::Ellipse)
                .overflow(Overflow::Hidden)
        })
        .child(color_stripes(theme, 92.0));

    let soft = View::new()
        .with_style(|s| {
            s.size(92.0, 92.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(8.0)
        })
        .child(color_stripes(theme, 92.0));

    let content = View::new()
        .with_style(|s| s.row().gap(Space::Md).center())
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Xs).align(AlignItems::Center))
                .child(hard)
                .child(
                    View::new()
                        .text("Hard Stencil")
                        .text_tier(TextTier::Footnote)
                        .text_color(theme.subtle),
                ),
        )
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Xs).align(AlignItems::Center))
                .child(soft)
                .child(
                    View::new()
                        .text("Feathered (8 px)")
                        .text_tier(TextTier::Footnote)
                        .text_color(theme.subtle),
                ),
        );

    demo_card(theme, "Hard vs Soft Edge", content)
}

fn build_ui() -> View {
    let theme = Theme::dark();

    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .background(theme.bg)
                .padding(Space::Xl)
                .column()
                .gap(Space::Lg)
                .center()
                .align(AlignItems::Stretch)
        })
        .child(
            View::new()
                .with_style(|s| s.row().gap(Space::Lg).flex_grow(1.0))
                .child(ellipse_mask_demo(&theme))
                .child(soft_rect_demo(&theme))
                .child(hexagon_mask_demo(&theme))
                .child(star_mask_demo(&theme)),
        )
        .child(
            View::new()
                .with_style(|s| s.row().gap(Space::Lg).flex_grow(1.0))
                .child(vignette_demo(&theme))
                .child(triangle_stencil_demo(&theme))
                .child(nested_clip_demo(&theme))
                .child(comparison_demo(&theme)),
        )
}

struct AlphaMaskApp {
    tree: Option<ViewTree>,
}

impl AlphaMaskApp {
    fn new() -> Self {
        Self { tree: None }
    }
}

impl App for AlphaMaskApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} - Alpha Mask & Shape Clip Demo", lumina::VERSION);
        println!("Press Q or Escape to quit");
        let mut tree = ViewTree::new(build_ui()).expect("failed to create view tree");
        let (w, h) = renderer.size();
        renderer
            .layout_view_tree(&mut tree, w, h, 0.0)
            .expect("layout failed");
        self.tree = Some(tree);
        Ok(())
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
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
        let tree = match self.tree.as_mut() {
            Some(tree) => tree,
            None => return Ok(()),
        };
        frame
            .renderer
            .layout_view_tree(tree, frame.width, frame.height, frame.dt)
            .expect("layout failed");

        let bg = Theme::dark().bg;
        let clear = wgpu::Color {
            r: f64::from(bg.linear_r()),
            g: f64::from(bg.linear_g()),
            b: f64::from(bg.linear_b()),
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear, frame.time)?
            .view_tree(tree)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina - Alpha Mask & Clip Demo")
        .size(1100, 620)
        .run(AlphaMaskApp::new())
        .expect("event loop failed");
}
