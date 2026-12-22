//! Text on a view with children: the view lays its text out in an anonymous
//! leaf, so the text is measured wherever it sits.

use super::*;
use crate::api::design::{DesignTokens, Space, TextDensity};
use crate::api::text_content::TextEditInfo;
use crate::api::{GridTrack, Style, View};
use crate::layout::{InteractionContext, Rect, TextMeasurer, ViewTree};

/// Monospace text, `font_size * 0.6` per character, wrapped greedily at
/// spaces: at zero width every word takes a line of its own.
struct Measurer;

impl TextMeasurer for Measurer {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        let char_width = font_size * 0.6;
        let Some(max) = max_width else {
            return (text.len() as f32 * char_width, line_height);
        };
        let (mut lines, mut line, mut widest) = (1.0, 0.0_f32, 0.0_f32);
        for word in text.split(' ') {
            let word = word.len() as f32 * char_width;
            if line > 0.0 && line + char_width + word > max {
                widest = widest.max(line);
                lines += 1.0;
                line = word;
            } else if line > 0.0 {
                line += char_width + word;
            } else {
                line = word;
            }
        }
        (widest.max(line), lines * line_height)
    }
}

/// Ten characters at 10 px: 60 px of text on a 12 px line.
const TEXT: &str = "abcdefghij";
const TEXT_WIDTH: f32 = 60.0;
const LINE: f32 = 12.0;

fn label() -> View {
    View::new().text(TEXT).font_size(10.0).line_height(LINE)
}

fn absolute_child() -> View {
    View::new().style(Style::new().absolute().left(0.0).right(0.0).height(4.0))
}

fn laid_out(root: View, width: f32, height: f32) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout_with_text(width, height, &mut Measurer)
        .expect("layout");
    tree
}

/// Lays `view` out in a 400 x 40 row with no gap and returns its bounds and
/// the absolute rectangle its text lays out in.
fn in_row(view: View) -> (Rect, Rect) {
    let id = view.id();
    let root = View::new()
        .style(
            Style::new()
                .row()
                .gap(Space::Px(0.0))
                .width(400.0)
                .height(40.0),
        )
        .child(view);
    let tree = laid_out(root, 400.0, 40.0);
    (bounds(&tree, id), text_box(&tree, id))
}

fn bounds(tree: &ViewTree, id: crate::api::ViewId) -> Rect {
    tree.get_bounds(id).expect("bounds")
}

fn text_box(tree: &ViewTree, id: crate::api::ViewId) -> Rect {
    let b = bounds(tree, id);
    let node = tree.get_node_for_view(id).expect("node");
    let layout = tree.get_layout(node).expect("layout");
    let insets = tree.text_insets(id, layout);
    Rect::new(
        b.x + insets.left,
        b.y + insets.top,
        b.width - insets.left - insets.right,
        b.height - insets.top - insets.bottom,
    )
}

#[test]
fn wrapping_text_with_an_absolute_child_sizes_like_a_leaf() {
    let leaf = in_row(label().wrap());
    let with_child = in_row(label().wrap().child(absolute_child()));
    assert_eq!(leaf.0.width, TEXT_WIDTH);
    assert_eq!(with_child, leaf);
}

#[test]
fn truncating_text_with_an_absolute_child_takes_its_explicit_width() {
    let style = || Style::new().width(30.0);
    let leaf = in_row(label().truncate().style(style()));
    let with_child = in_row(label().truncate().style(style()).child(absolute_child()));
    assert_eq!(leaf.0.width, 30.0);
    assert_eq!(with_child, leaf);
}

