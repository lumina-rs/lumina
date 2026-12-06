//! CSS Grid layout (`Style::grid_columns` etc.) through the whole pipeline:
//! Style → taffy grid layout → scene generation → render, for the
//! representative grid shapes: the auto-fill card grid at two container
//! widths (the motivating responsive behaviour), spanning items, a mixed
//! explicit template with line placement, and column auto-flow.
//!
//! Each test states where the grid puts every card, reads the cards' bounds
//! back from the laid-out tree, and checks the render agrees: every pixel
//! clear of a card's rounded edge is the canvas or the card, except where
//! the card's label inks it, and every label inks. Every scene also goes to
//! review under its old golden's name.

use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::{Frame, linear_rgb};
use crate::common::rounded_rect::RoundedRect;
use lumina::api::{Color, GridPlacement, GridTrack, RepeatCount, TrackBound, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{Radius, Space};

const CANVAS: Color = Color::rgb(23, 23, 31);
const RADIUS: f32 = 10.0;
const PADDING: f32 = 10.0;

const PALETTE: [Color; 6] = [
    Color::rgb(219, 87, 87),
    Color::rgb(235, 158, 64),
    Color::rgb(87, 184, 107),
    Color::rgb(69, 140, 224),
    Color::rgb(148, 107, 219),
    Color::rgb(217, 112, 173),
];

/// A card with a white label, keyed by it. Text is deliberate: quad-only
/// fixtures skip the text path entirely and have let regressions ship green
/// before.
fn card(label: &'static str, color: Color) -> View {
    View::new()
        .key(label)
        .text(label)
        .font_size(20.0)
        .with_style(move |s| {
            s.background(color)
                .corner_radius(Radius::Px(RADIUS))
                .padding(Space::Px(PADDING))
                .text_color(Color::WHITE)
        })
}

/// Root canvas with padding around a single grid child.
fn canvas(width: f32, height: f32, grid: View) -> View {
    View::new()
        .with_style(move |s| {
            s.width(width)
                .height(height)
                .background(CANVAS)
                .padding(Space::Px(16.0))
        })
        .child(grid)
}

/// Where the grid must put one card, and its colour.
struct Placed {
    label: &'static str,
    color: Color,
    rect: [f32; 4],
}

impl Placed {
    /// A card the grid puts at `[x, y, width, height]`, laid out on whole
    /// pixels: layout rounds each edge to the nearest one, so a track's
    /// width is the difference of its rounded edges.
    fn new(label: &'static str, color: Color, [x, y, width, height]: [f32; 4]) -> Self {
        let (left, top) = (x.round(), y.round());
        let rect = [
            left,
            top,
            (x + width).round() - left,
            (y + height).round() - top,
        ];
        Self { label, color, rect }
    }
}

/// Lays `root` out with bundled-font text measurement on CPU, asserts each of
/// `cards` sits at its rect, and asserts scene generation emits a matching quad
/// and in-bounds label for every card without touching the GPU.
fn assert_grid_layout(name: &str, (width, height): (u32, u32), root: View, cards: &[Placed]) {
    let mut tree = ViewTree::new(root).expect("tree");
    let mut text_renderer = lumina::text::TextRenderer::new_bundled();
    tree.compute_layout_with_text(width as f32, height as f32, &mut text_renderer)
        .expect("layout");
    for card in cards {
        let (_, bounds) = tree.view_by_key(card.label).expect("a keyed card");
        let got = [bounds.x, bounds.y, bounds.width, bounds.height];
        assert!(
            got.iter().zip(card.rect).all(|(a, b)| (a - b).abs() < 1e-3),
            "{name}: {} is laid out at {got:?}, not {:?}",
            card.label,
            card.rect
        );
    }

    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    let quads: Vec<[f32; 4]> = scene
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .map(|q| [q.position[0], q.position[1], q.size[0], q.size[1]])
        .collect();
    for card in cards {
        assert!(
            quads
                .iter()
                .any(|q| q.iter().zip(card.rect).all(|(a, b)| (a - b).abs() < 1e-3)),
            "{name}: {} has no quad at {:?} in scene (quads: {quads:?})",
            card.label,
            card.rect
        );
        let text = scene
            .text
            .iter()
            .find(|text| text.text == card.label)
            .unwrap_or_else(|| panic!("{name}: {} has no label in the scene", card.label));
        let label = [text.x, text.y, text.width, text.height];
        let [lx, ly, lw, lh] = label;
        let [cx, cy, cw, ch] = card.rect;
        assert!(
            lx >= cx + PADDING && ly >= cy && lx + lw <= cx + cw && ly + lh <= cy + ch,
            "{name}: {}'s label {label:?} lies on its card, past its leading padding",
            card.label
        );
    }
}

/// Lays `root` out in a `width × height` frame, asserts each of `cards` sits
/// at its rect, renders the tree, and asserts the render shows the cards
/// there with their labels.
fn assert_grid(name: &str, (width, height): (u32, u32), root: View, cards: &[Placed]) {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    for card in cards {
        let (_, bounds) = tree.view_by_key(card.label).expect("a keyed card");
        let got = [bounds.x, bounds.y, bounds.width, bounds.height];
        assert!(
            got.iter().zip(card.rect).all(|(a, b)| (a - b).abs() < 1e-3),
            "{name}: {} is laid out at {got:?}, not {:?}",
            card.label,
            card.rect
        );
    }

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(width, height)).expect("harness");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    let labels: Vec<[f32; 4]> = cards
        .iter()
        .map(|card| {
            let text = scene
                .text
                .iter()
                .find(|text| text.text == card.label)
                .unwrap_or_else(|| panic!("{name}: {} has no label in the scene", card.label));
            [text.x, text.y, text.width, text.height]
        })
        .collect();
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("frame renders");
    let frame = Frame::new(pixels, width, height);
    frame.capture(&format!("grid/{name}"));

    let shapes: Vec<RoundedRect> = cards
        .iter()
        .map(|card| RoundedRect::uniform(card.rect, RADIUS))
        .collect();
    let in_label = |[x, y, w, h]: [f32; 4], px: u32, py: u32| {
        let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
        (x..x + w).contains(&cx) && (y..y + h).contains(&cy)
    };
    frame.assert_stores(0, &format!("{name}: cards and canvas"), |x, y| {
        let mut on = None;
        for (i, shape) in shapes.iter().enumerate() {
            let d = shape.distance(x, y);
            if d.abs() <= CLEAR_OF_EDGE {
                return None;
            }
            if d < 0.0 {
                on = Some(i);
            }
        }
        match on {
            None => Some(linear_rgb(CANVAS)),
            Some(i) if in_label(labels[i], x, y) => None,
            Some(i) => Some(linear_rgb(cards[i].color)),
        }
    });

    for ((card, label), shape) in cards.iter().zip(&labels).zip(&shapes) {
        let [lx, ly, lw, lh] = *label;
        let [cx, cy, cw, ch] = card.rect;
        assert!(
            lx >= cx + PADDING && ly >= cy && lx + lw <= cx + cw && ly + lh <= cy + ch,
            "{name}: {}'s label {label:?} lies on its card, past its leading padding",
            card.label
        );
        // White ink can only brighten the card under it; the strokes it
        // covers fully are brighter than any card colour.
        let card_bytes = frame_bytes(card.color);
        let mut inked = 0;
        for (x, y) in frame.coordinates() {
            if !in_label(*label, x, y) || shape.distance(x, y) > -CLEAR_OF_EDGE {
                continue;
            }
            let pixel = frame.at(x, y);
            assert!(
                (0..3).all(|c| pixel[c] >= card_bytes[c]),
                "{name}: ({x}, {y}) in {}'s label is {pixel:?}, darker than the card",
                card.label
            );
            if pixel[..3].iter().all(|&c| c >= 245) {
                inked += 1;
            }
        }
        assert!(
            inked >= 10,
            "{name}: {}'s label inks {inked} pixels fully",
            card.label
        );
    }
}

