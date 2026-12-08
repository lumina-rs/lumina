//! Turns a glyph's outline into the pixels the atlas keeps.

use cosmic_text::{CacheKeyFlags, FontSystem, SwashImage};
use swash::scale::image::Content;
use swash::scale::outline::Outline;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Command, Format, Mask, Origin, PathData, Scratch, Transform, Vector};

use super::atlas::GlyphKey;
use crate::math::glyph_dilation::{Contour, Segment, dilated, dilated_to_height};

/// The slant of an italic synthesized for a family that has none, the angle
/// cosmic-text shapes and measures such a run for.
const FAKE_ITALIC_DEGREES: f32 = 14.0;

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

    /// The pixels of the glyph `key` names, or `None` when its font is gone
    /// or holds nothing to draw for it.
    ///
    /// An outline is dilated by the key's distance, after its font's hinting
    /// and before the slant of a synthesized italic; one that was fitted to
    /// the grid keeps the height it was fitted to. An emoji, which has
    /// colours and no one outline to move, is drawn as its font has it.
    pub(super) fn image(
        &mut self,
        font_system: &mut FontSystem,
        key: GlyphKey,
    ) -> Option<SwashImage> {
        let glyph = key.glyph;
        let Some(font) = font_system.get_font(glyph.font_id, glyph.font_weight) else {
            tracing::warn!(font = ?glyph.font_id, "a shaped glyph names a font the font system no longer holds");
            return None;
        };
        let face = font.as_swash();

        let mut scaler = self
            .context
            .builder(face)
            .size(f32::from_bits(glyph.font_size_bits))
            .hint(!glyph.flags.contains(CacheKeyFlags::DISABLE_HINTING));
        let weight = swash::Tag::from_be_bytes(*b"wght");
        if let Some(axis) = face.variations().find_by_tag(weight) {
            let drawn = f32::from(glyph.font_weight.0).clamp(axis.min_value(), axis.max_value());
            scaler =
                scaler.normalized_coords(face.variations().normalized_coords([(weight, drawn)]));
        }
        let mut scaler = scaler.build();

        let (x, y) = (glyph.x_bin.as_float(), glyph.y_bin.as_float());
        let between_pixels = if glyph.flags.contains(CacheKeyFlags::PIXEL_FONT) {
            Vector::new(x.round(), y.round())
        } else {
            Vector::new(x, y)
        };
        let slant = glyph.flags.contains(CacheKeyFlags::FAKE_ITALIC).then(|| {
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
        .render(&mut scaler, glyph.glyph_id);
        if let Some(emoji) = emoji
            && emoji.placement.width > 0
            && emoji.placement.height > 0
        {
            return Some(emoji);
        }

        // Swash has no COLRv1 support (and Google Fonts serves Noto Color Emoji
        // as pure COLRv1 with zero v0 layers). Check the SFNT table directory
        // first so fonts without a COLR table pay ~zero cost.
        #[cfg(feature = "color-fonts")]
        if face.table(swash::Tag::from_be_bytes(*b"COLR")).is_some()
            && let Some(colr_glyph) = font_system
                .db()
                .with_face_data(glyph.font_id, |data, face_index| {
                    super::colr::rasterize_colr_glyph(
                        data,
                        face_index,
                        glyph.glyph_id,
                        f32::from_bits(glyph.font_size_bits),
                        glyph.flags.contains(CacheKeyFlags::FAKE_ITALIC),
                        [0, 0, 0, 255],
                    )
                })
                .flatten()
        {
            return Some(SwashImage {
                source: Source::ColorOutline(0),
                content: Content::Color,
                placement: swash::zeno::Placement {
                    left: colr_glyph.left,
                    top: colr_glyph.top,
                    width: colr_glyph.width,
                    height: colr_glyph.height,
                },
                data: colr_glyph.data,
            });
        }

        self.outline.clear();
        if !scaler.scale_outline_into(glyph.glyph_id, &mut self.outline) {
            return None;
        }
        let mut path: Vec<Command> = self.outline.path().commands().collect();
        if key.dilation() > 0.0 {
            let outline = contours(&path);
            let fitted = !glyph.flags.contains(CacheKeyFlags::DISABLE_HINTING);
            path = commands(&if fitted {
                dilated_to_height(&outline, key.dilation())
            } else {
                dilated(&outline, key.dilation())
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
        Some(SwashImage {
            source: Source::Outline,
            content: Content::Mask,
            placement,
            data,
        })
    }

    /// Whether `glyph_id` in `font_id` has a color representation (COLRv0,
    /// CBDT/sbix bitmap, or COLRv1 when `color-fonts` is enabled) so the SDF
    /// lane can route it to the color atlas instead of generating a monochrome
    /// outline SDF.
    #[cfg(feature = "text-sdf")]
    pub(super) fn is_color_glyph(
        &mut self,
        font_system: &mut FontSystem,
        font_id: cosmic_text::fontdb::ID,
        font_weight: cosmic_text::fontdb::Weight,
        glyph_id: u16,
    ) -> bool {
        let Some(font) = font_system.get_font(font_id, font_weight) else {
            return false;
        };
        let face = font.as_swash();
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
            && font_system
                .db()
                .with_face_data(font_id, |data, face_index| {
                    ttf_parser::Face::parse(data, face_index)
                        .ok()
                        .is_some_and(|f| f.is_color_glyph(ttf_parser::GlyphId(glyph_id)))
                })
                .unwrap_or(false)
        {
            return true;
        }
        false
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
    use cosmic_text::{CacheKey, fontdb};

    const INTER: &[u8] = include_bytes!("../../fonts/Inter-Regular.ttf");

    fn inter() -> (FontSystem, fontdb::ID) {
        let mut db = fontdb::Database::new();
        db.load_font_data(INTER.to_vec());
        let id = db.faces().next().expect("Inter has a face").id;
        (FontSystem::new_with_locale_and_db("en-US".into(), db), id)
    }

    fn key(
        fonts: &mut FontSystem,
        font: fontdb::ID,
        character: char,
        size: f32,
        between_pixels: (f32, f32),
        flags: CacheKeyFlags,
    ) -> CacheKey {
        let weight = fontdb::Weight::NORMAL;
        let glyph = fonts
            .get_font(font, weight)
            .expect("the font just loaded")
            .as_swash()
            .charmap()
            .map(character);
        CacheKey::new(font, glyph, size, between_pixels, weight, flags).0
    }

    const UNHINTED: CacheKeyFlags = CacheKeyFlags::DISABLE_HINTING;

    /// A glyph's coverage on a canvas whose pixel `(0, 0)` holds the pen:
    /// rows up from the baseline, columns right of the origin, both offset
    /// by `MARGIN`.
    const MARGIN: i32 = 16;
    const CANVAS: usize = 96;

    fn canvas(image: &SwashImage) -> Vec<[f32; CANVAS]> {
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

    fn ink(image: &SwashImage) -> f32 {
        image
            .data
            .iter()
            .map(|&texel| f32::from(texel) / 255.0)
            .sum()
    }

    #[test]
    fn an_undilated_glyph_is_the_one_cosmic_text_draws() {
        let (mut fonts, font) = inter();
        let mut rasterizer = GlyphRasterizer::new();
        let mut cosmic = cosmic_text::SwashCache::new();
        for flags in [CacheKeyFlags::empty(), UNHINTED, CacheKeyFlags::FAKE_ITALIC] {
            for (size, between_pixels) in
                [(13.0, (0.0, 0.0)), (16.0, (0.25, 0.0)), (40.0, (0.75, 0.5))]
            {
                for character in "Hamburgefonstiv.".chars() {
                    let glyph = key(&mut fonts, font, character, size, between_pixels, flags);
                    let ours = rasterizer
                        .image(&mut fonts, glyph.into())
                        .expect("Inter draws every letter");
                    let theirs = cosmic
                        .get_image_uncached(&mut fonts, glyph)
                        .expect("Inter draws every letter");
                    let placed = |image: &SwashImage| {
                        let placement = image.placement;
                        (
                            placement.left,
                            placement.top,
                            placement.width,
                            placement.height,
                        )
                    };
                    assert_eq!(placed(&ours), placed(&theirs), "{character} at {size}");
                    assert!(ours.data == theirs.data, "{character} at {size} {flags:?}");
                    assert_eq!(ours.content, theirs.content);
                }
            }
        }
    }

    /// Where the ink of a row or column of coverage starts and ends, read
    /// as an edge crossing its first and last pixels.
    fn span(coverage: &[f32]) -> [f32; 2] {
        let first = coverage.iter().position(|&c| c > 0.0).expect("ink");
        let last = coverage.iter().rposition(|&c| c > 0.0).expect("ink");
        [
            first as f32 + 1.0 - coverage[first],
            last as f32 + coverage[last],
        ]
    }

    #[test]
    fn a_dilated_stem_grows_by_the_distance_each_side_and_twice_it_upward() {
        let (mut fonts, font) = inter();
        let mut rasterizer = GlyphRasterizer::new();
        let glyph = key(&mut fonts, font, 'I', 40.0, (0.5, 0.5), UNHINTED);
        let distance = 0.25;
        let plain = canvas(&rasterizer.image(&mut fonts, glyph.into()).expect("I"));
        let thick = canvas(
            &rasterizer
                .image(&mut fonts, GlyphKey::new(glyph, distance))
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
        // Coverage is stored in 255 levels, so an edge reads to 1/255 px.
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(near(thick_left, left - distance), "{thick_left} {left}");
        assert!(near(thick_right, right + distance), "{thick_right} {right}");
        assert!(near(thick_bottom, bottom), "{thick_bottom} {bottom}");
        assert!(near(thick_top, top + 2.0 * distance), "{thick_top} {top}");
    }

    /// What Core Graphics added to these glyphs' ink when it smoothed them at
    /// 40 device pixels per em in black, where it moves outlines 0.2304 px.
    /// Moving an outline along its normals instead gives an `o` 13.5%.
    #[test]
    fn a_round_or_leaning_glyph_gains_what_core_graphics_gives_it() {
        let (mut fonts, font) = inter();
        let mut rasterizer = GlyphRasterizer::new();
        for (character, measured) in [
            ('I', 1.1415),
            ('H', 1.1349),
            ('o', 1.1691),
            ('x', 1.2116),
            ('s', 1.1913),
        ] {
            let glyph = key(&mut fonts, font, character, 40.0, (0.0, 0.0), UNHINTED);
            let plain = ink(&rasterizer
                .image(&mut fonts, glyph.into())
                .expect("a letter"));
            let thick = ink(&rasterizer
                .image(&mut fonts, GlyphKey::new(glyph, 0.2304))
                .expect("a letter"));
            let gain = thick / plain;
            assert!(
                (gain - measured).abs() < 0.005,
                "{character} gained {gain}, Core Graphics gave it {measured}"
            );
        }
    }

    /// The thicker shape holds the plain one: an edge that moved the wrong
    /// way, or two pieces of outline that cancelled where they crossed,
    /// would leave a pixel far lighter than it was. A curve is filled as a
    /// run of chords, cut differently once it has moved, which by itself
    /// takes up to four levels off a pixel of these glyphs; six are allowed.
    #[test]
    fn a_dilated_glyph_covers_all_its_plain_one_does() {
        let (mut fonts, font) = inter();
        let mut rasterizer = GlyphRasterizer::new();
        let letters = "ABCDEGKMOQRSWXZabcdefghijklmnopqrstuvwxyz0123456789&@%#$?!*+=/{}";
        let mut worst = (0.0, String::new());
        for flags in [CacheKeyFlags::empty(), UNHINTED, CacheKeyFlags::FAKE_ITALIC] {
            for (size, distance) in [(13.0, 0.075), (13.0, 0.2), (26.0, 0.297), (40.0, 0.297)] {
                for character in letters.chars() {
                    let glyph = key(&mut fonts, font, character, size, (0.0, 0.0), flags);
                    let plain =
                        canvas(&rasterizer.image(&mut fonts, glyph.into()).expect("a glyph"));
                    let thick = canvas(
                        &rasterizer
                            .image(&mut fonts, GlyphKey::new(glyph, distance))
                            .expect("a glyph"),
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
