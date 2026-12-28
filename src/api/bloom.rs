//! HDR bloom configuration.
//!
//! Bloom is the glow that bright light spills onto its surroundings. Lumina's
//! bloom is a threshold bloom over the linear HDR frame: energy above a
//! brightness threshold is extracted, blurred across a progressively
//! downsampled chain, and added back before tone mapping. Nothing marks
//! emitters — any pixel bright enough blooms, so a view with a colour above
//! `1.0` glows by construction.
//!
//! Set on the [`Renderer`](crate::Renderer) via
//! [`set_bloom_config`](crate::Renderer::set_bloom_config).

/// Threshold bloom over the HDR frame.
///
/// # Examples
///
/// ```
/// use lumina::BloomConfig;
///
/// // Default: only energy above SDR white blooms, softly.
/// let bloom = BloomConfig::default();
/// assert_eq!(bloom.threshold, 1.0);
///
/// // A stronger, wider glow.
/// let bloom = BloomConfig::build(|b| {
///     b.intensity = 0.4;
///     b.max_mip_levels = 6;
/// });
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct BloomConfig {
    /// Brightness above which a pixel starts to bloom, in exposure-scaled
    /// linear units: `1.0` is SDR white after
    /// [`HdrConfig::exposure_ev`](crate::HdrConfig::exposure_ev) is applied.
    ///
    /// Brightness is the pixel's largest channel, so a saturated colour
    /// blooms as soon as *any* channel exceeds the threshold.
    ///
    /// Default: `1.0` — only HDR (> 1.0) energy blooms.
    pub threshold: f32,
    /// Soft-knee half-width as a fraction of [`threshold`](Self::threshold).
    ///
    /// Pixels within `threshold ± knee · threshold` fade into the bloom
    /// along a quadratic curve instead of switching on abruptly. `0.0` is a
    /// hard cutoff.
    ///
    /// Default: `0.5`.
    pub knee: f32,
    /// Strength of the glow added back to the frame.
    ///
    /// Default: `0.15`.
    pub intensity: f32,
    /// Maximum depth of the blur chain.
    ///
    /// Each level halves resolution and roughly doubles the glow's radius.
    /// The chain is also limited by the viewport: it never downsamples a
    /// dimension below 8 pixels.
    ///
    /// Default: `5`.
    pub max_mip_levels: u32,
}

/// [`BloomConfig::max_mip_levels`] when not set.
const DEFAULT_MAX_MIP_LEVELS: u32 = 5;

impl Default for BloomConfig {
    fn default() -> Self {
        Self {
            threshold: 1.0,
            knee: 0.5,
            intensity: 0.15,
            max_mip_levels: DEFAULT_MAX_MIP_LEVELS,
        }
    }
}

impl BloomConfig {
    /// Builds a bloom configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this bloom configuration by applying `f`.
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
    fn default_blooms_only_hdr_energy() {
        let config = BloomConfig::default();
        assert_eq!(config.threshold, 1.0);
        assert_eq!(config.knee, 0.5);
        assert_eq!(config.intensity, 0.15);
        assert_eq!(config.max_mip_levels, 5);
    }

    #[test]
    fn partial_override_keeps_the_other_defaults() {
        let config = BloomConfig {
            intensity: 0.4,
            ..Default::default()
        };
        assert_eq!(config.intensity, 0.4);
        assert_eq!(config.threshold, 1.0);
        assert_eq!(config.max_mip_levels, 5);
    }

    #[test]
    fn config_round_trips_by_value() {
        let config = BloomConfig {
            threshold: 0.8,
            knee: 0.2,
            intensity: 0.3,
            max_mip_levels: 3,
        };
        let copy = config;
        assert_eq!(config, copy);
        assert_ne!(config, BloomConfig::default());
        assert_eq!(
            format!("{config:?}"),
            "BloomConfig { threshold: 0.8, knee: 0.2, intensity: 0.3, max_mip_levels: 3 }"
        );
    }
}
