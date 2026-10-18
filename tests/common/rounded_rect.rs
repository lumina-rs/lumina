//! A rounded rectangle on whole pixels: the quad that draws it, the layer
//! that predicts it (`zorder`), its distance field and its area.

use super::zorder::Layer;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::math::normalize_corner_radii;
use lumina::math::sdf::sd_rounded_box;
use std::f32::consts::FRAC_PI_4;

#[derive(Debug, Clone, Copy)]
pub struct RoundedRect {
    /// `[x, y, width, height]`, in whole pixels
    pub rect: [f32; 4],
    /// Top-left, top-right, bottom-right, bottom-left, as given to the quad
    pub radii: [f32; 4],
}

impl RoundedRect {
    pub const fn new(rect: [f32; 4], radii: [f32; 4]) -> Self {
        Self { rect, radii }
    }

    pub const fn uniform(rect: [f32; 4], radius: f32) -> Self {
        Self::new(rect, [radius; 4])
    }

    /// The radii the shape is drawn with: scaled down where they overlap, as
    /// CSS scales them.
    pub fn drawn_radii(self) -> [f32; 4] {
        let [_, _, width, height] = self.rect;
        normalize_corner_radii(self.radii, width, height)
    }

    pub fn instance(self, color: Color) -> QuadInstance {
        let [x, y, width, height] = self.rect;
        QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(color)
            .corner_radii(self.radii)
    }

    pub fn layer<'a>(self, z: f32, color: Color) -> Layer<'a> {
        Layer::rounded(self.rect, self.radii, z, color)
    }

    /// Signed distance from pixel `(x, y)`'s centre to the edge, negative
    /// inside.
    pub fn distance(self, x: u32, y: u32) -> f32 {
        let [left, top, width, height] = self.rect;
        let p = [
            x as f32 + 0.5 - (left + width / 2.0),
            y as f32 + 0.5 - (top + height / 2.0),
        ];
        sd_rounded_box(p, [width / 2.0, height / 2.0], self.drawn_radii())
    }

    /// The area it covers, in px²: the rect less, at each corner, the part of
    /// the radius's square outside its quarter circle. Drawn radii never
    /// overlap, so those parts are disjoint.
    pub fn area(self) -> f32 {
        let [_, _, width, height] = self.rect;
        let cut: f32 = self.drawn_radii().iter().map(|r| r * r).sum();
        width * height - (1.0 - FRAC_PI_4) * cut
    }

    /// How many full turns of arc its corners make: a quarter per rounded
    /// corner.
    pub fn turns(self) -> f32 {
        self.drawn_radii().iter().filter(|&&r| r > 0.0).count() as f32 / 4.0
    }
}
