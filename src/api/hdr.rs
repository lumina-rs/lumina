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
/// let config = HdrConfig {
///     exposure_ev: 1.0,
///     ..Default::default()
/// };
///
/// // Use Reinhard with custom peak luminance
/// let config = HdrConfig {
///     operator: ToneMapOperator::Reinhard,
///     max_nits: 400.0,
///     ..Default::default()
/// };
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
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
}
