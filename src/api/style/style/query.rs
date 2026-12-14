//! Style override application, query methods, visual hashing, and [`Adjustments`].

use super::*;
use crate::backend::gradients::GradientDefinition;

impl Style {
    // === Style Override Application ===

    /// Applies a [`StyleOverride`] with interpolation.
    ///
    /// This is the core method for animated state transitions. It blends
    /// between the base style and the override based on the interpolation
    /// factor `t`.
    ///
    /// # Arguments
    ///
    /// * `override_style` - The style override to apply
    /// * `t` - Interpolation factor (0.0 = base style, 1.0 = fully applied override)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// let base = Style::new().background(Color::BLUE);
    /// let hover = StyleOverride::new().background(Color::hex(0x60A5FA));
    ///
    /// // At t=0.0, returns base style unchanged
    /// let style_0 = base.apply_override(&hover, 0.0);
    ///
    /// // At t=0.5, returns 50% blend
    /// let style_half = base.apply_override(&hover, 0.5);
    ///
    /// // At t=1.0, returns fully overridden style
    /// let style_1 = base.apply_override(&hover, 1.0);
    /// ```
    pub fn apply_override(&self, override_style: &StyleOverride, t: f32) -> Style {
        let mut result = self.with_override_values(override_style, t);
        Adjustments::NONE.then(override_style, t).apply(&mut result);
        result
    }

    /// [`apply_override`](Self::apply_override) without its
    /// [`Adjustments`]: every property the override sets a value for, blended
    /// toward that value by `t`. A chain of overrides applies these one after
    /// another and folds the adjustments separately.
    pub(crate) fn with_override_values(&self, override_style: &StyleOverride, t: f32) -> Style {
        let mut result = self.clone();

        // Visual properties
        if let Some(bg) = override_style.background {
            result.background = result.background.lerp(bg, t);
        }
        if let Some(bw) = override_style.border_width {
            for edge in [
                &mut result.border_top,
                &mut result.border_right,
                &mut result.border_bottom,
                &mut result.border_left,
            ] {
                let (w, c) = edge.unwrap_or((0.0, Color::TRANSPARENT));
                *edge = Some((lerp_f32(w, bw, t), c));
            }
        }
        if let Some(bc) = override_style.border_color {
            for edge in [
                &mut result.border_top,
                &mut result.border_right,
                &mut result.border_bottom,
                &mut result.border_left,
            ] {
                let (w, c) = edge.unwrap_or((0.0, Color::TRANSPARENT));
                *edge = Some((w, c.lerp(bc, t)));
            }
        }
        if let Some(ref target) = override_style.box_shadows {
            result.box_shadows = lerp_shadows(&result.box_shadows, target, t);
        }
        if let Some(ref target) = override_style.filter {
            result.filter = lerp_filter_chain(&result.filter, target, t);
        }
        if let Some(ref target) = override_style.inline_gradient {
            // With no base gradient the view fills flat, so the blend starts
            // from that background flattened into the target's own shape —
            // which also means a solid control can animate into a glossy one.
            let base = match result.inline_gradient.as_deref() {
                Some(base) => base.clone(),
                None => target.flattened_to(result.background),
            };
            result.inline_gradient = Some(Box::new(base.lerp(target, t)));
        }
        if let Some(cr) = override_style.corner_radii_px() {
            result.set_corner_radii_px(lerp_array(result.corner_radii_px(), cr, t));
        }

        // Transform properties
        if let Some(s3d) = override_style.scale_3d {
            result.scale_3d = lerp_array(result.scale_3d, s3d, t);
        }
        if let Some(rot) = override_style.rotation {
            result.rotation = lerp_f32(result.rotation, rot, t);
        }
        if let Some(rot3d) = override_style.rotation_3d {
            result.rotation_3d = result.rotation_3d.slerp(&rot3d, t);
        }
        if let Some(skew) = override_style.skew_x {
            result.skew_x = lerp_f32(result.skew_x, skew, t);
        }
        if let Some(trans) = override_style.translation {
            result.translation = lerp_array(result.translation, trans, t);
        }
        if let Some(ss) = override_style.subtree_scale {
            result.subtree_scale = lerp_f32(result.subtree_scale, ss, t);
        }
        if let Some(so) = override_style.subtree_opacity {
            result.subtree_opacity = lerp_f32(result.subtree_opacity, so, t);
        }

        // Text color. Without a base color there is nothing to lerp from:
        // the override applies once the transition has left rest, and at
        // rest the view keeps its content or inherited color.
        if let Some(tc) = override_style.text_color {
            result.text_color = match result.text_color {
                Some(base) => Some(base.lerp(tc, t)),
                None if t > 0.0 => Some(tc),
                None => None,
            };
        }

        // Backdrop blur
        if let Some(target_blur) = override_style.backdrop_blur {
            let base_blur = if result.backdrop {
                result.backdrop_blur
            } else {
                0.0
            };
            result.backdrop_blur = lerp_f32(base_blur, target_blur, t);
            result.backdrop = result.backdrop_blur > 0.0;
        }

        // Outline properties
        if let Some(ow) = override_style.outline_width {
            result.outline_width = lerp_f32(result.outline_width, ow, t);
        }
        if let Some(oc) = override_style.outline_color {
            result.outline_color = result.outline_color.lerp(oc, t);
        }
        if let Some(oo) = override_style.outline_offset {
            result.outline_offset = lerp_f32(result.outline_offset, oo, t);
        }

        result
    }

