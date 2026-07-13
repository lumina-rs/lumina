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

    /// The filter-space request to hand the filter pipelines, given the
    /// working textures' blend space.
    ///
    /// The pipelines' conversion variants assume *linear* samples (sRGB-format
    /// textures) and encode per tap when asked for `Srgb`. Under gamma
    /// compositing (`blend == Srgb`) the textures hold encoded bytes, so
    /// pass-through — the `Linear` request — already averages encoded values,
    /// which IS gamma filtering; a conversion there would double-encode.
    /// Under gamma compositing every filter therefore runs on encoded values
    /// regardless of its requested space — matching browsers, which run CSS
    /// filters in sRGB. (A chain's default `Linear` request is
    /// indistinguishable from an explicit one, so this clamps silently;
    /// linear-light filtering inside gamma compositing has no CSS analogue
    /// and no supported path in v1.)
    pub fn effective_filter_space(requested: Self, blend: Self) -> Self {
        if blend.is_linear() {
            requested
        } else {
            Self::Linear
        }
    }

    /// The blend space a render format implies — the single source of truth,
    /// derived rather than stored so configuration can never disagree with
    /// what the hardware actually does.
    ///
    /// - sRGB-suffixed formats decode/encode around every blend → `Linear`.
    /// - Float and HDR formats hold linear values by definition → `Linear`.
    /// - Raw 8-bit UNORM formats blend the stored (encoded) bytes → `Srgb`.
    pub fn of_format(format: wgpu::TextureFormat) -> Self {
        use wgpu::TextureFormat as F;
        if format.is_srgb() {
            return Self::Linear;
        }
        match format {
            F::Rgba16Float | F::Rgba32Float | F::Rg11b10Ufloat | F::Rgb10a2Unorm => Self::Linear,
            _ => Self::Srgb,
        }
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

    #[test]
    fn format_derivation_is_the_source_of_truth() {
        use wgpu::TextureFormat as F;
        // sRGB views: hardware decodes/encodes around blends.
        assert_eq!(BlendSpace::of_format(F::Rgba8UnormSrgb), BlendSpace::Linear);
        assert_eq!(BlendSpace::of_format(F::Bgra8UnormSrgb), BlendSpace::Linear);
        // HDR/float targets hold linear values by definition.
        assert_eq!(BlendSpace::of_format(F::Rgba16Float), BlendSpace::Linear);
        assert_eq!(BlendSpace::of_format(F::Rgb10a2Unorm), BlendSpace::Linear);
        // Raw UNORM targets blend the stored (encoded) bytes.
        assert_eq!(BlendSpace::of_format(F::Rgba8Unorm), BlendSpace::Srgb);
        assert_eq!(BlendSpace::of_format(F::Bgra8Unorm), BlendSpace::Srgb);
    }

    #[test]
    fn filter_requests_clamp_under_gamma_compositing() {
        use BlendSpace::{Linear, Srgb};
        // Linear compositing honors the request (4.3 behavior).
        assert_eq!(BlendSpace::effective_filter_space(Linear, Linear), Linear);
        assert_eq!(BlendSpace::effective_filter_space(Srgb, Linear), Srgb);
        // Gamma compositing: samples are already encoded — pass-through IS
        // gamma filtering; a conversion request would double-encode.
        assert_eq!(BlendSpace::effective_filter_space(Srgb, Srgb), Linear);
        assert_eq!(BlendSpace::effective_filter_space(Linear, Srgb), Linear);
    }
}
