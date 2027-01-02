//! The clipped path's layer-overlay phase.
//!
//! [`RenderLayer::Overlay`] promises "on top of everything". The auto-backdrop
//! path keeps that promise by sorting on the layer before z; the clipped path
//! has no depth buffer and no global sort — only phase order puts one draw
//! above another. So overlay-layer content renders in a phase of its own,
//! after every other: one overlay phase past the frame's last tree overlay.
//!
//! Content leaves for that phase only where it would otherwise draw straight
//! into the scene. A scroll container's cache, a transition screen, a filter,
//! an alpha mask and an isolated layer each render their content through an
//! offscreen target first; overlay-layer content inside one stays with it.

use crate::api::Quad;
use crate::backend::buffers::RenderLayer;
#[cfg(feature = "text")]
use crate::compositor::clip_planning::{
    is_filter_carved_text, is_isolation_carved_text, is_screen_transition_text,
};
#[cfg(feature = "text")]
use crate::compositor::state::QueuedText;
use crate::layout::ClippedQuadGroup;

/// A frame's overlay phases, in render order: one per tree overlay, then the
/// layer-overlay phase when the frame has overlay-layer content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OverlayPhases {
    /// Tree overlays with content of their own.
    pub(super) tree: usize,
    /// Whether the layer-overlay phase follows them.
    pub(super) layer: bool,
}

impl OverlayPhases {
    /// Every overlay phase, the layer-overlay phase included.
    pub(super) fn count(self) -> usize {
        self.tree + usize::from(self.layer)
    }

    /// The layer-overlay phase's overlay index, past every tree overlay.
    pub(super) fn layer_index(self) -> Option<usize> {
        self.layer.then_some(self.tree)
    }
}

/// True when `g` draws straight into the scene, and so gives its
/// overlay-layer quads up to the layer-overlay phase.
pub(super) fn releases_layer_overlay(g: &ClippedQuadGroup) -> bool {
    g.scroll_container_key.is_none()
        && g.screen_layer.is_none()
        && g.filter.is_none()
        && g.alpha_mask.is_none()
        && g.isolated_layer.is_none()
}

/// The quads that leave `g` for the layer-overlay phase.
pub(super) fn lifted_quads(g: &ClippedQuadGroup) -> impl Iterator<Item = &Quad> {
    let releases = releases_layer_overlay(g);
    g.quads
        .iter()
        .filter(move |q| releases && q.render_layer == RenderLayer::Overlay)
}

/// The quads that render with `g` in its own phase: all but the
/// [`lifted_quads`].
pub(super) fn kept_quads(g: &ClippedQuadGroup) -> impl Iterator<Item = &Quad> {
    let releases = releases_layer_overlay(g);
    g.quads
        .iter()
        .filter(move |q| !(releases && q.render_layer == RenderLayer::Overlay))
}

/// True when any of the frame's groups gives a quad to the layer-overlay
/// phase.
pub(super) fn has_lifted_quads(groups: &[ClippedQuadGroup]) -> bool {
    groups.iter().any(|g| lifted_quads(g).next().is_some())
}

/// True when a queued text item renders in the layer-overlay phase: on the
/// overlay layer, and not carved into a filter or isolated layer, a scroll
/// container's cache or a transition screen.
#[cfg(feature = "text")]
pub(super) fn is_layer_overlay_text(t: &QueuedText) -> bool {
    t.render_layer == RenderLayer::Overlay
        && !is_filter_carved_text(t)
        && !is_isolation_carved_text(t)
        && t.scroll_container_key.is_none()
        && !is_screen_transition_text(t)
}

#[cfg(test)]
mod tests {
    use super::{
        OverlayPhases, has_lifted_quads, kept_quads, lifted_quads, releases_layer_overlay,
    };
    use crate::api::{Color, Quad};
    use crate::backend::buffers::RenderLayer;
    use crate::layout::ClippedQuadGroup;

    const BOUNDS: [f32; 4] = [0.0, 0.0, 10.0, 10.0];

    fn quad(z: f32, layer: RenderLayer) -> Quad {
        Quad::new()
            .z(z)
            .size(10.0, 10.0)
            .color(Color::WHITE)
            .layer(layer)
    }

    /// A plain main-tree group: one background quad at z 0 and one
    /// overlay-layer quad at z 1.
    fn mixed_group() -> ClippedQuadGroup {
        ClippedQuadGroup {
            quads: vec![
                quad(0.0, RenderLayer::Background),
                quad(1.0, RenderLayer::Overlay),
            ],
            ..Default::default()
        }
    }