    // === Query Methods ===

    /// Returns true if this style's fill is fully opaque (alpha >= 1.0).
    ///
    /// A style is opaque when its background completely blocks content behind it:
    /// - `opacity >= 1.0`, and
    /// - For solid fills: `background.a >= 1.0`
    /// - For gradients: both `gradient_start.a >= 1.0` AND `gradient_end.a >= 1.0`
    ///
    /// This is used by the compositor for automatic occlusion culling -
    /// content behind fully opaque elements can be skipped.
    ///
    /// Note: This does not account for textures with alpha or advanced gradients
    /// with transparent stops. For maximum culling accuracy, ensure textures and
    /// advanced gradients used on opaque backgrounds are themselves opaque.
    #[inline]
    pub fn is_opaque(&self) -> bool {
        if self.opacity < 1.0 {
            return false;
        }
        if self.gradient_enabled {
            // For simple 2-color gradients, both ends must be opaque
            // Advanced gradients (gradient_id != 0) are conservatively treated as non-opaque
            // since we can't easily check all stops
            self.advanced_gradient_id == 0
                && self.gradient_start.a >= 1.0
                && self.gradient_end.a >= 1.0
        } else {
            self.background.a >= 1.0
        }
    }

    /// Returns the maximum corner radius from all four corners.
    ///
    /// Used by occlusion culling to compute the inscribed opaque rectangle
    /// for rounded elements.
    #[inline]
    pub fn max_corner_radius(&self) -> f32 {
        self.corner_radii_px().into_iter().fold(0.0_f32, f32::max)
    }

    /// Computes a hash of all fields that affect scene output (quads and text).
    ///
    /// This is a superset of [`layout_hash`](Self::layout_hash) — it includes every
    /// field that could change the rendered quads or positioned text. Used by
    /// scene fragment caching (Phase 4) to detect when a keyed view's base style
    /// has changed between rebuilds.
    ///
    /// Excludes behavior-only fields that don't affect rendering:
    /// `cursor`, `pointer_events`, `inert`, `contain_scroll`.
    pub fn visual_hash(&self) -> u64 {
        use std::hash::Hasher;

        let mut hasher = crate::hash::FastHasher::default();
        self.hash_placement(&mut hasher);
        self.hash_paint(&mut hasher);
        hasher.finish()
    }

    /// Computes a hash of the fields that decide how this style's quads look,
    /// leaving out those that only decide where they land.
    ///
    /// Two views painted alike hash alike wherever layout places them. The
    /// filter-layer cache keys a subtree on it beside each quad's own size and
    /// position, so copies of one layer at different places share a render.
    pub(crate) fn paint_hash(&self) -> u64 {
        use std::hash::Hasher;

        let mut hasher = crate::hash::FastHasher::default();
        self.hash_paint(&mut hasher);
        hasher.finish()
    }

    /// Hashes the fields that place this style's quads: layout, and the
    /// translation the scene walk adds to their positions.
    fn hash_placement(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        use std::mem::discriminant;

        self.width.layout_hash(hasher);
        self.height.layout_hash(hasher);
        self.min_width.layout_hash(hasher);
        self.min_height.layout_hash(hasher);
        self.max_width.layout_hash(hasher);
        self.max_height.layout_hash(hasher);
        discriminant(&self.flex_direction).hash(hasher);
        discriminant(&self.justify_content).hash(hasher);
        discriminant(&self.align_items).hash(hasher);
        discriminant(&self.align_content).hash(hasher);
        self.align_self.map(|a| discriminant(&a)).hash(hasher);
        self.flex_grow.to_bits().hash(hasher);
        self.flex_shrink.to_bits().hash(hasher);
        self.flex_basis.layout_hash(hasher);
        self.row_gap_px().to_bits().hash(hasher);
        self.column_gap_px().to_bits().hash(hasher);
        discriminant(&self.display).hash(hasher);
        hash_grid_tracks(&self.grid_template_columns, hasher);
        hash_grid_tracks(&self.grid_template_rows, hasher);
        hash_grid_tracks(&self.grid_auto_rows, hasher);
        hash_grid_tracks(&self.grid_auto_columns, hasher);
        discriminant(&self.grid_auto_flow).hash(hasher);
        self.grid_column.layout_hash(hasher);
        self.grid_row.layout_hash(hasher);
        for &m in &self.margin {
            m.to_bits().hash(hasher);
        }
        for p in self.padding_px() {
            p.to_bits().hash(hasher);
        }
        discriminant(&self.position).hash(hasher);
        self.inset_top.layout_hash(hasher);
        self.inset_right.layout_hash(hasher);
        self.inset_bottom.layout_hash(hasher);
        self.inset_left.layout_hash(hasher);
        discriminant(&self.overflow).hash(hasher);
        self.translation[0].to_bits().hash(hasher);
        self.translation[1].to_bits().hash(hasher);
    }

