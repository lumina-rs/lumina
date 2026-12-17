//! Progressive blur — a blur whose radius varies across the element.
//!
//! `Filter::ProgressiveBlur { sigma, ramp }` blurs a subtree from sharp where
//! the [`BlurRamp`] reads 0 to a Gaussian-equivalent `sigma` where it reads 1.
//! The layer renders once into a mip-chained target; a resolve pass picks a
//! level of detail per pixel, so the cost does not grow with `sigma`.
//!
//! ```ignore
//! View::new()
//!     .with_style(|s| s.filter(Filter::progressive_blur(14.0, BlurRamp::vertical())))
//!     .child(content)
//! ```
//!
//! Four cards:
//! - **Content ramp** — the element's own content dissolves toward its top
//!   edge (`Style::filter`).
//! - **Fold line** — a linear ramp whose boundary sweeps across the content,
//!   the wipe a folding screen plays as one display hands off to the other.
//! - **Focus ring** — a radial ramp, sharp in the middle and soft outside.
//! - **Toolbar** — a bar over the content blurs what is *behind* it with a
//!   ramp (`Style::backdrop` + `backdrop_ramp`), the iOS scrim: sharp at the
//!   bar's bottom edge so the content reads right up to it, soft at the top.
//!
//! Controls:
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::api::{BlurRamp, Filter};
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{AlignItems, Color, Radius, Space, TextTier, View, ViewTree};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const CONTENT: f32 = 200.0;
const SIGMA: f32 = 14.0;

struct Theme {
    bg: Color,
    card: Color,
    label: Color,
    ink: Color,
    stripes: [Color; 4],
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.07, 0.07, 0.10, 1.0),
            card: Color::srgba(0.12, 0.12, 0.16, 1.0),
            label: Color::srgba(0.65, 0.65, 0.72, 1.0),
            ink: Color::srgba(0.95, 0.95, 0.98, 1.0),
            stripes: [
                Color::srgba(0.90, 0.30, 0.30, 1.0),
                Color::srgba(0.95, 0.60, 0.20, 1.0),
                Color::srgba(0.30, 0.80, 0.45, 1.0),
                Color::srgba(0.30, 0.50, 0.95, 1.0),
            ],
        }
    }
}

/// Text lines over coloured bands: structure at every scale, so a blur
/// gradient reads at a glance.
fn content(theme: &Theme) -> View {
    let mut column = View::new().with_style(|s| {
        s.size(CONTENT, CONTENT)
            .background(Color::srgba(0.16, 0.16, 0.22, 1.0))
            .corner_radius(Radius::Xl)
            .column()
            // The stripes below are `CONTENT - 24.0` wide: they fill this inset.
            .padding(Space::Px(12.0))
            .gap(Space::Md)
    });
    let lines = [
        "Two screens.",
        "One motion.",
        "Sharp where it matters,",
        "soft where it fades.",
    ];
    for (i, line) in lines.iter().enumerate() {
        column = column
            .child(View::new().with_style(move |s| {
                s.width(CONTENT - 24.0)
                    .height(10.0)
                    .corner_radius(Radius::Full)
                    .background(theme.stripes[i])
            }))
            .child(
                View::new()
                    .text(*line)
                    .text_tier(TextTier::Body)
                    .text_color(theme.ink),
            );
    }
    column
}

fn card(theme: &Theme, label: &str, body: View) -> View {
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
                .text_color(theme.label),
        )
        .child(
            View::new()
                .with_style(|s| s.flex_grow(1.0).center())
                .child(body),
        )
}

/// The content under a progressive blur of its own pixels.
fn content_ramp(theme: &Theme, ramp: BlurRamp) -> View {
    View::new()
        .with_style(move |s| s.filter(Filter::progressive_blur(SIGMA, ramp)))
        .child(content(theme))
}

/// The content with a toolbar band over its top: the band has no colour of
/// its own and blurs what is behind it, sharp along its bottom edge.
fn toolbar_over_content(theme: &Theme) -> View {
    const BAR: f32 = 64.0;
    View::new()
        .with_style(|s| s.size(CONTENT, CONTENT))
        .child(content(theme))
        .child(
            View::new()
                .with_style(|s| {
                    s.absolute()
                        .top(0.0)
                        .left(0.0)
                        .size(CONTENT, BAR)
                        .corner_radius(Radius::Xl)
                        .backdrop(SIGMA)
                        .backdrop_ramp(BlurRamp::vertical())
                })
                .child(
                    View::new()
                        .with_style(|s| s.absolute().right(12.0).top(10.0))
                        .text("Toolbar")
                        .text_tier(TextTier::Subheading)
                        .text_color(theme.ink),
                ),
        )
}

/// The fold line's position sweeps back and forth across the content; the
/// ramp softens over a quarter of the width on the blurred side of it.
fn fold_ramp(t: f32) -> BlurRamp {
    let x = 0.5 + 0.55 * (t * 0.9).sin();
    BlurRamp::linear([x, 0.5], [x + 0.25, 0.5])
}

fn build_ui(theme: &Theme, t: f32) -> View {
    View::new()
        .with_style(|s| {
            s.background(theme.bg)
                .padding(Space::Xl)
                .row()
                .gap(Space::Lg)
                .align(AlignItems::Stretch)
                .flex_grow(1.0)
        })
        .child(card(
            theme,
            "Content ramp — filter, vertical()",
            content_ramp(theme, BlurRamp::vertical()),
        ))
        .child(card(
            theme,
            "Fold line — linear(), animated",
            content_ramp(theme, fold_ramp(t)),
        ))
        .child(card(
            theme,
            "Focus ring — radial()",
            content_ramp(theme, BlurRamp::radial([0.5, 0.5], 0.15, 0.7)),
        ))
        .child(card(
            theme,
            "Toolbar — backdrop_ramp()",
            toolbar_over_content(theme),
        ))
}

struct ProgressiveBlurApp {
    theme: Theme,
    elapsed: f32,
}

impl App for ProgressiveBlurApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} - Progressive Blur Demo", lumina::VERSION);
        println!("Press Q or Escape to quit");
        Ok(())
    }

    fn is_animating(&self) -> bool {
        true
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
        self.elapsed += frame.dt;
        let ui = build_ui(&self.theme, self.elapsed);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");
        frame
            .renderer
            .layout_view_tree(&mut tree, frame.width, frame.height, frame.dt)
            .expect("layout failed");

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
    AppLoop::new("Lumina - Progressive Blur")
        .size(1180, 420)
        .run(ProgressiveBlurApp {
            theme: Theme::dark(),
            elapsed: 0.0,
        })
        .expect("event loop failed");
}
