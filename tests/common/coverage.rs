//! A glyph's coverage, read off renders of it rather than predicted.
//!
//! Text drawn in white on black stores its coverage at each pixel, and drawn
//! in black on white its complement. An sRGB target stores dark values finely
//! and light ones coarsely, so each pixel is read from the render that stores
//! it dark: either way the coverage is known to a fraction of a level.

use super::frame::Frame;

/// A coverage per pixel of one frame.
pub struct Coverage {
    pub on_black: Frame,
    pub on_white: Frame,
}

impl Coverage {
    /// The coverage two renders of one text store: in white on black, and in
    /// black on white.
    pub fn new(on_black: Frame, on_white: Frame) -> Self {
        assert_eq!(
            (on_black.width, on_black.height),
            (on_white.width, on_white.height),
            "both renders are of one frame"
        );
        Self { on_black, on_white }
    }

    /// The coverage at `(x, y)`; nothing is drawn off the frame.
    pub fn at(&self, x: i64, y: i64) -> f32 {
        let inside = (0..i64::from(self.on_black.width)).contains(&x)
            && (0..i64::from(self.on_black.height)).contains(&y);
        if !inside {
            return 0.0;
        }
        let (x, y) = (x as u32, y as u32);
        let lit = self.on_black.linear(x, y)[0];
        if lit < 0.5 {
            lit
        } else {
            1.0 - self.on_white.linear(x, y)[0]
        }
    }
}
