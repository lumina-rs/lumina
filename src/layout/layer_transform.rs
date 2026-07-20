//! Per-element transform applied when compositing an independent tree's render
//! data into the frame.
//!
//! Overlays ([`OverlayLayer`](super::OverlayLayer)) and screen transitions
//! ([`ScreenTransition`](super::ScreenTransition)) both render a *separate*
//! `ViewTree` on top of the main tree, transformed by a single
//! scale-around-anchor + translate + opacity-multiply + depth-offset. That math
//! used to be hand-inlined at every overlay render site (the flat renderer path,
//! the clipped renderer path, and the headless mirror), so the three copies
//! could drift. [`LayerTransform`] is the one place it lives: every site builds
//! a `LayerTransform` from the interpolated transition values and calls
//! [`apply_quad`](LayerTransform::apply_quad) /
//! [`apply_text`](LayerTransform::apply_text) /
//! [`apply_clip`](LayerTransform::apply_clip). Renderer and headless stay in
//! lockstep because they run the same code.
//!
//! The transform order matches [`RenderTransform`](super::RenderTransform):
//! scale around the anchor first, then translate, then multiply opacity. The
//! anchor is an *absolute* logical-pixel point (typically `bounds.origin +
//! bounds.size * scale_anchor`), not a fraction.

use crate::api::Quad;

use super::types::{ClippedQuadGroup, PositionedText};

/// Scale-around-anchor + translate + opacity + depth offset applied to one
/// composited layer's render primitives.
///
/// Construct one per layer (or per screen, for a screen transition) from the
/// interpolated `(opacity, scale, offset)` of an
/// [`ViewTransition`](crate::api::ViewTransition), then apply it to every
/// quad, text run, and clip region the layer produced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerTransform {
    /// Uniform scale factor (`1.0` = no scaling).
    pub scale: f32,
    /// Absolute logical-pixel point that scaling pivots around.
    pub anchor: [f32; 2],
    /// Translation in logical pixels, applied after scaling.
    pub offset: [f32; 2],
    /// Opacity multiplier (`1.0` = unchanged, `0.0` = invisible).
    pub opacity: f32,
    /// Added to each primitive's z (depth) value to place the whole layer in
    /// its compositing band (e.g. the overlay band, or the screen-transition
    /// band beneath it).
    pub z_offset: f32,
}

impl LayerTransform {
    /// Returns whether the scale component meaningfully differs from identity.
    ///
    /// Mirrors the `(scale - 1.0).abs() > 0.001` guard the overlay paths have
    /// always used: below this threshold the scale branch is skipped entirely
    /// so unscaled layers don't accumulate floating-point drift.
    #[inline]
    fn has_scale(&self) -> bool {
        (self.scale - 1.0).abs() > 0.001
    }

    /// Applies the transform to a single quad in place.
    pub fn apply_quad(&self, quad: &mut Quad) {
        if self.has_scale() {
            let dx = quad.position[0] - self.anchor[0];
            let dy = quad.position[1] - self.anchor[1];
            quad.position[0] = self.anchor[0] + dx * self.scale;
            quad.position[1] = self.anchor[1] + dy * self.scale;
            quad.size[0] *= self.scale;
            quad.size[1] *= self.scale;
        }

        quad.position[0] += self.offset[0];
        quad.position[1] += self.offset[1];

        quad.style.background.a *= self.opacity;
        for (_, c) in [
            &mut quad.style.border_top,
            &mut quad.style.border_right,
            &mut quad.style.border_bottom,
            &mut quad.style.border_left,
        ]
        .into_iter()
        .flatten()
        {
            c.a *= self.opacity;
        }

        quad.position[2] += self.z_offset;
    }

    /// Applies the transform to a single positioned text run in place.
    ///
    /// Scales the position, font size, and line height around the anchor;
    /// translates; multiplies the text alpha; offsets the z-index; and keeps any
    /// `clip_bounds` glued to the text by transforming them the same way.
    pub fn apply_text(&self, text: &mut PositionedText) {
        let has_scale = self.has_scale();
        if has_scale {
            let dx = text.x - self.anchor[0];
            let dy = text.y - self.anchor[1];
            text.x = self.anchor[0] + dx * self.scale;
            text.y = self.anchor[1] + dy * self.scale;
            text.font_size *= self.scale;
            text.line_height *= self.scale;
        }

        text.x += self.offset[0];
        text.y += self.offset[1];

        text.color[3] *= self.opacity;
        text.z_index += self.z_offset;

        if let Some(ref mut cb) = text.clip_bounds {
            if has_scale {
                let dx = cb[0] - self.anchor[0];
                let dy = cb[1] - self.anchor[1];
                cb[0] = self.anchor[0] + dx * self.scale;
                cb[1] = self.anchor[1] + dy * self.scale;
                cb[2] *= self.scale;
                cb[3] *= self.scale;
            }
            cb[0] += self.offset[0];
            cb[1] += self.offset[1];
        }
    }