#[test]
fn truncating_text_with_children_shrinks_in_a_crowded_row_and_hugs_with_room() {
    // A fixed 100 px sibling, then the label with 8 px of side padding.
    let width_in_row = |label: View, row_width: f32| {
        let id = label.id();
        let root = View::new()
            .style(
                Style::new()
                    .row()
                    .gap(Space::Px(0.0))
                    .width(row_width)
                    .height(40.0),
            )
            .child(View::new().style(Style::new().width(100.0).flex_shrink(0.0)))
            .child(label);
        bounds(&laid_out(root, row_width, 40.0), id).width
    };
    let padded = || {
        label().truncate().style(Style::new().padding_edges(
            Space::Px(0.0),
            Space::Px(8.0),
            Space::Px(0.0),
            Space::Px(8.0),
        ))
    };
    for row_width in [150.0, 400.0] {
        assert_eq!(
            width_in_row(padded().child(absolute_child()), row_width),
            width_in_row(padded(), row_width),
            "in a {row_width} px row"
        );
    }
    assert_eq!(width_in_row(padded().child(absolute_child()), 150.0), 50.0);
    assert_eq!(width_in_row(padded().child(absolute_child()), 400.0), 76.0);
}

#[test]
fn a_view_draws_its_text_where_it_would_without_absolute_children() {
    let view = |child: bool| {
        let v = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(40.0)
                    .padding(Space::Px(6.0)),
            )
            .text(TEXT)
            .font_size(10.0)
            .line_height(LINE)
            .text_centered()
            .truncate();
        if child { v.child(absolute_child()) } else { v }
    };
    let placed = |tree: &mut ViewTree| {
        let text = |items: Vec<crate::layout::PositionedText>| {
            items
                .into_iter()
                .map(|t| (t.x, t.y, t.width, t.height, t.clip_bounds))
                .collect::<Vec<_>>()
        };
        let state = InteractionContext::new();
        (
            text(tree.generate_positioned_text(None)),
            text(tree.generate_clipped_scene(&state, 0.0).text),
        )
    };
    let mut leaf = laid_out(view(false), 400.0, 100.0);
    let mut with_child = laid_out(view(true), 400.0, 100.0);
    let leaf_text = placed(&mut leaf);
    assert_eq!(leaf_text.0.len(), 1);
    assert_eq!(placed(&mut with_child), leaf_text);
}

#[test]
fn in_flow_children_lay_out_beside_the_text() {
    let child = View::new().style(Style::new().width(20.0).height(10.0));
    let child_id = child.id();
    let view = label().truncate().child(child);
    let id = view.id();
    let root = View::new()
        .style(
            Style::new()
                .row()
                .gap(Space::Px(0.0))
                .width(400.0)
                .height(40.0),
        )
        .child(view.style(Style::new().gap(Space::Px(0.0))));
    let tree = laid_out(root, 400.0, 40.0);
    assert_eq!(bounds(&tree, id).width, TEXT_WIDTH + 20.0);
    let text = text_box(&tree, id);
    assert_eq!((text.x, text.width), (0.0, TEXT_WIDTH));
    assert_eq!(bounds(&tree, child_id).x, TEXT_WIDTH);
}

#[test]
fn in_a_column_the_text_takes_the_height_its_children_leave() {
    let child = View::new().style(Style::new().height(30.0));
    let child_id = child.id();
    let view = label()
        .truncate()
        .style(Style::new().column().gap(Space::Px(0.0)).height(100.0))
        .child(child);
    let id = view.id();
    let tree = laid_out(View::new().child(view), 400.0, 200.0);
    let text = text_box(&tree, id);
    assert_eq!((text.y, text.height), (0.0, 70.0));
    assert_eq!(bounds(&tree, child_id).y, 70.0);
}

#[test]
fn a_grid_views_text_is_its_first_item() {
    let child = View::new();
    let child_id = child.id();
    let view = label()
        .truncate()
        .style(
            Style::new()
                .grid_columns([GridTrack::Fr(1.0), GridTrack::Fr(1.0)])
                .gap(Space::Px(0.0))
                .width(200.0)
                .height(40.0),
        )
        .child(child);
    let id = view.id();
    let tree = laid_out(View::new().child(view), 400.0, 200.0);
    let text = text_box(&tree, id);
    assert_eq!((text.x, text.width, text.height), (0.0, 100.0, 40.0));
    assert_eq!(bounds(&tree, child_id).x, 100.0);
}

