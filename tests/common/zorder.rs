//! A flat scene painted on the CPU, layer by layer in z order, to predict the
//! frame the flat path stores for it.
//!
//! A quad covers a pixel fully or not at all: its rectangle sits on whole
//! pixels, and a rounded corner's anti-aliased edge is left unpredicted. Text
//! covers what it stores drawn alone in white over black ([`mask`]), which is
//! its glyph coverage, since text blends its colour by coverage in linear
//! light. A coverage read back from 8 bits is off by up to half a level, so a
//! prediction that lays text over something holds to within two levels.

use super::frame::{Frame, over};
use lumina::TextOverflow;
use lumina::api::{Color, View};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::HeadlessContext;
use lumina::layout::PositionedText;
use lumina::math::normalize_corner_radii;
use lumina::math::sdf::sd_rounded_box;

/// The colour a layer lays over pixel `(x, y)` and the alpha it lays it at,
/// or `None` where the prediction cannot say.
type Paint<'a> = Box<dyn Fn(u32, u32) -> Option<([f32; 3], f32)> + 'a>;

/// One thing the scene paints, at its z.
pub struct Layer<'a> {
    z: f32,
    paint: Paint<'a>,
}

impl<'a> Layer<'a> {
    /// A quad over `rect` (`[x, y, width, height]` in whole pixels) with
    /// corners of `radius`, filled with `color`.
    pub fn quad(rect: [f32; 4], radius: f32, z: f32, color: Color) -> Self {
        Self::rounded(rect, [radius; 4], z, color)
    }

    /// A quad over `rect` (`[x, y, width, height]` in whole pixels) with
    /// corner `radii` (top-left, top-right, bottom-right, bottom-left),
    /// scaled down where they overlap as CSS scales them, filled with `color`.
    pub fn rounded(rect: [f32; 4], radii: [f32; 4], z: f32, color: Color) -> Self {
        assert!(
            rect.iter().all(|v| v.fract() == 0.0),
            "{rect:?}: a predicted quad sits on whole pixels"
        );
        let [x, y, width, height] = rect;
        let radii = normalize_corner_radii(radii, width, height);
        // A straight edge on whole pixels leaves every pixel centre half a
        // pixel or more from it; a curve's anti-aliasing reaches about a
        // pixel either side.
        let margin = if radii.iter().any(|&r| r > 0.0) {
            1.0
        } else {
            0.0
        };
        Self {
            z,
            paint: Box::new(move |px, py| {
                let p = [
                    px as f32 + 0.5 - (x + width / 2.0),
                    py as f32 + 0.5 - (y + height / 2.0),
                ];
                let d = sd_rounded_box(p, [width / 2.0, height / 2.0], radii);
                let coverage = if d < -margin {
                    1.0
                } else if d > margin {
                    0.0
                } else {
                    return None;
                };
                Some(([color.r, color.g, color.b], color.a * coverage))
            }),
        }
    }

    /// Text whose coverage `mask` holds, in the linear `color` it is queued
    /// with and with no paper stated: on this linear target it blends with
    /// the coverage `math::text_blend` gives for a paper assumed from its
    /// ink. Panics if the mask holds no ink: text that never drew would make
    /// every prediction about it vacuous.
    pub fn text(mask: &'a Frame, z: f32, color: [f32; 4]) -> Self {
        let full = mask
            .coordinates()
            .filter(|&(x, y)| mask.at(x, y)[0] == 255)
            .count();
        assert!(
            full > 20,
            "the text's mask holds {full} fully covered pixels: it never drew"
        );
        Self {
            z,
            paint: Box::new(move |x, y| {
                let ink = [color[0], color[1], color[2]];
                let coverage = f32::from(mask.at(x, y)[0]) / 255.0;
                let blended =
                    lumina::math::text_blend::blended_coverage(color[3] * coverage, ink, None);
                Some((ink, blended))
            }),
        }
    }

    /// What `frame` stores, laid opaquely over everything below `z`: content
    /// rendered on its own, as it should lie under what the scene adds.
    pub fn image(frame: &'a Frame, z: f32) -> Self {
        Self {
            z,
            paint: Box::new(move |x, y| Some((frame.linear(x, y), 1.0))),
        }
    }
}

/// A filled rectangle on whole pixels: drawn as a quad, predicted as a layer.
#[derive(Clone, Copy)]
pub struct Fill {
    pub rect: [f32; 4],
    pub radius: f32,
    pub z: f32,
    pub color: Color,
}

impl Fill {
    pub fn instance(self) -> QuadInstance {
        let [x, y, width, height] = self.rect;
        QuadInstance::new()
            .at(x, y)
            .z(self.z)
            .size(width, height)
            .color(self.color)
            .corner_radius(self.radius)
    }

    pub fn layer<'a>(self) -> Layer<'a> {
        Layer::quad(self.rect, self.radius, self.z, self.color)
    }
}

/// Layers over a background colour, in the order the flat path paints them.
pub struct Scene<'a> {
    background: [f32; 3],
    layers: Vec<Layer<'a>>,
}

impl<'a> Scene<'a> {
    /// Paints `layers` over the linear `background` by ascending z. The sort
    /// is stable, as the flat path's is: at equal z, earlier layers paint
    /// first, so list quads before text, which wins its ties.
    pub fn new(background: [f32; 3], mut layers: Vec<Layer<'a>>) -> Self {
        layers.sort_by(|a, b| a.z.total_cmp(&b.z));
        Self { background, layers }
    }

    /// The linear colour the scene paints at `(x, y)`, or `None` if a layer
    /// there has an edge the prediction leaves out.
    pub fn at(&self, x: u32, y: u32) -> Option<[f32; 3]> {
        self.layers
            .iter()
            .try_fold(self.background, |under, layer| {
                let (color, alpha) = (layer.paint)(x, y)?;
                Some(over(under, color, alpha))
            })
    }
}

/// `text` in white on black, drawn alone above a black quad (so a frame with
/// quads, the common case), read back: its coverage of each pixel, as the
/// byte stored. With its paper stated, white on black stores the blend of
/// the encoded values, which is the coverage itself.
pub fn mask(ctx: &mut HeadlessContext, text: &PositionedText) -> Frame {
    let (width, height) = ctx.dimensions();
    let white = PositionedText {
        color: [1.0; 4],
        paper: Some([0.0; 3]),
        z_index: 1.0,
        vibrant: None,
        ..text.clone()
    };
    let backing = QuadInstance::new()
        .size(width as f32, height as f32)
        .color(Color::BLACK);
    ctx.compositor_mut().queue_positioned_text(vec![white]);
    ctx.render(&[backing], wgpu::Color::BLACK)
        .expect("mask renders");
    Frame::new(ctx.read_pixels().expect("read mask"), width, height)
}

/// One line of unstyled text in the box `[x, y, width, height]`, its lines
/// 1.2 times its size apart.
pub fn label(
    text: &str,
    rect: [f32; 4],
    font_size: f32,
    z: f32,
    color: [f32; 4],
) -> PositionedText {
    let [x, y, width, height] = rect;
    PositionedText {
        view_id: View::new().id(),
        text: text.to_string(),
        spans: Vec::new(),
        x,
        y,
        z_index: z,
        width,
        height,
        font_size,
        line_height: font_size * 1.2,
        color,
        paper: None,
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        rotation: 0.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }
}
