//! How a glyph of a shaped run is drawn from the raster atlas: from a raster
//! of the size it is drawn at, or, past [`MAX_RASTER_PX_PER_EM`], from one of
//! that size stretched.

use cosmic_text::{CacheKey, LayoutGlyph, PhysicalGlyph, SubpixelBin};

use super::atlas::AtlasGlyph;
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
/// device pixels along each axis: the reach of the `i32` cosmic-text keeps a
/// placed glyph's pixel in. A pen past it is held at it.
///
/// A target's side is a texture's, tens of thousands of pixels at most, so a
/// glyph held here reaches a pixel only if it is itself billions of pixels
/// across, far past [`MAX_RASTER_PX_PER_EM`]: it is drawn stretched and
/// counted as [`Degraded::Glyph`](crate::Degraded::Glyph) already.
pub const MAX_PEN_PX: f32 = 2_147_483_648.0;

/// `glyph` on the device pixel grid, its buffer's corner at `offset`.
///
/// Matches [`LayoutGlyph::physical`] horizontally (quarter-pixel subpixel
/// bins), clamps pens past [`MAX_PEN_PX`] so cosmic-text's `i32` arithmetic
/// cannot overflow, and rounds `pen_y` to the nearest whole device pixel
/// rather than truncating toward zero (which biases every positive-y baseline
/// upward by up to 1 physical pixel).
pub(super) fn on_pixel_grid(glyph: &LayoutGlyph, offset: (f32, f32)) -> PhysicalGlyph {
    let pen_x = glyph.x + glyph.font_size * glyph.x_offset + offset.0;
    let pen_y = (glyph.y - glyph.font_size * glyph.y_offset + offset.1).round();
    let (cache_key, x, y) = CacheKey::new(
        glyph.font_id,
        glyph.glyph_id,
        glyph.font_size,
        (
            pen_x.clamp(-MAX_PEN_PX, MAX_PEN_PX),
            pen_y.clamp(-MAX_PEN_PX, MAX_PEN_PX),
        ),
        glyph.font_weight,
        glyph.cache_key_flags,
    );
    PhysicalGlyph { cache_key, x, y }
}

