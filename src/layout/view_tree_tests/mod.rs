//! Tests for `ViewTree` layout, event dispatch, caching, overlays, and animations.

use super::TextMeasurer;
use super::*;
use crate::a11y::Role;
use crate::api::design::{Radius, Space};
use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
use crate::api::{Color, Overflow, Style, View};
use crate::layout::{InteractionContext, OverlayFocus};
use std::time::Duration;

mod core;
mod drag_and_input;
mod keyed_reuse;
mod layout_features;
mod node_transform;
mod overlays_and_transitions;
mod patch_and_paths;
mod presence;
mod rtl;
mod scene_cache;
mod scroll_and_bench;
mod text_and_focus;

/// Mock text measurer that returns consistent dimensions based on character count.
struct MockMeasurer;

impl TextMeasurer for MockMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        // Approximate width: chars * font_size * 0.6 (monospace-ish)
        let width = text.len() as f32 * font_size * 0.6;
        (width, line_height)
    }
}

/// Helper: generates a scene and returns the output.
fn gen_scene(tree: &mut ViewTree) -> crate::layout::SceneOutput {
    let state = InteractionContext::new();
    tree.generate_clipped_scene(&state, 0.0)
}

/// Finds the first quad in a scene matching a background-color predicate.
/// Opacity premultiplies alpha (not RGB), so an RGB predicate is opacity-stable.
fn nt_quad(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> crate::api::Quad {
    scene
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .find(|q| pred(q))
        .cloned()
        .expect("no quad matched the predicate")
}

/// The quad matching `pred` and the fade region it renders in; `None` when no
/// quad matches or the matching quad renders inline.
fn faded_quad(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> Option<(crate::layout::FilterRegion, crate::api::Quad)> {
    scene.quad_groups.iter().find_map(|g| {
        let region = g.filter.as_ref().filter(|f| f.is_fade())?;
        g.quads
            .iter()
            .find(|q| pred(q))
            .map(|q| (region.clone(), q.clone()))
    })
}

/// The alpha `text` composites at: its own, times the opacity of the layer it
/// renders into, if any.
fn composited_text_alpha(
    scene: &crate::layout::SceneOutput,
    text: &crate::layout::PositionedText,
) -> f32 {
    let layer_opacity = scene
        .quad_groups
        .iter()
        .filter_map(|g| g.filter.as_ref())
        .find(|f| Some(f.identity()) == text.filter_layer)
        .map_or(1.0, |f| f.opacity);
    text.color[3] * layer_opacity
}

fn is_red(q: &crate::api::Quad) -> bool {
    q.style.background.linear_r() > 0.5
        && q.style.background.linear_g() < 0.3
        && q.style.background.linear_b() < 0.3
}

fn is_blue(q: &crate::api::Quad) -> bool {
    q.style.background.linear_b() > 0.5
        && q.style.background.linear_r() < 0.3
        && q.style.background.linear_g() < 0.3
}
