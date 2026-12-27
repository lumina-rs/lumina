//! Visual, resolved-measure, and 2D/3D transform builders on [`Style`](super::Style).

use super::*;

impl Style {
    // === Visual Builders ===

    /// Sets the shape primitive for this element.
    ///
    /// By default, elements are rounded rectangles. Use this to render
    /// triangles, ellipses, polygons, callouts, or stars instead.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape, TriangleDirection};
    ///
    /// // Dropdown indicator triangle
    /// Style::new()
    ///     .shape(Shape::triangle(TriangleDirection::Down))
    ///     .size(12.0, 8.0)
    ///     .background(Color::GRAY);
    ///
    /// // Circular avatar
    /// Style::new()
    ///     .shape(Shape::Ellipse)
    ///     .size(48.0, 48.0)
    ///     .background(Color::BLUE);
    ///
    /// // Hexagonal button
    /// Style::new()
    ///     .shape(Shape::hexagon())
    ///     .size(80.0, 80.0);
    /// ```
    #[inline]
    pub fn shape(mut self, shape: Shape) -> Self {
        self.effects_mut().shape = shape;
        self
    }

    /// Sets shape to an ellipse/circle.
    ///
    /// Convenience method equivalent to `.shape(Shape::Ellipse)`.
    /// A square element produces a perfect circle.
    #[inline]
    pub fn ellipse(mut self) -> Self {
        self.effects_mut().shape = Shape::Ellipse;
        self
    }

    /// Sets a deferred callout shape that resolves after layout.
    ///
    /// The callout's polygon vertices are computed from the view's resolved
    /// pixel dimensions, so there's no need to know the size up front.
    /// This is the preferred way to create callout shapes for auto-sized views.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, CalloutConfig, Edge, Color};
    ///
    /// // Tooltip with bottom pointer — no hardcoded dimensions needed
    /// Style::new()
    ///     .callout(CalloutConfig::new(Edge::Bottom).corner_radius(6.0))
    ///     .background(Color::WHITE)
    ///     .padding(Space::Lg)
    /// ```
    #[inline]
    pub fn callout(mut self, config: crate::api::shape::CalloutConfig) -> Self {
        self.effects_mut().deferred_shape = Some(DeferredShape::Callout(config));
        self
    }

    /// Sets the stroke pattern for dashed/dotted lines and borders.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape, StrokePattern, Color};
    ///
    /// // Dashed separator line
    /// Style::new()
    ///     .shape(Shape::line_horizontal())
    ///     .size(200.0, 1.0)
    ///     .stroke_pattern(StrokePattern::dashed(8.0, 4.0))
    ///     .background(Color::GRAY);
    ///
    /// // Dotted focus indicator
    /// Style::new()
    ///     .border(1.0, Color::BLUE)
    ///     .stroke_pattern(StrokePattern::dotted(2.0));
    ///
    /// // Animated "marching ants" selection
    /// Style::new()
    ///     .border(1.0, Color::BLACK)
    ///     .stroke_pattern(StrokePattern::dashed(4.0, 4.0).with_offset(time * 30.0));
    /// ```
    #[inline]
    pub fn stroke_pattern(mut self, pattern: StrokePattern) -> Self {
        self.effects_mut().stroke_pattern = pattern;
        self
    }

