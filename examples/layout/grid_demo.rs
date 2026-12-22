//! CSS Grid Demo - Responsive Card Grid
//!
//! Demonstrates `display: grid` on the Style API:
//!
//! - **Auto-fill columns**: `repeat(auto-fill, minmax(220px, 1fr))` — the
//!   column count comes from the container's laid-out width, recomputed
//!   every layout pass. Resize the window and watch the cards reflow with
//!   no build-time width math.
//! - **Spanning items**: the featured card spans two columns via
//!   `grid_column_span(2)`.
//! - **Implicit rows**: `grid_auto_rows` gives every row a uniform height.
//!
//! ## Key API Pattern
//!
//! ```ignore
//! Style::new()
//!     .grid_columns([GridTrack::repeat(
//!         RepeatCount::AutoFill,
//!         vec![GridTrack::minmax(TrackBound::Px(220.0), TrackBound::Fr(1.0))],
//!     )])
//!     .grid_auto_rows([GridTrack::Px(120.0)])
//!     .gap(Space::Lg)
//! ```
//!
//! Controls:
//! - Resize the window to change the column count
//! - Press Q/Escape to quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    Color, GridTrack, Radius, Renderer, RepeatCount, Space, TextTier, TrackBound, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const BG: Color = Color::rgb(23, 23, 31);
const CARD_TITLES: [&str; 9] = [
    "Featured",
    "Analytics",
    "Reports",
    "Inbox",
    "Calendar",
    "Contacts",
    "Settings",
    "Billing",
    "Support",
];

fn card_color(index: usize) -> Color {
    let palette = [
        Color::srgb(0.27, 0.55, 0.88),
        Color::srgb(0.86, 0.34, 0.34),
        Color::srgb(0.92, 0.62, 0.25),
        Color::srgb(0.34, 0.72, 0.42),
        Color::srgb(0.58, 0.42, 0.86),
        Color::srgb(0.85, 0.44, 0.68),
    ];
    palette[index % palette.len()]
}

fn card(index: usize) -> View {
    View::new()
        .text(CARD_TITLES[index])
        .text_tier(TextTier::Subtitle)
        .with_style(move |s| {
            let s = s
                .background(card_color(index))
                .corner_radius(Radius::Xl)
                .padding(Space::Lg)
                .text_color(Color::WHITE);
            // The featured card spans two columns; auto-placement flows the
            // rest around it, exactly as in CSS.
            if index == 0 { s.grid_column_span(2) } else { s }
        })
}

fn build_ui(width: f32, height: f32, columns_hint: &str) -> View {
    let mut grid = View::new().key("grid").with_style(|s| {
        s.width_percent(100.0)
            .grid_columns([GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(220.0),
                    TrackBound::Fr(1.0),
                )],
            )])
            .grid_auto_rows([GridTrack::Px(120.0)])
            .gap(Space::Lg)
    });
    for index in 0..CARD_TITLES.len() {
        grid = grid.child(card(index));
    }

    let header = View::new()
        .text(columns_hint)
        .text_tier(TextTier::Callout)
        .with_style(|s| s.height(28.0).text_color(Color::srgb(0.62, 0.64, 0.72)));

    View::new()
        .with_style(move |s| {
            s.width(width)
                .height(height)
                .column()
                .padding(Space::Xl)
                .gap(Space::Lg)
                .background(BG)
        })
        .child(header)
        .child(grid)
}

struct GridDemo;

impl App for GridDemo {
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        println!("Lumina CSS Grid Demo - Responsive Cards");
        println!("=======================================");
        println!();
        println!("  Style::new().grid_columns([GridTrack::repeat(");
        println!("      RepeatCount::AutoFill,");
        println!("      vec![GridTrack::minmax(TrackBound::Px(220.0), TrackBound::Fr(1.0))],");
        println!("  )])");
        println!();
        println!("Resize the window — the column count follows the container width.");
        println!("Q/Escape: quit");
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
        let (w, h) = (frame.width, frame.height);

        // The native grid recomputes the column count from the container
        // width at layout time; this hint just narrates it in the header,
        // from the same tokens the page's padding and gap resolve against.
        let tokens = frame.renderer.design_tokens();
        let gap = tokens.space(Space::Lg);
        let content = w - 2.0 * tokens.space(Space::Xl);
        let columns = (((content + gap) / (220.0 + gap)).floor() as usize).max(1);
        let hint = format!(
            "repeat(auto-fill, minmax(220px, 1fr)) — {columns} columns at {w:.0}px  ·  Resize window to reflow columns | Q/Esc: Quit"
        );

        let ui = build_ui(w, h, &hint);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        #[cfg(feature = "text")]
        {
            let text_renderer = frame
                .renderer
                .compositor_mut()
                .text_renderer_mut()
                .expect("renderer should have text support");
            tree.compute_layout_with_text(w, h, text_renderer)
                .expect("layout computation failed");
        }
        #[cfg(not(feature = "text"))]
        tree.compute_layout(w, h)
            .expect("layout computation failed");

        let quads = tree.generate_quads();

        #[cfg(feature = "text")]
        {
            let positioned_text = tree.generate_positioned_text(None);
            frame
                .renderer
                .compositor_mut()
                .queue_positioned_text(positioned_text.to_vec());
        }

        let clear_color = wgpu::Color {
            r: BG.linear_r() as f64,
            g: BG.linear_g() as f64,
            b: BG.linear_b() as f64,
            a: 1.0,
        };
        frame
            .renderer
            .frame(clear_color, frame.time)?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    AppLoop::new("Lumina CSS Grid Demo - Responsive Cards")
        .size(960, 640)
        .run(GridDemo)
        .expect("Event loop error");
}