/// How a glyph placed on the pixel grid is drawn from the raster atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RasterPlacement {
    /// The raster the atlas keeps for the glyph, as its outline has it.
    pub(super) raster: CacheKey,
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
    /// The placement of `glyph`, which cosmic-text put on the grid at the
    /// size it is drawn, under `hinting`.
    ///
    /// Past [`MAX_RASTER_PX_PER_EM`] the raster is the glyph at that size, in
    /// no subpixel bin, so every larger size and every place between pixels
    /// draws from the same texels. Hinting follows the raster's size: it fits
    /// an outline to the grid of the pixels it is filled on.
    pub(super) fn on_grid(glyph: PhysicalGlyph, hinting: GlyphHinting) -> Self {
        let drawn_px_per_em = f32::from_bits(glyph.cache_key.font_size_bits);
        let mut placement = if drawn_px_per_em > MAX_RASTER_PX_PER_EM {
            Self {
                raster: CacheKey {
                    font_size_bits: MAX_RASTER_PX_PER_EM.to_bits(),
                    x_bin: SubpixelBin::Zero,
                    y_bin: SubpixelBin::Zero,
                    ..glyph.cache_key
                },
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
        placement.raster.flags |= hinting.cache_key_flags(placement.raster_px_per_em());
        placement
    }

    /// The size the raster is filled at, in device pixels per em.
    fn raster_px_per_em(&self) -> f32 {
        f32::from_bits(self.raster.font_size_bits)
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::atlas::GlyphLocation;
    use cosmic_text::{CacheKeyFlags, fontdb};

    /// A glyph as cosmic-text places it at `px_per_em` with its pen at `pen`.
    fn placed(px_per_em: f32, pen: (f32, f32)) -> PhysicalGlyph {
        let weight = fontdb::Weight::NORMAL;
        let (cache_key, x, y) = CacheKey::new(
            Default::default(),
            7,
            px_per_em,
            pen,
            weight,
            CacheKeyFlags::empty(),
        );
        PhysicalGlyph { cache_key, x, y }
    }

    fn atlas_glyph(left: i32, top: i32, width: u32, height: u32) -> AtlasGlyph {
        AtlasGlyph {
            location: GlyphLocation {
                x: 40,
                y: 80,
                width,
                height,
            },
            left,
            top,
        }
    }

    /// The glyphs of a shaped line of Inter.
    fn shaped_glyphs() -> Vec<LayoutGlyph> {
        let mut renderer = crate::text::TextRenderer::new();
        let buffer = renderer.create_buffer("fjord Wave", 17.5, 22.0);
        let glyphs: Vec<LayoutGlyph> = buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.to_vec())
            .collect();
        assert_eq!(glyphs.len(), 10);
        glyphs
    }

    /// Horizontally, the grid matches cosmic-text's quarter-pixel subpixel
    /// bins bit for bit; vertically, `pen_y` rounds to the nearest whole
    /// device pixel (keeping `y_bin == Zero` without cosmic-text's upward
    /// `.trunc()` bias).
    #[test]
    fn a_glyph_is_put_on_the_grid_with_rounded_baseline() {
        let offsets = [
            (0.0, 0.0),
            (10.3, 20.7),
            (-10.3, -20.7),
            (0.125, 0.875),
            (-0.125, -0.875),
            (-250.375, 3.625),
            (1e6 + 0.25, -1e6 - 0.5),
            (MAX_PEN_PX / 4.0, -MAX_PEN_PX / 4.0),
        ];
        for glyph in shaped_glyphs() {
            for offset in offsets {
                let ours = on_pixel_grid(&glyph, offset);
                let theirs = glyph.physical(offset, 1.0);
                let expected_y =
                    (glyph.y - glyph.font_size * glyph.y_offset + offset.1).round() as i32;
                assert_eq!(
                    (ours.cache_key, ours.x, ours.y),
                    (theirs.cache_key, theirs.x, expected_y),
                    "glyph {} at {offset:?}",
                    glyph.glyph_id
                );
                assert_eq!(ours.cache_key.y_bin, SubpixelBin::Zero);
            }
        }
    }

    /// Fractional baselines near the next pixel (e.g. 42.853 px at 2× Retina)
    /// round to 43 instead of truncating down to 42.
    #[test]
    fn baseline_y_rounds_to_nearest_device_pixel() {
        let glyph = &shaped_glyphs()[0];
        let placed = on_pixel_grid(glyph, (0.0, 42.853));
        assert_eq!(placed.y, 43);
        assert_eq!(placed.cache_key.y_bin, SubpixelBin::Zero);

        let low = on_pixel_grid(glyph, (0.0, 42.2));
        assert_eq!(low.y, 42);
    }

    #[test]
    fn a_pen_past_its_reach_is_held_at_it() {
        let far = [3e9, 1e30, f32::MAX, f32::INFINITY];
        for glyph in shaped_glyphs() {
            for distance in far {
                let held = on_pixel_grid(&glyph, (distance, -distance));
                assert_eq!((held.x, held.y), (i32::MAX, i32::MIN), "{distance}");
                let held = on_pixel_grid(&glyph, (-distance, distance));
                assert_eq!((held.x, held.y), (i32::MIN, i32::MAX), "{distance}");
            }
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

    /// The quad of an unstretched glyph is the whole-pixel sum the raster
    /// path has always drawn: nothing about text within the limit moves.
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
        assert_eq!(
            f32::from_bits(placement.raster.font_size_bits),
            MAX_RASTER_PX_PER_EM
        );
        assert_eq!(placement.stretch, 4.0);
        assert!(placement.is_stretched());
        // The quarter pixel cosmic-text put in the key's bin moves the quad.
        assert_eq!(placement.pen, [10.25, 20.0]);

        // Every length of the raster's placement is four times as long.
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

    /// A stretched glyph is the glyph at the limit, enlarged: at the limit's
    /// own size the two coincide, so text does not jump as it grows past it.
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

    /// Hinting fits an outline to the pixels it is filled on, so a stretched
    /// glyph is hinted as a glyph of the raster's size is.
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
                hinting.cache_key_flags(MAX_RASTER_PX_PER_EM),
                "{hinting:?}"
            );
            let small = RasterPlacement::on_grid(placed(12.0, (0.0, 0.0)), hinting);
            assert_eq!(
                small.raster.flags,
                hinting.cache_key_flags(12.0),
                "{hinting:?}"
            );
        }
    }

    #[test]
    fn a_quad_scales_its_lengths_and_keeps_its_texels() {
        let quad = RasterQuad {
            position: [10.0, -20.0],
            size: [30.0, 40.0],
            baseline: 36.0,
            uv: [1.0, 2.0, 31.0, 42.0],
        };
        assert_eq!(
            quad.scaled(0.5),
            RasterQuad {
                position: [5.0, -10.0],
                size: [15.0, 20.0],
                baseline: 18.0,
                uv: [1.0, 2.0, 31.0, 42.0],
            }
        );
    }
}
