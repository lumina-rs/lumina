//! How a glyph of a shaped run is drawn from the raster atlas: from a raster
//! of the size it is drawn at, or, past [`MAX_RASTER_PX_PER_EM`], from one of
//! that size stretched.

use super::atlas::{AtlasGlyph, FontId, GlyphKey, GlyphKeyFlags, SubpixelBin};
use super::hinting::GlyphHinting;

/// The largest size a glyph is rasterized at, in device pixels per em.
///
/// A larger glyph is drawn from its raster at this size, stretched to the
/// size asked for: in its own place and shape, its edges as many pixels wide
/// as it is stretched, and counted as
/// [`Degraded::Glyph`](crate::Degraded::Glyph). Text that has to stay sharp
/// at such sizes is scalable text
/// ([`View::text_scalable`](crate::api::View::text_scalable),
/// [`TextBuilder::scalable`](crate::TextBuilder::scalable)), drawn from
/// distance fields.
///
/// Every raster glyph a frame draws shares one atlas of at most 4096² texels,
/// and a glyph with no room in it is left out, so a raster that grew with its
/// text would cost large text its letters. At this size every printable ASCII
/// glyph of one weight fits the atlas at once, in under half of it (Inter's
/// fit up to 544 and lose one at 560): text within it is drawn texel for
/// pixel, and a line of any size keeps its letters.
pub const MAX_RASTER_PX_PER_EM: f32 = 512.0;

/// The farthest from its target's origin a raster glyph's pen is placed, in
/// device pixels along each axis: the reach of the `i32` a placed glyph's
/// pixel sits in. A pen past it is held at it.
///
/// A target's side is a texture's, tens of thousands of pixels at most, so a
/// glyph held here reaches a pixel only if it is itself billions of pixels
/// across, far past [`MAX_RASTER_PX_PER_EM`]: it is drawn stretched and
/// counted as [`Degraded::Glyph`](crate::Degraded::Glyph) already.
pub const MAX_PEN_PX: f32 = 2_147_483_648.0;

/// A glyph snapped onto the device pixel grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PhysicalGlyph {
    pub(super) cache_key: GlyphKey,
    pub(super) x: i32,
    pub(super) y: i32,
}

/// Places a glyph on the device pixel grid at `(pen_x, pen_y)` physical pixels.
///
/// Quantizes `pen_x` horizontally into quarter-pixel subpixel bins, clamps pens
/// past [`MAX_PEN_PX`] so `i32` arithmetic cannot overflow, and rounds `pen_y`
/// to the nearest whole device pixel (`y_bin == Zero`).
#[allow(clippy::too_many_arguments)]
pub(super) fn on_pixel_grid(
    font_id: FontId,
    glyph_id: u16,
    font_size_px: f32,
    pen_x: f32,
    pen_y: f32,
    flags: GlyphKeyFlags,
    variations_hash: u64,
) -> PhysicalGlyph {
    let clamped_x = if pen_x.is_nan() {
        0.0
    } else {
        pen_x.clamp(-MAX_PEN_PX, MAX_PEN_PX)
    };
    let clamped_y = if pen_y.is_nan() {
        0.0
    } else {
        pen_y.round().clamp(-MAX_PEN_PX, MAX_PEN_PX)
    };
    let (x, x_bin) = SubpixelBin::quantize(clamped_x);
    let (y, y_bin) = SubpixelBin::quantize(clamped_y);
    let cache_key = GlyphKey::new_raster(
        font_id,
        glyph_id,
        font_size_px,
        x_bin,
        y_bin,
        flags,
        variations_hash,
    );
    PhysicalGlyph { cache_key, x, y }
}

/// How a glyph placed on the pixel grid is drawn from the raster atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RasterPlacement {
    /// The raster the atlas keeps for the glyph, as its outline has it.
    pub(super) raster: GlyphKey,
    /// Where the raster's placement is measured from, in device pixels. A
    /// raster of the glyph's own size holds the pen's fraction of a pixel
    /// itself (its key's subpixel bin), so this is whole; a stretched raster
    /// is shared by every place between pixels, and this carries the
    /// fraction.
    pub(super) pen: [f32; 2],
    /// Device pixels a texel of the raster covers along each axis: 1 for a
    /// glyph rasterized at the size it is drawn.
    pub(super) stretch: f32,
}