    fn zs<'a>(quads: impl Iterator<Item = &'a Quad>) -> Vec<f32> {
        quads.map(|q| q.position[2]).collect()
    }

    #[test]
    fn overlay_phases_put_the_layer_phase_after_every_tree_overlay() {
        let with_layer = OverlayPhases {
            tree: 2,
            layer: true,
        };
        assert_eq!(with_layer.count(), 3);
        assert_eq!(with_layer.layer_index(), Some(2));

        let without = OverlayPhases {
            tree: 2,
            layer: false,
        };
        assert_eq!(without.count(), 2);
        assert_eq!(without.layer_index(), None);
    }

    #[test]
    fn a_plain_group_splits_its_overlay_layer_quads_off() {
        let g = mixed_group();
        assert_eq!(zs(lifted_quads(&g)), vec![1.0]);
        assert_eq!(zs(kept_quads(&g)), vec![0.0]);
        assert!(has_lifted_quads(&[g]));
    }

    #[test]
    fn a_tree_overlay_group_releases_too() {
        let g = ClippedQuadGroup {
            overlay_index: Some(0),
            ..mixed_group()
        };
        assert!(releases_layer_overlay(&g));
        assert_eq!(zs(lifted_quads(&g)), vec![1.0]);
    }

    #[test]
    fn groups_rendered_through_a_target_keep_their_overlay_layer_quads() {
        let through_target = [
            ClippedQuadGroup {
                scroll_container_key: Some(std::sync::Arc::from("list")),
                ..mixed_group()
            },
            ClippedQuadGroup {
                screen_layer: Some(1),
                ..mixed_group()
            },
            ClippedQuadGroup {
                filter: Some(crate::layout::FilterRegion::new(
                    crate::api::FilterChain::default(),
                    BOUNDS,
                )),
                ..mixed_group()
            },
            ClippedQuadGroup {
                alpha_mask: Some(crate::layout::AlphaMaskRegion {
                    shape: crate::api::Shape::Ellipse,
                    bounds: BOUNDS,
                    corner_radii: [0.0; 4],
                    feather: 0.0,
                }),
                ..mixed_group()
            },
            ClippedQuadGroup {
                isolated_layer: Some(crate::layout::IsolatedLayer {
                    sum: 1,
                    id: 1,
                    bounds: BOUNDS,
                    corner_radii: [0.0; 4],
                    weight: 1.0,
                    last: true,
                }),
                ..mixed_group()
            },
        ];
        for g in &through_target {
            assert!(!releases_layer_overlay(g));
            assert_eq!(zs(kept_quads(g)), vec![0.0, 1.0]);
        }
        assert!(!has_lifted_quads(&through_target));
    }

    #[test]
    fn a_group_without_overlay_layer_quads_lifts_nothing() {
        let g = ClippedQuadGroup {
            quads: vec![quad(0.0, RenderLayer::Background)],
            ..Default::default()
        };
        assert!(!has_lifted_quads(&[g]));
    }

    #[cfg(feature = "text")]
    mod text {
        use super::super::is_layer_overlay_text;
        use crate::backend::buffers::RenderLayer;
        use crate::compositor::state::QueuedText;

        fn text(render_layer: RenderLayer) -> QueuedText {
            QueuedText {
                content: "label".to_string(),
                spans: Vec::new(),
                position: [0.0, 0.0],
                z_index: 0.0,
                font_size: 16.0,
                line_height: 20.0,
                color: crate::api::Color::WHITE,
                paper: None,
                max_width: None,
                scalable: false,
                style: None,
                clip_bounds: None,
                vibrant: None,
                render_layer,
                font_family: None,
                letter_spacing: 0.0,
                font_weight: None,
                font_style: None,
                font_features: None,
                font_variations: None,
                text_scale: 1.0,
                rotation: 0.0,
                overflow: crate::api::TextOverflow::Clip,
                scroll_container_key: None,
                filter_layer: None,
                isolated_layer: None,
                screen_layer: None,
                overlay_index: None,
                view_key: None,
                edit_text_id: None,
                edit_info: None,
                direction: crate::api::ResolvedDirection::Ltr,
                align: crate::api::TextAlign::Start,
                paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
                align_in_buffer: false,
                call_order: 0,
                plane_3d: None,
                clip_shapes: Vec::new(),
                prepared_stencil_range: None,
            }
        }

        fn overlay_layer_text() -> QueuedText {
            text(RenderLayer::Overlay)
        }

        #[test]
        fn overlay_layer_text_in_the_scene_takes_the_layer_phase() {
            assert!(is_layer_overlay_text(&overlay_layer_text()));
            assert!(!is_layer_overlay_text(&text(RenderLayer::Background)));
        }

        #[test]
        fn overlay_layer_text_inside_a_target_stays_there() {
            let scrolled = QueuedText {
                scroll_container_key: Some(std::sync::Arc::from("list")),
                ..overlay_layer_text()
            };
            let on_a_screen = QueuedText {
                screen_layer: Some(0),
                ..overlay_layer_text()
            };
            assert!(!is_layer_overlay_text(&scrolled));
            assert!(!is_layer_overlay_text(&on_a_screen));
        }
    }
}
