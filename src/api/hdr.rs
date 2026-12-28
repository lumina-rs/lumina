//! HDR rendering configuration types.
//!
//! These types control how HDR content is tone-mapped for display.
//! Used with [`Renderer::set_hdr_config`](crate::backend::Renderer) to
//! configure the tone mapping pass.

/// Tone mapping operator for HDR to display conversion.
///
/// Controls how linear HDR values `[0, infinity)` are compressed to the
/// display's output range. The default is [`AcesFilmic`](Self::AcesFilmic).
///
/// # Examples
///
/// ```
/// use lumina::ToneMapOperator;
///
/// // Use the default (ACES Filmic)
/// let op = ToneMapOperator::default();
/// assert_eq!(op, ToneMapOperator::AcesFilmic);
///
/// // Switch to Reinhard for softer highlight rolloff
/// let op = ToneMapOperator::Reinhard;
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToneMapOperator {
    /// ACES Filmic — cinematic highlight rolloff with good saturation.
    ///
    /// Industry standard used by Unreal Engine, Unity, and Blender.
    /// Provides a pleasing S-curve that compresses highlights while
    /// maintaining rich midtone contrast.
    #[default]
    AcesFilmic,
    /// Reinhard (extended) — softer compression, preserves more highlight detail.
    ///
    /// Uses display peak luminance (`HdrConfig::max_nits`) to determine
    /// the white point. Good for previewing raw dynamic range.
    Reinhard,
    /// Passthrough — no tone mapping applied.
    ///
    /// Use this when outputting to an HDR display with PQ or scRGB
    /// encoding, where the display handles the mapping.
    Passthrough,
}

impl ToneMapOperator {
    /// Returns the GPU shader constant for this operator.
    #[inline]
    pub(crate) fn to_u32(self) -> u32 {
        match self {
            Self::AcesFilmic => 0,
            Self::Reinhard => 1,
            Self::Passthrough => 2,
        }
    }
}

/// How the display surface expects its pixels encoded.
///
/// Decided once when the surface is negotiated and reported by
/// [`Renderer::display_target`](crate::Renderer::display_target); the tonemap
/// pass encodes for it and screenshots decode from it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DisplayEncoding {
    /// Standard dynamic range: BT.709 primaries, the surface's sRGB view
    /// applies the transfer function. Values above 1.0 clip.
    #[default]
    Srgb,
    /// scRGB: linear BT.709 floats on an `Rgba16Float` surface, where 1.0 is
    /// SDR white and brighter values reach the display (Windows scRGB,
    /// macOS EDR, Vulkan's extended linear sRGB).
    ScRgbLinear,
    /// HDR10: BT.2020 primaries under the SMPTE ST 2084 perceptual quantizer
    /// on an `Rgb10a2Unorm` surface. The signal is absolute luminance, so
    /// [`DisplayTarget::sdr_white_nits`] decides how bright 1.0 is.
    Bt2100Pq,
    /// Wide-gamut standard dynamic range: Display P3 primaries, D65 white
    /// point, sRGB transfer function. Values outside the P3 `[0, 1]` cube clip.
    DisplayP3,
}

impl DisplayEncoding {
    /// Whether values above 1.0 can reach the display brighter than SDR white.
    #[inline]
    pub fn is_hdr(self) -> bool {
        matches!(self, Self::ScRgbLinear | Self::Bt2100Pq)
    }

    /// Whether this encoding covers a wider colour gamut than standard sRGB
    /// (Display P3, scRGB, or BT.2020 HDR10).
    #[inline]
    pub fn is_wide_gamut(self) -> bool {
        !matches!(self, Self::Srgb)
    }

    /// Returns the GPU shader constant for this encoding: `0` writes linear
    /// BT.709 (an sRGB view or scRGB surface interprets it), `1` PQ-encodes
    /// BT.2020 for HDR10, and `2` converts to clamped linear Display P3 (for
    /// an `*Srgb` view; see [`to_u32_for_format`](Self::to_u32_for_format)
    /// when targeting a non-sRGB Display P3 surface like `Rgb10a2Unorm`).
    #[inline]
    pub(crate) fn to_u32(self) -> u32 {
        match self {
            Self::Srgb | Self::ScRgbLinear => 0,
            Self::Bt2100Pq => 1,
            Self::DisplayP3 => 2,
        }
    }

