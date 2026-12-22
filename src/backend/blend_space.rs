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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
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
        if format.has_srgb_suffix() {
            return Self::Linear;
        }
        match format {
            F::Rgba16Float | F::Rgba32Float | F::Rg11b10Ufloat | F::Rgb10a2Unorm => Self::Linear,
            _ => Self::Srgb,
        }
    }

    /// The raw `wgpu` clear value that displays as the given **linear-light**
    /// color under this blend space.
    ///
    /// Render-pass clears write component values into the target verbatim: an
    /// sRGB-view target encodes on store, so linear values pass through
    /// unchanged, while a gamma (`Srgb` blend space) target stores raw bytes —
    /// the components must be gamma-encoded here or dark clears crush toward
    /// black (linear 0.005 stores as byte ~1 instead of the intended ~20).
    /// Alpha is coverage, not light, and passes through in both spaces.
    pub fn clear_color(&self, linear: wgpu::Color) -> wgpu::Color {
        match self {
            Self::Linear => linear,
            Self::Srgb => {
                let encode = |l: f64| {
                    if l <= 0.003_130_8 {
                        12.92 * l
                    } else {
                        1.055 * l.powf(1.0 / 2.4) - 0.055
                    }
                };
                wgpu::Color {
                    r: encode(linear.r),
                    g: encode(linear.g),
                    b: encode(linear.b),
                    a: linear.a,
                }
            }
        }
    }

    /// Like [`clear_color`](Self::clear_color), premultiplying RGB by alpha in
    /// the target's blend space for transparent surfaces.
    ///
    /// Every compositor pass uses straight-alpha fragment outputs with
    /// `BlendState::ALPHA_BLENDING` (which produces exact premultiplied results
    /// when the destination already holds premultiplied color). Premultiplying
    /// the clear maintains that invariant for translucent clears (`0 < a < 1`)
    /// while remaining identical to [`clear_color`](Self::clear_color) for
    /// opaque (`a = 1`) and fully transparent (`a = 0`) clears.
    pub fn clear_color_premultiplied(&self, linear: wgpu::Color) -> wgpu::Color {
        let a = linear.a.clamp(0.0, 1.0);
        let encoded = self.clear_color(wgpu::Color { a, ..linear });
        wgpu::Color {
            r: encoded.r * a,
            g: encoded.g * a,
            b: encoded.b * a,
            a,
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
    fn clear_color_encodes_only_under_gamma() {
        let dark = wgpu::Color {
            r: 0.005,
            g: 0.008,
            b: 0.02,
            a: 1.0,
        };
        // Linear pipeline: hardware encodes on store, pass through.
        assert_eq!(BlendSpace::Linear.clear_color(dark).r, 0.005);

        // Gamma pipeline: dark values must land at their encoded bytes, not
        // crush to ~1/255 (the Solstice-background-goes-black failure mode).
        let encoded = BlendSpace::Srgb.clear_color(dark);
        assert!((encoded.r - 0.0611).abs() < 0.002, "got {}", encoded.r);
        assert!(encoded.b > 0.14 && encoded.b < 0.17, "got {}", encoded.b);
        assert_eq!(encoded.a, 1.0);

        // Endpoints stay at the endpoints (within byte quantization).
        let white = BlendSpace::Srgb.clear_color(wgpu::Color::WHITE).r;
        assert!((white - 1.0).abs() < 1e-9, "got {white}");
        assert_eq!(BlendSpace::Srgb.clear_color(wgpu::Color::BLACK).r, 0.0);
    }

    #[test]
    fn clear_color_premultiplied_scales_rgb_in_target_blend_space() {
        let half_white = wgpu::Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.5,
        };
        let lin = BlendSpace::Linear.clear_color_premultiplied(half_white);
        assert!((lin.r - 0.5).abs() < 1e-6);
        assert!((lin.a - 0.5).abs() < 1e-6);

        // Linear 0.214 encodes to sRGB ~0.500; premultiplied by 0.5 -> ~0.250.
        let mid_grey = wgpu::Color {
            r: 0.21404114,
            g: 0.21404114,
            b: 0.21404114,
            a: 0.5,
        };
        let srgb = BlendSpace::Srgb.clear_color_premultiplied(mid_grey);
        assert!((srgb.r - 0.25).abs() < 0.002, "got {}", srgb.r);
        assert!((srgb.a - 0.5).abs() < 1e-6);

        // Alpha 0.0 zeros RGB; alpha 1.0 matches clear_color verbatim.
        let zero = BlendSpace::Linear.clear_color_premultiplied(wgpu::Color {
            r: 0.8,
            g: 0.4,
            b: 0.2,
            a: 0.0,
        });
        assert_eq!((zero.r, zero.g, zero.b, zero.a), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(
            BlendSpace::Srgb.clear_color_premultiplied(wgpu::Color::WHITE),
            BlendSpace::Srgb.clear_color(wgpu::Color::WHITE)
        );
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