    /// Hashes the fields that decide how this style's quads look.
    fn hash_paint(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        use std::mem::discriminant;

        match &self.deferred_shape {
            Some(DeferredShape::Callout(config)) => {
                1u8.hash(hasher);
                discriminant(&config.edge).hash(hasher);
                config.pointer_height.to_bits().hash(hasher);
            }
            None => {
                0u8.hash(hasher);
            }
        }

        hash_shape(&self.shape, hasher);
        self.stroke_pattern.dash.to_bits().hash(hasher);
        self.stroke_pattern.gap.to_bits().hash(hasher);
        self.stroke_pattern.offset.to_bits().hash(hasher);
        hash_color(&self.background, hasher);
        for r in self.corner_radii_px() {
            r.to_bits().hash(hasher);
        }
        hash_opt_border(&self.border_top, hasher);
        hash_opt_border(&self.border_right, hasher);
        hash_opt_border(&self.border_bottom, hasher);
        hash_opt_border(&self.border_left, hasher);
        self.box_shadows.len().hash(hasher);
        for s in &self.box_shadows {
            hash_shadow(s, hasher);
        }
        self.filter.filters().len().hash(hasher);
        for f in self.filter.filters() {
            hash_filter(f, hasher);
        }
        (self.filter.filter_space as u32).hash(hasher);
        self.opacity.to_bits().hash(hasher);
        self.backdrop.hash(hasher);
        self.backdrop_blur.to_bits().hash(hasher);
        if let Some(ramp) = &self.backdrop_ramp {
            ramp.hash_params(hasher);
        }

        // Transform fields
        self.z_index.to_bits().hash(hasher);
        self.skew_x.to_bits().hash(hasher);
        self.rotation.to_bits().hash(hasher);
        self.transform_origin[0].to_bits().hash(hasher);
        self.transform_origin[1].to_bits().hash(hasher);
        self.subtree_scale.to_bits().hash(hasher);
        self.subtree_opacity.to_bits().hash(hasher);

        // Text color
        match &self.text_color {
            Some(c) => {
                1u8.hash(hasher);
                hash_color(c, hasher);
            }
            None => {
                0u8.hash(hasher);
            }
        }

        // 3D transforms
        hash_rotation3d(&self.rotation_3d, hasher);
        for &s in &self.scale_3d {
            s.to_bits().hash(hasher);
        }
        self.transform_origin_z.to_bits().hash(hasher);
        match self.perspective {
            Some(d) => {
                1u8.hash(hasher);
                d.to_bits().hash(hasher);
            }
            None => 0u8.hash(hasher),
        }
        self.perspective_origin[0].to_bits().hash(hasher);
        self.perspective_origin[1].to_bits().hash(hasher);

        // Materials
        self.material_id.hash(hasher);
        self.inline_material.is_some().hash(hasher);
        // Inline material identity: hash debug repr as a stable fingerprint.
        // Material doesn't implement Hash, but any field change alters Debug output.
        if let Some(ref mat) = self.inline_material {
            format!("{mat:?}").hash(hasher);
        }

        // Gradients
        hash_color(&self.gradient_start, hasher);
        hash_color(&self.gradient_end, hasher);
        self.gradient_angle.to_bits().hash(hasher);
        self.gradient_enabled.hash(hasher);
        self.gradient_conic.hash(hasher);
        (self.gradient_color_space as u32).hash(hasher);
        self.advanced_gradient_id.hash(hasher);
        self.inline_gradient.is_some().hash(hasher);
        if let Some(ref grad) = self.inline_gradient {
            format!("{grad:?}").hash(hasher);
        }
        self.border_gradient.is_some().hash(hasher);
        if let Some(ref grad) = self.border_gradient {
            format!("{grad:?}").hash(hasher);
        }

        // Texture
        self.texture.0.hash(hasher);
        self.texture_mix.to_bits().hash(hasher);
        self.texture_scale[0].to_bits().hash(hasher);
        self.texture_scale[1].to_bits().hash(hasher);
        self.texture_layer.hash(hasher);
        self.texture_is_template.hash(hasher);
        self.texture_is_render_target.hash(hasher);
        discriminant(&self.image_fit).hash(hasher);

        // Distortion
        self.distortion.to_bits().hash(hasher);

        // Ripple/reveal (colors affect quad generation via inject_interaction_effects)
        self.ripple_color.is_some().hash(hasher);
        if let Some(ref c) = self.ripple_color {
            hash_color(c, hasher);
        }
        self.reveal_color.is_some().hash(hasher);
        if let Some(ref c) = self.reveal_color {
            hash_color(c, hasher);
        }

        // Outline
        self.outline_width.to_bits().hash(hasher);
        hash_color(&self.outline_color, hasher);
        self.outline_offset.to_bits().hash(hasher);
        self.outline_only.hash(hasher);

        // Clip properties
        self.clip_shape.is_some().hash(hasher);
        if let Some(ref s) = self.clip_shape {
            hash_shape(s, hasher);
        }
        self.alpha_mask.is_some().hash(hasher);
        if let Some(ref s) = self.alpha_mask {
            hash_shape(s, hasher);
        }
        self.alpha_mask_feather.to_bits().hash(hasher);

        // HDR
        self.hdr_content.hash(hasher);
        self.exposure.to_bits().hash(hasher);
    }

