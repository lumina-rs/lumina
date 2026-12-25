//! Wide-gamut Display P3 SDR swapchain demo.
//!
//! Opts the window into [`ColorGamut::DisplayP3`] without enabling the `hdr`
//! feature and compares sRGB primaries (top row) against Display P3 primaries
//! (bottom row) plus an Oklab wide-gamut gradient bar.
//!
//! Run with:
//! ```bash
//! cargo run --release --example display_p3_demo
//! ```
//! Or capture headlessly:
//! ```bash
//! cargo run --release --example display_p3_demo -- --snap /tmp/display_p3_demo.png --scale 2
//! ```

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, ColorGamut, Gradient, JustifyContent, Radius, Renderer, Space, Style,
    TextTier, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

struct DisplayP3Demo {
    tree: Option<ViewTree>,
    status: String,
}

impl DisplayP3Demo {
    fn new() -> Self {
        Self {
            tree: None,
            status: String::new(),
        }
    }

    fn build_ui(&mut self) {
        let pairs: [(&str, Color, Color); 6] = [
            (
                "Red",
                Color::rgb(255, 0, 0),
                Color::display_p3(1.0, 0.0, 0.0),
            ),
            (
                "Green",
                Color::rgb(0, 255, 0),
                Color::display_p3(0.0, 1.0, 0.0),
            ),
            (
                "Blue",
                Color::rgb(0, 0, 255),
                Color::display_p3(0.0, 0.0, 1.0),
            ),
            (
                "Cyan",
                Color::rgb(0, 255, 255),
                Color::display_p3(0.0, 1.0, 1.0),
            ),
            (
                "Magenta",
                Color::rgb(255, 0, 255),
                Color::display_p3(1.0, 0.0, 1.0),
            ),
            (
                "Orange",
                Color::rgb(255, 128, 0),
                Color::display_p3(1.0, 0.5, 0.0),
            ),
        ];

        let swatch_columns: Vec<View> = pairs
            .into_iter()
            .map(|(name, srgb, p3)| {
                View::new()
                    .style(Style::new().column().gap(Space::Sm).flex_grow(1.0))
                    .child(
                        View::new().style(
                            Style::new()
                                .height(110.0)
                                .corner_radius(Radius::Lg)
                                .background(srgb)
                                .border(1.0, Color::rgba(255, 255, 255, 36)),
                        ),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .height(110.0)
                                .corner_radius(Radius::Lg)
                                .background(p3)
                                .border(1.0, Color::rgba(255, 255, 255, 36)),
                        ),
                    )
                    .child(
                        View::new()
                            .text(name)
                            .text_tier(TextTier::Footnote)
                            .style(Style::new().text_color(Color::rgb(210, 214, 224))),
                    )
            })
            .collect();

        let p3_gradient = Gradient::linear(0.0)
            .stop(Color::display_p3(1.0, 0.0, 0.0), 0.0)
            .stop(Color::display_p3(1.0, 0.85, 0.0), 0.33)
            .stop(Color::display_p3(0.0, 1.0, 0.4), 0.66)
            .stop(Color::display_p3(0.0, 0.65, 1.0), 1.0)
            .in_oklab()
            .build();

        let root = View::new()
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height_percent(100.0)
                    .column()
                    .padding(Space::Xxl)
                    .gap(Space::Lg)
                    .background(Color::rgb(18, 20, 26)),
            )
            .child(
                View::new()
                    .style(
                        Style::new()
                            .row()
                            .align(AlignItems::Center)
                            .justify(JustifyContent::SpaceBetween),
                    )
                    .child(
                        View::new()
                            .text("Display P3 Wide-Gamut SDR")
                            .text_tier(TextTier::Title)
                            .style(Style::new().text_color(Color::WHITE)),
                    )
                    .child(
                        View::new()
                            .text(&self.status)
                            .text_tier(TextTier::Footnote)
                            .style(
                                Style::new()
                                    .text_color(Color::rgb(170, 212, 255))
                                    .padding_vh(Space::Xs, Space::Md)
                                    .corner_radius(Radius::Md)
                                    .background(Color::rgba(255, 255, 255, 18)),
                            ),
                    ),
            )
            .child(
                View::new()
                    .text(
                        "Top row: sRGB (color-managed inside P3)  |  Bottom row: Display P3 wide-gamut primaries",
                    )
                    .text_tier(TextTier::Callout)
                    .style(Style::new().text_color(Color::rgb(168, 174, 188))),
            )
            .child(
                View::new()
                    .style(Style::new().row().gap(Space::Md))
                    .children(swatch_columns),
            )
            .child(
                View::new()
                    .text("Oklab wide-gamut Display P3 gradient")
                    .text_tier(TextTier::Callout)
                    .style(Style::new().text_color(Color::rgb(168, 174, 188))),
            )
            .child(
                View::new().style(
                    Style::new()
                        .height(64.0)
                        .corner_radius(Radius::Lg)
                        .inline_gradient(p3_gradient)
                        .border(1.0, Color::rgba(255, 255, 255, 36)),
                ),
            );

        self.tree = ViewTree::new(root).ok();
    }
}

impl App for DisplayP3Demo {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        let gamut = match renderer.active_color_gamut() {
            ColorGamut::DisplayP3 => "Display P3",
            ColorGamut::Srgb => "sRGB",
            _ => "Extended",
        };
        let space = match renderer.surface_color_space() {
            wgpu::SurfaceColorSpace::DisplayP3 => "Display P3 Swapchain",
            _ => "sRGB Swapchain",
        };
        self.status = format!("Active Gamut: {gamut}  \u{00b7}  Output: {space}");
        self.build_ui();
        Ok(())
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
            && event.physical_key == PhysicalKey::Code(KeyCode::Escape)
        {
            cx.exit();
        }
        if let Some(tree) = &mut self.tree {
            cx.renderer.dispatch_to_tree(tree, event);
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if self.tree.is_none() {
            self.build_ui();
        }
        let clear = wgpu::Color {
            r: 0.01,
            g: 0.01,
            b: 0.02,
            a: 1.0,
        };
        let mut f = frame.renderer.frame(clear, frame.time)?;
        if let Some(tree) = &mut self.tree {
            f = f.view_tree(tree);
        }
        f.present()?;
        Ok(())
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    if let Err(err) = AppLoop::new("Lumina — Display P3 Wide-Gamut SDR")
        .size(960, 480)
        .color_gamut(ColorGamut::DisplayP3)
        .run(DisplayP3Demo::new())
    {
        eprintln!("display_p3_demo failed: {err}");
    }
}