    /// Applies the transform to a clipped group's clip regions in place.
    ///
    /// Keeps the scissor rect, stencil clip shapes, and alpha mask aligned with
    /// the quads they clip (which are transformed separately via
    /// [`apply_quad`](Self::apply_quad)). The whole block is a no-op when the
    /// transform is a pure z-offset, matching the original guard.
    pub fn apply_clip(&self, group: &mut ClippedQuadGroup) {
        let has_scale = self.has_scale();
        if !(has_scale || self.offset[0] != 0.0 || self.offset[1] != 0.0) {
            return;
        }

        if let Some(ref mut clip) = group.clip_rect {
            if has_scale {
                let dx = clip[0] - self.anchor[0];
                let dy = clip[1] - self.anchor[1];
                clip[0] = self.anchor[0] + dx * self.scale;
                clip[1] = self.anchor[1] + dy * self.scale;
                clip[2] *= self.scale;
                clip[3] *= self.scale;
            }
            clip[0] += self.offset[0];
            clip[1] += self.offset[1];
        }

        for shape in &mut group.clip_shapes {
            if has_scale {
                let dx = shape.bounds[0] - self.anchor[0];
                let dy = shape.bounds[1] - self.anchor[1];
                shape.bounds[0] = self.anchor[0] + dx * self.scale;
                shape.bounds[1] = self.anchor[1] + dy * self.scale;
                shape.bounds[2] *= self.scale;
                shape.bounds[3] *= self.scale;
            }
            shape.bounds[0] += self.offset[0];
            shape.bounds[1] += self.offset[1];
        }

        if let Some(ref mut mask) = group.alpha_mask {
            if has_scale {
                let dx = mask.bounds[0] - self.anchor[0];
                let dy = mask.bounds[1] - self.anchor[1];
                mask.bounds[0] = self.anchor[0] + dx * self.scale;
                mask.bounds[1] = self.anchor[1] + dy * self.scale;
                mask.bounds[2] *= self.scale;
                mask.bounds[3] *= self.scale;
            }
            mask.bounds[0] += self.offset[0];
            mask.bounds[1] += self.offset[1];
        }

        // The filter layer's bounds live in the same space as the clip/mask
        // bounds, so a layer transform must move and scale them identically — or
        // a filtered subtree inside a transformed layer (e.g. a screen
        // transition) would render its layer at the pre-transform position.
        if let Some(ref mut filter) = group.filter {
            if has_scale {
                let dx = filter.bounds[0] - self.anchor[0];
                let dy = filter.bounds[1] - self.anchor[1];
                filter.bounds[0] = self.anchor[0] + dx * self.scale;
                filter.bounds[1] = self.anchor[1] + dy * self.scale;
                filter.bounds[2] *= self.scale;
                filter.bounds[3] *= self.scale;
            }
            filter.bounds[0] += self.offset[0];
            filter.bounds[1] += self.offset[1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Quad, Shape, Style};
    use crate::layout::types::{AlphaMaskRegion, ClipRegion};

    fn quad_at(x: f32, y: f32, w: f32, h: f32, z: f32) -> Quad {
        Quad::new()
            .at(x, y)
            .z(z)
            .size(w, h)
            .with_style(Style::new().background(Color::linear(1.0, 1.0, 1.0, 1.0)))
    }

    #[test]
    fn identity_only_offsets_z() {
        let t = LayerTransform {
            scale: 1.0,
            anchor: [50.0, 50.0],
            offset: [0.0, 0.0],
            opacity: 1.0,
            z_offset: 500.0,
        };
        let mut q = quad_at(10.0, 20.0, 30.0, 40.0, 5.0);
        t.apply_quad(&mut q);
        assert_eq!(q.position[0], 10.0);
        assert_eq!(q.position[1], 20.0);
        assert_eq!(q.size, [30.0, 40.0]);
        assert_eq!(q.position[2], 505.0);
        assert_eq!(q.style.background.a, 1.0);
    }

    #[test]
    fn offset_translates_position_not_size() {
        let t = LayerTransform {
            scale: 1.0,
            anchor: [0.0, 0.0],
            offset: [100.0, -25.0],
            opacity: 1.0,
            z_offset: 0.0,
        };
        let mut q = quad_at(10.0, 20.0, 30.0, 40.0, 0.0);
        t.apply_quad(&mut q);
        assert_eq!(q.position[0], 110.0);
        assert_eq!(q.position[1], -5.0);
        assert_eq!(q.size, [30.0, 40.0]);
    }

    #[test]
    fn scale_pivots_around_anchor() {
        // A quad whose top-left sits exactly on the anchor doesn't move; one
        // offset from the anchor moves proportionally, and its size scales.
        let t = LayerTransform {
            scale: 2.0,
            anchor: [100.0, 100.0],
            offset: [0.0, 0.0],
            opacity: 1.0,
            z_offset: 0.0,
        };
        let mut on_anchor = quad_at(100.0, 100.0, 10.0, 10.0, 0.0);
        t.apply_quad(&mut on_anchor);
        assert_eq!(on_anchor.position[0], 100.0);
        assert_eq!(on_anchor.position[1], 100.0);
        assert_eq!(on_anchor.size, [20.0, 20.0]);

        let mut off_anchor = quad_at(120.0, 80.0, 10.0, 10.0, 0.0);
        t.apply_quad(&mut off_anchor);
        // (120 - 100) * 2 + 100 = 140 ; (80 - 100) * 2 + 100 = 60
        assert_eq!(off_anchor.position[0], 140.0);
        assert_eq!(off_anchor.position[1], 60.0);
    }

    #[test]
    fn opacity_multiplies_background_and_borders() {
        let t = LayerTransform {
            scale: 1.0,
            anchor: [0.0, 0.0],
            offset: [0.0, 0.0],
            opacity: 0.5,
            z_offset: 0.0,
        };
        let mut q = Quad::new().at(0.0, 0.0).z(0.0).size(10.0, 10.0).with_style(
            Style::new()
                .background(Color::linear(1.0, 1.0, 1.0, 0.8))
                .border(2.0, Color::linear(0.0, 0.0, 0.0, 1.0)),
        );
        t.apply_quad(&mut q);
        assert!((q.style.background.a - 0.4).abs() < 1e-6);
        // Border alpha halved on every present edge.
        for edge in [
            q.style.border_top,
            q.style.border_right,
            q.style.border_bottom,
            q.style.border_left,
        ]
        .into_iter()
        .flatten()
        {
            assert!((edge.1.a - 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn text_clip_bounds_follow_offset_and_scale() {
        let t = LayerTransform {
            scale: 2.0,
            anchor: [0.0, 0.0],
            offset: [10.0, 5.0],
            opacity: 0.5,
            z_offset: 1000.0,
        };
        let mut text = PositionedText {
            view_id: crate::api::ViewId(1),
            text: "hi".into(),
            x: 4.0,
            y: 6.0,
            z_index: 3.0,
            width: 50.0,
            height: 20.0,
            font_size: 16.0,
            line_height: 20.0,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: crate::api::text_content::TextOverflow::Clip,
            clip_bounds: Some([4.0, 6.0, 50.0, 20.0]),
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            render_layer: crate::backend::buffers::RenderLayer::Background,
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        };
        t.apply_text(&mut text);
        // pos: (4*2)+10 = 18, (6*2)+5 = 17
        assert_eq!(text.x, 18.0);
        assert_eq!(text.y, 17.0);
        assert_eq!(text.font_size, 32.0);
        assert_eq!(text.line_height, 40.0);
        assert_eq!(text.color[3], 0.5);
        assert_eq!(text.z_index, 1003.0);
        let cb = text.clip_bounds.unwrap();
        assert_eq!(cb, [18.0, 17.0, 100.0, 40.0]);
    }

    #[test]
    fn clip_regions_track_quads() {
        let t = LayerTransform {
            scale: 1.0,
            anchor: [0.0, 0.0],
            offset: [30.0, 40.0],
            opacity: 1.0,
            z_offset: 0.0,
        };
        let mut group = ClippedQuadGroup {
            clip_rect: Some([0.0, 0.0, 100.0, 100.0]),
            clip_shapes: vec![ClipRegion {
                shape: Shape::RoundedRect,
                bounds: [0.0, 0.0, 50.0, 50.0],
                corner_radii: [0.0; 4],
                depth: 1,
            }],
            alpha_mask: Some(AlphaMaskRegion {
                shape: Shape::Ellipse,
                bounds: [10.0, 10.0, 20.0, 20.0],
                corner_radii: [0.0; 4],
                feather: 1.0,
            }),
            filter: None,
            quads: Vec::new(),
            overlay_index: None,
            screen_layer: None,
            scroll_container_key: None,
        };
        t.apply_clip(&mut group);
        assert_eq!(group.clip_rect.unwrap(), [30.0, 40.0, 100.0, 100.0]);
        assert_eq!(group.clip_shapes[0].bounds, [30.0, 40.0, 50.0, 50.0]);
        assert_eq!(group.alpha_mask.unwrap().bounds, [40.0, 50.0, 20.0, 20.0]);
    }

    #[test]
    fn pure_z_offset_leaves_clip_untouched() {
        let t = LayerTransform {
            scale: 1.0,
            anchor: [0.0, 0.0],
            offset: [0.0, 0.0],
            opacity: 1.0,
            z_offset: 500.0,
        };
        let mut group = ClippedQuadGroup {
            clip_rect: Some([1.0, 2.0, 3.0, 4.0]),
            ..Default::default()
        };
        t.apply_clip(&mut group);
        assert_eq!(group.clip_rect.unwrap(), [1.0, 2.0, 3.0, 4.0]);
    }
}