    /// Computes a hash of only the layout-affecting fields.
    ///
    /// This hash captures exactly the fields that flow into `convert_style_to_taffy()`:
    /// dimensions, flex properties, margin, padding, position, insets, overflow,
    /// and deferred_shape (which affects padding via callout pointer).
    ///
    /// Visual-only fields (background, border colors, shadow, opacity, transforms,
    /// textures, gradients, etc.) are deliberately excluded. A hover color change
    /// should NOT trigger layout recalculation.
    ///
    /// Used by incremental layout to skip `set_style()` / `set_children()` on
    /// Taffy nodes whose layout inputs haven't changed.
    pub fn layout_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        use std::mem::discriminant;

        let mut hasher = crate::hash::FastHasher::default();

        // Dimensions
        self.width.layout_hash(&mut hasher);
        self.height.layout_hash(&mut hasher);
        self.min_width.layout_hash(&mut hasher);
        self.min_height.layout_hash(&mut hasher);
        self.max_width.layout_hash(&mut hasher);
        self.max_height.layout_hash(&mut hasher);

        // Flex properties
        discriminant(&self.flex_direction).hash(&mut hasher);
        discriminant(&self.justify_content).hash(&mut hasher);
        discriminant(&self.align_items).hash(&mut hasher);
        discriminant(&self.align_content).hash(&mut hasher);
        self.align_self.map(|a| discriminant(&a)).hash(&mut hasher);
        self.flex_grow.to_bits().hash(&mut hasher);
        self.flex_shrink.to_bits().hash(&mut hasher);
        self.flex_basis.layout_hash(&mut hasher);
        self.row_gap_px().to_bits().hash(&mut hasher);
        self.column_gap_px().to_bits().hash(&mut hasher);

        // Display + grid
        discriminant(&self.display).hash(&mut hasher);
        hash_grid_tracks(&self.grid_template_columns, &mut hasher);
        hash_grid_tracks(&self.grid_template_rows, &mut hasher);
        hash_grid_tracks(&self.grid_auto_rows, &mut hasher);
        hash_grid_tracks(&self.grid_auto_columns, &mut hasher);
        discriminant(&self.grid_auto_flow).hash(&mut hasher);
        self.grid_column.layout_hash(&mut hasher);
        self.grid_row.layout_hash(&mut hasher);

        // Spacing & box model
        discriminant(&self.box_sizing).hash(&mut hasher);
        for &m in &self.margin {
            m.to_bits().hash(&mut hasher);
        }
        for p in self.padding_px() {
            p.to_bits().hash(&mut hasher);
        }
        for b in self.border_widths() {
            b.to_bits().hash(&mut hasher);
        }

        // Position + insets
        discriminant(&self.position).hash(&mut hasher);
        self.inset_top.layout_hash(&mut hasher);
        self.inset_right.layout_hash(&mut hasher);
        self.inset_bottom.layout_hash(&mut hasher);
        self.inset_left.layout_hash(&mut hasher);

        // Overflow (affects Taffy layout behavior)
        discriminant(&self.overflow).hash(&mut hasher);

        // Deferred shape — callout adds implicit padding
        match &self.deferred_shape {
            Some(DeferredShape::Callout(config)) => {
                1u8.hash(&mut hasher);
                discriminant(&config.edge).hash(&mut hasher);
                config.pointer_height.to_bits().hash(&mut hasher);
            }
            None => {
                0u8.hash(&mut hasher);
            }
        }

        hasher.finish()
    }
}

// =============================================================================
// Hashing helpers for visual_hash (private, file-scoped)
// =============================================================================

fn hash_grid_tracks(tracks: &[GridTrack], hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    tracks.len().hash(hasher);
    for track in tracks {
        track.layout_hash(hasher);
    }
}

fn hash_color(c: &Color, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    c.r.to_bits().hash(hasher);
    c.g.to_bits().hash(hasher);
    c.b.to_bits().hash(hasher);
    c.a.to_bits().hash(hasher);
}

/// The adjustments an override makes relative to the style it lands on:
/// brightness and saturation on the fill, and a factor on the opacity.
///
/// Each is a value a later state replaces, as a later state replaces a
/// colour, so a chain of state overrides folds them with
/// [`then`](Self::then) and applies them once, to the style the chain
/// resolves. Applied per override instead, a press would darken the
/// fill its hover had already lightened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Adjustments {
    /// Toward white (positive) or black (negative); 0 changes nothing.
    brightness: f32,
    /// 0 is grey, 1 changes nothing.
    saturation: f32,
    /// Multiplies the style's own opacity; 1 changes nothing.
    opacity: f32,
}

impl Adjustments {
    /// The adjustments of no override.
    pub(crate) const NONE: Self = Self {
        brightness: 0.0,
        saturation: 1.0,
        opacity: 1.0,
    };

