//! Glyph-instance scaling for subtree zoom.
//!
//! Scales an already-shaped glyph instance's position and size relative to a
//! text origin, so a `subtree_scale`d region renders text at the correct
//! visual size without re-shaping — the glyph atlas stays stable. The live
//! text paths (`text_helpers` and the compositor's z-band renderer) call these
//! scalers; the rendering itself lives there, not here.

use crate::backend::buffers::{StyledTextInstance, TextInstance};

/// Scales a plain glyph instance's position and size relative to a text origin.
///
/// Glyph offsets from the origin are multiplied by `text_scale`, and glyph
/// dimensions are uniformly scaled. This enables subtree zoom without
/// re-shaping text (the glyph atlas stays stable).
#[inline]
pub(crate) fn scale_plain_glyph(
    inst: &TextInstance,
    text_scale: f32,
    origin: [f32; 2],
) -> TextInstance {
    let mut out = *inst;
    let pos = inst.position();
    let size = inst.size();
    let orig = inst.origin();
    out.set_position([
        origin[0] + (pos[0] - origin[0]) * text_scale,
        origin[1] + (pos[1] - origin[1]) * text_scale,
    ]);
    out.set_size([size[0] * text_scale, size[1] * text_scale]);
    out.set_origin_xy([orig[0] * text_scale, orig[1] * text_scale]);
    out
}

/// Scales an SDF glyph instance's position and size relative to a text
/// origin (subtree zoom), mirroring [`scale_plain_glyph`].
///
/// `screen_px_range` scales with the glyph: it counts screen pixels per SDF
/// distance unit, which grows with the rendered size — leaving it fixed would
/// widen the anti-aliasing ramp under zoom and soften exactly the text the
/// scalable flag promises stays sharp. The outline width and the shadow's
/// blur, in screen pixels, grow with the glyph as [`scale_styled_glyph`]'s
/// do; the shadow offset, in atlas texels, already does.
#[cfg(feature = "text-sdf")]
#[inline]
pub(crate) fn scale_sdf_glyph(
    inst: &crate::backend::buffers::SdfTextInstance,
    text_scale: f32,
    origin: [f32; 2],
) -> crate::backend::buffers::SdfTextInstance {
    let mut out = *inst;
    let pos = inst.position();
    let size = inst.size();
    out.set_position([
        origin[0] + (pos[0] - origin[0]) * text_scale,
        origin[1] + (pos[1] - origin[1]) * text_scale,
    ]);
    out.set_size([size[0] * text_scale, size[1] * text_scale]);
    out.scale_origin_and_range(text_scale);
    out
}

/// Scales a styled glyph instance's position and size relative to a text
/// origin. Its outline and shadow are its style row's, and scale there.
#[inline]
pub(crate) fn scale_styled_glyph(
    inst: &StyledTextInstance,
    text_scale: f32,
    origin: [f32; 2],
) -> StyledTextInstance {
    let mut out = *inst;
    let pos = inst.position();
    let size = inst.size();
    let orig = inst.origin();
    out.set_position([
        origin[0] + (pos[0] - origin[0]) * text_scale,
        origin[1] + (pos[1] - origin[1]) * text_scale,
    ]);
    out.set_size([size[0] * text_scale, size[1] * text_scale]);
    out.set_origin_xy([orig[0] * text_scale, orig[1] * text_scale]);
    out
}

/// Rotates a plain glyph instance rigidly by `rotation` radians (clockwise in
/// y-down pixel space) about the shared pixel-space `pivot`.
///
/// The text vertex shaders evaluate `inst_position + rot * (corner * size - origin) + origin`,
/// so setting `origin = pivot - inst_position` turns every glyph vertex rigidly
/// about `pivot` without re-shaping or invalidating the text instance cache.
#[inline]
pub(crate) fn rotate_plain_glyph(inst: &mut TextInstance, rotation: f32, pivot: [f32; 2]) {
    let pos = inst.position();
    inst.add_rotation(rotation);
    inst.set_origin_xy([pivot[0] - pos[0], pivot[1] - pos[1]]);
}

/// Rotates a styled glyph instance rigidly by `rotation` radians about `pivot`,
/// mirroring [`rotate_plain_glyph`].
#[inline]
pub(crate) fn rotate_styled_glyph(inst: &mut StyledTextInstance, rotation: f32, pivot: [f32; 2]) {
    let pos = inst.position();
    inst.add_rotation(rotation);
    inst.set_origin_xy([pivot[0] - pos[0], pivot[1] - pos[1]]);
}

