//! The shared "away-state" transition vocabulary.
//!
//! A [`ViewTransition`] describes where a view sits at animation progress `0.0`
//! — its offset, scale (around an anchor), and opacity relative to identity. At
//! progress `1.0` the view is at identity (in place, full size, fully opaque).
//! Springs drive the progress; [`ViewTransition::interpolate`] samples the
//! away-state at any progress.
//!
//! It is the single vocabulary shared by overlay entry/exit
//! ([`OverlayLayer`](crate::layout::OverlayLayer)), whole-screen transitions
//! ([`ScreenTransition`](crate::layout::ScreenTransition)), and per-view presence
//! (enter/exit) animation — so a slide-and-fade means the same thing everywhere
//! and is realized through the same [`LayerTransform`](crate::layout::LayerTransform).

use super::Edge;

/// Defines the "away" state a view animates from (on enter) or to (on exit).
///
/// The transition describes the state at `progress = 0.0`. At `progress = 1.0`
/// the view is at identity (fully visible, no transform applied).
///
/// # Examples
///
/// ```
/// use lumina::ViewTransition;
///
/// // Modal: scale up from 95% while fading in
/// let modal = ViewTransition::scale_and_fade(0.95);
///
/// // Tooltip: fade in while sliding up 8px
/// let tooltip = ViewTransition::fade()
///     .with_offset(0.0, 8.0);
///
/// // Dropdown: slide down from above
/// let dropdown = ViewTransition::fade()
///     .with_offset(0.0, -20.0);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ViewTransition {
    /// Opacity at progress=0 (0.0 = transparent, 1.0 = opaque).
    ///
    /// Default: 0.0 (fade in from transparent)
    pub opacity: f32,

    /// Scale at progress=0 (1.0 = no scale change).
    ///
    /// Default: 1.0
    pub scale: f32,

    /// Scale anchor point as fraction of view size.
    ///
    /// `[0.0, 0.0]` = top-left, `[0.5, 0.5]` = center, `[1.0, 1.0]` = bottom-right.
    ///
    /// Default: `[0.5, 0.5]` (center)
    pub scale_anchor: [f32; 2],

    /// Offset in logical pixels at progress=0.
    ///
    /// The view animates from this offset to `[0, 0]`.
    ///
    /// Default: `[0.0, 0.0]`
    pub offset: [f32; 2],
}

impl Default for ViewTransition {
    fn default() -> Self {
        Self {
            opacity: 0.0,
            scale: 1.0,
            scale_anchor: [0.5, 0.5],
            offset: [0.0, 0.0],
        }
    }
}

impl ViewTransition {
    /// Creates an identity transition (no opacity, scale, or offset change).
    pub fn identity() -> Self {
        Self {
            opacity: 1.0,
            scale: 1.0,
            scale_anchor: [0.5, 0.5],
            offset: [0.0, 0.0],
        }
    }

    /// Creates a fade-only transition (opacity: 0 → 1).
    pub fn fade() -> Self {
        Self::default()
    }

    /// Creates a scale-only transition (no opacity change).
    ///
    /// # Arguments
    ///
    /// * `scale` - Scale factor at progress=0 (e.g., 0.95 for slight zoom-in)
    pub fn scale(scale: f32) -> Self {
        Self {
            opacity: 1.0,
            scale,
            ..Default::default()
        }
    }

    /// Creates a combined scale and fade transition.
    ///
    /// This is the most common modal animation: fade in while scaling up slightly.
    ///
    /// # Arguments
    ///
    /// * `scale` - Scale factor at progress=0 (typically 0.9-0.98)
    pub fn scale_and_fade(scale: f32) -> Self {
        Self {
            opacity: 0.0,
            scale,
            ..Default::default()
        }
    }

    /// Creates a modal-style transition that starts partially visible.
    ///
    /// Unlike `scale_and_fade` which starts from opacity 0, this starts at
    /// a higher opacity (like iOS modals) for immediate visual feedback.
    ///
    /// # Arguments
    ///
    /// * `scale` - Scale factor at progress=0 (typically 0.95-0.98)
    /// * `start_opacity` - Starting opacity at progress=0 (typically 0.3-0.5)
    pub fn modal(scale: f32, start_opacity: f32) -> Self {
        Self {
            opacity: start_opacity,
            scale,
            ..Default::default()
        }
    }