    /// Sets the background color.
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = color;
        self
    }

    /// Sets one corner radius for all four corners.
    #[inline]
    pub const fn corner_radius(mut self, radius: Radius) -> Self {
        self.corner_radii = neutral_radii([radius; 4]);
        self.logical_edges.set_corner_radii_logical(false);
        self
    }

    /// Sets each corner's radius: [top-left, top-right, bottom-right,
    /// bottom-left].
    #[inline]
    pub const fn corner_radii(mut self, radii: [Radius; 4]) -> Self {
        self.corner_radii = neutral_radii(radii);
        self.logical_edges.set_corner_radii_logical(false);
        self
    }

    /// Sets each corner's radius using logical corners:
    /// `[block_start_inline_start, block_start_inline_end, block_end_inline_end, block_end_inline_start]`.
    ///
    /// In LTR these map to `[top-left, top-right, bottom-right, bottom-left]`;
    /// in RTL they mirror horizontally to `[top-right, top-left, bottom-left, bottom-right]`.
    #[inline]
    pub const fn corner_radii_logical(
        mut self,
        block_start_inline_start: Radius,
        block_start_inline_end: Radius,
        block_end_inline_end: Radius,
        block_end_inline_start: Radius,
    ) -> Self {
        self.corner_radii = neutral_radii([
            block_start_inline_start,
            block_start_inline_end,
            block_end_inline_end,
            block_end_inline_start,
        ]);
        self.logical_edges.set_corner_radii_logical(true);
        self
    }

    /// Sets a uniform border on all four edges.
    #[inline]
    pub fn border(mut self, width: f32, color: Color) -> Self {
        let edge = Some((width, color));
        let b = self.borders_mut();
        b.top = edge;
        b.right = edge;
        b.bottom = edge;
        b.left = edge;
        b.inline_start = None;
        b.inline_end = None;
        b.seq.reset_physical_all();
        self
    }

    /// Sets a uniform border painted from a gradient (CSS `border-image`).
    ///
    /// The gradient spans the border box and is clipped to the border band. A
    /// conic gradient therefore sweeps around the outline, which is the usual
    /// intent for a rainbow or animated border:
    ///
    /// ```
    /// use lumina::api::{Color, Style};
    /// use lumina::{Gradient, Radius};
    ///
    /// Style::new()
    ///     .corner_radius(Radius::Xl)
    ///     .border_gradient(3.0, Gradient::conic()
    ///         .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
    ///         .stop(Color::srgb(0.0, 1.0, 0.0), 0.33)
    ///         .stop(Color::srgb(0.0, 0.0, 1.0), 0.66)
    ///         .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
    ///         .build());
    /// ```
    ///
    /// The border colour is left transparent so the gradient shows on its own.
    /// To tint a solid border with a translucent gradient, call
    /// [`border`](Self::border) afterwards — the gradient composites over
    /// whatever colour the edges carry.
    #[inline]
    pub fn border_gradient(
        mut self,
        width: f32,
        gradient: crate::backend::gradients::GradientDefinition,
    ) -> Self {
        self = self.border(width, Color::TRANSPARENT);
        self.borders_mut().gradient = Some(Box::new(gradient));
        self
    }

    /// Sets a border on only the top edge.
    #[inline]
    pub fn border_top(mut self, width: f32, color: Color) -> Self {
        self.borders_mut().top = Some((width, color));
        self
    }

    /// Sets a border on only the right edge.
    #[inline]
    pub fn border_right(mut self, width: f32, color: Color) -> Self {
        let b = self.borders_mut();
        b.right = Some((width, color));
        b.seq.mark_right();
        self
    }

    /// Sets a border on only the bottom edge.
    #[inline]
    pub fn border_bottom(mut self, width: f32, color: Color) -> Self {
        self.borders_mut().bottom = Some((width, color));
        self
    }

    /// Sets a border on only the left edge.
    #[inline]
    pub fn border_left(mut self, width: f32, color: Color) -> Self {
        let b = self.borders_mut();
        b.left = Some((width, color));
        b.seq.mark_left();
        self
    }

    /// Sets a border on the logical inline-start edge (left in LTR, right in RTL).
    #[inline]
    pub fn border_inline_start(mut self, width: f32, color: Color) -> Self {
        let b = self.borders_mut();
        b.inline_start = Some((width, color));
        b.seq.mark_inline_start();
        self
    }

    /// Sets a border on the logical inline-end edge (right in LTR, left in RTL).
    #[inline]
    pub fn border_inline_end(mut self, width: f32, color: Color) -> Self {
        let b = self.borders_mut();
        b.inline_end = Some((width, color));
        b.seq.mark_inline_end();
        self
    }

    /// Sets a border on the logical block-start edge (top in horizontal writing modes).
    #[inline]
    pub fn border_block_start(mut self, width: f32, color: Color) -> Self {
        self.borders_mut().top = Some((width, color));
        self
    }

    /// Sets a border on the logical block-end edge (bottom in horizontal writing modes).
    #[inline]
    pub fn border_block_end(mut self, width: f32, color: Color) -> Self {
        self.borders_mut().bottom = Some((width, color));
        self
    }

    /// Per-edge borders `[top, right, bottom, left]` resolved in LTR.
    ///
    /// Use [`border_edges_for`](Self::border_edges_for) when resolving against a
    /// known [`ResolvedDirection`].
    #[inline]
    pub fn border_edges(&self) -> [Option<(f32, Color)>; 4] {
        self.border_edges_for(ResolvedDirection::Ltr)
    }

    /// Per-edge borders `[top, right, bottom, left]` resolved for `dir`.
    #[inline]
    pub fn border_edges_for(&self, dir: ResolvedDirection) -> [Option<(f32, Color)>; 4] {
        match self.borders.as_deref() {
            Some(b) => b.resolve(dir),
            None => [None; 4],
        }
    }

    /// Overwrites all four border edges `[top, right, bottom, left]`.
    #[inline]
    pub(crate) fn set_border_edges(&mut self, edges: [Option<(f32, Color)>; 4]) {
        if edges.iter().all(Option::is_none) && self.borders.is_none() {
            return;
        }
        let b = self.borders_mut();
        b.top = edges[0];
        b.right = edges[1];
        b.bottom = edges[2];
        b.left = edges[3];
        b.inline_start = None;
        b.inline_end = None;
        b.seq.reset_physical_all();
    }

    /// Raw resolved padding slots `[top, right, bottom, left]`.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn padding_resolved(&self) -> [Resolved<Space>; 4] {
        self.padding
    }

    /// Overwrites the raw resolved padding slots `[top, right, bottom, left]`.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn set_padding_resolved(&mut self, padding: [Resolved<Space>; 4]) {
        self.padding = padding;
        self.logical_edges.set_padding_physical_all();
    }

    /// Sets padding edges directly in logical pixels `[top, right, bottom, left]`.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn set_padding_px(&mut self, px: [f32; 4]) {
        self.padding = neutral_spaces([
            Space::Px(px[0]),
            Space::Px(px[1]),
            Space::Px(px[2]),
            Space::Px(px[3]),
        ]);
        self.logical_edges.set_padding_physical_all();
    }

    /// Sets margin edges directly in logical pixels `[top, right, bottom, left]`.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn set_margin_px(&mut self, px: [f32; 4]) {
        self.margin = px;
        self.logical_edges.set_margin_physical_all();
    }

    /// Raw resolved gap slot.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn gap_resolved(&self) -> Resolved<Space> {
        self.gap
    }

    /// Overwrites the raw resolved gap slot.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn set_gap_resolved(&mut self, gap: Resolved<Space>) {
        self.gap = gap;
    }

    /// Sets the gap directly in logical pixels.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn set_gap_px(&mut self, px: f32) {
        self.gap = Resolved::<Space>::neutral(Space::Px(px));
    }

    /// Raw resolved corner radii slots `[top_left, top_right, bottom_right, bottom_left]`.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn corner_radii_resolved(&self) -> [Resolved<Radius>; 4] {
        self.corner_radii
    }

    /// Overwrites the raw resolved corner radii slots.
    #[cfg(feature = "devtools")]
    #[inline]
    pub(crate) const fn set_corner_radii_resolved(&mut self, radii: [Resolved<Radius>; 4]) {
        self.corner_radii = radii;
        self.logical_edges.set_corner_radii_logical(false);
    }

    /// Returns the layout border widths `[top, right, bottom, left]` in logical
    /// pixels (clamped non-negative), resolved in LTR.
    ///
    /// Use [`border_widths_for`](Self::border_widths_for) when resolving
    /// against a known [`ResolvedDirection`].
    #[inline]
    pub fn border_widths(&self) -> [f32; 4] {
        self.border_widths_for(ResolvedDirection::Ltr)
    }

    /// Returns the layout border widths `[top, right, bottom, left]` in logical
    /// pixels (clamped non-negative) resolved for `dir`.
    ///
    /// Follows the same precedence as quad lowering: if an
    /// [`inline_material`](Self::inline_material) is attached, its border
    /// widths govern both layout and paint; otherwise the per-edge style
    /// fields do. A border with a transparent colour (such as
    /// `border_gradient` or a placeholder `border(1.0, Color::TRANSPARENT)`)
    /// still reserves its width in layout, matching CSS.
    #[inline]
    pub fn border_widths_for(&self, dir: ResolvedDirection) -> [f32; 4] {
        if let Some(ref mat) = self.inline_material {
            return mat.border_widths();
        }
        let Some(b) = self.borders.as_deref() else {
            return [0.0; 4];
        };
        let [top, right, bottom, left] = b.resolve(dir);
        [
            top.map_or(0.0, |(w, _)| w.max(0.0)),
            right.map_or(0.0, |(w, _)| w.max(0.0)),
            bottom.map_or(0.0, |(w, _)| w.max(0.0)),
            left.map_or(0.0, |(w, _)| w.max(0.0)),
        ]
    }

    /// Multiplies every declared border width by `factor`, matching a
    /// paint-time scale transform (`subtree_scale` / `RenderTransform`).
    #[inline]
    pub(crate) fn scale_borders(&mut self, factor: f32) {
        if (factor - 1.0).abs() < 1e-6 {
            return;
        }
        if let Some(b) = self.borders.as_deref_mut() {
            for (w, _) in [
                &mut b.top,
                &mut b.right,
                &mut b.bottom,
                &mut b.left,
                &mut b.inline_start,
                &mut b.inline_end,
            ]
            .into_iter()
            .flatten()
            {
                *w *= factor;
            }
        }
        if let Some(ref mut mat) = self.inline_material {
            mat.scale_borders(factor);
        }
    }

    /// Returns true if any edge has a visible border.
    #[inline]
    pub fn has_visible_border(&self) -> bool {
        let Some(b) = self.borders.as_deref() else {
            return false;
        };
        Self::edge_visible(b.top)
            || Self::edge_visible(b.right)
            || Self::edge_visible(b.bottom)
            || Self::edge_visible(b.left)
            || Self::edge_visible(b.inline_start)
            || Self::edge_visible(b.inline_end)
    }

    /// Whether an image texture is mixed into the fill.
    #[inline]
    pub fn shows_texture(&self) -> bool {
        self.effects
            .as_deref()
            .is_some_and(|e| e.texture_mix > 0.0 && e.texture.0 > 0)
    }

    /// Whether this style draws anything of its own: a fill (background,
    /// gradient, material, or image texture), a border, or a backdrop filter
    /// (which paints the blurred scene behind the element, as CSS
    /// `backdrop-filter` does on a transparent box). A view whose style
    /// paints nothing emits no quad, whatever its size.
    #[inline]
    pub fn paints(&self) -> bool {
        self.background.alpha() > 0.0
            || self.backdrop
            || self.has_visible_border()
            || self.material_id > 0
            || self.inline_material.is_some()
            || self.gradient_enabled_val()
            // A gradient border leaves the edge colours transparent, so
            // `has_visible_border` cannot see it.
            || self.border_gradient_def().is_some()
            || self.shows_texture()
    }

    /// Returns the uniform border `(width, color)` if all four edges are
    /// identical.
    #[inline]
    pub fn uniform_border(&self) -> Option<(f32, Color)> {
        let b = self.borders.as_deref()?;
        let t = b.top?;
        if b.right == Some(t) && b.bottom == Some(t) && b.left == Some(t) {
            Some(t)
        } else {
            None
        }
    }

    #[inline]
    fn edge_visible(edge: Option<(f32, Color)>) -> bool {
        matches!(edge, Some((w, c)) if w > 0.0 && c.alpha() > 0.0)
    }

    /// Sets a single drop shadow, replacing any existing shadow list.
    ///
    /// Sugar for a one-element [`box_shadow`](Self::box_shadow): outer, no
    /// spread. `softness` is the CSS blur radius.
    #[inline]
    pub fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.effects_mut().box_shadows = vec![Shadow {
            offset,
            blur: softness,
            spread: 0.0,
            color,
            inset: false,
        }];
        self
    }

    /// Sets the CSS `box-shadow` list: any number of stacked outer and inset
    /// shadows, composited in order. Replaces any existing shadows.
    #[inline]
    pub fn box_shadow(mut self, shadows: impl Into<Vec<Shadow>>) -> Self {
        let shadows = shadows.into();
        if !shadows.is_empty() || self.effects.is_some() {
            self.effects_mut().box_shadows = shadows;
        }
        self
    }

    /// Sets the CSS `filter` chain (per-element post-processing). Replaces any
    /// existing filter. Accepts a single [`Filter`], a [`FilterChain`], or a
    /// `Vec<Filter>`.
    #[inline]
    pub fn filter(mut self, chain: impl Into<FilterChain>) -> Self {
        let chain = chain.into();
        if !chain.is_empty() || self.effects.is_some() {
            self.effects_mut().filter = chain;
        }
        self
    }

    /// Sets the same padding on all sides.
    ///
    /// Padding has no default: an inset compounds at every level of nesting,
    /// so each container states its own.
    #[inline]
    pub const fn padding(mut self, p: Space) -> Self {
        self.padding = neutral_spaces([p; 4]);
        self.logical_edges.set_padding_symmetric();
        self
    }

    /// Sets each side's padding.
    #[inline]
    pub const fn padding_edges(
        mut self,
        top: Space,
        right: Space,
        bottom: Space,
        left: Space,
    ) -> Self {
        self.padding = neutral_spaces([top, right, bottom, left]);
        self.logical_edges.set_padding_physical_all();
        self
    }

    /// Sets padding using vertical and horizontal values, like CSS's
    /// two-value `padding`: `padding_vh(Space::Sm, Space::Lg)` is
    /// `padding_edges(Space::Sm, Space::Lg, Space::Sm, Space::Lg)`.
    #[inline]
    pub const fn padding_vh(mut self, vertical: Space, horizontal: Space) -> Self {
        self.padding = neutral_spaces([vertical, horizontal, vertical, horizontal]);
        self.logical_edges.set_padding_symmetric();
        self
    }

    /// Sets the top padding.
    #[inline]
    pub const fn padding_top(mut self, p: Space) -> Self {
        self.padding[0] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets the right padding.
    #[inline]
    pub const fn padding_right(mut self, p: Space) -> Self {
        self.padding[1] = Resolved::<Space>::neutral(p);
        self.logical_edges.set_padding_right();
        self
    }

    /// Sets the bottom padding.
    #[inline]
    pub const fn padding_bottom(mut self, p: Space) -> Self {
        self.padding[2] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets the left padding.
    #[inline]
    pub const fn padding_left(mut self, p: Space) -> Self {
        self.padding[3] = Resolved::<Space>::neutral(p);
        self.logical_edges.set_padding_left();
        self
    }

    /// Sets the logical inline-start padding (left in LTR, right in RTL).
    #[inline]
    pub const fn padding_inline_start(mut self, p: Space) -> Self {
        self.padding[3] = Resolved::<Space>::neutral(p);
        self.logical_edges.set_padding_inline_start();
        self
    }

    /// Sets the logical inline-end padding (right in LTR, left in RTL).
    #[inline]
    pub const fn padding_inline_end(mut self, p: Space) -> Self {
        self.padding[1] = Resolved::<Space>::neutral(p);
        self.logical_edges.set_padding_inline_end();
        self
    }

    /// Sets both logical inline padding edges (`inline_start` and `inline_end`).
    #[inline]
    pub const fn padding_inline(mut self, p: Space) -> Self {
        let resolved = Resolved::<Space>::neutral(p);
        self.padding[1] = resolved;
        self.padding[3] = resolved;
        self.logical_edges.set_padding_symmetric();
        self
    }

    /// Sets the logical block-start padding (top in horizontal writing modes).
    #[inline]
    pub const fn padding_block_start(mut self, p: Space) -> Self {
        self.padding[0] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets the logical block-end padding (bottom in horizontal writing modes).
    #[inline]
    pub const fn padding_block_end(mut self, p: Space) -> Self {
        self.padding[2] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets both logical block padding edges (`block_start` and `block_end`).
    #[inline]
    pub const fn padding_block(mut self, p: Space) -> Self {
        let resolved = Resolved::<Space>::neutral(p);
        self.padding[0] = resolved;
        self.padding[2] = resolved;
        self
    }

    // === Resolved Measures ===

    /// The gap between children in logical pixels.
    #[inline]
    pub const fn gap_px(&self) -> f32 {
        self.gap.px()
    }

    /// The gap between rows (flex lines, grid rows) in logical pixels.
    #[inline]
    pub fn row_gap_px(&self) -> f32 {
        match self.insets.as_deref().and_then(|i| i.row_gap) {
            Some(gap) => gap.px(),
            None => self.gap.px(),
        }
    }

    /// The gap between columns (flex items, grid columns) in logical pixels.
    #[inline]
    pub fn column_gap_px(&self) -> f32 {
        match self.insets.as_deref().and_then(|i| i.column_gap) {
            Some(gap) => gap.px(),
            None => self.gap.px(),
        }
    }

    /// Padding in logical pixels, `[top, right, bottom, left]`, resolved in LTR.
    #[inline]
    pub const fn padding_px(&self) -> [f32; 4] {
        px4(&self.padding)
    }

    /// Padding in logical pixels, `[top, right, bottom, left]`, resolved for `dir`.
    #[inline]
    pub const fn padding_px_for(&self, dir: ResolvedDirection) -> [f32; 4] {
        let resolved = self.logical_edges.resolve_padding(self.padding, dir);
        px4(&resolved)
    }

    /// Margin in logical pixels, `[top, right, bottom, left]`, resolved in LTR.
    #[inline]
    pub const fn margin_px(&self) -> [f32; 4] {
        self.margin
    }

    /// Margin in logical pixels, `[top, right, bottom, left]`, resolved for `dir`.
    #[inline]
    pub const fn margin_px_for(&self, dir: ResolvedDirection) -> [f32; 4] {
        self.logical_edges.resolve_margin(self.margin, dir)
    }

    /// Position insets `[top, right, bottom, left]` resolved in LTR.
    #[inline]
    pub fn insets(&self) -> [Dimension; 4] {
        self.insets_for(ResolvedDirection::Ltr)
    }

    /// Position insets `[top, right, bottom, left]` resolved for `dir`.
    #[inline]
    pub fn insets_for(&self, dir: ResolvedDirection) -> [Dimension; 4] {
        match self.insets.as_deref() {
            Some(i) => i.resolve(dir),
            None => [Dimension::Auto; 4],
        }
    }

    /// Corner radii in logical pixels, `[top-left, top-right, bottom-right,
    /// bottom-left]`, resolved in LTR.
    #[inline]
    pub const fn corner_radii_px(&self) -> [f32; 4] {
        px4(&self.corner_radii)
    }

    /// Corner radii in logical pixels, `[top-left, top-right, bottom-right,
    /// bottom-left]`, resolved for `dir`.
    #[inline]
    pub const fn corner_radii_px_for(&self, dir: ResolvedDirection) -> [f32; 4] {
        let resolved = self
            .logical_edges
            .resolve_corner_radii(self.corner_radii, dir);
        px4(&resolved)
    }

    /// The declared gap step.
    #[inline]
    pub const fn gap_step(&self) -> Space {
        self.gap.step()
    }

    /// The declared row gap step, if the row axis overrides the gap.
    #[inline]
    pub fn row_gap_step(&self) -> Option<Space> {
        self.insets
            .as_deref()
            .and_then(|i| i.row_gap)
            .map(|gap| gap.step())
    }

    /// The declared column gap step, if the column axis overrides the gap.
    #[inline]
    pub fn column_gap_step(&self) -> Option<Space> {
        self.insets
            .as_deref()
            .and_then(|i| i.column_gap)
            .map(|gap| gap.step())
    }

    /// The declared padding steps, `[top, right, bottom, left]`, resolved in LTR.
    #[inline]
    pub const fn padding_steps(&self) -> [Space; 4] {
        steps4(&self.padding)
    }

    /// The declared padding steps, `[top, right, bottom, left]`, resolved for `dir`.
    #[inline]
    pub const fn padding_steps_for(&self, dir: ResolvedDirection) -> [Space; 4] {
        let resolved = self.logical_edges.resolve_padding(self.padding, dir);
        steps4(&resolved)
    }

    /// The declared corner radius steps, `[top-left, top-right, bottom-right,
    /// bottom-left]`, resolved in LTR.
    #[inline]
    pub const fn corner_radius_steps(&self) -> [Radius; 4] {
        steps4(&self.corner_radii)
    }

    /// The declared corner radius steps, `[top-left, top-right, bottom-right,
    /// bottom-left]`, resolved for `dir`.
    #[inline]
    pub const fn corner_radius_steps_for(&self, dir: ResolvedDirection) -> [Radius; 4] {
        let resolved = self
            .logical_edges
            .resolve_corner_radii(self.corner_radii, dir);
        steps4(&resolved)
    }

    /// Direction used when resolving a standalone [`Style`] outside a
    /// `ViewTree` (e.g. a raw `Quad` or direct `convert_style_to_taffy` call).
    #[inline]
    pub(crate) const fn standalone_direction(&self) -> ResolvedDirection {
        match self.direction {
            Some(Direction::Rtl) => ResolvedDirection::Rtl,
            _ => ResolvedDirection::Ltr,
        }
    }

    /// Collapses logical borders and logical corner radii into their resolved
    /// physical slots for `dir` so downstream quad/material lowering sees
    /// physical `[top, right, bottom, left]` and `[tl, tr, br, bl]` directly.
    #[inline]
    pub(crate) fn resolve_logical_visual_edges_in_place(&mut self, dir: ResolvedDirection) {
        if self.logical_edges.corner_radii_logical() {
            self.corner_radii = self
                .logical_edges
                .resolve_corner_radii(self.corner_radii, dir);
            self.logical_edges.set_corner_radii_logical(false);
        }
        if let Some(b) = self.borders.as_deref_mut() {
            b.resolve_in_place(dir);
        }
    }

    /// Sets the corner radii to exact pixel values computed by the engine,
    /// such as a shared-element morph frame.
    #[inline]
    pub(crate) const fn set_corner_radii_px(&mut self, radii: [f32; 4]) {
        self.corner_radii = px_radii(radii);
        self.logical_edges.set_corner_radii_logical(false);
    }

    /// Builder form of [`set_corner_radii_px`](Self::set_corner_radii_px),
    /// for the engine's own quads, which carry measured radii.
    #[inline]
    pub(crate) const fn with_corner_radii_px(mut self, radii: [f32; 4]) -> Self {
        self.set_corner_radii_px(radii);
        self
    }

    /// Multiplies the resolved corner radii by `factor`, as a render
    /// transform scales the box they round.
    #[inline]
    pub(crate) fn scale_corner_radii(&mut self, factor: f32) {
        self.set_corner_radii_px(self.corner_radii_px().map(|r| r * factor));
    }

    /// Resolves every spacing and radius step against `tokens`.
    ///
    /// The view tree calls this as a view enters it and again when its
    /// tokens change; builders resolve against the neutral tokens.
    pub(crate) fn resolve_design_tokens(&mut self, tokens: &DesignTokens) {
        self.gap.resolve(tokens);
        if let Some(insets) = self.insets.as_deref_mut() {
            for gap in [&mut insets.row_gap, &mut insets.column_gap]
                .into_iter()
                .flatten()
            {
                gap.resolve(tokens);
            }
        }
        for side in &mut self.padding {
            side.resolve(tokens);
        }
        for corner in &mut self.corner_radii {
            corner.resolve(tokens);
        }
    }

    /// Sets overflow handling for child content.
    ///
    /// Controls whether children that extend beyond this View's bounds are visible
    /// or clipped. Essential for scroll containers and fixed-size panels.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Create a clipped container (for scrollable content)
    /// Style::new()
    ///     .width(300.0)
    ///     .height(200.0)
    ///     .overflow(Overflow::Hidden);
    ///
    /// // Allow content to overflow (default behavior)
    /// Style::new()
    ///     .overflow(Overflow::Visible);
    /// ```
    #[inline]
    pub const fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Enables offscreen-texture caching for a `Overflow::Scroll` container.
    ///
    /// Only meaningful when combined with `Overflow::Scroll`. See
    /// [`Style::cache_scroll_content`](Self::cache_scroll_content) for the
    /// trade-offs.
    #[inline]
    pub const fn cache_scroll_content(mut self, enabled: bool) -> Self {
        self.cache_scroll_content = enabled;
        self
    }

    /// Excludes this view and its subtree from being baked into an ancestor
    /// cached scroll container's offscreen texture.
    ///
    /// See [`Style::exclude_from_scroll_cache`](Self::exclude_from_scroll_cache).
    #[inline]
    pub const fn exclude_from_scroll_cache(mut self, excluded: bool) -> Self {
        self.exclude_from_scroll_cache = excluded;
        self
    }

    /// Sets a clip shape for children of this view.
    ///
    /// Children are clipped to the specified shape using GPU stencil operations.
    /// The clip shape uses the view's bounds and corner radii.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Circular avatar container
    /// Style::new()
    ///     .size(96.0, 96.0)
    ///     .clip_shape(Shape::Ellipse)
    ///
    /// // Hexagonal clip mask
    /// Style::new()
    ///     .size(100.0, 100.0)
    ///     .clip_shape(Shape::hexagon())
    /// ```
    #[inline]
    pub fn clip_shape(mut self, shape: Shape) -> Self {
        self.effects_mut().clip_shape = Some(shape);
        self
    }

    /// Sets an alpha mask shape for feathered/gradient clipping of children.
    ///
    /// Children are rendered to an offscreen texture, then composited with
    /// the mask shape's smooth SDF falloff. Use [`alpha_mask_feather`](Self::alpha_mask_feather)
    /// to control edge softness.
    ///
    /// For hard-edge clipping, prefer [`clip_shape`](Self::clip_shape) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// Style::new()
    ///     .size(200.0, 200.0)
    ///     .alpha_mask(Shape::Ellipse)
    ///     .alpha_mask_feather(12.0)
    /// ```
    #[inline]
    pub fn alpha_mask(mut self, shape: Shape) -> Self {
        self.effects_mut().alpha_mask = Some(shape);
        self
    }

    /// Sets the feather width for the alpha mask edge in logical pixels.
    ///
    /// Controls how many pixels the mask transitions from opaque to transparent.
    /// Default is 1.0 (anti-aliased edge). Use 0.0 for the sharpest possible
    /// edge, or higher values (8-20) for a soft vignette-like fade.
    #[inline]
    pub fn alpha_mask_feather(mut self, pixels: f32) -> Self {
        self.effects_mut().alpha_mask_feather = pixels;
        self
    }

    /// Sets a texture-based alpha mask with default settings ([`MaskFit::Fill`](crate::api::MaskFit::Fill),
    /// [`MaskMode::Alpha`](crate::api::MaskMode::Alpha), sharp edges).
    ///
    /// Masks this element and its entire subtree (backgrounds, images,
    /// gradients, backdrop blur, text, and child views) using the mask
    /// texture's alpha channel.
    ///
    /// For full control over fit mode, offset, inversion, luminance mode, or
    /// blur softness, see [`texture_mask_config`](Self::texture_mask_config).
    #[inline]
    pub fn texture_mask(mut self, texture: TextureId) -> Self {
        self.effects_mut().texture_mask = Some(crate::api::TextureMaskConfig::new(texture));
        self
    }

    /// Sets a texture-based alpha or luminance mask with full configuration.
    ///
    /// Masks this element and its entire subtree using [`TextureMaskConfig`](crate::api::TextureMaskConfig).
    #[inline]
    pub fn texture_mask_config(mut self, config: crate::api::TextureMaskConfig) -> Self {
        self.effects_mut().texture_mask = Some(config);
        self
    }

    /// Enables backdrop blur effect with the specified blur amount.
    ///
    /// This applies a blur to content behind this element, similar to
    /// CSS `backdrop-filter: blur()`.
    #[inline]
    pub const fn backdrop(mut self, blur: f32) -> Self {
        self.backdrop = true;
        self.backdrop_blur = blur;
        self
    }

    /// Ramps the backdrop blur from sharp to the [`backdrop`](Self::backdrop)
    /// radius across the element — `BlurRamp::vertical()` creates a progressive
    /// scrim under a toolbar, sharp at its bottom edge and soft at its top.
    /// Has no effect without `backdrop`.
    pub fn backdrop_ramp(mut self, ramp: BlurRamp) -> Self {
        self.effects_mut().backdrop_ramp = Some(ramp);
        self
    }

    /// Sets the opacity of everything this view's own box paints
    /// (0.0 = invisible, 1.0 = as painted): fill, image, gradient, border and
    /// shadows fade together. Override-layer opacity (from hover/pressed/
    /// disabled styles) stacks on top.
    #[inline]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Sets the compositing blend mode (CSS `mix-blend-mode`).
    ///
    /// Controls how this element's painted pixels combine with whatever was
    /// drawn behind it. Defaults to [`BlendMode::Normal`].
    #[inline]
    pub fn blend_mode(mut self, mode: BlendMode) -> Self {
        if mode != BlendMode::Normal || self.effects.is_some() {
            self.effects_mut().blend_mode = mode;
        }
        self
    }

    /// Returns the configured [`BlendMode`] (defaults to [`BlendMode::Normal`]).
    #[inline]
    pub fn get_blend_mode(&self) -> BlendMode {
        self.effects
            .as_deref()
            .map_or(BlendMode::Normal, |fx| fx.blend_mode)
    }

    // === Transform Builders ===

    /// Sets the z-index for depth ordering.
    ///
    /// Higher z-index values render on top of lower values. Elements with
    /// equal z-index maintain their tree order (later siblings on top).
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Popup overlay that renders above other content
    /// Style::new()
    ///     .z_index(100.0)
    ///     .background(Color::WHITE);
    ///
    /// // Background element
    /// Style::new()
    ///     .z_index(-1.0)
    ///     .background(Color::GRAY);
    /// ```
    #[inline]
    pub const fn z_index(mut self, z: f32) -> Self {
        self.z_index = z;
        self
    }

    /// Sets horizontal skew/shear for slanted geometry.
    ///
    /// Positive values slant the shape to the right, negative to the left.
    /// A value of 0.3 creates a noticeable slant effect.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.skew_x = skew_x;
        self
    }

    /// Sets rotation angle in radians.
    #[inline]
    pub const fn rotate(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Sets rotation angle in degrees.
    #[inline]
    pub fn rotate_degrees(mut self, degrees: f32) -> Self {
        self.rotation = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Sets both skew and rotation for complex transforms.
    #[inline]
    pub const fn transform(mut self, skew_x: f32, rotation: f32) -> Self {
        self.skew_x = skew_x;
        self.rotation = rotation;
        self
    }

    /// Sets the transform origin as normalized coordinates.
    ///
    /// The origin determines the pivot point for rotation and skew transforms.
    /// Coordinates are normalized where (0,0) is top-left and (1,1) is bottom-right.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal position (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 0.5 = center, 1.0 = bottom)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Rotate around top-left corner (expanding menu effect)
    /// Style::new()
    ///     .transform_origin(0.0, 0.0)
    ///     .rotate_degrees(15.0);
    ///
    /// // Rotate around bottom-center (pendulum effect)
    /// Style::new()
    ///     .transform_origin(0.5, 1.0)
    ///     .rotate_degrees(10.0);
    /// ```
    #[inline]
    pub const fn transform_origin(mut self, x: f32, y: f32) -> Self {
        self.transform_origin = [x, y];
        self
    }

    /// Sets translation offset in pixels.
    ///
    /// Translation is applied after layout, shifting the rendered element
    /// without affecting layout. Useful for hover "lift" or press "push" effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lift element up on hover
    /// StyleOverride::new().translation(0.0, -4.0)
    ///
    /// // Push element down on press
    /// StyleOverride::new().translation(0.0, 2.0)
    /// ```
    #[inline]
    pub const fn translation(mut self, x: f32, y: f32) -> Self {
        self.translation = [x, y];
        self
    }

    /// Sets the cascading subtree scale factor.
    ///
    /// All descendant views' positions, sizes, corner radii, border widths,
    /// and font sizes are multiplied by this factor during rendering. Layout
    /// is not affected — this is a paint-phase-only transform.
    ///
    /// Composes multiplicatively: parent `subtree_scale(2.0)` + child
    /// `subtree_scale(0.5)` = effective 1.0 for grandchildren.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Zoom a canvas container to 150%
    /// Style::new()
    ///     .subtree_scale(1.5)
    ///     .fill()
    /// ```
    #[inline]
    pub const fn subtree_scale(mut self, scale: f32) -> Self {
        self.subtree_scale = scale;
        self
    }

    /// Sets the opacity of this view and its whole subtree.
    ///
    /// See [`subtree_opacity`](Self::subtree_opacity) for how it differs from
    /// the box-only [`opacity`](Self::opacity).
    #[inline]
    pub const fn subtree_opacity(mut self, opacity: f32) -> Self {
        self.subtree_opacity = opacity;
        self
    }

    /// Sets the inherited text color for this view and its descendants.
    ///
    /// Descendants without their own `text_color` inherit this color (CSS
    /// `color` semantics). [`View::text_color`](crate::View::text_color) is a
    /// shorthand that sets this same field. Useful for containers and
    /// interactive states that change text color on hover, press, or disabled
    /// states.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Change text to white on hover
    /// StyleOverride::new()
    ///     .background(Color::hex(0x3B82F6))
    ///     .text_color(Color::WHITE)
    /// ```
    #[inline]
    pub const fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Sets an inheritable font family for this view's text and its descendants.
    ///
    /// Accepts a concrete family name or a CSS generic family (`"monospace"`,
    /// `"serif"`, `"sans-serif"`, `"cursive"`, `"fantasy"`, case-insensitive).
    /// A descendant's `Style::font_family` overrides its parent's, and an
    /// explicit [`View::font_family`](crate::View::font_family) overrides the
    /// inherited value.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// Style::new().font_family("Inter")
    /// ```
    #[inline]
    pub fn font_family(mut self, family: impl Into<std::sync::Arc<str>>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    /// Sets inheritable OpenType font features for this view's text and its
    /// descendants.
    ///
    /// Like CSS `font-feature-settings` and [`font_family`](Self::font_family),
    /// a descendant's `Style::font_features` replaces its parent's inherited
    /// set (passing an empty [`FontFeatures`](crate::FontFeatures) resets the
    /// subtree back to font-family defaults). Leaf
    /// [`View::font_features`](crate::View::font_features) and
    /// [`SpanStyle::font_features`](crate::SpanStyle::font_features) merge
    /// tag-by-tag on top of the inherited set.
    #[inline]
    pub fn font_features(mut self, features: crate::api::FontFeatures) -> Self {
        self.insets_mut().font_features = Some(std::sync::Arc::new(features));
        self
    }

    /// Sets an inheritable font size in logical pixels for this view's
    /// [`TextTier::Body`](crate::TextTier::Body) text and its descendants.
    ///
    /// Clears any inherited [`line_height`](Self::line_height) set earlier on
    /// this style so leaf text scales its leading proportionally to `size`;
    /// call [`line_height`](Self::line_height) after this to pin an explicit
    /// leading. Descendant `Style::font_size`, explicit leaf
    /// [`View::font_size`](crate::View::font_size), and non-Body tiers
    /// (`Heading`, `Caption`, etc.) take precedence.
    #[inline]
    pub fn font_size(mut self, size: f32) -> Self {
        let typo = self.typography_mut();
        typo.size = Some(size);
        typo.line_height = None;
        self
    }

    /// Sets an inheritable line height in logical pixels for this view's
    /// [`TextTier::Body`](crate::TextTier::Body) text and its descendants.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        self.typography_mut().line_height = Some(height);
        self
    }

    /// Sets an inheritable font weight for this view's
    /// [`TextTier::Body`](crate::TextTier::Body) text and its descendants.
    #[inline]
    pub fn font_weight(mut self, weight: crate::api::FontWeight) -> Self {
        self.typography_mut().weight = Some(weight);
        self
    }

    /// Sets an inheritable letter spacing (tracking) in logical pixels for this
    /// view's [`TextTier::Body`](crate::TextTier::Body) text and its descendants.
    #[inline]
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.typography_mut().letter_spacing = Some(spacing);
        self
    }

    /// Sets inheritable size, line height, font weight, and letter spacing from
    /// a resolved [`TextMetrics`](crate::api::design::TextMetrics) for this
    /// view's [`TextTier::Body`](crate::TextTier::Body) text and its descendants.
    ///
    /// Ideal for containers such as status bar sections or table cells that
    /// want all nested body labels to share one typographic scale while still
    /// honoring explicit per-label overrides and non-Body tiers.
    #[inline]
    pub fn typography(mut self, metrics: crate::api::design::TextMetrics) -> Self {
        *self.typography_mut() = crate::api::TextMetricOverrides::from_metrics(metrics);
        self
    }

    // === 3D Transform Builders ===

    /// Sets 3D rotation using the Rotation3D type.
    ///
    /// When set, this takes precedence over the 2D `rotation` field.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Rotation3D};
    ///
    /// // Card flip animation around Y axis
    /// Style::new()
    ///     .rotation_3d(Rotation3D::rotate_y(45.0));
    ///
    /// // Tilted panel
    /// Style::new()
    ///     .rotation_3d(Rotation3D::euler(15.0, 30.0, 0.0));
    /// ```
    #[inline]
    pub fn rotation_3d(mut self, rotation: Rotation3D) -> Self {
        self.effects_mut().rotation_3d = rotation;
        self
    }

    /// Sets 3D rotation around the Y axis (yaw).
    ///
    /// Convenience method for the common card flip pattern.
    #[inline]
    pub fn rotate_y(mut self, degrees: f32) -> Self {
        self.effects_mut().rotation_3d = Rotation3D::rotate_y(degrees);
        self
    }

    /// Sets 3D rotation around the X axis (pitch).
    ///
    /// Tilts the element forward or backward.
    #[inline]
    pub fn rotate_x(mut self, degrees: f32) -> Self {
        self.effects_mut().rotation_3d = Rotation3D::rotate_x(degrees);
        self
    }

    /// Sets 3D scale factors.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal scale (1.0 = normal)
    /// * `y` - Vertical scale (1.0 = normal)
    /// * `z` - Depth scale (1.0 = normal, affects 3D rotations)
    #[inline]
    pub fn scale_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.effects_mut().scale_3d = [x, y, z];
        self
    }

    /// Sets uniform 3D scale.
    #[inline]
    pub fn scale_uniform(mut self, scale: f32) -> Self {
        self.effects_mut().scale_3d = [scale, scale, scale];
        self
    }

    /// Sets the 3D transform origin: x/y normalized (0-1), z in logical px.
    ///
    /// Combines X, Y, and Z components for the pivot point of 3D transforms.
    /// A non-zero z lifts the rotation pivot off the view's plane (CSS
    /// `transform-origin`'s z component, a length — never a percentage).
    #[inline]
    pub fn transform_origin_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.transform_origin = [x, y];
        self.effects_mut().transform_origin_z = z;
        self
    }

    /// Declares a perspective camera for this view's descendants
    /// (CSS `perspective: <px>` on a container).
    ///
    /// Descendants with 3D rotations foreshorten toward one shared
    /// vanishing point — this view's center unless moved with
    /// [`perspective_origin`](Self::perspective_origin). Distances of
    /// 500–1200 px feel like CSS; smaller exaggerates. Values are clamped
    /// to at least 1 px (a camera on the picture plane has no meaningful
    /// projection).
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::{Rotation3D, Style};
    ///
    /// // Launcher fold: the container declares the camera,
    /// // edge icons rotate away and foreshorten toward its center.
    /// let launcher = Style::new().perspective(800.0);
    /// let folded_icon = Style::new().rotation_3d(Rotation3D::rotate_x(60.0));
    /// ```
    #[inline]
    pub fn perspective(mut self, distance: f32) -> Self {
        self.effects_mut().perspective = Some(distance.max(1.0));
        self
    }

    /// Moves the vanishing point of [`perspective`](Self::perspective),
    /// normalized over this view's rect: (0,0) top-left, (0.5,0.5) center
    /// (default), (1,1) bottom-right (CSS `perspective-origin`).
    #[inline]
    pub fn perspective_origin(mut self, x: f32, y: f32) -> Self {
        self.effects_mut().perspective_origin = [x, y];
        self
    }

    /// Sets how this view's children participate in 3D space (CSS
    /// `transform-style`).
    ///
    /// [`TransformStyle::Flat`](crate::TransformStyle::Flat) (default) flattens
    /// descendants into this view's plane.
    /// [`TransformStyle::Preserve3d`](crate::TransformStyle::Preserve3d)
    /// composes nested 3D transforms (`rotation_3d`, `translate_z`, pivots)
    /// across descendants and depth-sorts overlapping planes back-to-front.
    #[inline]
    pub fn transform_style(mut self, style: crate::api::TransformStyle) -> Self {
        self.effects_mut().transform_style = style;
        self
    }

    /// Shorthand for `.transform_style(TransformStyle::Preserve3d)` (CSS
    /// `transform-style: preserve-3d`).
    #[inline]
    pub fn preserve_3d(mut self) -> Self {
        self.effects_mut().transform_style = crate::api::TransformStyle::Preserve3d;
        self
    }

    /// Translates the view along the Z axis in logical pixels (CSS
    /// `translateZ(<px>)`).
    ///
    /// Positive values move the view toward the viewer (appearing larger under
    /// [`perspective`](Self::perspective)); negative values push it deeper into
    /// the scene. Paint-only — does not affect layout.
    #[inline]
    pub fn translate_z(mut self, z: f32) -> Self {
        self.effects_mut().translate_z = z;
        self
    }

    /// Controls whether the back face of this view is visible when 3D-rotated
    /// away from the viewer (CSS `backface-visibility`).
    #[inline]
    pub fn backface_visibility(mut self, visibility: crate::api::BackfaceVisibility) -> Self {
        self.effects_mut().backface_visibility = visibility;
        self
    }

    /// Shorthand for `.backface_visibility(BackfaceVisibility::Hidden)` (CSS
    /// `backface-visibility: hidden`).
    #[inline]
    pub fn backface_hidden(mut self) -> Self {
        self.effects_mut().backface_visibility = crate::api::BackfaceVisibility::Hidden;
        self
    }

    /// Sets the material ID for shared effects.
    ///
    /// Materials allow multiple elements to share the same visual effects
    /// (border, shadow, gradient, texture, backdrop blur) without duplicating
    /// the data for each quad.
    ///
    /// # Arguments
    ///
    /// * `id` - Material ID from a MaterialCache. 0 = no material.
    #[inline]
    pub const fn material(mut self, id: u32) -> Self {
        self.material_id = id;
        self
    }

    /// Sets an inline material for advanced optical effects.
    ///
    /// This method allows using [`Material`] features (displacement, specular,
    /// inset shadows, dynamic lighting) directly in the View/Style API without
    /// manual pre-registration.
    ///
    /// The material is automatically registered with the compositor during
    /// quad conversion.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, Material, SurfaceEffect, Color};
    ///
    /// // Glass panel with shimmer effect
    /// Style::new()
    ///     .background(Color::WHITE.with_alpha(0.2))
    ///     .corner_radius(Radius::Xl)
    ///     .with_material(
    ///         Material::new()
    ///             .surface_effect(SurfaceEffect::Shimmer, 0.1)
    ///             .specular(0.4, 16.0)
    ///     );
    ///
    /// // Force field button
    /// Style::new()
    ///     .with_material(Material::energy_field());
    /// ```
    #[inline]
    pub fn with_material(mut self, material: Material) -> Self {
        self.inline_material = Some(Box::new(material));
        self
    }
}
