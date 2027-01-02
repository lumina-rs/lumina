//! Per-element transform applied when compositing an independent tree's render
//! data into the frame.
//!
//! Overlays ([`OverlayLayer`](super::OverlayLayer)) and screen transitions
//! ([`ScreenTransition`](super::ScreenTransition)) both render a *separate*
//! `ViewTree` on top of the main tree, transformed by a single
//! scale-around-anchor + translate + opacity-multiply + depth-offset.
//! [`LayerTransform`] is that transform: a frame builds one from the
//! interpolated transition values and places each element of the layer with
//! [`apply_quad`](LayerTransform::apply_quad) /
//! [`apply_text`](LayerTransform::apply_text) /
//! [`apply_clip`](LayerTransform::apply_clip).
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
    /// Per-axis scale factors (`[1.0, 1.0]` = no scaling). Overlay and
    /// screen-transition layers scale uniformly (`[s, s]`); shared-element
    /// morphs rect-map a fragment onto an interpolated box, which needs
    /// independent x/y factors.
    pub scale: [f32; 2],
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
    /// Multiplies opacity and moves nothing: the per-primitive premultiply a
    /// fade takes when its subtree can't composite as one layer.
    pub fn fade(opacity: f32) -> Self {
        Self {
            scale: [1.0, 1.0],
            anchor: [0.0, 0.0],
            offset: [0.0, 0.0],
            opacity,
            z_offset: 0.0,
        }
    }

    /// A uniform scale, for the layers (overlays, screens, ghosts) that scale
    /// both axes together.
    #[inline]
    pub fn uniform_scale(scale: f32) -> [f32; 2] {
        [scale, scale]
    }

    /// Returns whether the scale component meaningfully differs from identity.
    ///
    /// Mirrors the `(scale - 1.0).abs() > 0.001` guard the overlay paths have
    /// always used: below this threshold the scale branch is skipped entirely
    /// so unscaled layers don't accumulate floating-point drift.
    /// This transform applied inside `parent`: a point lands where
    /// `parent(self(p))` puts it. Scales and opacities multiply, and the
    /// offset absorbs the parent's scaling of this layer's anchor and offset,
    /// so the result is again a scale about this layer's own anchor plus an
    /// offset. The z offset stays this layer's.
    pub fn within(&self, parent: &Self) -> Self {
        let mut scale = [0.0; 2];
        let mut offset = [0.0; 2];
        for axis in 0..2 {
            let (sp, sc) = (parent.scale[axis], self.scale[axis]);
            let (ap, ac) = (parent.anchor[axis], self.anchor[axis]);
            let s = sp * sc;
            // parent(self(p)) = p * s + k
            let k = ap * (1.0 - sp)
                + ac * sp * (1.0 - sc)
                + self.offset[axis] * sp
                + parent.offset[axis];
            scale[axis] = s;
            offset[axis] = k - ac * (1.0 - s);
        }
        Self {
            scale,
            anchor: self.anchor,
            offset,
            opacity: self.opacity * parent.opacity,
            z_offset: self.z_offset,
        }
    }

    #[inline]
    fn has_scale(&self) -> bool {
        (self.scale[0] - 1.0).abs() > 0.001 || (self.scale[1] - 1.0).abs() > 0.001
    }

    /// Applies the transform to a single quad in place.
    pub fn apply_quad(&self, quad: &mut Quad) {
        if self.has_scale() {
            let dx = quad.position[0] - self.anchor[0];
            let dy = quad.position[1] - self.anchor[1];
            quad.position[0] = self.anchor[0] + dx * self.scale[0];
            quad.position[1] = self.anchor[1] + dy * self.scale[1];
            quad.size[0] *= self.scale[0];
            quad.size[1] *= self.scale[1];
        }

        quad.position[0] += self.offset[0];
        quad.position[1] += self.offset[1];

        // The instance's own opacity fades everything it paints at once —
        // fill, image, border and shadows — so nothing per-component is
        // dimmed here.
        quad.style.opacity *= self.opacity;
        self.scale_shadows(quad);

        quad.position[2] += self.z_offset;
    }

    /// Scales a quad's box shadows with the quad. Shadows live in two places
    /// — the style list and an inline material's copy (which wins at instance
    /// conversion) — and skipping either leaves a scaled quad casting an
    /// unscaled shadow.
    fn scale_shadows(&self, quad: &mut Quad) {
        if !self.has_scale() {
            return;
        }
        // Blur and spread are scalar reaches with no axis; under anisotropic
        // scale they take the mean.
        let mean = (self.scale[0] + self.scale[1]) / 2.0;
        let apply = |shadow: &crate::Shadow| crate::Shadow {
            offset: [
                shadow.offset[0] * self.scale[0],
                shadow.offset[1] * self.scale[1],
            ],
            blur: shadow.blur * mean,
            spread: shadow.spread * mean,
            ..*shadow
        };
        if let Some(fx) = quad
            .style
            .effects()
            .is_some()
            .then(|| quad.style.effects_mut())
        {
            for shadow in &mut fx.box_shadows {
                *shadow = apply(shadow);
            }
        }
        if let Some(material) = quad.style.inline_material.take() {
            if material.shadows().is_empty() {
                quad.style.inline_material = Some(material);
            } else {
                let shadows: Vec<crate::Shadow> = material.shadows().iter().map(apply).collect();
                quad.style.inline_material = Some(Box::new((*material).box_shadow(shadows)));
            }
        }
    }

    /// Applies the transform to a single positioned text run in place.
    ///
    /// Scales the position and `text_scale` around the anchor (keeping layout
    /// `font_size` and `line_height` fixed so shaped buffers and glyph rasters
    /// stay cached across scale animations); translates; multiplies the text
    /// alpha; offsets the z-index; and keeps any `clip_bounds` glued to the
    /// text by transforming them the same way.
    ///
    /// Under an anisotropic scale, glyph *positions* map per-axis but glyphs
    /// themselves are not stretched: `text_scale` scales by the vertical
    /// factor. Anisotropic consumers (shared-element morphs) cross-fade their
    /// fragments, so a fragment is only strongly visible near its own endpoint
    /// — where its rect-map is near-identity.
    pub fn apply_text(&self, text: &mut PositionedText) {
        let old_origin = [text.x, text.y];
        let has_scale = self.has_scale();
        if has_scale {
            let dx = text.x - self.anchor[0];
            let dy = text.y - self.anchor[1];
            text.x = self.anchor[0] + dx * self.scale[0];
            text.y = self.anchor[1] + dy * self.scale[1];
            text.text_scale *= self.scale[1];
        }

        text.x += self.offset[0];
        text.y += self.offset[1];

        if let Some(ref mut plane) = text.plane_3d {
            if has_scale {
                *plane = plane.transformed_text_plane(
                    old_origin,
                    [text.x, text.y],
                    self.anchor,
                    self.scale,
                    self.offset,
                );
            } else {
                *plane = plane.shifted_text_origin(self.offset[0], self.offset[1]);
            }
        }

        // Text routed into a layer fades with the layer's composite (see
        // `apply_group`); premultiplying it too would fade it twice.
        let span_opacity = if text.filter_layer.is_none() {
            text.color[3] *= self.opacity;
            self.opacity
        } else {
            1.0
        };
        if !text.spans.is_empty() && (span_opacity - 1.0).abs() > f32::EPSILON {
            for span in &mut text.spans {
                span.style = span.style.scaled_and_faded(1.0, span_opacity);
            }
        }
        text.z_index += self.z_offset;

        if let Some(ref mut cb) = text.clip_bounds {
            if has_scale {
                self.scale_rect(cb);
            }
            cb[0] += self.offset[0];
            cb[1] += self.offset[1];
        }
        for shape in &mut text.clip_shapes {
            if has_scale {
                self.scale_rect(&mut shape.bounds);
            }
            shape.bounds[0] += self.offset[0];
            shape.bounds[1] += self.offset[1];
        }
    }

    /// Applies the transform to a whole group: its quads and its clip.
    ///
    /// A group that renders as a layer — a filter or fade region — takes the
    /// transform's opacity on the layer's composite instead of on each quad,
    /// so its content still fades as one surface. The region's identity is
    /// unchanged, so the layer's text (whose opacity [`apply_text`](Self::apply_text)
    /// leaves to the layer) still finds it.
    pub fn apply_group(&self, group: &mut ClippedQuadGroup) {
        let quad_transform = match group.filter.as_mut() {
            Some(region) => {
                region.opacity *= self.opacity;
                Self {
                    opacity: 1.0,
                    ..*self
                }
            }
            None => *self,
        };
        for quad in &mut group.quads {
            quad_transform.apply_quad(quad);
        }
        group.prelowered.clear();
        self.apply_clip(group);
    }

    /// Where an `[x, y, w, h]` rect lands under this transform.
    ///
    /// The geometric half of the transform on its own — the destination a
    /// layer rendered into its own target blits to, where the per-primitive
    /// paths instead move each primitive by the same amount. Opacity is not
    /// part of it: an offscreen layer applies opacity once to its finished
    /// image rather than to each thing inside it.
    #[inline]
    pub fn apply_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        let mut out = rect;
        if self.has_scale() {
            self.scale_rect(&mut out);
        }
        out[0] += self.offset[0];
        out[1] += self.offset[1];
        out
    }

    /// Scales an `[x, y, w, h]` rect around the anchor, per-axis.
    #[inline]
    fn scale_rect(&self, rect: &mut [f32; 4]) {
        let dx = rect[0] - self.anchor[0];
        let dy = rect[1] - self.anchor[1];
        rect[0] = self.anchor[0] + dx * self.scale[0];
        rect[1] = self.anchor[1] + dy * self.scale[1];
        rect[2] *= self.scale[0];
        rect[3] *= self.scale[1];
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
                self.scale_rect(clip);
            }
            clip[0] += self.offset[0];
            clip[1] += self.offset[1];
        }

        for shape in &mut group.clip_shapes {
            if has_scale {
                self.scale_rect(&mut shape.bounds);
            }
            shape.bounds[0] += self.offset[0];
            shape.bounds[1] += self.offset[1];
        }

        if let Some(ref mut mask) = group.alpha_mask {
            if has_scale {
                self.scale_rect(&mut mask.bounds);
            }
            mask.bounds[0] += self.offset[0];
            mask.bounds[1] += self.offset[1];
        }

        // The filter layer's bounds live in the same space as the clip/mask
        // bounds, so a layer transform must move and scale them identically — or
        // a filtered subtree inside a transformed layer (e.g. a screen
        // transition) would render its layer at the pre-transform position.
        if let Some(ref mut filter) = group.filter {
            for rect in [&mut filter.bounds, &mut filter.element] {
                if has_scale {
                    self.scale_rect(rect);
                }
                rect[0] += self.offset[0];
                rect[1] += self.offset[1];
            }
            if has_scale && let Some(ref mut mask) = filter.texture_mask {
                mask.offset.0 *= self.scale[0];
                mask.offset.1 *= self.scale[1];
                let avg_scale = (self.scale[0].abs() + self.scale[1].abs()) * 0.5;
                mask.blur_radius =
                    (mask.blur_radius * avg_scale).clamp(0.0, crate::api::MAX_MASK_BLUR_RADIUS);
            }
            if has_scale && let Some(ref mut vm_arc) = filter.view_mask {
                let vm = std::sync::Arc::make_mut(vm_arc);
                vm.config.offset.0 *= self.scale[0];
                vm.config.offset.1 *= self.scale[1];
                let avg_scale = (self.scale[0].abs() + self.scale[1].abs()) * 0.5;
                vm.config.blur_radius = (vm.config.blur_radius * avg_scale)
                    .clamp(0.0, crate::api::MAX_MASK_BLUR_RADIUS);
                vm.rehash();
            }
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
            scale: [1.0, 1.0],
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
        assert_eq!(q.style.background.alpha(), 1.0);
    }

    #[test]
    fn offset_translates_position_not_size() {
        let t = LayerTransform {
            scale: [1.0, 1.0],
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

    fn shadowed_quad() -> Quad {
        let style = Style::new()
            .background(Color::linear(1.0, 1.0, 1.0, 1.0))
            .shadow(10.0, Color::linear(0.0, 0.0, 0.0, 0.8), [4.0, 6.0])
            .with_material(crate::Material::new().box_shadow(vec![crate::Shadow {
                offset: [4.0, 6.0],
                blur: 10.0,
                spread: 2.0,
                color: Color::linear(0.0, 0.0, 0.0, 0.8),
                inset: false,
            }]));
        Quad::new().at(0.0, 0.0).size(30.0, 40.0).with_style(style)
    }

    #[test]
    fn shadows_scale_with_the_quad() {
        let t = LayerTransform {
            scale: [2.0, 0.5],
            anchor: [0.0, 0.0],
            offset: [0.0, 0.0],
            opacity: 0.5,
            z_offset: 0.0,
        };
        let mut q = shadowed_quad();
        t.apply_quad(&mut q);

        let s = &q.style.box_shadows()[0];
        assert_eq!(s.offset, [8.0, 3.0], "offset scales per axis");
        assert!((s.blur - 12.5).abs() < 1e-6, "blur scales by the mean");
        assert!(
            (s.color.alpha() - 0.8).abs() < 1e-6,
            "the fade is the quad's opacity"
        );
        assert!((q.style.opacity - 0.5).abs() < 1e-6);

        let m = q.style.inline_material.as_ref().expect("material kept");
        let ms = &m.shadows()[0];
        assert_eq!(ms.offset, [8.0, 3.0], "inline material copy stays in step");
        assert!((ms.spread - 2.5).abs() < 1e-6, "spread scales by the mean");
        assert!((ms.color.alpha() - 0.8).abs() < 1e-6);
    }

    #[test]
    fn identity_transform_leaves_shadows_untouched() {
        let t = LayerTransform {
            scale: [1.0, 1.0],
            anchor: [0.0, 0.0],
            offset: [5.0, 5.0],
            opacity: 1.0,
            z_offset: 0.0,
        };
        let mut q = shadowed_quad();
        let before = q.style.box_shadows().to_vec();
        t.apply_quad(&mut q);
        assert_eq!(q.style.box_shadows(), before.as_slice());
        let m = q.style.inline_material.as_ref().expect("material kept");
        assert_eq!(m.shadows()[0].color.alpha(), 0.8);
    }

    #[test]
    fn scale_pivots_around_anchor() {
        // A quad whose top-left sits exactly on the anchor doesn't move; one
        // offset from the anchor moves proportionally, and its size scales.
        let t = LayerTransform {
            scale: [2.0, 2.0],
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

    /// The fade lands on the quad's own opacity, which the shader applies to
    /// everything the quad paints; the colours stay as authored.
    #[test]
    fn opacity_multiplies_the_quad_opacity_not_its_colours() {
        let t = LayerTransform {
            scale: [1.0, 1.0],
            anchor: [0.0, 0.0],
            offset: [0.0, 0.0],
            opacity: 0.5,
            z_offset: 0.0,
        };
        let mut q = Quad::new().at(0.0, 0.0).z(0.0).size(10.0, 10.0).with_style(
            Style::new()
                .background(Color::linear(1.0, 1.0, 1.0, 0.8))
                .border(2.0, Color::linear(0.0, 0.0, 0.0, 1.0))
                .opacity(0.8),
        );
        t.apply_quad(&mut q);
        assert!((q.style.opacity - 0.4).abs() < 1e-6);
        assert!((q.style.background.alpha() - 0.8).abs() < 1e-6);
        assert_eq!(q.style.border_edges()[0].unwrap().1.alpha(), 1.0);
    }

    /// "hi" at (4, 6), 50×20, opaque white, clipped to its own box.
    fn sample_text() -> PositionedText {
        PositionedText {
            view_id: crate::api::ViewId(1),
            text: "hi".into(),
            spans: Vec::new(),
            x: 4.0,
            y: 6.0,
            z_index: 3.0,
            width: 50.0,
            height: 20.0,
            font_size: 16.0,
            line_height: 20.0,
            color: [1.0, 1.0, 1.0, 1.0],
            paper: None,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
            ..PositionedText::default()
        }
    }

    #[test]
    fn text_clip_bounds_follow_offset_and_scale() {
        let t = LayerTransform {
            scale: [2.0, 2.0],
            anchor: [0.0, 0.0],
            offset: [10.0, 5.0],
            opacity: 0.5,
            z_offset: 1000.0,
        };
        let mut text = sample_text();
        t.apply_text(&mut text);
        // pos: (4*2)+10 = 18, (6*2)+5 = 17
        assert_eq!(text.x, 18.0);
        assert_eq!(text.y, 17.0);
        // Layout font_size/line_height stay fixed so glyph/shaping caches hit;
        // scale travels via text_scale.
        assert_eq!(text.font_size, 16.0);
        assert_eq!(text.line_height, 20.0);
        assert_eq!(text.text_scale, 2.0);
        assert_eq!(text.color[3], 0.5);
        assert_eq!(text.z_index, 1003.0);
        let cb = text.clip_bounds.unwrap();
        assert_eq!(cb, [18.0, 17.0, 100.0, 40.0]);
    }

    #[test]
    fn apply_text_composes_text_scale_without_double_scaling_spans() {
        let t = LayerTransform {
            scale: [0.97, 0.97],
            anchor: [50.0, 50.0],
            offset: [0.0, 0.0],
            opacity: 0.5,
            z_offset: 0.0,
        };
        let mut text = sample_text();
        text.text_scale = 1.5;
        text.spans = vec![crate::api::StyledSpan::new(
            0..2,
            crate::api::SpanStyle::new()
                .font_size(20.0)
                .color(Color::WHITE),
        )];
        t.apply_text(&mut text);
        assert!((text.text_scale - 1.5 * 0.97).abs() < 1e-6);
        assert_eq!(text.font_size, 16.0);
        assert_eq!(text.spans[0].style.font_size, Some(20.0));
        assert!((text.spans[0].style.color.unwrap().alpha() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn clip_regions_track_quads() {
        let t = LayerTransform {
            scale: [1.0, 1.0],
            anchor: [0.0, 0.0],
            offset: [30.0, 40.0],
            opacity: 1.0,
            z_offset: 0.0,
        };
        let mut group = ClippedQuadGroup {
            clip_rect: Some([0.0, 0.0, 100.0, 100.0]),
            clip_shapes: vec![ClipRegion::new(
                Shape::RoundedRect,
                [0.0, 0.0, 50.0, 50.0],
                [0.0; 4],
                1,
            )],
            alpha_mask: Some(AlphaMaskRegion {
                shape: Shape::Ellipse,
                bounds: [10.0, 10.0, 20.0, 20.0],
                corner_radii: [0.0; 4],
                feather: 1.0,
            }),
            filter: None,
            quads: Vec::new(),
            prelowered: Vec::new(),
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
            call_order: 0,
        };
        t.apply_clip(&mut group);
        assert_eq!(group.clip_rect.unwrap(), [30.0, 40.0, 100.0, 100.0]);
        assert_eq!(group.clip_shapes[0].bounds, [30.0, 40.0, 50.0, 50.0]);
        assert_eq!(group.alpha_mask.unwrap().bounds, [40.0, 50.0, 20.0, 20.0]);
    }

    /// A layer fades once, on its composite: its quads and its text keep full
    /// alpha, the region takes the opacity, and the region keeps the identity
    /// its text was tagged with while its bounds move.
    #[test]
    fn a_layer_group_takes_opacity_on_its_composite() {
        let t = LayerTransform {
            scale: [1.0, 1.0],
            anchor: [0.0, 0.0],
            offset: [30.0, 40.0],
            opacity: 0.5,
            z_offset: 0.0,
        };
        let region = crate::layout::FilterRegion::fade([0.0, 0.0, 50.0, 50.0], 0.8);
        let identity = region.identity();
        let mut group = ClippedQuadGroup {
            filter: Some(region),
            quads: vec![Quad::new().at(0.0, 0.0).size(50.0, 50.0)],
            ..Default::default()
        };
        t.apply_group(&mut group);
        let region = group.filter.as_ref().expect("region kept");
        assert_eq!(region.opacity, 0.4);
        assert_eq!(region.bounds, [30.0, 40.0, 50.0, 50.0]);
        assert_eq!(region.identity(), identity);
        assert_eq!(group.quads[0].style.opacity, 1.0);
        assert_eq!(group.quads[0].position[0], 30.0);

        let mut layer_text = PositionedText {
            filter_layer: Some(identity),
            ..sample_text()
        };
        t.apply_text(&mut layer_text);
        assert_eq!(layer_text.color[3], 1.0);

        let mut plain = ClippedQuadGroup {
            quads: vec![Quad::new().at(0.0, 0.0).size(50.0, 50.0)],
            ..Default::default()
        };
        t.apply_group(&mut plain);
        assert_eq!(plain.quads[0].style.opacity, 0.5);
    }

    #[test]
    fn pure_z_offset_leaves_clip_untouched() {
        let t = LayerTransform {
            scale: [1.0, 1.0],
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

    #[test]
    fn within_lands_points_where_parent_then_child_would() {
        let parent = LayerTransform {
            scale: [0.5, 0.5],
            anchor: [100.0, 100.0],
            offset: [10.0, -4.0],
            opacity: 0.5,
            z_offset: 1001.0,
        };
        let child = LayerTransform {
            scale: [2.0, 2.0],
            anchor: [20.0, 40.0],
            offset: [5.0, 5.0],
            opacity: 0.8,
            z_offset: 2001.0,
        };
        let map = |t: &LayerTransform, p: [f32; 2]| {
            [
                t.anchor[0] + (p[0] - t.anchor[0]) * t.scale[0] + t.offset[0],
                t.anchor[1] + (p[1] - t.anchor[1]) * t.scale[1] + t.offset[1],
            ]
        };
        let composed = child.within(&parent);
        for p in [[30.0, 50.0], [0.0, 0.0], [200.0, -30.0]] {
            let direct = map(&parent, map(&child, p));
            let via = map(&composed, p);
            assert!((direct[0] - via[0]).abs() < 1e-3 && (direct[1] - via[1]).abs() < 1e-3);
        }
        assert_eq!(composed.scale, [1.0, 1.0]);
        assert!((composed.opacity - 0.4).abs() < 1e-6);
        assert_eq!(composed.z_offset, 2001.0, "the child keeps its own z band");
    }
}
