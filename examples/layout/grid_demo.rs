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

fn build_ui(width: f32, height: f32, hint: &str) -> View {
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
        grid = grid.child(card(index).key(format!("card-{index}")));
    }

    let header = View::new()
        .key("header")
        .text(hint)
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

struct GridDemo {
    tree: Option<ViewTree>,
}

impl GridDemo {
    fn new() -> Self {
        Self { tree: None }
    }

    fn rebuild_tree(&mut self, renderer: &mut Renderer) {
        let (w, h) = renderer.size();
        let placeholder_hint =
            "Responsive CSS Grid (min 220 px columns)  ·  Resize window to reflow  ·  Q/Esc: Quit";
        let ui = build_ui(w, h, placeholder_hint);
        let tree = self
            .tree
            .get_or_insert_with(|| ViewTree::new(build_ui(w, h, placeholder_hint)).expect("tree"));
        let _ = tree.set_root(ui);
        renderer
            .layout_view_tree(tree, w, h, 0.0)
            .expect("layout computation failed");

        // Derive the laid-out column count directly from the first card's width vs grid width.
        if let (Some((_, grid_bounds)), Some((_, c0_bounds))) =
            (tree.view_by_key("grid"), tree.view_by_key("card-0"))
        {
            let cols = if c0_bounds.width > 0.0 && grid_bounds.width > 0.0 {
                // Card 0 spans 2 columns when >= 2 fit, otherwise 1.
                let first_col_w = tree
                    .view_by_key("card-1")
                    .map(|(_, b)| b.width)
                    .unwrap_or(c0_bounds.width);
                let gap = renderer.design_tokens().space(Space::Lg);
                ((grid_bounds.width + gap) / (first_col_w + gap))
                    .round()
                    .max(1.0) as usize
            } else {
                1
            };
            let hint = format!(
                "Responsive Grid — {cols} columns at {w:.0} px  ·  Resize window to reflow  ·  Q/Esc: Quit"
            );
            let _ = tree.set_root(build_ui(w, h, &hint));
            renderer
                .layout_view_tree(tree, w, h, 0.0)
                .expect("layout computation failed");
        }
    }
}

impl App for GridDemo {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        self.rebuild_tree(renderer);
        println!("Lumina CSS Grid Demo - Responsive Cards");
        println!("=======================================");
        println!();
        println!("Resize the window — the column count follows the container width.");
        println!("Q/Escape: quit");
        Ok(())
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. }
                if event.state.is_pressed()
                    && matches!(
                        event.physical_key,
                        PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ)
                    ) =>
            {
                cx.exit();
            }
            WindowEvent::Resized(_) => {
                self.rebuild_tree(cx.renderer);
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let clear_color = wgpu::Color {
            r: BG.linear_r() as f64,
            g: BG.linear_g() as f64,
            b: BG.linear_b() as f64,
            a: 1.0,
        };
        let mut f = frame.renderer.frame(clear_color, frame.time)?;
        if let Some(tree) = self.tree.as_mut() {
            f = f.view_tree(tree);
        }
        f.present()?;
        Ok(())
    }
}

fn main() {
    AppLoop::new("Lumina CSS Grid Demo - Responsive Cards")
        .size(960, 640)
        .run(GridDemo::new())
        .expect("Event loop error");
}