    /// Shader constant specialized for `target_format`: Display P3 writes
    /// linear P3 to `*Srgb` views (`2`, hardware applies sRGB OETF) and
    /// sRGB-encoded P3 to non-sRGB views such as `Rgb10a2Unorm` (`3`).
    #[inline]
    pub(crate) fn to_u32_for_format(self, target_format: wgpu::TextureFormat) -> u32 {
        match self {
            Self::DisplayP3 if !target_format.has_srgb_suffix() => 3,
            other => other.to_u32(),
        }
    }

    /// The luminance a value of 1.0 denotes on this encoding when the OS
    /// reports nothing better: 80 nits, the SDR reference, for sRGB, Display
    /// P3, and scRGB; 203 nits, BT.2408's graphics white, for HDR10.
    #[inline]
    pub fn reference_white_nits(self) -> f32 {
        match self {
            Self::Srgb | Self::DisplayP3 | Self::ScRgbLinear => {
                crate::math::hdr_transfer::SDR_REFERENCE_WHITE_NITS
            }
            Self::Bt2100Pq => crate::math::hdr_transfer::HDR10_REFERENCE_WHITE_NITS,
        }
    }
}

/// The display the tonemap pass writes for: its encoding and where the
/// display puts SDR white.
///
/// `sdr_white_nits` anchors the scene's relative scale to absolute luminance.
/// A PQ surface needs it to encode at all; the Reinhard operator uses it to
/// turn [`HdrConfig::max_nits`] into a white point in scene units.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DisplayTarget {
    /// How the surface expects its pixels encoded.
    pub encoding: DisplayEncoding,
    /// Luminance the display shows a value of 1.0 at, in nits.
    pub sdr_white_nits: f32,
}

impl DisplayTarget {
    /// A target with the encoding's reference white.
    pub fn new(encoding: DisplayEncoding) -> Self {
        Self {
            encoding,
            sdr_white_nits: encoding.reference_white_nits(),
        }
    }

    /// A standard dynamic range target: sRGB at 80 nits.
    pub fn sdr() -> Self {
        Self::new(DisplayEncoding::Srgb)
    }

    /// Builds a display target by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this display target by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Whether values above 1.0 can reach the display brighter than SDR white.
    #[inline]
    pub fn is_hdr(&self) -> bool {
        self.encoding.is_hdr()
    }
}

impl Default for DisplayTarget {
    fn default() -> Self {
        Self::sdr()
    }
}

/// HDR rendering configuration.
///
/// Controls the tone mapping pass that converts the HDR compositor
/// intermediate to the display output. Set on the [`Renderer`](crate::Renderer)
/// via [`set_hdr_config`](crate::Renderer::set_hdr_config).
///
/// # Examples
///
/// ```
/// use lumina::{HdrConfig, ToneMapOperator};
///
/// // Default: ACES with no exposure adjustment
/// let config = HdrConfig::default();
///
/// // Brighten by 1 EV stop
/// let config = HdrConfig::build(|c| {
///     c.exposure_ev = 1.0;
/// });
///
/// // Use Reinhard with custom peak luminance
/// let config = HdrConfig::build(|c| {
///     c.operator = ToneMapOperator::Reinhard;
///     c.max_nits = 400.0;
/// });
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct HdrConfig {
    /// Tone mapping operator. Default: [`ToneMapOperator::AcesFilmic`].
    pub operator: ToneMapOperator,
    /// Exposure value adjustment in EV stops.
    ///
    /// Each +1.0 doubles brightness, each -1.0 halves it.
    /// Default: `0.0` (no change).
    pub exposure_ev: f32,
    /// Display peak luminance in nits.
    ///
    /// SDR reference white is 80 nits. Typical HDR displays range from
    /// 400 to 1000+ nits. This value affects the Reinhard operator's
    /// white point.
    ///
    /// Default: `80.0` (SDR).
    pub max_nits: f32,
}

impl Default for HdrConfig {
    fn default() -> Self {
        Self {
            operator: ToneMapOperator::default(),
            exposure_ev: 0.0,
            max_nits: 80.0,
        }
    }
}