#[test]
fn wrapping_text_wraps_in_the_width_its_children_leave() {
    // 258 px of text beside a fixed 100 px child in a 200 px view: the text
    // has 100 px, so it wraps to three lines (the widest 90 px), and is
    // drawn against them.
    let sentence = "the quick brown fox jumps over the lazy dog";
    let view = View::new()
        .style(Style::new().row().gap(Space::Px(0.0)).width(200.0))
        .text(sentence)
        .font_size(10.0)
        .line_height(15.0)
        .wrap()
        .child(View::new().style(Style::new().width(100.0).flex_shrink(0.0)));
    let id = view.id();
    let tree = laid_out(View::new().child(view), 400.0, 600.0);
    assert_eq!(bounds(&tree, id).height, 45.0);
    assert_eq!(text_box(&tree, id).width, 100.0);
    assert_eq!(tree.get_text_measurement(id), Some((90.0, 45.0)));
}

#[test]
fn an_empty_field_with_children_keeps_its_line() {
    let child = View::new().style(Style::new().height(20.0));
    let view = View::new()
        .style(Style::new().column().gap(Space::Px(0.0)))
        .text("")
        .font_size(10.0)
        .line_height(LINE)
        .text_edit_info(Some(TextEditInfo {
            caret: None,
            selection: None,
        }))
        .child(child);
    let id = view.id();
    let tree = laid_out(View::new().child(view), 400.0, 200.0);
    assert_eq!(text_box(&tree, id).height, LINE);
    assert_eq!(bounds(&tree, id).height, LINE + 20.0);
}

/// A row holding a keyed label with text and an absolute child, or without
/// the child.
fn keyed(child: bool) -> View {
    let label = label().key("label").truncate();
    let label = if child {
        label.child(absolute_child())
    } else {
        label
    };
    View::new().style(Style::new().row()).child(label)
}

fn text_leaf_of(tree: &ViewTree, key: &str) -> Option<NodeId> {
    let id = tree.find_view_by_key(key)?;
    tree.view_to_text_node.get(&id).copied()
}

#[test]
fn a_text_rebuild_reuses_the_text_leaf() {
    let mut tree = laid_out(keyed(true), 400.0, 40.0);
    let leaf = text_leaf_of(&tree, "label").expect("a text leaf");
    let nodes = tree.layout.total_node_count();

    // New tokens rebuild every node style without a new tree.
    let mut tokens = DesignTokens::default();
    tokens.density.text = TextDensity::Compact;
    tree.set_design_tokens(tokens);
    tree.compute_layout_with_text(400.0, 40.0, &mut Measurer)
        .expect("layout");
    assert_eq!(text_leaf_of(&tree, "label"), Some(leaf));
    assert_eq!(tree.layout.total_node_count(), nodes);
}

#[test]
fn text_leaves_come_and_go_with_children_without_leaking() {
    let mut tree = laid_out(keyed(true), 400.0, 40.0);
    let with_child = tree.layout.total_node_count();
    for _ in 0..3 {
        tree.set_root(keyed(false)).expect("set root");
        tree.compute_layout_with_text(400.0, 40.0, &mut Measurer)
            .expect("layout");
        assert_eq!(text_leaf_of(&tree, "label"), None);
        // The child and the text leaf are gone.
        assert_eq!(tree.layout.total_node_count(), with_child - 2);

        tree.set_root(keyed(true)).expect("set root");
        tree.compute_layout_with_text(400.0, 40.0, &mut Measurer)
            .expect("layout");
        assert!(text_leaf_of(&tree, "label").is_some());
        assert_eq!(tree.layout.total_node_count(), with_child);
    }
}

