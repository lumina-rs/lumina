//! The flat walk and the clipped walk describe the same picture.
//!
//! A tree with nothing to clip has one correct set of quads and text whichever
//! path draws it: the clipped scene's groups then carry no clip, mask or
//! filter, and their quads in order must be the flat walk's quads.

use crate::api::design::{Radius, Space};
use crate::api::{Color, ContentFit, ContinuousAnimation, Quad, Style, StyleOverride, View};
use crate::layout::{InteractionContext, NodeTransform, PositionedText, TextMeasurer, ViewTree};

/// Monospace text, `font_size * 0.6` per character, on one line.
struct Measurer;

impl TextMeasurer for Measurer {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        (text.len() as f32 * font_size * 0.6, line_height)
    }
}

fn boxed(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

fn label(text: &str) -> View {
    View::new().text(text).font_size(14.0)
}

/// Every kind of thing a view paints, none of it clipped — `animated` adds
/// continuous animations, which a static frame does not run.
fn fixture(animated: bool) -> View {
    let animate = |view: View, animation| {
        if animated {
            view.animate(animation)
        } else {
            view
        }
    };
    let red = Color::srgb(0.9, 0.2, 0.2);
    let blue = Color::srgb(0.2, 0.3, 0.9);
    let row = |children: Vec<View>| {
        View::new()
            .style(Style::new().row().gap(Space::Px(6.0)))
            .children(children)
    };
    View::new()
        .style(
            boxed(400.0, 300.0)
                .column()
                .gap(Space::Px(6.0))
                .background(Color::srgb(0.1, 0.1, 0.12))
                .text_color(Color::WHITE),
        )
        .child(row(vec![
            View::new()
                .key("card")
                .style(
                    boxed(120.0, 40.0)
                        .background(blue)
                        .corner_radius(Radius::Px(8.0))
                        .border(2.0, Color::WHITE)
                        .shadow(6.0, Color::BLACK.with_alpha(0.4), [0.0, 2.0])
                        .translation(5.0, 3.0)
                        .z_index(1.0),
                )
                .child(label("Card")),
            View::new().style(
                boxed(60.0, 30.0)
                    .background(red)
                    .border(1.0, blue)
                    .border_left(4.0, Color::WHITE),
            ),
            View::new().style(
                boxed(40.0, 30.0)
                    .background(blue)
                    .outline(2.0, Color::srgb(1.0, 0.9, 0.2)),
            ),
            View::new().style(boxed(60.0, 30.0).gradient(red, blue)),
        ]))
        .child(row(vec![
            View::new()
                .style(Style::new().subtree_scale(1.5))
                .child(View::new().style(boxed(20.0, 20.0).background(red)))
                .child(label("Scaled")),
            View::new()
                .style(boxed(80.0, 40.0).content_fit(ContentFit::Contain))
                .child(
                    View::new()
                        .style(boxed(40.0, 20.0).background(blue))
                        .child(label("Fit")),
                ),
            View::new()
                .style(Style::new().subtree_opacity(0.5))
                .child(View::new().style(boxed(30.0, 20.0).background(blue)))
                .child(label("Faded")),
            View::new().style(boxed(30.0, 20.0).background(red).opacity(0.5)),
        ]))
        .child(row(vec![
            animate(
                View::new()
                    .key("spinner")
                    .style(boxed(20.0, 20.0).background(blue)),
                ContinuousAnimation::Rotate(0.5),
            ),
            animate(
                View::new()
                    .key("shaker")
                    .style(boxed(70.0, 24.0).background(red))
                    .child(label("Shake")),
                ContinuousAnimation::Shake {
                    frequency: 3.0,
                    amplitude: 6.0,
                    angle: 0.0,
                    phase: 0.25,
                },
            ),
            View::new()
                .key("hover")
                .style(boxed(70.0, 24.0).background(blue))
                .hover_style(StyleOverride::new().background(red))
                .child(label("Hover")),
            View::new()
                .key("moved")
                .style(boxed(40.0, 24.0).background(red))
                .child(label("Moved")),
        ]))
}

fn laid_out(scale: f32, animated: bool) -> ViewTree {
    let mut tree = ViewTree::new(fixture(animated)).expect("tree");
    tree.set_scale_factor(scale);
    tree.compute_layout_with_text(400.0, 300.0, &mut Measurer)
        .expect("layout");
    tree
}

/// A hovered view mid-transition, animations a quarter-second in.
fn mid_interaction() -> InteractionContext {
    let mut state = InteractionContext::new();
    state.set_hovered(Some("hover"));
    state.update_animations(0.05);
    state.set_time(0.25);
    state
}

/// The quads in the order they draw, each as its full description.
fn described(quads: impl IntoIterator<Item = Quad>) -> Vec<String> {
    quads.into_iter().map(|quad| format!("{quad:?}")).collect()
}

/// The clipped scene of `tree`, with its groups checked to clip nothing.
fn clipped(tree: &ViewTree, state: &InteractionContext) -> (Vec<String>, Vec<PositionedText>) {
    let scene = tree.generate_clipped_scene_uncached(state, 1.0);
    for group in &scene.quad_groups {
        assert!(
            group.clip_rect.is_none()
                && group.clip_shapes.is_empty()
                && group.alpha_mask.is_none()
                && group.filter.is_none(),
            "the fixture clips nothing, yet a group carries clip state: {group:?}"
        );
    }
    let quads = scene.quad_groups.into_iter().flat_map(|group| group.quads);
    (described(quads), scene.text)
}

/// Where `flat` and `clipped` first differ, with the text around it.
fn difference(flat: &str, clipped: &str) -> String {
    let at = flat
        .char_indices()
        .zip(clipped.chars())
        .find(|((_, a), b)| a != b)
        .map_or(flat.len().min(clipped.len()), |((at, _), _)| at);
    let window = |text: &str| {
        let start = text.floor_char_boundary(at.saturating_sub(60));
        let end = text.ceil_char_boundary((at + 60).min(text.len()));
        text[start..end].to_owned()
    };
    format!(
        "flat:    …{}…\nclipped: …{}…",
        window(flat),
        window(clipped)
    )
}

/// Asserts two walks drew the same, listing everything they disagree on.
fn assert_same(
    flat: (Vec<String>, Vec<PositionedText>),
    clipped: (Vec<String>, Vec<PositionedText>),
) {
    let (flat_quads, flat_text) = flat;
    let (clipped_quads, clipped_text) = clipped;
    let mut disagreements = Vec::new();
    if flat_quads.len() != clipped_quads.len() {
        disagreements.push(format!(
            "{} flat quads, {} clipped",
            flat_quads.len(),
            clipped_quads.len()
        ));
    }
    for (index, (flat, clipped)) in flat_quads.iter().zip(&clipped_quads).enumerate() {
        if flat != clipped {
            disagreements.push(format!("quad {index}:\n{}", difference(flat, clipped)));
        }
    }
    if flat_text.len() != clipped_text.len() {
        disagreements.push(format!(
            "{} flat texts, {} clipped",
            flat_text.len(),
            clipped_text.len()
        ));
    }
    for (index, (flat, clipped)) in flat_text.iter().zip(&clipped_text).enumerate() {
        if flat != clipped {
            let (flat, clipped) = (format!("{flat:?}"), format!("{clipped:?}"));
            disagreements.push(format!("text {index}:\n{}", difference(&flat, &clipped)));
        }
    }
    assert!(
        disagreements.is_empty(),
        "the walks disagree:\n{}",
        disagreements.join("\n")
    );
}

#[test]
fn animated_walks_agree_without_clips() {
    let tree = laid_out(1.0, true);
    let state = mid_interaction();
    let (quads, text) = tree.generate_animated_render_data(&state);
    assert_same((described(quads), text), clipped(&tree, &state));
}

#[test]
fn static_walks_agree_without_clips() {
    let tree = laid_out(1.0, false);
    let (quads, text) = tree.generate_render_data();
    assert_same(
        (described(quads), text),
        clipped(&tree, &InteractionContext::new()),
    );
}

#[test]
fn walks_agree_at_twice_the_device_scale() {
    let tree = laid_out(2.0, true);
    let state = mid_interaction();
    let (quads, text) = tree.generate_animated_render_data(&state);
    assert_same((described(quads), text), clipped(&tree, &state));
}

#[test]
fn walks_agree_on_a_moved_and_scaled_node() {
    let mut tree = laid_out(1.0, true);
    assert!(tree.set_node_transform_by_key(
        "moved",
        NodeTransform {
            offset: (10.0, 5.0),
            scale: 1.25,
            opacity: 1.0,
        },
    ));
    let state = mid_interaction();
    let (quads, text) = tree.generate_animated_render_data(&state);
    assert_same((described(quads), text), clipped(&tree, &state));
}