/// The bytes an sRGB target stores for an opaque `color`.
fn frame_bytes(color: Color) -> [u8; 3] {
    linear_rgb(color).map(crate::common::frame::srgb_byte)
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
    for (label, color) in ["One", "Two", "Three", "Four", "Five", "Six"]
        .into_iter()
        .zip(PALETTE)
    {
        grid = grid.child(card(label, color));
    }
    grid
}

/// The six auto-fill cards in `columns` equal columns from (16, 16), 90 px
/// rows and 12 px gaps.
fn auto_fill_cards(columns: usize, grid_width: f32) -> Vec<Placed> {
    let width = (grid_width - 12.0 * (columns as f32 - 1.0)) / columns as f32;
    ["One", "Two", "Three", "Four", "Five", "Six"]
        .into_iter()
        .zip(PALETTE)
        .enumerate()
        .map(|(i, (label, color))| {
            let x = 16.0 + (width + 12.0) * (i % columns) as f32;
            let y = 16.0 + 102.0 * (i / columns) as f32;
            Placed::new(label, color, [x, y, width, 90.0])
        })
        .collect()
}

/// Wide container: 488px of grid width fits three 140 px columns, 2 rows.
#[test]
fn auto_fill_fits_three_columns_in_a_wide_grid() {
    assert_grid_layout(
        "auto_fill_wide",
        (520, 260),
        canvas(520.0, 260.0, auto_fill_card_grid()),
        &auto_fill_cards(3, 488.0),
    );
}