    /// These adjustments with `over`'s blended over them by `t`: each one it
    /// sets moves from its value here toward its own.
    pub(crate) fn then(self, over: &StyleOverride, t: f32) -> Self {
        let toward = |from: f32, to: Option<f32>| to.map_or(from, |to| lerp_f32(from, to, t));
        Self {
            brightness: toward(self.brightness, over.brightness),
            saturation: toward(self.saturation, over.saturation),
            opacity: toward(self.opacity, over.opacity),
        }
    }

    /// Applies these adjustments to `style`: brightness to its background
    /// and every gradient it fills with, saturation to its background, and
    /// the factor to its opacity.
    pub(crate) fn apply(self, style: &mut Style) {
        let adj = self.brightness;
        if adj != 0.0 {
            adjust_brightness(&mut style.background, adj);
            if style.gradient_enabled {
                adjust_brightness(&mut style.gradient_start, adj);
                adjust_brightness(&mut style.gradient_end, adj);
            }
            if let Some(gradient) = style.inline_gradient.as_mut() {
                adjust_gradient_brightness(gradient, adj);
            }
            if let Some(gradient) = style.border_gradient.as_mut() {
                adjust_gradient_brightness(gradient, adj);
            }
        }
        if self.saturation != 1.0 {
            let sat = self.saturation;
            let gray = style.background.r * 0.299
                + style.background.g * 0.587
                + style.background.b * 0.114;
            style.background.r = lerp_f32(gray, style.background.r, sat);
            style.background.g = lerp_f32(gray, style.background.g, sat);
            style.background.b = lerp_f32(gray, style.background.b, sat);
        }
        style.opacity *= self.opacity;
    }
}

/// Lightens (`adj > 0`, toward white) or darkens (`adj < 0`, toward black)
/// a straight-alpha color in place. Alpha is preserved.
fn adjust_brightness(color: &mut Color, adj: f32) {
    let target = if adj > 0.0 { 1.0 } else { 0.0 };
    let amount = adj.abs();
    color.r = lerp_f32(color.r, target, amount);
    color.g = lerp_f32(color.g, target, amount);
    color.b = lerp_f32(color.b, target, amount);
}

/// Brightness-adjusts a gradient's stops toward white (`adj > 0`) or black
/// (`adj < 0`), the multi-stop counterpart of [`adjust_brightness`]: stops
/// hold straight alpha, as a flat fill does.
fn adjust_gradient_brightness(
    gradient: &mut crate::backend::gradients::GradientDefinition,
    adj: f32,
) {
    for stop in &mut gradient.stops {
        adjust_brightness(&mut stop.color, adj);
    }
}

fn hash_shadow(s: &Shadow, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    s.offset[0].to_bits().hash(hasher);
    s.offset[1].to_bits().hash(hasher);
    s.blur.to_bits().hash(hasher);
    s.spread.to_bits().hash(hasher);
    hash_color(&s.color, hasher);
    s.inset.hash(hasher);
}

/// Interpolates two box-shadow lists element-wise by position. When the
/// counts differ, the shorter list is padded with transparent copies of the
/// longer list's extra entries (same geometry, alpha 0), so a shadow that
/// exists on one side only fades in or out rather than popping at the
/// midpoint — a focus halo added on selection, say.
pub(crate) fn lerp_shadows(from: &[Shadow], to: &[Shadow], t: f32) -> Vec<Shadow> {
    let transparent = |s: &Shadow| Shadow {
        color: s.color.with_alpha(0.0),
        ..*s
    };
    let pair = |i: usize| match (from.get(i), to.get(i)) {
        (Some(a), Some(b)) => (*a, *b),
        (Some(a), None) => (*a, transparent(a)),
        (None, Some(b)) => (transparent(b), *b),
        (None, None) => unreachable!("index below both lengths"),
    };
    (0..from.len().max(to.len()))
        .map(pair)
        .map(|(a, b)| Shadow {
            offset: lerp_array(a.offset, b.offset, t),
            blur: lerp_f32(a.blur, b.blur, t),
            spread: lerp_f32(a.spread, b.spread, t),
            color: a.color.lerp(b.color, t),
            // `inset` is discrete; snap at the midpoint.
            inset: if t < 0.5 { a.inset } else { b.inset },
        })
        .collect()
}

/// Interpolates two filter chains. Chains of equal length whose ops pairwise
/// share a variant blend field-wise, so an animating blur radius or a moving
/// progressive-blur ramp tweens; any other pair has no in-between and swaps
/// discretely at the midpoint.
pub(crate) fn lerp_filter_chain(from: &FilterChain, to: &FilterChain, t: f32) -> FilterChain {
    let (a, b) = (from.filters(), to.filters());
    if a.len() != b.len() {
        return if t < 0.5 { from.clone() } else { to.clone() };
    }
    let mut blended = Vec::with_capacity(a.len());
    for (fa, fb) in a.iter().zip(b) {
        match lerp_filter(fa, fb, t) {
            Some(f) => blended.push(f),
            None => return if t < 0.5 { from.clone() } else { to.clone() },
        }
    }
    FilterChain::from(blended).filter_space(if t < 0.5 {
        from.filter_space
    } else {
        to.filter_space
    })
}

