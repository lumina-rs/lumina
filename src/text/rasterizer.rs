//! Turns a glyph's outline into the pixels the atlas keeps.

use swash::scale::image::{Content, Image as SwashImage};
use swash::scale::outline::Outline;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Command, Format, Mask, Origin, PathData, Scratch, Transform, Vector};

use super::atlas::{GlyphKey, GlyphKeyFlags, GlyphPlacement};
use crate::math::glyph_dilation::{Contour, Segment, dilated, dilated_to_height};

/// The slant of an italic synthesized for a family that has none.
const FAKE_ITALIC_DEGREES: f32 = 14.0;

/// Content kind of a rasterized glyph image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RasterContent {
    Mask,
    ColorPremulSrgb,
    ColorStraightSrgb,
    SubpixelMask,
}

/// Output of rasterizing a single glyph for upload into a glyph atlas.
pub(super) struct RasterizedGlyph {
    pub(super) content: RasterContent,
    pub(super) placement: GlyphPlacement,
    pub(super) data: Vec<u8>,
}

/// Rasterizes glyphs, each as its [`GlyphKey`] describes it. It keeps no
/// pixels: the atlas is where a glyph's are held.
pub(super) struct GlyphRasterizer {
    context: ScaleContext,
    /// The outline being drawn and the memory filling it takes, kept from
    /// one glyph to the next.
    outline: Outline,
    scratch: Scratch,
}

impl GlyphRasterizer {
    pub(super) fn new() -> Self {
        Self {
            context: ScaleContext::new(),
            outline: Outline::new(),
            scratch: Scratch::new(),
        }
    }