impl HdrConfig {
    /// Builds an HDR configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this HDR configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_map_operator_default_is_aces() {
        assert_eq!(ToneMapOperator::default(), ToneMapOperator::AcesFilmic);
    }

    #[test]
    fn tone_map_operator_to_u32() {
        assert_eq!(ToneMapOperator::AcesFilmic.to_u32(), 0);
        assert_eq!(ToneMapOperator::Reinhard.to_u32(), 1);
        assert_eq!(ToneMapOperator::Passthrough.to_u32(), 2);
    }

    #[test]
    fn tone_map_operator_equality() {
        assert_eq!(ToneMapOperator::AcesFilmic, ToneMapOperator::AcesFilmic);
        assert_ne!(ToneMapOperator::AcesFilmic, ToneMapOperator::Reinhard);
        assert_ne!(ToneMapOperator::Reinhard, ToneMapOperator::Passthrough);
    }

    #[test]
    fn tone_map_operator_clone() {
        let op = ToneMapOperator::Reinhard;
        let cloned = op;
        assert_eq!(op, cloned);
    }

    #[test]
    fn tone_map_operator_debug() {
        let s = format!("{:?}", ToneMapOperator::AcesFilmic);
        assert_eq!(s, "AcesFilmic");
    }

    #[test]
    fn hdr_config_default() {
        let config = HdrConfig::default();
        assert_eq!(config.operator, ToneMapOperator::AcesFilmic);
        assert_eq!(config.exposure_ev, 0.0);
        assert_eq!(config.max_nits, 80.0);
    }

    #[test]
    fn hdr_config_custom() {
        let config = HdrConfig {
            operator: ToneMapOperator::Reinhard,
            exposure_ev: 2.0,
            max_nits: 1000.0,
        };
        assert_eq!(config.operator, ToneMapOperator::Reinhard);
        assert!((config.exposure_ev - 2.0).abs() < f32::EPSILON);
        assert!((config.max_nits - 1000.0).abs() < f32::EPSILON);
    }

    #[test]
    fn hdr_config_equality() {
        let a = HdrConfig::default();
        let b = HdrConfig::default();
        assert_eq!(a, b);
    }

    #[test]
    fn hdr_config_clone() {
        let config = HdrConfig {
            operator: ToneMapOperator::Passthrough,
            exposure_ev: -0.5,
            max_nits: 600.0,
        };
        let cloned = config;
        assert_eq!(config, cloned);
    }

    #[test]
    fn hdr_config_partial_override() {
        let config = HdrConfig {
            exposure_ev: 1.0,
            ..Default::default()
        };
        assert_eq!(config.operator, ToneMapOperator::AcesFilmic);
        assert!((config.exposure_ev - 1.0).abs() < f32::EPSILON);
        assert!((config.max_nits - 80.0).abs() < f32::EPSILON);
    }

    #[test]
    fn display_encoding_hdr_classification() {
        assert!(!DisplayEncoding::Srgb.is_hdr());
        assert!(!DisplayEncoding::DisplayP3.is_hdr());
        assert!(DisplayEncoding::ScRgbLinear.is_hdr());
        assert!(DisplayEncoding::Bt2100Pq.is_hdr());
        assert!(!DisplayEncoding::Srgb.is_wide_gamut());
        assert!(DisplayEncoding::DisplayP3.is_wide_gamut());
        assert!(DisplayEncoding::ScRgbLinear.is_wide_gamut());
        assert!(DisplayEncoding::Bt2100Pq.is_wide_gamut());
        assert_eq!(DisplayEncoding::default(), DisplayEncoding::Srgb);
    }

    #[test]
    fn display_encoding_shader_constants() {
        assert_eq!(DisplayEncoding::Srgb.to_u32(), 0);
        assert_eq!(DisplayEncoding::ScRgbLinear.to_u32(), 0);
        assert_eq!(DisplayEncoding::Bt2100Pq.to_u32(), 1);
        assert_eq!(DisplayEncoding::DisplayP3.to_u32(), 2);
        assert_eq!(
            DisplayEncoding::DisplayP3.to_u32_for_format(wgpu::TextureFormat::Bgra8UnormSrgb),
            2
        );
        assert_eq!(
            DisplayEncoding::DisplayP3.to_u32_for_format(wgpu::TextureFormat::Rgb10a2Unorm),
            3
        );
    }

    #[test]
    fn display_target_reference_white() {
        assert_eq!(DisplayTarget::default(), DisplayTarget::sdr());
        assert_eq!(DisplayTarget::sdr().sdr_white_nits, 80.0);
        assert!(!DisplayTarget::sdr().is_hdr());
        let p3 = DisplayTarget::new(DisplayEncoding::DisplayP3);
        assert_eq!(p3.sdr_white_nits, 80.0);
        assert!(!p3.is_hdr());
        let pq = DisplayTarget::new(DisplayEncoding::Bt2100Pq);
        assert_eq!(pq.sdr_white_nits, 203.0);
        assert!(pq.is_hdr());
        assert_eq!(
            DisplayTarget::new(DisplayEncoding::ScRgbLinear).sdr_white_nits,
            80.0
        );
    }
}
