//! Perspective camera resolved from a container's style at paint time.
//!
//! A view with [`Style::perspective`](crate::Style::perspective) establishes
//! a camera for its subtree; the tree walk resolves that declaration against
//! the view's painted rect into a [`PerspectiveCamera`] — a distance plus a
//! world-space vanishing point — and attaches it to descendant quads so
//! siblings foreshorten toward one shared point (CSS `perspective` +
//! `perspective-origin` on a container).

/// Controls whether a view's children share its 3D rendering space or flatten
/// into its 2D plane (CSS `transform-style`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TransformStyle {
    /// Children are flattened into this view's 2D plane (CSS `flat`, default).
    #[default]
    Flat,
    /// Children participate in the same 3D space as this view and depth-sort
    /// back-to-front by their transformed 3D geometry (CSS `preserve-3d`).
    Preserve3d,
}

/// Controls whether a view's back face is visible when 3D-rotated away from
/// the viewer (CSS `backface-visibility`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BackfaceVisibility {
    /// The back face remains visible when turned away from the viewer (default).
    #[default]
    Visible,
    /// The back face is culled when turned away from the viewer (CSS `hidden`).
    Hidden,
}

/// A resolved perspective camera: the paint-time form of a container's
/// `perspective`/`perspective_origin` declaration.
///
/// Both fields are in the same px space as quad positions, already scaled
/// by any cascading paint transforms (`subtree_scale`, render transform).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PerspectiveCamera {
    /// Camera distance in px (CSS `perspective`). Always positive.
    pub distance: f32,
    /// World-space vanishing point [x, y]: the container's rect sampled at
    /// its `perspective_origin`.
    pub vanishing_point: [f32; 2],
}

impl PerspectiveCamera {
    /// Resolves a camera against the container's painted rect.
    ///
    /// `origin` is the normalized `perspective_origin` ((0.5, 0.5) =
    /// center); `x`/`y`/`width`/`height` the container's world-space rect.
    /// `distance` is clamped to at least 1 px — a camera on the picture
    /// plane has no meaningful projection, and the clamp keeps the
    /// shader's divide well-conditioned for any caller input.
    #[inline]
    #[must_use]
    pub fn for_rect(
        distance: f32,
        origin: [f32; 2],
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    ) -> Self {
        Self {
            distance: distance.max(1.0),
            vanishing_point: [x + origin[0] * width, y + origin[1] * height],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn for_rect_centers_vanishing_point_by_default() {
        let cam = PerspectiveCamera::for_rect(800.0, [0.5, 0.5], 100.0, 50.0, 200.0, 300.0);
        assert_eq!(cam.distance, 800.0);
        assert_eq!(cam.vanishing_point, [200.0, 200.0]);
    }

    #[test]
    fn for_rect_respects_offset_origin() {
        // Top-left and bottom-right corners of the rect.
        let tl = PerspectiveCamera::for_rect(600.0, [0.0, 0.0], 10.0, 20.0, 100.0, 50.0);
        assert_eq!(tl.vanishing_point, [10.0, 20.0]);
        let br = PerspectiveCamera::for_rect(600.0, [1.0, 1.0], 10.0, 20.0, 100.0, 50.0);
        assert_eq!(br.vanishing_point, [110.0, 70.0]);
    }

    #[test]
    fn for_rect_clamps_degenerate_distance() {
        // Zero and negative distances have no meaningful projection;
        // they clamp to the 1px floor instead of poisoning the divide.
        assert_eq!(
            PerspectiveCamera::for_rect(0.0, [0.5, 0.5], 0.0, 0.0, 10.0, 10.0).distance,
            1.0
        );
        assert_eq!(
            PerspectiveCamera::for_rect(-50.0, [0.5, 0.5], 0.0, 0.0, 10.0, 10.0).distance,
            1.0
        );
    }

    #[test]
    fn for_rect_zero_size_rect_pins_vanishing_point_to_position() {
        let cam = PerspectiveCamera::for_rect(800.0, [0.5, 0.5], 40.0, 60.0, 0.0, 0.0);
        assert_eq!(cam.vanishing_point, [40.0, 60.0]);
    }
}
