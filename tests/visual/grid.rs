//! Golden image tests for CSS Grid layout (`Style::grid_columns` etc.).
//!
//! These exercise the full pipeline — Style → taffy grid layout → scene
//! generation → render — for the representative grid shapes: the auto-fill
//! card grid at two container widths (the motivating responsive behavior),
//! spanning items, a mixed explicit template with line placement, and
//! column auto-flow.

use lumina::api::{Color, GridPlacement, GridTrack, RepeatCount, TrackBound, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{Radius, Space};

fn card_color(index: usize) -> Color {
    let palette = [
        Color::srgb(0.86, 0.34, 0.34),
        Color::srgb(0.92, 0.62, 0.25),
        Color::srgb(0.34, 0.72, 0.42),
        Color::srgb(0.27, 0.55, 0.88),
        Color::srgb(0.58, 0.42, 0.86),
        Color::srgb(0.85, 0.44, 0.68),
    ];
    palette[index % palette.len()]
}

/// A labeled card. Text is deliberate: quad-only fixtures skip the text
/// path entirely and have let regressions ship green before.
fn card(label: &'static str, color_index: usize) -> View {
    View::new()
        .text(label)
        .font_size(20.0)
        .with_style(move |s| {
            s.background(card_color(color_index))
                .corner_radius(Radius::Px(10.0))
                .padding(Space::Px(10.0))
                .text_color(Color::WHITE)
        })
}

/// Renders `root` through the ViewTree scene path and compares against the
/// committed golden. The fixture must produce text (see [`card`]).
fn render_grid_golden(name: &str, width: u32, height: u32, root: View) {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(width, height))
        .expect("Failed to create harness");

    let mut tree = ViewTree::new(root).expect("Failed to create ViewTree");
    tree.compute_layout(width as f32, height as f32)
        .expect("Layout failed");

    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    assert!(
        !scene.text.is_empty(),
        "fixture must produce text through scene generation"
    );

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let result = harness
        .render_clipped_groups_and_compare(
            &format!("grid/{name}"),
            &scene.quad_groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "{name}: visual regression — {:.2}% different",
        result.diff_percentage()
    );
}

/// Root canvas with padding around a single grid child.
fn canvas(width: f32, height: f32, grid: View) -> View {
    View::new()
        .with_style(move |s| {
            s.width(width)
                .height(height)
                .background(Color::srgb(0.09, 0.09, 0.12))
                .padding(Space::Px(16.0))
        })
        .child(grid)
}

/// The responsive card template: as many ≥140px equal columns as fit.
fn auto_fill_card_grid() -> View {
    let mut grid = View::new().with_style(|s| {
        s.width_percent(100.0)
            .grid_columns([GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(140.0),
                    TrackBound::Fr(1.0),
                )],
            )])
            .grid_auto_rows([GridTrack::Px(90.0)])
            .gap(Space::Px(12.0))
    });
    for (i, label) in ["One", "Two", "Three", "Four", "Five", "Six"]
        .into_iter()
        .enumerate()
    {
        grid = grid.child(card(label, i));
    }
    grid
}

/// Wide container: 488px of grid width → 3 columns, 2 rows.
#[test]
#[ignore = "requires GPU backend"]
fn golden_grid_auto_fill_wide() {
    render_grid_golden(
        "auto_fill_wide",
        520,
        260,
        canvas(520.0, 260.0, auto_fill_card_grid()),
    );
}

/// Narrow container, same tree: 328px of grid width → 2 columns, 3 rows.
/// Paired with `golden_grid_auto_fill_wide` this is the motivating story:
/// the column count comes from the container's laid-out width.
#[test]
#[ignore = "requires GPU backend"]
fn golden_grid_auto_fill_narrow() {
    render_grid_golden(
        "auto_fill_narrow",
        360,
        360,
        canvas(360.0, 360.0, auto_fill_card_grid()),
    );
}

/// A featured card spanning two of three equal columns.
#[test]
#[ignore = "requires GPU backend"]
fn golden_grid_column_span() {
    let featured = View::new()
        .text("Featured")
        .font_size(20.0)
        .with_style(|s| {
            s.background(card_color(3))
                .corner_radius(Radius::Px(10.0))
                .padding(Space::Px(10.0))
                .text_color(Color::WHITE)
                .grid_column_span(2)
        });
    let grid = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .grid_columns([GridTrack::Fr(1.0), GridTrack::Fr(1.0), GridTrack::Fr(1.0)])
                .grid_auto_rows([GridTrack::Px(90.0)])
                .gap(Space::Px(12.0))
        })
        .child(featured)
        .child(card("Two", 1))
        .child(card("Three", 2))
        .child(card("Four", 4));
    render_grid_golden("column_span", 520, 260, canvas(520.0, 260.0, grid));
}

/// A dashboard template mixing px, fr, and minmax tracks with explicit
/// line placement: a header spanning every column, then auto-placed panes.
#[test]
#[ignore = "requires GPU backend"]
fn golden_grid_dashboard_template() {
    let header = View::new().text("Header").font_size(20.0).with_style(|s| {
        s.background(Color::srgb(0.20, 0.22, 0.30))
            .corner_radius(Radius::Px(10.0))
            .padding(Space::Px(10.0))
            .text_color(Color::WHITE)
            .grid_column(GridPlacement::LineRange(1, -1))
    });
    let grid = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .grid_columns([
                    GridTrack::Px(120.0),
                    GridTrack::Fr(1.0),
                    GridTrack::minmax(TrackBound::Px(80.0), TrackBound::Px(120.0)),
                ])
                .grid_rows([GridTrack::Px(56.0), GridTrack::Fr(1.0)])
                .gap(Space::Px(12.0))
        })
        .child(header)
        .child(card("Nav", 2))
        .child(card("Main", 3))
        .child(card("Aside", 5));
    render_grid_golden("dashboard_template", 520, 300, canvas(520.0, 300.0, grid));
}

/// Column auto-flow: two fixed rows, items flow top-to-bottom then right
/// into implicit 110px columns.
#[test]
#[ignore = "requires GPU backend"]
fn golden_grid_auto_flow_column() {
    let mut grid = View::new().with_style(|s| {
        s.height_percent(100.0)
            .grid_rows([GridTrack::Fr(1.0), GridTrack::Fr(1.0)])
            .grid_auto_columns([GridTrack::Px(110.0)])
            .grid_auto_flow(lumina::GridAutoFlow::Column)
            .gap(Space::Px(12.0))
    });
    for (i, label) in ["A", "B", "C", "D", "E", "F"].into_iter().enumerate() {
        grid = grid.child(card(label, i));
    }
    render_grid_golden("auto_flow_column", 520, 260, canvas(520.0, 260.0, grid));
}