/// Field-wise blend of two filters of the same variant, or `None` when the
/// variants differ.
fn lerp_filter(a: &Filter, b: &Filter, t: f32) -> Option<Filter> {
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Some(match (*a, *b) {
        (Filter::Brightness(x), Filter::Brightness(y)) => Filter::Brightness(mix(x, y)),
        (Filter::Contrast(x), Filter::Contrast(y)) => Filter::Contrast(mix(x, y)),
        (Filter::Saturate(x), Filter::Saturate(y)) => Filter::Saturate(mix(x, y)),
        (Filter::Grayscale(x), Filter::Grayscale(y)) => Filter::Grayscale(mix(x, y)),
        (Filter::Sepia(x), Filter::Sepia(y)) => Filter::Sepia(mix(x, y)),
        (Filter::HueRotate(x), Filter::HueRotate(y)) => Filter::HueRotate(mix(x, y)),
        (Filter::Invert(x), Filter::Invert(y)) => Filter::Invert(mix(x, y)),
        (Filter::Blur(x), Filter::Blur(y)) => Filter::Blur(mix(x, y)),
        (
            Filter::ProgressiveBlur {
                sigma: sa,
                ramp: ra,
            },
            Filter::ProgressiveBlur {
                sigma: sb,
                ramp: rb,
            },
        ) => Filter::ProgressiveBlur {
            sigma: mix(sa, sb),
            ramp: BlurRamp::lerp(&ra, &rb, t),
        },
        (
            Filter::DropShadow {
                offset: oa,
                blur: ba,
                color: ca,
            },
            Filter::DropShadow {
                offset: ob,
                blur: bb,
                color: cb,
            },
        ) => Filter::DropShadow {
            offset: [mix(oa[0], ob[0]), mix(oa[1], ob[1])],
            blur: mix(ba, bb),
            color: ca.lerp(cb, t),
        },
        (Filter::ColorMatrix(ma), Filter::ColorMatrix(mb)) => {
            let mut m = ma;
            for (row, brow) in m.matrix.iter_mut().zip(mb.matrix) {
                for (c, bc) in row.iter_mut().zip(brow) {
                    *c = mix(*c, bc);
                }
            }
            for (o, bo) in m.offset.iter_mut().zip(mb.offset) {
                *o = mix(*o, bo);
            }
            Filter::ColorMatrix(m)
        }
        _ => return None,
    })
}

/// Hashes a filter into the visual hash so a filter change re-renders (and, with
/// Phase B, invalidates the layer cache). Variants are distinguished by
/// discriminant; floats hash by bit pattern, matching the other visual fields.
fn hash_filter(f: &Filter, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::mem::discriminant;
    discriminant(f).hash(hasher);
    match *f {
        Filter::Brightness(v)
        | Filter::Contrast(v)
        | Filter::Saturate(v)
        | Filter::Grayscale(v)
        | Filter::Sepia(v)
        | Filter::HueRotate(v)
        | Filter::Invert(v)
        | Filter::Blur(v) => v.to_bits().hash(hasher),
        Filter::ColorMatrix(m) => {
            for row in m.matrix {
                for c in row {
                    c.to_bits().hash(hasher);
                }
            }
            for o in m.offset {
                o.to_bits().hash(hasher);
            }
        }
        Filter::DropShadow {
            offset,
            blur,
            color,
        } => {
            offset[0].to_bits().hash(hasher);
            offset[1].to_bits().hash(hasher);
            blur.to_bits().hash(hasher);
            hash_color(&color, hasher);
        }
        Filter::ProgressiveBlur { sigma, ramp } => {
            sigma.to_bits().hash(hasher);
            ramp.hash_params(hasher);
        }
    }
}

fn hash_opt_border(b: &Option<(f32, Color)>, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    match b {
        Some((w, c)) => {
            1u8.hash(hasher);
            w.to_bits().hash(hasher);
            hash_color(c, hasher);
        }
        None => 0u8.hash(hasher),
    }
}

fn hash_shape(s: &Shape, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::mem::discriminant;
    discriminant(s).hash(hasher);
    match s {
        Shape::RoundedRect | Shape::Ellipse => {}
        Shape::Line {
            start,
            end,
            cap,
            thickness,
        } => {
            start.0.to_bits().hash(hasher);
            start.1.to_bits().hash(hasher);
            end.0.to_bits().hash(hasher);
            end.1.to_bits().hash(hasher);
            discriminant(cap).hash(hasher);
            thickness.to_bits().hash(hasher);
        }
        Shape::Polygon(poly) => {
            poly.count.hash(hasher);
            for i in 0..(poly.count as usize) {
                poly.vertices[i].0.to_bits().hash(hasher);
                poly.vertices[i].1.to_bits().hash(hasher);
                poly.radii[i].to_bits().hash(hasher);
            }
        }
        Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
        } => {
            start_angle.to_bits().hash(hasher);
            sweep_angle.to_bits().hash(hasher);
            inner_radius.to_bits().hash(hasher);
            outer_radius.to_bits().hash(hasher);
        }
    }
}

