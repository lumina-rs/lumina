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
    TextInstance {
        position: [
            origin[0] + (inst.position[0] - origin[0]) * text_scale,
            origin[1] + (inst.position[1] - origin[1]) * text_scale,
        ],
        size: [inst.size[0] * text_scale, inst.size[1] * text_scale],
        uv: inst.uv,
        color: inst.color,
        transform: inst.transform,
        origin: [
            inst.origin[0] * text_scale,
            inst.origin[1] * text_scale,
            inst.origin[2],
            inst.origin[3],
        ],
        z_index: inst.z_index,
        clip_rect: inst.clip_rect,
        paper: inst.paper,
    }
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
    out.position = [
        origin[0] + (inst.position[0] - origin[0]) * text_scale,
        origin[1] + (inst.position[1] - origin[1]) * text_scale,
    ];
    out.size = [inst.size[0] * text_scale, inst.size[1] * text_scale];
    out.origin[0] *= text_scale;
    out.origin[1] *= text_scale;
    out.origin[2] *= text_scale; // screen_px_range
    out.outline_params[0] *= text_scale;
    out.shadow_params[2] *= text_scale;
    out
}

/// Scales a styled glyph instance's position and size relative to a text origin.
#[inline]
pub(crate) fn scale_styled_glyph(
    inst: &StyledTextInstance,
    text_scale: f32,
    origin: [f32; 2],
) -> StyledTextInstance {
    StyledTextInstance {
        position: [
            origin[0] + (inst.position[0] - origin[0]) * text_scale,
            origin[1] + (inst.position[1] - origin[1]) * text_scale,
        ],
        size: [inst.size[0] * text_scale, inst.size[1] * text_scale],
        uv: inst.uv,
        color: inst.color,
        transform: inst.transform,
        origin: [
            inst.origin[0] * text_scale,
            inst.origin[1] * text_scale,
            inst.origin[2],
            inst.origin[3],
        ],
        outline_color: inst.outline_color,
        outline_params: [
            inst.outline_params[0] * text_scale,
            inst.outline_params[1],
            inst.outline_params[2],
            inst.outline_params[3],
        ],
        shadow_color: inst.shadow_color,
        shadow_params: [
            inst.shadow_params[0] * text_scale,
            inst.shadow_params[1] * text_scale,
            inst.shadow_params[2] * text_scale,
            inst.shadow_params[3],
        ],
        glyph_uv_bounds: inst.glyph_uv_bounds,
        z_index: inst.z_index,
        clip_rect: inst.clip_rect,
        layer: inst.layer,
        paper: inst.paper,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "text-sdf")]
    #[test]
    fn scale_sdf_glyph_grows_the_outline_with_the_glyph() {
        let inst = crate::backend::buffers::SdfTextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 4],
            4.0,
        )
        .outline([0.0; 4], 1.5)
        .shadow([0.0; 4], [3.0, -2.0], 2.5);
        let result = scale_sdf_glyph(&inst, 2.0, [80.0, 190.0]);
        assert_eq!(result.origin[2], 8.0);
        assert_eq!(result.outline_params[0], 3.0);
        assert_eq!(
            result.shadow_params[2], 5.0,
            "the blur grows with the glyph"
        );
        assert_eq!(
            [result.shadow_params[0], result.shadow_params[1]],
            [3.0, -2.0],
            "atlas texels, which the larger glyph already spreads"
        );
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
            (result.position[0] - 120.0).abs() < 0.001,
            "x={}",
            result.position[0]
        );
        assert!(
            (result.position[1] - 210.0).abs() < 0.001,
            "y={}",
            result.position[1]
        );
        // Size doubled
        assert!((result.size[0] - 20.0).abs() < 0.001);
        assert!((result.size[1] - 28.0).abs() < 0.001);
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
        assert!((result.position[0] - 50.0).abs() < 0.001);
        assert!((result.position[1] - 50.0).abs() < 0.001);
        // Size still scales
        assert!((result.size[0] - 24.0).abs() < 0.001);
        assert!((result.size[1] - 36.0).abs() < 0.001);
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
        assert_eq!(result.position, inst.position);
        assert_eq!(result.size, inst.size);
        assert_eq!(result.uv, inst.uv);
        assert_eq!(result.color, inst.color);
    }

    #[test]
    fn scale_plain_glyph_preserves_uv_and_color() {
        let inst = TextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.1, 0.2, 0.3, 0.4],
            [0.5, 0.6, 0.7, 0.8],
        );
        let result = scale_plain_glyph(&inst, 2.5, [0.0, 0.0]);
        assert_eq!(result.uv, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(result.color, [0.5, 0.6, 0.7, 0.8]);
    }

    #[test]
    fn scale_styled_glyph_scales_offset_from_origin() {
        let inst = StyledTextInstance {
            position: [110.0, 210.0],
            size: [12.0, 16.0],
            uv: [0.0; 4],
            color: [1.0; 4],
            transform: [0.0; 4],
            origin: [0.0; 4],
            outline_color: [0.0; 4],
            outline_params: [2.0, 0.0, 0.0, 0.0],
            shadow_color: [0.0; 4],
            shadow_params: [3.0, 4.0, 5.0, 0.0],
            glyph_uv_bounds: [0.0; 4],
            z_index: [0.0; 4],
            clip_rect: crate::backend::buffers::NO_CLIP,
            layer: crate::backend::buffers::GlyphLayer::Fill as u32,
            paper: [0.0; 4],
        };
        let origin = [100.0, 200.0];
        let result = scale_styled_glyph(&inst, 2.0, origin);

        // Offset (10, 10) → (20, 20)
        assert!((result.position[0] - 120.0).abs() < 0.001);
        assert!((result.position[1] - 220.0).abs() < 0.001);
        assert!((result.size[0] - 24.0).abs() < 0.001);
        assert!((result.size[1] - 32.0).abs() < 0.001);
        // Outline width scaled
        assert!((result.outline_params[0] - 4.0).abs() < 0.001);
        // Shadow offset scaled
        assert!((result.shadow_params[0] - 6.0).abs() < 0.001);
        assert!((result.shadow_params[1] - 8.0).abs() < 0.001);
        assert!((result.shadow_params[2] - 10.0).abs() < 0.001);
    }
}