impl RasterPlacement {
    /// The placement of `glyph`, put on the grid at the size it is drawn,
    /// under `hinting`.
    ///
    /// Past [`MAX_RASTER_PX_PER_EM`] the raster is the glyph at that size, in
    /// no subpixel bin, so every larger size and every place between pixels
    /// draws from the same texels. Hinting follows the raster's size: it fits
    /// an outline to the grid of the pixels it is filled on.
    pub(super) fn on_grid(glyph: PhysicalGlyph, hinting: GlyphHinting) -> Self {
        let drawn_px_per_em = glyph.cache_key.font_size_px();
        let mut placement = if drawn_px_per_em > MAX_RASTER_PX_PER_EM {
            let raster = GlyphKey::new_raster(
                glyph.cache_key.font_id,
                glyph.cache_key.glyph_id,
                MAX_RASTER_PX_PER_EM,
                SubpixelBin::Zero,
                SubpixelBin::Zero,
                glyph.cache_key.flags,
                glyph.cache_key.variations_hash,
            );
            Self {
                raster,
                pen: [
                    glyph.x as f32 + glyph.cache_key.x_bin.as_float(),
                    glyph.y as f32 + glyph.cache_key.y_bin.as_float(),
                ],
                stretch: drawn_px_per_em / MAX_RASTER_PX_PER_EM,
            }
        } else {
            Self {
                raster: glyph.cache_key,
                pen: [glyph.x as f32, glyph.y as f32],
                stretch: 1.0,
            }
        };
        placement.raster.flags = placement
            .raster
            .flags
            .union(hinting.key_flags(placement.raster_px_per_em()));
        placement
    }

    /// The size the raster is filled at, in device pixels per em.
    fn raster_px_per_em(&self) -> f32 {
        self.raster.font_size_px()
    }

    /// Whether the glyph is drawn from fewer texels than the pixels it covers.
    pub(super) fn is_stretched(&self) -> bool {
        self.stretch > 1.0
    }

    /// The quad that draws `glyph`, this placement's raster as the atlas
    /// holds it.
    pub(super) fn quad(&self, glyph: AtlasGlyph) -> RasterQuad {
        let stretch = self.stretch;
        let baseline = glyph.top as f32 * stretch;
        RasterQuad {
            position: [
                self.pen[0] + glyph.left as f32 * stretch,
                self.pen[1] - baseline,
            ],
            size: [
                glyph.location.width as f32 * stretch,
                glyph.location.height as f32 * stretch,
            ],
            baseline,
            uv: glyph.location.uv(),
            page: glyph.location.page,
        }
    }
}

/// A raster glyph's quad and the texels it draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RasterQuad {
    /// The quad's top-left corner.
    pub(super) position: [f32; 2],
    /// The quad's width and height.
    pub(super) size: [f32; 2],
    /// How far below the quad's top the glyph's baseline lies.
    pub(super) baseline: f32,
    /// The glyph's rectangle in the atlas, in texels.
    pub(super) uv: [f32; 4],
    /// The atlas texture array page holding this glyph.
    pub(super) page: u32,
}