#[test]
fn patching_a_child_keeps_its_parents_text_leaf() {
    let child = |width: f32| View::new().key("child").style(Style::new().width(width));
    let root = View::new().style(Style::new().row()).child(
        label()
            .key("label")
            .truncate()
            .style(Style::new().gap(Space::Px(0.0)))
            .child(child(20.0)),
    );
    let mut tree = laid_out(root, 400.0, 40.0);
    let leaf = text_leaf_of(&tree, "label").expect("a text leaf");
    let nodes = tree.layout.total_node_count();

    tree.patch_subtree("child", child(40.0)).expect("patch");
    let label_id = tree.find_view_by_key("label").expect("label");
    let child_id = tree.find_view_by_key("child").expect("child");
    assert_eq!(
        tree.layout.parent(leaf),
        tree.get_node_for_view(label_id),
        "the parent's text leaf stays its first child"
    );
    tree.compute_layout_with_text(400.0, 40.0, &mut Measurer)
        .expect("layout");

    assert_eq!(text_leaf_of(&tree, "label"), Some(leaf));
    assert_eq!(tree.layout.total_node_count(), nodes);
    assert_eq!(bounds(&tree, label_id).width, TEXT_WIDTH + 40.0);
    assert_eq!(bounds(&tree, child_id).x, TEXT_WIDTH);
}

#[test]
fn hash_view_visual_changes_when_spans_change() {
    use crate::api::{Color, StyledSpan};
    use std::hash::Hasher;

    let hash_of = |view: &View| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        hash_view_visual(view, view.style.standalone_direction(), &mut h);
        h.finish()
    };

    let plain = View::new().key("rich").text("Hello world");
    let red = View::new()
        .key("rich")
        .text("Hello world")
        .text_spans([StyledSpan::color(0..5, Color::srgb(1.0, 0.0, 0.0))]);
    let blue = View::new()
        .key("rich")
        .text("Hello world")
        .text_spans([StyledSpan::color(0..5, Color::srgb(0.0, 0.0, 1.0))]);

    assert_ne!(
        hash_of(&plain),
        hash_of(&red),
        "adding styled spans must change visual hash"
    );
    assert_ne!(
        hash_of(&red),
        hash_of(&blue),
        "changing span color must change visual hash"
    );
}

#[test]
fn rich_text_view_propagates_scaled_and_faded_spans() {
    use crate::api::{Color, RichText, SpanStyle, TextSpan};

    let rich = RichText::new().text("Base ").push(
        TextSpan::new("Accent").style(
            SpanStyle::new()
                .font_size(24.0)
                .letter_spacing(2.0)
                .color(Color::srgba(1.0, 0.0, 0.0, 1.0))
                .background(Color::srgba(0.0, 1.0, 0.0, 0.8))
                .underline_color(Color::srgba(0.0, 0.0, 1.0, 0.6))
                .strikethrough_color(Color::srgba(1.0, 1.0, 0.0, 0.4)),
        ),
    );

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0).subtree_opacity(0.5))
        .child(
            View::new()
                .rich_text(rich)
                .font_size(16.0)
                .line_height(20.0),
        );
    let tree = laid_out(root, 400.0, 100.0);
    let positioned = tree.generate_positioned_text(None);
    assert_eq!(positioned.len(), 1);
    assert_eq!(positioned[0].text, "Base Accent");
    assert_eq!(positioned[0].spans.len(), 1);
    let span = &positioned[0].spans[0];
    assert_eq!(span.range, 5..11);
    assert_eq!(span.style.font_size, Some(24.0));
    assert_eq!(span.style.letter_spacing, Some(2.0));
    assert!((span.style.color.unwrap().alpha() - 0.5).abs() < 1e-4);
    assert!((span.style.background.unwrap().alpha() - 0.4).abs() < 1e-4);
    assert!((span.style.underline_color.unwrap().alpha() - 0.3).abs() < 1e-4);
    assert!((span.style.strikethrough_color.unwrap().alpha() - 0.2).abs() < 1e-4);
}