    /// Creates an offset-only transition (no opacity or scale change).
    ///
    /// The view slides from the specified offset to its final position.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal offset in logical pixels
    /// * `y` - Vertical offset in logical pixels
    pub fn offset(x: f32, y: f32) -> Self {
        Self {
            opacity: 1.0,
            offset: [x, y],
            ..Default::default()
        }
    }

    /// Creates a slide-and-fade transition entering from the given edge.
    ///
    /// The view starts `distance` logical pixels off toward `edge` and fully
    /// transparent, then slides to its resting position while fading in — the
    /// common toast/snackbar motion (`Edge::Right` for a trailing-corner stack).
    ///
    /// # Arguments
    ///
    /// * `edge` - Which side the view enters from.
    /// * `distance` - How far off (logical pixels) the away-state sits.
    pub fn slide(edge: Edge, distance: f32) -> Self {
        let offset = match edge {
            Edge::Top => [0.0, -distance],
            Edge::Bottom => [0.0, distance],
            Edge::Left => [-distance, 0.0],
            Edge::Right => [distance, 0.0],
        };
        Self {
            opacity: 0.0,
            offset,
            ..Default::default()
        }
    }

    /// Sets the offset for this transition.
    pub fn with_offset(mut self, x: f32, y: f32) -> Self {
        self.offset = [x, y];
        self
    }

    /// Sets the scale anchor point for this transition.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal anchor (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical anchor (0.0 = top, 0.5 = center, 1.0 = bottom)
    pub fn with_anchor(mut self, x: f32, y: f32) -> Self {
        self.scale_anchor = [x, y];
        self
    }

    /// Combines this transition with another.
    ///
    /// Opacity values are multiplied, offsets are added, and scale values
    /// are multiplied. The anchor point is taken from `other` if it differs
    /// from center.
    pub fn combined(mut self, other: &ViewTransition) -> Self {
        self.opacity *= other.opacity;
        self.scale *= other.scale;
        self.offset[0] += other.offset[0];
        self.offset[1] += other.offset[1];
        // Take non-center anchor if present
        if other.scale_anchor != [0.5, 0.5] {
            self.scale_anchor = other.scale_anchor;
        }
        self
    }

    /// Returns true if this is a no-op transition (identity at progress=0).
    pub fn is_identity(&self) -> bool {
        (self.opacity - 1.0).abs() < f32::EPSILON
            && (self.scale - 1.0).abs() < f32::EPSILON
            && self.offset[0].abs() < f32::EPSILON
            && self.offset[1].abs() < f32::EPSILON
    }

    /// Interpolates the transition values at the given progress.
    ///
    /// Returns `(opacity, scale, offset_x, offset_y)` interpolated between
    /// the away state (progress=0) and identity (progress=1).
    pub fn interpolate(&self, progress: f32) -> (f32, f32, f32, f32) {
        let opacity = self.opacity + (1.0 - self.opacity) * progress;
        let scale = self.scale + (1.0 - self.scale) * progress;
        let offset_x = self.offset[0] * (1.0 - progress);
        let offset_y = self.offset[1] * (1.0 - progress);
        (opacity, scale, offset_x, offset_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slide_offsets_toward_entering_edge_and_fades() {
        // Away-state sits off toward the edge, fully transparent.
        assert_eq!(ViewTransition::slide(Edge::Right, 24.0).offset, [24.0, 0.0]);
        assert_eq!(ViewTransition::slide(Edge::Left, 24.0).offset, [-24.0, 0.0]);
        assert_eq!(ViewTransition::slide(Edge::Top, 24.0).offset, [0.0, -24.0]);
        assert_eq!(
            ViewTransition::slide(Edge::Bottom, 24.0).offset,
            [0.0, 24.0]
        );
        assert_eq!(ViewTransition::slide(Edge::Right, 24.0).opacity, 0.0);
    }

    #[test]
    fn slide_interpolates_to_identity() {
        let t = ViewTransition::slide(Edge::Right, 24.0);
        // progress 0 = full away-state, progress 1 = identity.
        let (o0, s0, x0, y0) = t.interpolate(0.0);
        assert_eq!((o0, s0, x0, y0), (0.0, 1.0, 24.0, 0.0));
        let (o1, s1, x1, y1) = t.interpolate(1.0);
        assert_eq!((o1, s1, x1, y1), (1.0, 1.0, 0.0, 0.0));
        // Halfway: linear in offset and opacity.
        let (o5, _, x5, _) = t.interpolate(0.5);
        assert!((o5 - 0.5).abs() < f32::EPSILON);
        assert!((x5 - 12.0).abs() < f32::EPSILON);
    }
}