    /// The pixels of the glyph `key` names, or `None` when the face cannot be
    /// parsed or holds nothing to draw for it.
    ///
    /// An outline is dilated by the key's distance, after its font's hinting
    /// and before the slant of a synthesized italic; one that was fitted to
    /// the grid keeps the height it was fitted to. An emoji, which has
    /// colours and no one outline to move, is drawn as its font has it.
    pub(super) fn rasterize(
        &mut self,
        font_data: &[u8],
        face_index: u32,
        normalized_coords: &[i16],
        key: GlyphKey,
    ) -> Option<RasterizedGlyph> {
        let face = swash::FontRef::from_index(font_data, face_index as usize)?;

        let mut scaler = self
            .context
            .builder(face)
            .size(key.font_size_px())
            .hint(!key.flags.contains(GlyphKeyFlags::DISABLE_HINTING));
        if !normalized_coords.is_empty() {
            scaler = scaler.normalized_coords(normalized_coords);
        }
        let mut scaler = scaler.build();

        let between_pixels = Vector::new(key.x_bin.as_float(), key.y_bin.as_float());
        let slant = key.flags.contains(GlyphKeyFlags::FAKE_ITALIC).then(|| {
            Transform::skew(
                Angle::from_degrees(FAKE_ITALIC_DEGREES),
                Angle::from_degrees(0.0),
            )
        });

        let emoji = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
        ])
        .format(Format::Alpha)
        .offset(between_pixels)
        .transform(slant)
        .render(&mut scaler, key.glyph_id);
        if let Some(emoji) = emoji
            && emoji.placement.width > 0
            && emoji.placement.height > 0
        {
            return Some(from_swash_image(emoji));
        }

        // Swash has no COLRv1 support (and Google Fonts serves Noto Color Emoji
        // as pure COLRv1 with zero v0 layers). Check the SFNT table directory
        // first so fonts without a COLR table pay ~zero cost.
        #[cfg(feature = "color-fonts")]
        if face.table(swash::Tag::from_be_bytes(*b"COLR")).is_some()
            && let Some(colr_glyph) = super::colr::rasterize_colr_glyph(
                font_data,
                face_index,
                key.glyph_id,
                key.font_size_px(),
                key.flags.contains(GlyphKeyFlags::FAKE_ITALIC),
                [0, 0, 0, 255],
            )
        {
            return Some(RasterizedGlyph {
                content: RasterContent::ColorPremulSrgb,
                placement: GlyphPlacement::new(
                    colr_glyph.left,
                    colr_glyph.top,
                    colr_glyph.width,
                    colr_glyph.height,
                ),
                data: colr_glyph.data,
            });
        }

        self.outline.clear();
        if !scaler.scale_outline_into(key.glyph_id, &mut self.outline) {
            return None;
        }
        let mut path: Vec<Command> = self.outline.path().commands().collect();
        let mut dilation = key.dilation();
        if key.flags.contains(GlyphKeyFlags::FAKE_BOLD) {
            dilation += (key.font_size_px() * 0.02).max(0.25);
        }
        if dilation > 0.0 {
            let outline = contours(&path);
            let fitted = !key.flags.contains(GlyphKeyFlags::DISABLE_HINTING);
            path = commands(&if fitted {
                dilated_to_height(&outline, dilation)
            } else {
                dilated(&outline, dilation)
            });
        }
        if let Some(slant) = slant {
            for command in &mut path {
                *command = command.transform(&slant);
            }
        }
        // The mask places its rows above the baseline only once it knows its
        // height, which sizing the buffer through `inspect` makes it work out.
        let mut data = Vec::new();
        let placement = Mask::with_scratch(&path[..], &mut self.scratch)
            .format(Format::Alpha)
            .origin(Origin::BottomLeft)
            .offset(between_pixels)
            .render_offset(between_pixels)
            .inspect(|format, width, height| data.resize(format.buffer_size(width, height), 0))
            .render_into(&mut data, None);
        Some(RasterizedGlyph {
            content: RasterContent::Mask,
            placement: GlyphPlacement::new(
                placement.left,
                placement.top,
                placement.width,
                placement.height,
            ),
            data,
        })
    }

    /// Whether `glyph_id` in the font face has a color representation (COLRv0,
    /// CBDT/sbix bitmap, or COLRv1 when `color-fonts` is enabled) so the SDF
    /// lane can route it to the color atlas instead of generating a monochrome
    /// outline SDF.
    #[cfg(feature = "text-sdf")]
    pub(super) fn is_color_glyph(
        &mut self,
        font_data: &[u8],
        face_index: u32,
        glyph_id: u16,
    ) -> bool {
        let Some(face) = swash::FontRef::from_index(font_data, face_index as usize) else {
            return false;
        };
        let mut scaler = self.context.builder(face).size(32.0).hint(false).build();
        if scaler.has_color_outlines()
            && Render::new(&[Source::ColorOutline(0)])
                .render(&mut scaler, glyph_id)
                .is_some_and(|img| img.placement.width > 0 && img.placement.height > 0)
        {
            return true;
        }
        if scaler.has_color_bitmaps()
            && Render::new(&[Source::ColorBitmap(StrikeWith::BestFit)])
                .render(&mut scaler, glyph_id)
                .is_some_and(|img| img.placement.width > 0 && img.placement.height > 0)
        {
            return true;
        }
        #[cfg(feature = "color-fonts")]
        if face.table(swash::Tag::from_be_bytes(*b"COLR")).is_some()
            && super::colr::is_color_glyph(font_data, face_index, glyph_id)
        {
            return true;
        }
        false
    }
}

fn from_swash_image(image: SwashImage) -> RasterizedGlyph {
    let content = match image.content {
        Content::Mask => RasterContent::Mask,
        Content::SubpixelMask => RasterContent::SubpixelMask,
        Content::Color => match image.source {
            Source::ColorOutline(_) => RasterContent::ColorPremulSrgb,
            _ => RasterContent::ColorStraightSrgb,
        },
    };
    RasterizedGlyph {
        content,
        placement: GlyphPlacement::new(
            image.placement.left,
            image.placement.top,
            image.placement.width,
            image.placement.height,
        ),
        data: image.data,
    }
}

/// Converts a rasterized glyph to one coverage byte per pixel for the mask atlas.
pub(super) fn coverage(image: RasterizedGlyph) -> Vec<u8> {
    match image.content {
        RasterContent::Mask => image.data,
        RasterContent::ColorPremulSrgb | RasterContent::ColorStraightSrgb => {
            let (pixels, _) = image.data.as_chunks::<4>();
            pixels.iter().map(|&[_, _, _, a]| a).collect()
        }
        RasterContent::SubpixelMask => {
            let (pixels, _) = image.data.as_chunks::<3>();
            pixels
                .iter()
                .map(|&[r, g, b]| ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8)
                .collect()
        }
    }
}