fn hash_rotation3d(r: &Rotation3D, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::mem::discriminant;
    discriminant(r).hash(hasher);
    match r {
        Rotation3D::None => {}
        Rotation3D::AxisAngle { axis, degrees } => {
            for &a in axis {
                a.to_bits().hash(hasher);
            }
            degrees.to_bits().hash(hasher);
        }
        Rotation3D::Euler { x, y, z } => {
            x.to_bits().hash(hasher);
            y.to_bits().hash(hasher);
            z.to_bits().hash(hasher);
        }
        Rotation3D::Quaternion(q) => {
            for &v in q {
                v.to_bits().hash(hasher);
            }
        }
    }
}

/// Interpolable visual fields of a [`Style`] (plus any direct `View::text_color`),
/// captured for cross-rebuild base-style transitions
/// ([`View::animate_style_changes`](crate::View::animate_style_changes)).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VisualStyleSnapshot {
    background: Color,
    border_top: Option<(f32, Color)>,
    border_right: Option<(f32, Color)>,
    border_bottom: Option<(f32, Color)>,
    border_left: Option<(f32, Color)>,
    box_shadows: Vec<Shadow>,
    filter: FilterChain,
    inline_gradient: Option<Box<GradientDefinition>>,
    corner_radii: [f32; 4],
    scale_3d: [f32; 3],
    rotation: f32,
    rotation_3d: Rotation3D,
    skew_x: f32,
    translation: [f32; 2],
    subtree_scale: f32,
    subtree_opacity: f32,
    text_color: Option<Color>,
    opacity: f32,
    backdrop_blur: f32,
    outline_width: f32,
    outline_color: Color,
    outline_offset: f32,
}

impl VisualStyleSnapshot {
    /// Captures the base visual style from `style` and an optional direct
    /// text-content color.
    pub(crate) fn from_style(style: &Style, content_text_color: Option<Color>) -> Self {
        Self {
            background: style.background,
            border_top: style.border_top,
            border_right: style.border_right,
            border_bottom: style.border_bottom,
            border_left: style.border_left,
            box_shadows: style.box_shadows.clone(),
            filter: style.filter.clone(),
            inline_gradient: style.inline_gradient.clone(),
            corner_radii: style.corner_radii_px(),
            scale_3d: style.scale_3d,
            rotation: style.rotation,
            rotation_3d: style.rotation_3d,
            skew_x: style.skew_x,
            translation: style.translation,
            subtree_scale: style.subtree_scale,
            subtree_opacity: style.subtree_opacity,
            text_color: style.text_color.or(content_text_color),
            opacity: style.opacity,
            backdrop_blur: if style.backdrop {
                style.backdrop_blur
            } else {
                0.0
            },
            outline_width: style.outline_width,
            outline_color: style.outline_color,
            outline_offset: style.outline_offset,
        }
    }

    /// Blends `self` (`target`, at `t = 0.0`) toward `from` (at `t = 1.0`).
    ///
    /// Used when an active transition is interrupted mid-flight so the new
    /// transition begins smoothly from the exact painted state on screen.
    pub(crate) fn lerp_toward(&self, from: &Self, t: f32) -> Self {
        let tc = t.clamp(0.0, 1.0);
        let (outline_width, outline_color) = lerp_outline(
            (self.outline_width, self.outline_color),
            (from.outline_width, from.outline_color),
            tc,
        );
        Self {
            background: self.background.lerp(from.background, tc),
            border_top: lerp_border_edge(self.border_top, from.border_top, tc),
            border_right: lerp_border_edge(self.border_right, from.border_right, tc),
            border_bottom: lerp_border_edge(self.border_bottom, from.border_bottom, tc),
            border_left: lerp_border_edge(self.border_left, from.border_left, tc),
            box_shadows: lerp_shadows(&self.box_shadows, &from.box_shadows, tc),
            filter: lerp_filter_chain(&self.filter, &from.filter, tc),
            inline_gradient: lerp_gradient(
                self.inline_gradient.as_deref(),
                self.background,
                from.inline_gradient.as_deref(),
                from.background,
                tc,
            ),
            corner_radii: lerp_array(self.corner_radii, from.corner_radii, tc),
            scale_3d: lerp_array(self.scale_3d, from.scale_3d, t),
            rotation: lerp_f32(self.rotation, from.rotation, t),
            rotation_3d: self.rotation_3d.slerp(&from.rotation_3d, tc),
            skew_x: lerp_f32(self.skew_x, from.skew_x, t),
            translation: lerp_array(self.translation, from.translation, t),
            subtree_scale: lerp_f32(self.subtree_scale, from.subtree_scale, t),
            subtree_opacity: lerp_f32(self.subtree_opacity, from.subtree_opacity, tc),
            text_color: lerp_text_color(self.text_color, from.text_color, tc),
            opacity: lerp_f32(self.opacity, from.opacity, tc),
            backdrop_blur: lerp_f32(self.backdrop_blur, from.backdrop_blur, tc),
            outline_width,
            outline_color,
            outline_offset: lerp_f32(self.outline_offset, from.outline_offset, t),
        }
    }