impl RasterQuad {
    /// The quad with its lengths multiplied by `factor`: device pixels to
    /// logical ones.
    pub(super) fn scaled(self, factor: f32) -> Self {
        Self {
            position: self.position.map(|length| length * factor),
            size: self.size.map(|length| length * factor),
            baseline: self.baseline * factor,
            uv: self.uv,
            page: self.page,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::atlas::GlyphLocation;

    fn placed(px_per_em: f32, pen: (f32, f32)) -> PhysicalGlyph {
        on_pixel_grid(
            FontId::dummy(),
            7,
            px_per_em,
            pen.0,
            pen.1,
            GlyphKeyFlags::EMPTY,
            0,
        )
    }

    fn atlas_glyph(left: i32, top: i32, width: u32, height: u32) -> AtlasGlyph {
        AtlasGlyph {
            location: GlyphLocation {
                x: 40,
                y: 80,
                width,
                height,
                page: 0,
            },
            left,
            top,
        }
    }

    #[test]
    fn a_glyph_is_put_on_the_grid_with_rounded_baseline() {
        let high = placed(17.5, (0.0, 42.853));
        assert_eq!(high.y, 43);
        assert_eq!(high.cache_key.y_bin, SubpixelBin::Zero);

        let low = placed(17.5, (0.0, 42.2));
        assert_eq!(low.y, 42);
    }

    #[test]
    fn subpixel_x_bins_match_quarter_pixel_grid() {
        assert_eq!(SubpixelBin::quantize(10.0), (10, SubpixelBin::Zero));
        assert_eq!(SubpixelBin::quantize(10.2), (10, SubpixelBin::One));
        assert_eq!(SubpixelBin::quantize(10.5), (10, SubpixelBin::Two));
        assert_eq!(SubpixelBin::quantize(10.75), (10, SubpixelBin::Three));
        assert_eq!(SubpixelBin::quantize(10.9), (11, SubpixelBin::Zero));
        assert_eq!(SubpixelBin::quantize(-10.2), (-11, SubpixelBin::Three));
        assert_eq!(SubpixelBin::quantize(-10.5), (-11, SubpixelBin::Two));
        assert_eq!(SubpixelBin::quantize(-10.75), (-11, SubpixelBin::One));
        assert_eq!(SubpixelBin::quantize(-10.9), (-11, SubpixelBin::Zero));
    }

    #[test]
    fn a_pen_past_its_reach_is_held_at_it() {
        let far = [3e9, 1e30, f32::MAX, f32::INFINITY];
        for distance in far {
            let held = placed(17.5, (distance, -distance));
            assert_eq!((held.x, held.y), (i32::MAX, i32::MIN), "{distance}");
            let held = placed(17.5, (-distance, distance));
            assert_eq!((held.x, held.y), (i32::MIN, i32::MAX), "{distance}");
        }
    }

    #[test]
    fn a_glyph_up_to_the_largest_raster_is_drawn_from_its_own() {
        for px_per_em in [9.0, 16.5, 400.0, MAX_RASTER_PX_PER_EM] {
            let glyph = placed(px_per_em, (10.3, 20.0));
            let own = glyph.cache_key;
            let placement = RasterPlacement::on_grid(glyph, GlyphHinting::Hinted);
            assert_eq!(placement.raster, own, "{px_per_em}");
            assert_eq!(placement.pen, [10.0, 20.0], "{px_per_em}");
            assert_eq!(placement.stretch, 1.0, "{px_per_em}");
            assert!(!placement.is_stretched(), "{px_per_em}");
        }
    }

    #[test]
    fn an_unstretched_quad_sits_on_whole_pixels() {
        let placement = RasterPlacement::on_grid(placed(100.0, (10.3, -4.0)), GlyphHinting::Hinted);
        let quad = placement.quad(atlas_glyph(-3, 71, 60, 74));
        assert_eq!(quad.position, [7.0, -75.0]);
        assert_eq!(quad.size, [60.0, 74.0]);
        assert_eq!(quad.baseline, 71.0);
        assert_eq!(quad.uv, [40.0, 80.0, 100.0, 154.0]);
    }

    #[test]
    fn a_larger_glyph_is_drawn_from_the_largest_raster_stretched() {
        let glyph = placed(2048.0, (10.3, 20.0));
        let placement = RasterPlacement::on_grid(glyph, GlyphHinting::Hinted);
        assert_eq!(placement.raster.font_size_px(), MAX_RASTER_PX_PER_EM);
        assert_eq!(placement.stretch, 4.0);
        assert!(placement.is_stretched());
        assert_eq!(placement.pen, [10.25, 20.0]);

        let quad = placement.quad(atlas_glyph(-3, 371, 300, 380));
        assert_eq!(quad.position, [10.25 - 12.0, 20.0 - 1484.0]);
        assert_eq!(quad.size, [1200.0, 1520.0]);
        assert_eq!(quad.baseline, 1484.0);
        assert_eq!(quad.uv, [40.0, 80.0, 340.0, 460.0]);
    }

    #[test]
    fn every_size_and_place_past_the_limit_shares_one_raster() {
        let raster = |px_per_em, pen| {
            RasterPlacement::on_grid(placed(px_per_em, pen), GlyphHinting::Hinted).raster
        };
        let first = raster(513.0, (0.0, 0.0));
        for (px_per_em, pen) in [
            (513.0, (0.3, 7.0)),
            (600.0, (0.5, 0.0)),
            (1024.0, (99.75, -3.0)),
            (4096.0, (0.6, 0.0)),
        ] {
            assert_eq!(raster(px_per_em, pen), first, "{px_per_em} at {pen:?}");
        }
        assert_ne!(first, raster(MAX_RASTER_PX_PER_EM, (0.3, 0.0)));
    }

    #[test]
    fn a_glyph_just_past_the_limit_is_the_one_at_it() {
        let pen = (10.0, 20.0);
        let at = RasterPlacement::on_grid(placed(MAX_RASTER_PX_PER_EM, pen), GlyphHinting::Hinted);
        let past = RasterPlacement::on_grid(
            placed(MAX_RASTER_PX_PER_EM * 1.001, pen),
            GlyphHinting::Hinted,
        );
        assert_eq!(past.raster, at.raster);
        let glyph = atlas_glyph(-3, 371, 300, 380);
        let (at, past) = (at.quad(glyph), past.quad(glyph));
        for (at, past) in at
            .position
            .into_iter()
            .chain(at.size)
            .zip(past.position.into_iter().chain(past.size))
        {
            assert!((at - past).abs() < 0.5, "{at} {past}");
        }
    }

    #[test]
    fn a_stretched_raster_is_hinted_as_its_own_size_is() {
        for hinting in [
            GlyphHinting::Hinted,
            GlyphHinting::Unhinted,
            GlyphHinting::SmallWholeSizes,
        ] {
            let stretched = RasterPlacement::on_grid(placed(2000.0, (0.0, 0.0)), hinting);
            assert_eq!(
                stretched.raster.flags,
                hinting.key_flags(MAX_RASTER_PX_PER_EM),
                "{hinting:?}"
            );
            let small = RasterPlacement::on_grid(placed(12.0, (0.0, 0.0)), hinting);
            assert_eq!(small.raster.flags, hinting.key_flags(12.0), "{hinting:?}");
        }
    }

    #[test]
    fn a_quad_scales_its_lengths_and_keeps_its_texels() {
        let quad = RasterQuad {
            position: [10.0, -20.0],
            size: [30.0, 40.0],
            baseline: 36.0,
            uv: [1.0, 2.0, 31.0, 42.0],
            page: 2,
        };
        assert_eq!(
            quad.scaled(0.5),
            RasterQuad {
                position: [5.0, -10.0],
                size: [15.0, 20.0],
                baseline: 18.0,
                uv: [1.0, 2.0, 31.0, 42.0],
                page: 2,
            }
        );
    }
}