/// Narrow container, same tree: 328px of grid width fits two, 3 rows.
/// Paired with the wide grid this is the motivating story: the column count
/// comes from the container's laid-out width.
#[test]
fn auto_fill_fits_two_columns_in_a_narrow_grid() {
    assert_grid_layout(
        "auto_fill_narrow",
        (360, 360),
        canvas(360.0, 360.0, auto_fill_card_grid()),
        &auto_fill_cards(2, 328.0),
    );
}

/// A featured card spans two of three equal columns, and the rest flow
/// after it.
#[test]
fn a_card_spans_two_of_three_columns() {
    let featured = card("Featured", PALETTE[3]).with_style(|s| s.grid_column_span(2));
    let grid = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .grid_columns([GridTrack::Fr(1.0), GridTrack::Fr(1.0), GridTrack::Fr(1.0)])
                .grid_auto_rows([GridTrack::Px(90.0)])
                .gap(Space::Px(12.0))
        })
        .child(featured)
        .child(card("Two", PALETTE[1]))
        .child(card("Three", PALETTE[2]))
        .child(card("Four", PALETTE[4]));
    let column = (488.0 - 24.0) / 3.0;
    let x = |k: f32| 16.0 + (column + 12.0) * k;
    let placed = Placed::new;
    assert_grid_layout(
        "column_span",
        (520, 260),
        canvas(520.0, 260.0, grid),
        &[
            placed(
                "Featured",
                PALETTE[3],
                [16.0, 16.0, 2.0 * column + 12.0, 90.0],
            ),
            placed("Two", PALETTE[1], [x(2.0), 16.0, column, 90.0]),
            placed("Three", PALETTE[2], [16.0, 118.0, column, 90.0]),
            placed("Four", PALETTE[4], [x(1.0), 118.0, column, 90.0]),
        ],
    );
}

/// A dashboard template mixing px, fr, and minmax tracks with explicit line
/// placement: a header spanning every column, then auto-placed panes. The
/// minmax column takes its maximum, and the fr column the rest.
#[test]
#[ignore = "requires GPU backend"]
fn a_dashboard_template_places_header_and_panes() {
    let header_color = Color::rgb(51, 56, 77);
    let header =
        card("Header", header_color).with_style(|s| s.grid_column(GridPlacement::LineRange(1, -1)));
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
        .child(card("Nav", PALETTE[2]))
        .child(card("Main", PALETTE[3]))
        .child(card("Aside", PALETTE[5]));
    let placed = Placed::new;
    assert_grid(
        "dashboard_template",
        (520, 300),
        canvas(520.0, 300.0, grid),
        &[
            placed("Header", header_color, [16.0, 16.0, 488.0, 56.0]),
            placed("Nav", PALETTE[2], [16.0, 84.0, 120.0, 200.0]),
            placed("Main", PALETTE[3], [148.0, 84.0, 224.0, 200.0]),
            placed("Aside", PALETTE[5], [384.0, 84.0, 120.0, 200.0]),
        ],
    );
}

/// Column auto-flow: two fr rows fill top to bottom, then implicit 110px
/// columns to the right.
#[test]
fn column_auto_flow_fills_rows_then_columns() {
    let labels = ["A", "B", "C", "D", "E", "F"];
    let mut grid = View::new().with_style(|s| {
        s.height_percent(100.0)
            .grid_rows([GridTrack::Fr(1.0), GridTrack::Fr(1.0)])
            .grid_auto_columns([GridTrack::Px(110.0)])
            .grid_auto_flow(lumina::GridAutoFlow::Column)
            .gap(Space::Px(12.0))
    });
    for (label, color) in labels.into_iter().zip(PALETTE) {
        grid = grid.child(card(label, color));
    }
    let row = (228.0 - 12.0) / 2.0;
    let cards: Vec<Placed> = labels
        .into_iter()
        .zip(PALETTE)
        .enumerate()
        .map(|(i, (label, color))| {
            let x = 16.0 + 122.0 * (i / 2) as f32;
            let y = 16.0 + (row + 12.0) * (i % 2) as f32;
            Placed::new(label, color, [x, y, 110.0, row])
        })
        .collect();
    assert_grid_layout(
        "auto_flow_column",
        (520, 260),
        canvas(520.0, 260.0, grid),
        &cards,
    );
}