    /// Applies `self` (the outgoing `from` visual snapshot) onto `target` at
    /// progress `t` (`1.0` = `from`, `0.0` = `target`).
    pub(crate) fn blend_into(
        &self,
        target: &Style,
        target_text_color: Option<Color>,
        t: f32,
    ) -> Style {
        let tc = t.clamp(0.0, 1.0);
        let mut result = target.clone();

        result.background = target.background.lerp(self.background, tc);
        result.border_top = lerp_border_edge(target.border_top, self.border_top, tc);
        result.border_right = lerp_border_edge(target.border_right, self.border_right, tc);
        result.border_bottom = lerp_border_edge(target.border_bottom, self.border_bottom, tc);
        result.border_left = lerp_border_edge(target.border_left, self.border_left, tc);
        result.box_shadows = lerp_shadows(&target.box_shadows, &self.box_shadows, tc);
        result.filter = lerp_filter_chain(&target.filter, &self.filter, tc);
        result.inline_gradient = lerp_gradient(
            target.inline_gradient.as_deref(),
            target.background,
            self.inline_gradient.as_deref(),
            self.background,
            tc,
        );
        result.set_corner_radii_px(lerp_array(target.corner_radii_px(), self.corner_radii, tc));

        result.scale_3d = lerp_array(target.scale_3d, self.scale_3d, t);
        result.rotation = lerp_f32(target.rotation, self.rotation, t);
        result.rotation_3d = target.rotation_3d.slerp(&self.rotation_3d, tc);
        result.skew_x = lerp_f32(target.skew_x, self.skew_x, t);
        result.translation = lerp_array(target.translation, self.translation, t);
        result.subtree_scale = lerp_f32(target.subtree_scale, self.subtree_scale, t);
        result.subtree_opacity = lerp_f32(target.subtree_opacity, self.subtree_opacity, tc);

        let to_text = target.text_color.or(target_text_color);
        if let Some(blended_text) = lerp_text_color(to_text, self.text_color, tc) {
            result.text_color = Some(blended_text);
        }

        result.opacity = lerp_f32(target.opacity, self.opacity, tc);

        let target_blur = if target.backdrop {
            target.backdrop_blur
        } else {
            0.0
        };
        let blended_blur = lerp_f32(target_blur, self.backdrop_blur, tc);
        result.backdrop_blur = blended_blur;
        result.backdrop = blended_blur > 0.0;

        let (ow, oc) = lerp_outline(
            (target.outline_width, target.outline_color),
            (self.outline_width, self.outline_color),
            tc,
        );
        result.outline_width = ow;
        result.outline_color = oc;
        result.outline_offset = lerp_f32(target.outline_offset, self.outline_offset, t);

        result
    }
}

fn lerp_border_edge(
    to: Option<(f32, Color)>,
    from: Option<(f32, Color)>,
    t: f32,
) -> Option<(f32, Color)> {
    match (to, from) {
        (None, None) => None,
        (Some((tw, tc)), Some((fw, fc))) => Some((lerp_f32(tw, fw, t), tc.lerp(fc, t))),
        (Some((tw, tc)), None) => {
            Some((lerp_f32(tw, 0.0, t), tc.with_alpha(lerp_f32(tc.a, 0.0, t))))
        }
        (None, Some((fw, fc))) => {
            Some((lerp_f32(0.0, fw, t), fc.with_alpha(lerp_f32(0.0, fc.a, t))))
        }
    }
}

fn lerp_gradient(
    to: Option<&GradientDefinition>,
    to_bg: Color,
    from: Option<&GradientDefinition>,
    from_bg: Color,
    t: f32,
) -> Option<Box<GradientDefinition>> {
    match (to, from) {
        (None, None) => None,
        (Some(tg), Some(fg)) => Some(Box::new(tg.lerp(fg, t))),
        (Some(tg), None) => Some(Box::new(tg.lerp(&tg.flattened_to(from_bg), t))),
        (None, Some(fg)) => Some(Box::new(fg.flattened_to(to_bg).lerp(fg, t))),
    }
}

fn lerp_text_color(to: Option<Color>, from: Option<Color>, t: f32) -> Option<Color> {
    match (to, from) {
        (Some(tc), Some(fc)) => Some(tc.lerp(fc, t)),
        (None, Some(fc)) if t > 0.5 => Some(fc),
        (Some(tc), None) => Some(tc),
        _ => None,
    }
}

fn lerp_outline(to: (f32, Color), from: (f32, Color), t: f32) -> (f32, Color) {
    let width = lerp_f32(to.0, from.0, t);
    let color = if from.0 <= 0.0 && to.0 > 0.0 {
        to.1.with_alpha(lerp_f32(to.1.a, 0.0, t))
    } else if to.0 <= 0.0 && from.0 > 0.0 {
        from.1.with_alpha(lerp_f32(0.0, from.1.a, t))
    } else {
        to.1.lerp(from.1, t)
    };
    (width, color)
}