/// Rotates an SDF glyph instance rigidly by `rotation` radians about `pivot`,
/// leaving `origin[2]` (`screen_px_range`) untouched.
#[cfg(feature = "text-sdf")]
#[inline]
pub(crate) fn rotate_sdf_glyph(
    inst: &mut crate::backend::buffers::SdfTextInstance,
    rotation: f32,
    pivot: [f32; 2],
) {
    let pos = inst.position();
    inst.add_rotation(rotation);
    inst.set_origin_xy([pivot[0] - pos[0], pivot[1] - pos[1]]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "text-sdf")]
    #[test]
    fn scale_sdf_glyph_grows_the_field_span_with_the_glyph() {
        let inst = crate::backend::buffers::SdfTextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.0, 0.0, 1.0, 1.0],
            4.0,
        );
        let result = scale_sdf_glyph(&inst, 2.0, [80.0, 190.0]);
        assert_eq!(result.position(), [120.0, 210.0]);
        assert_eq!(result.size(), [20.0, 28.0]);
        assert_eq!(result.screen_px_range(), 8.0, "edges stay a pixel wide");
    }

    // ======================================================================
    // scale_plain_glyph / scale_styled_glyph
    // ======================================================================

    #[test]
    fn scale_plain_glyph_scales_offset_from_origin() {
        let inst = TextInstance::new(
            [100.0, 200.0], // position: origin + glyph offset
            [10.0, 14.0],   // glyph size
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        let origin = [80.0, 190.0]; // text origin
        let result = scale_plain_glyph(&inst, 2.0, origin);

        // Offset from origin: (20, 10) → scaled: (40, 20)
        assert!(
            (result.position()[0] - 120.0).abs() < 0.001,
            "x={}",
            result.position()[0]
        );
        assert!(
            (result.position()[1] - 210.0).abs() < 0.001,
            "y={}",
            result.position()[1]
        );
        // Size doubled
        assert!((result.size()[0] - 20.0).abs() < 0.001);
        assert!((result.size()[1] - 28.0).abs() < 0.001);
    }

    #[test]
    fn scale_plain_glyph_at_origin_stays_in_place() {
        let inst = TextInstance::new(
            [50.0, 50.0],
            [8.0, 12.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        // Glyph is exactly at the origin — offset is zero
        let result = scale_plain_glyph(&inst, 3.0, [50.0, 50.0]);
        assert!((result.position()[0] - 50.0).abs() < 0.001);
        assert!((result.position()[1] - 50.0).abs() < 0.001);
        // Size still scales
        assert!((result.size()[0] - 24.0).abs() < 0.001);
        assert!((result.size()[1] - 36.0).abs() < 0.001);
    }

    #[test]
    fn scale_plain_glyph_scale_one_is_identity() {
        let inst = TextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        let result = scale_plain_glyph(&inst, 1.0, [0.0, 0.0]);
        assert_eq!(result.position(), inst.position());
        assert_eq!(result.size(), inst.size());
        assert_eq!(result.uv(), inst.uv());
        assert_eq!(result.color(), inst.color());
    }

    #[test]
    fn scale_plain_glyph_preserves_uv_and_color() {
        let inst = TextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.1, 0.2, 0.3, 0.4],
            [0.5, 0.6, 0.7, 0.8],
        )
        .with_page(2);
        let result = scale_plain_glyph(&inst, 2.5, [0.0, 0.0]);
        assert_eq!(result.uv(), [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(result.color(), [0.5, 0.6, 0.7, 0.8]);
        assert_eq!(result.page(), 2);
    }

    #[test]
    fn scale_styled_glyph_scales_offset_from_origin() {
        let inst = StyledTextInstance::with_transform(
            [110.0, 210.0],
            [12.0, 16.0],
            [0.0; 4],
            [0.0; 4],
            [3.0, 5.0],
        )
        .with_style(9)
        .with_page(1);
        let origin = [100.0, 200.0];
        let result = scale_styled_glyph(&inst, 2.0, origin);

        // Offset (10, 10) → (20, 20)
        assert!((result.position()[0] - 120.0).abs() < 0.001);
        assert!((result.position()[1] - 220.0).abs() < 0.001);
        assert!((result.size()[0] - 24.0).abs() < 0.001);
        assert!((result.size()[1] - 32.0).abs() < 0.001);
        assert_eq!(result.origin(), [6.0, 10.0]);
        assert_eq!(result.style(), 9, "its appearance is its row's");
        assert_eq!(result.page(), 1);
    }

    #[test]
    fn rotate_plain_glyph_pivots_about_shared_origin() {
        let mut inst = TextInstance::new(
            [140.0, 210.0],
            [10.0, 14.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        let angle = std::f32::consts::FRAC_PI_2;
        rotate_plain_glyph(&mut inst, angle, [100.0, 200.0]);
        assert!((inst.transform()[1] - angle).abs() < 1e-6);
        // Shader evaluates: position + rot * (corner*size - origin) + origin.
        // For corner (0, 0): position + rot * (-origin) + origin = pivot + rot * (position - pivot).
        assert_eq!(inst.origin(), [-40.0, -10.0]);
    }
}
