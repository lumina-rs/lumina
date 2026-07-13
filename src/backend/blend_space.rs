//! The color space compositing and filter arithmetic operate in.
//!
//! Lumina works in linear light by default: hardware blending through sRGB
//! texture views decodes and re-encodes around every operation, so blurs,
//! shadows, and alpha compositing mix physical light. Browsers instead
//! composite SDR content and run most filters on gamma-encoded values, which
//! reads darker at blended edges — CSS ports only match pixel-for-pixel in
//! that space.
//!
//! [`BlendSpace`] names the two regimes. It is the compositing/filter
//! counterpart of [`ColorSpace`](crate::backend::gradients::ColorSpace),
//! which selects *interpolation* spaces (and includes Oklab — meaningful for
//! mixing two colors, meaningless for blending or convolving pixels).

/// Where alpha compositing and filter arithmetic happen.
///
/// Mirrors SVG `color-interpolation-filters: linearRGB | sRGB`, extended to
/// blending. Selected per operation: backdrop blur via
/// [`BackdropConfig::filter_space`](crate::compositor::BackdropConfig::filter_space),
/// layer filters via
/// [`FilterChain::filter_space`](crate::api::FilterChain::filter_space).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum BlendSpace {
    /// Operate on linear-light values (the default).
    ///
    /// Physically correct: blurs average light instead of encoded bytes, so
    /// bright-dark boundaries soften without the dark fringe gamma-space
    /// convolution produces. Consistent with HDR rendering.
    #[default]
    Linear = 0,

    /// Operate on gamma-encoded sRGB values, as browsers composite SDR
    /// content and run CSS filters.
    ///
    /// Use for pixel parity with verbatim CSS ports. The characteristic cost
    /// is the dark fringe where blurs cross bright-dark edges — that fringe
    /// *is* the browser rendering, not a bug in this mode.
    Srgb = 1,
}

impl BlendSpace {
    /// Whether operations should run on linear-light values.
    ///
    /// The render internals thread this as a plain flag; the enum exists so
    /// the public API names the semantics rather than a bool.
    #[inline]
    pub const fn is_linear(self) -> bool {
        matches!(self, Self::Linear)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_linear() {
        assert_eq!(BlendSpace::default(), BlendSpace::Linear);
        assert!(BlendSpace::Linear.is_linear());
        assert!(!BlendSpace::Srgb.is_linear());
    }
}