/// The closed contours of a path.
fn contours(path: &[Command]) -> Vec<Contour> {
    let point = |vector: Vector| [vector.x, vector.y];
    let mut contours: Vec<Contour> = Vec::new();
    for command in path {
        let segment = match *command {
            Command::MoveTo(start) => {
                contours.push(Contour {
                    start: point(start),
                    segments: Vec::new(),
                });
                continue;
            }
            Command::LineTo(end) => Segment::Line(point(end)),
            Command::QuadTo(control, end) => Segment::Quad(point(control), point(end)),
            Command::CurveTo(first, second, end) => {
                Segment::Cubic(point(first), point(second), point(end))
            }
            Command::Close => continue,
        };
        if let Some(contour) = contours.last_mut() {
            contour.segments.push(segment);
        }
    }
    contours
}

/// The path that draws `contours`, each closed.
fn commands(contours: &[Contour]) -> Vec<Command> {
    let vector = |[x, y]: [f32; 2]| Vector::new(x, y);
    let mut path = Vec::new();
    for contour in contours {
        path.push(Command::MoveTo(vector(contour.start)));
        path.extend(contour.segments.iter().map(|segment| match *segment {
            Segment::Line(end) => Command::LineTo(vector(end)),
            Segment::Quad(control, end) => Command::QuadTo(vector(control), vector(end)),
            Segment::Cubic(first, second, end) => {
                Command::CurveTo(vector(first), vector(second), vector(end))
            }
        }));
        path.push(Command::Close);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::atlas::{FontId, SubpixelBin};

    const INTER: &[u8] = include_bytes!("../../fonts/Inter-Regular.woff2");

    fn inter_bytes() -> Vec<u8> {
        wuff::decompress_woff2(INTER).expect("bundled Inter WOFF2 must decode")
    }

    fn key(
        font_bytes: &[u8],
        character: char,
        size: f32,
        between_pixels: (f32, f32),
        flags: GlyphKeyFlags,
    ) -> GlyphKey {
        let face = swash::FontRef::from_index(font_bytes, 0).expect("Inter face");
        let glyph = face.charmap().map(character);
        let (_, x_bin) = SubpixelBin::quantize(between_pixels.0);
        let (_, y_bin) = SubpixelBin::quantize(between_pixels.1);
        GlyphKey::new_raster(FontId::dummy(), glyph, size, x_bin, y_bin, flags, 0)
    }

    const UNHINTED: GlyphKeyFlags = GlyphKeyFlags::DISABLE_HINTING;
    const MARGIN: i32 = 16;
    const CANVAS: usize = 96;

    fn canvas(image: &RasterizedGlyph) -> Vec<[f32; CANVAS]> {
        let mut rows = vec![[0.0; CANVAS]; CANVAS];
        let placement = image.placement;
        for y in 0..placement.height as i32 {
            for x in 0..placement.width as i32 {
                let row = (placement.top - 1 - y + MARGIN) as usize;
                let column = (placement.left + x + MARGIN) as usize;
                let texel = image.data[(y * placement.width as i32 + x) as usize];
                rows[row][column] = f32::from(texel) / 255.0;
            }
        }
        rows
    }

    fn ink(image: &RasterizedGlyph) -> f32 {
        image
            .data
            .iter()
            .map(|&texel| f32::from(texel) / 255.0)
            .sum()
    }

    fn span(coverage: &[f32]) -> [f32; 2] {
        let first = coverage.iter().position(|&c| c > 0.0).expect("ink");
        let last = coverage.iter().rposition(|&c| c > 0.0).expect("ink");
        [
            first as f32 + 1.0 - coverage[first],
            last as f32 + coverage[last],
        ]
    }

    #[test]
    fn coverage_is_one_byte_per_pixel() {
        let make = |content, data: Vec<u8>| RasterizedGlyph {
            content,
            placement: GlyphPlacement::default(),
            data,
        };
        assert_eq!(coverage(make(RasterContent::Mask, vec![7, 200])), [7, 200]);
        assert_eq!(
            coverage(make(
                RasterContent::ColorPremulSrgb,
                vec![1, 2, 3, 40, 5, 6, 7, 80]
            )),
            [40, 80]
        );
        assert_eq!(
            coverage(make(
                RasterContent::SubpixelMask,
                vec![30, 60, 90, 255, 255, 255]
            )),
            [60, 255]
        );
    }

    #[test]
    fn a_dilated_stem_grows_by_the_distance_each_side_and_twice_it_upward() {
        let bytes = inter_bytes();
        let mut rasterizer = GlyphRasterizer::new();
        let glyph = key(&bytes, 'I', 40.0, (0.5, 0.5), UNHINTED);
        let distance = 0.25;
        let plain = canvas(&rasterizer.rasterize(&bytes, 0, &[], glyph).expect("I"));
        let thick = canvas(
            &rasterizer
                .rasterize(&bytes, 0, &[], glyph.with_dilation(distance))
                .expect("I"),
        );
        let middle_row = MARGIN as usize + 14;
        let column = |rows: &[[f32; CANVAS]]| {
            let [left, right] = span(&rows[middle_row]);
            let through = ((left + right) / 2.0) as usize;
            rows.iter().map(|row| row[through]).collect::<Vec<f32>>()
        };
        let ([left, right], [bottom, top]) = (span(&plain[middle_row]), span(&column(&plain)));
        let ([thick_left, thick_right], [thick_bottom, thick_top]) =
            (span(&thick[middle_row]), span(&column(&thick)));
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(near(thick_left, left - distance), "{thick_left} {left}");
        assert!(near(thick_right, right + distance), "{thick_right} {right}");
        assert!(near(thick_bottom, bottom), "{thick_bottom} {bottom}");
        assert!(near(thick_top, top + 2.0 * distance), "{thick_top} {top}");
    }

    #[test]
    fn a_round_or_leaning_glyph_gains_what_core_graphics_gives_it() {
        let bytes = inter_bytes();
        let mut rasterizer = GlyphRasterizer::new();
        for (character, measured) in [
            ('I', 1.1415),
            ('H', 1.1349),
            ('o', 1.1691),
            ('x', 1.2116),
            ('s', 1.1913),
        ] {
            let glyph = key(&bytes, character, 40.0, (0.0, 0.0), UNHINTED);
            let plain = ink(&rasterizer.rasterize(&bytes, 0, &[], glyph).expect("letter"));
            let thick = ink(&rasterizer
                .rasterize(&bytes, 0, &[], glyph.with_dilation(0.2304))
                .expect("letter"));
            let gain = thick / plain;
            assert!(
                (gain - measured).abs() < 0.005,
                "{character} gained {gain}, Core Graphics gave it {measured}"
            );
        }
    }

    #[test]
    fn a_dilated_glyph_covers_all_its_plain_one_does() {
        let bytes = inter_bytes();
        let mut rasterizer = GlyphRasterizer::new();
        let letters = "ABCDEGKMOQRSWXZabcdefghijklmnopqrstuvwxyz0123456789&@%#$?!*+=/{}";
        let mut worst = (0.0, String::new());
        for flags in [GlyphKeyFlags::EMPTY, UNHINTED, GlyphKeyFlags::FAKE_ITALIC] {
            for (size, distance) in [(13.0, 0.075), (13.0, 0.2), (26.0, 0.297), (40.0, 0.297)] {
                for character in letters.chars() {
                    let glyph = key(&bytes, character, size, (0.0, 0.0), flags);
                    let plain =
                        canvas(&rasterizer.rasterize(&bytes, 0, &[], glyph).expect("glyph"));
                    let thick = canvas(
                        &rasterizer
                            .rasterize(&bytes, 0, &[], glyph.with_dilation(distance))
                            .expect("glyph"),
                    );
                    for (row, (plain, thick)) in plain.iter().zip(&thick).enumerate() {
                        for (column, (plain, thick)) in plain.iter().zip(thick).enumerate() {
                            if plain - thick > worst.0 {
                                worst = (
                                    plain - thick,
                                    format!(
                                        "{character} at {size} by {distance} {flags:?}: \
                                         ({column}, {row}) fell from {plain} to {thick}"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(worst.0 <= 6.0 / 255.0, "{}", worst.1);
    }
}
