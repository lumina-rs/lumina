//! Configuration types for compositor effects.

use crate::api::Color;
use crate::backend::materials::backdrop_flags;
use crate::backend::pipelines::Pipeline;

/// What a region that names no fallback colour draws in the light scheme
/// when it falls back: the reference glass's surface under the
/// reduce-transparency setting, measured over a mid-grey backdrop (it reads
/// sRGB 229 over black and 255 over white; a solid fallback takes the
/// middle).
pub(crate) const SOLID_FALLBACK_LIGHT: Color = Color::rgb(246, 246, 246);

/// The dark scheme's: the reference glass reads sRGB 51 over any backdrop.
pub(crate) const SOLID_FALLBACK_DARK: Color = Color::rgb(51, 51, 51);

// ============================================================================
// Enums
// ============================================================================

/// Blur algorithm selection for backdrop effects.
///
/// `#[repr(u32)]` with `Kawase = 0` so a zero-initialized `QuadMaterial`
/// (via `QuadMaterial::DEFAULT`) round-trips to the library default
/// through `BackdropConfig::from_material`. Consumers that depend on a
/// specific discriminant should use `algo as u32` and match on the
/// explicit values below.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[repr(u32)]
#[non_exhaustive]
pub enum BlurAlgorithm {
    /// Classic Gaussian blur with separable passes: exact, O(σ) taps per
    /// pixel, the reference the others are calibrated against.
    Gaussian = 1,
    /// Kawase blur, up to eight 5-tap passes with an offset scale planned to
    /// land on the requested σ. Reaches about 12 slot texels, then escalates
    /// to DualFilter.
    #[default]
    Kawase = 0,
    /// Dual-filter blur, a downsample/upsample pyramid up to five levels deep
    /// with a planned tap offset. The cheapest large blur.
    DualFilter = 2,
}

impl BlurAlgorithm {
    /// Decodes a `QuadMaterial::backdrop_algorithm` u32 into a
    /// [`BlurAlgorithm`]. Unknown values fall back to [`Self::Kawase`],
    /// which is also the encoding of `0` (the zero-init default).
    pub fn from_u32(value: u32) -> Self {
        match value {
            1 => BlurAlgorithm::Gaussian,
            2 => BlurAlgorithm::DualFilter,
            _ => BlurAlgorithm::Kawase,
        }
    }
}

/// Material quality presets for performance scaling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaterialQuality {
    /// Fastest. Kawase 2 iterations, gamma-space blur.
    /// Target: integrated GPU, mobile, battery-conscious.
    Performance,
    /// Good balance. Kawase 4 iterations.
    /// Target: most desktop hardware.
    #[default]
    Balanced,
    /// High quality. Kawase 6 iterations.
    /// Target: dedicated GPU, quality-focused apps.
    Quality,
    /// Maximum quality. Gaussian 2 passes.
    /// Target: professional/creative applications.
    Ultra,
}

/// Blend mode for vibrancy compositing over backdrops.
///
/// Controls how the vibrancy effect is blended with the backdrop content.
/// This is different from [`crate::BlendMode`] which controls how quads
/// are blended onto the scene.
///
/// Most users should use `Auto`, which selects the appropriate mode
/// based on backdrop luminance for stable results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum VibrancyBlendMode {
    /// Select lighten/darken based on neighborhood average luminance.
    ///
    /// More stable than per-pixel decisions during dynamic scenes because
    /// it uses the average luminance of surrounding pixels rather than
    /// just the center pixel. Recommended for most use cases.
    #[default]
    Auto,
    /// Always lighten (overlay on dark backdrops).
    ///
    /// Use when you know the backdrop will always be dark.
    Lighten,
    /// Always darken (overlay on light backdrops).
    ///
    /// Use when you know the backdrop will always be light.
    Darken,
    /// Photoshop-style overlay blend (increases contrast).
    ///
    /// Multiplies dark colors and screens light colors, increasing
    /// overall contrast. Good for vibrant, high-contrast effects.
    Overlay,
    /// Soft light blend (subtle, natural effect).
    ///
    /// Similar to overlay but with less contrast. Produces a more
    /// natural, photographic look.
    SoftLight,
}

impl VibrancyBlendMode {
    /// Converts from the `u32` representation stored on `QuadMaterial`
    /// (see [`BackdropConfig::from_material`]). Unknown values fall back
    /// to `Auto`.
    pub fn from_u32(value: u32) -> Self {
        match value {
            1 => VibrancyBlendMode::Lighten,
            2 => VibrancyBlendMode::Darken,
            3 => VibrancyBlendMode::Overlay,
            4 => VibrancyBlendMode::SoftLight,
            _ => VibrancyBlendMode::Auto,
        }
    }
}

// ============================================================================
// Adaptive Vibrancy Configuration
// ============================================================================

/// Configuration for adaptive vibrancy over dynamic backdrops.
///
/// Use this for game HUDs, AR/VR interfaces, or any UI rendered over
/// rapidly changing backgrounds. The adaptive system provides:
///
/// - **Multi-scale sampling**: Analyzes neighborhood pixels instead of
///   single-pixel decisions, providing more stable results.
/// - **Temporal coherence**: Blends with previous frame to eliminate
///   flicker during explosions, camera movement, etc.
/// - **Configurable blend modes**: Beyond simple lighten/darken.
///
/// # Example
///
/// ```ignore
/// use lumina::{BackdropConfig, AdaptiveVibrancyConfig};
///
/// // Use a preset for common cases
/// let hud_config = BackdropConfig::game_hud();
///
/// // Or customize from any base config
/// let custom = BackdropConfig::frosted_glass()
///     .with_temporal(0.3);  // Add temporal smoothing
/// ```
///
/// # Performance
///
/// Adaptive vibrancy adds ~0.2-0.5ms per frame depending on settings:
/// - 3x3 sampling (default): ~0.2ms overhead
/// - 5x5 sampling: ~0.5ms overhead
/// - Temporal blend: ~0.1ms overhead
///
/// Quality scaling automatically reduces sample count on lower-end hardware.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct AdaptiveVibrancyConfig {
    // === Sampling ===
    /// Sample radius for neighborhood analysis.
    ///
    /// - `1.0` = 3x3 kernel (9 samples) - default, good for most cases
    /// - `2.0` = 5x5 kernel (25 samples) - better edge detection, higher cost
    ///
    /// Automatically clamped based on [`MaterialQuality`] setting.
    pub sample_radius: f32,

    // === Vibrancy ===
    /// Additional vibrancy boost when using adaptive mode.
    ///
    /// This is **additive** to [`BackdropConfig::vibrancy`], not a replacement.
    /// Use this to compensate for the averaging effect of multi-scale sampling.
    ///
    /// Range: 0.0-1.0. Default: 0.0 (use base vibrancy only)
    pub vibrancy_boost: f32,

    // === Border ===
    /// Sharpness of the glass panel boundary.
    ///
    /// - `0.0` = soft feathered edge (default, 2px feather)
    /// - `1.0` = hard edge (one pixel — the panel's true area coverage)
    ///
    /// Sets the width the boundary's coverage is measured over. One pixel is
    /// the floor: a narrower ramp is not a sharper edge, only an aliased one.
    pub border_blend: f32,

    // === Temporal ===
    /// Temporal blend factor for anti-flicker.
    ///
    /// Blends current frame with previous frame to reduce flicker during
    /// rapid backdrop changes (explosions, camera movement, etc.).
    ///
    /// - `0.0` = no temporal blending (standard single-sample path)
    /// - `0.2` = default, subtle smoothing
    /// - `0.3-0.4` = aggressive smoothing for very dynamic scenes
    /// - `>0.5` = not recommended (too much ghosting)
    ///
    /// **Important**: Never auto-disabled by quality settings. Temporal
    /// coherence is a correctness feature, not a luxury.
    pub temporal_blend: f32,

    // === Blend Mode ===
    /// How to blend the vibrancy effect with the backdrop.
    ///
    /// [`VibrancyBlendMode::Auto`] is recommended for most cases—it uses the
    /// neighborhood average luminance for stable mode selection.
    pub blend_mode: VibrancyBlendMode,
}

impl Default for AdaptiveVibrancyConfig {
    fn default() -> Self {
        Self {
            sample_radius: 1.0,
            vibrancy_boost: 0.0,
            border_blend: 0.0,
            temporal_blend: 0.2,
            blend_mode: VibrancyBlendMode::Auto,
        }
    }
}

impl AdaptiveVibrancyConfig {
    /// Builds an adaptive vibrancy configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this adaptive vibrancy configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Scale configuration based on quality preset.
    ///
    /// This clamps `sample_radius` for performance but **never** touches
    /// `temporal_blend` because temporal coherence is a correctness feature.
    ///
    /// Called internally by the compositor before rendering.
    pub fn scaled_for_quality(&self, quality: MaterialQuality) -> Self {
        Self {
            sample_radius: match quality {
                MaterialQuality::Performance => 1.0, // Force 3x3
                MaterialQuality::Balanced => self.sample_radius.min(1.5),
                MaterialQuality::Quality | MaterialQuality::Ultra => self.sample_radius,
            },
            // Never touch temporal_blend - it's correctness, not luxury
            temporal_blend: self.temporal_blend,
            ..*self
        }
    }

    /// Create config optimized for game HUD elements.
    ///
    /// Higher temporal blend for stability during action sequences.
    pub fn game_hud() -> Self {
        Self {
            temporal_blend: 0.3,
            border_blend: 0.2,
            ..Default::default()
        }
    }

    /// Create config optimized for AR over camera feed.
    ///
    /// Aggressive temporal smoothing handles varying lighting conditions.
    /// Uses 5x5 sampling for better edge detection on noisy camera input.
    pub fn augmented_reality() -> Self {
        Self {
            sample_radius: 2.0,
            temporal_blend: 0.4,
            border_blend: 0.3,
            ..Default::default()
        }
    }

    /// Create config optimized for VR interface panels.
    ///
    /// Moderate temporal smoothing works with head movement.
    /// Slightly crisper borders for depth perception.
    pub fn virtual_reality() -> Self {
        Self {
            temporal_blend: 0.25,
            border_blend: 0.15,
            ..Default::default()
        }
    }
}

// ============================================================================
// Backdrop Configuration
// ============================================================================

/// Configuration for backdrop blur effects with adaptive vibrancy.
///
/// This controls the multi-pass blur applied to content behind UI elements,
/// similar to CSS `backdrop-filter: blur()` but with additional material
/// properties for translucent compositor visual effects.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct BackdropConfig {
    // === Blur Settings ===
    /// Gaussian-equivalent σ of the blur in logical pixels, whichever
    /// algorithm runs it: Kawase and DualFilter plan their passes to land on
    /// this σ (see `backend::pipelines::blur_plan`). With a [`ramp`](Self::ramp)
    /// it is the σ at ramp value 1.
    ///
    /// Default: 10.0
    pub blur_radius: f32,

    /// Density of this region's capture: the scene behind it is copied into
    /// the blur slot at `capture_scale` texels per physical pixel, and every
    /// blur pass runs at that density. `0.5` blurs a quarter of the pixels a
    /// full capture would and is plenty for a uniform blur; a ramped blur's
    /// sharp end is only as sharp as the capture, so [`ramp`](Self::ramp) sets
    /// `1.0`. The pool sizes its slots to the frame's largest request.
    /// Range: 0.125-1.0. Default: 0.5
    pub capture_scale: f32,

    /// Where across the region the blur ramps from sharp to `blur_radius`
    /// (such as a progressive scrim under a toolbar). When set, the
    /// region blurs through a mip pyramid resolved per pixel instead of
    /// `algorithm`, and `blur_radius` is the Gaussian-equivalent σ at ramp
    /// value 1. Default: `None` — a uniform blur.
    pub ramp: Option<crate::api::BlurRamp>,

    /// The algorithm preferred for the blur — a performance choice, not a
    /// look: every algorithm produces `blur_radius`. Kawase escalates to
    /// DualFilter when σ is beyond its reach at this capture scale.
    /// Default: Kawase
    pub algorithm: BlurAlgorithm,

    // === Color Adjustments ===
    /// Vibrancy adjustment (selective saturation boost).
    /// Unlike simple saturation, vibrancy boosts muted colors more than
    /// already-saturated ones, preventing oversaturation.
    /// Range: 0.0-2.0. 1.0 = neutral. Default: 1.0 (no adjustment)
    pub vibrancy: f32,

    /// Brightness adjustment applied before blur.
    /// Range: -1.0 to 1.0. 0.0 = neutral. Default: 0.0
    pub brightness: f32,

    /// How much of the material processing (vibrancy, brightness, noise)
    /// reaches the output: `1.0` applies it fully, `0.0` shows the raw blur.
    /// Mixing against the raw blur rather than the sharp scene keeps a
    /// weakened effect from letting unblurred content bleed through.
    /// Range: 0.0-1.0. Default: 1.0
    pub effect_strength: f32,

    // === Noise/Grain ===
    /// Noise grain intensity for anti-banding.
    /// Range: 0.0-0.15. Default: 0.0 (disabled)
    pub noise_intensity: f32,

    /// Use temporally stable noise (no flickering).
    /// Default: true
    pub noise_stable: bool,

    /// Use blue noise instead of white noise for dithering.
    ///
    /// Blue noise has a specific frequency distribution where energy is
    /// concentrated at high frequencies. This makes it perceptually smoother
    /// than white noise, especially at higher dithering intensities.
    ///
    /// Trade-offs:
    /// - Pro: Smoother, less grainy appearance on gradients
    /// - Pro: Better anti-banding for subtle color transitions
    /// - Con: Requires an extra texture sample (~0.1ms overhead)
    ///
    /// Recommended for:
    /// - Material effects with `noise_intensity > 0.02`
    /// - Large blur regions where banding is more visible
    /// - High-quality rendering (Ultra quality preset)
    ///
    /// Default: false
    pub blue_noise: bool,

    // === Layering ===
    /// Backdrop layer for stacking order.
    /// Layer 0: blur the scene directly (default)
    /// Layer 1+: blur the previous layer's composite result
    /// Use for modal-over-sidebar effects.
    /// Default: 0
    pub layer: u32,

    // === Advanced ===
    /// Color space the blur runs in.
    ///
    /// `Linear` (default) averages light, preventing dark halos around
    /// bright objects. `Srgb` convolves gamma-encoded values — the browser
    /// behavior, with its characteristic dark fringe — and skips the
    /// transfer functions, which is also marginally cheaper.
    pub filter_space: crate::backend::BlendSpace,

    // === Accessibility ===
    /// Draw the solid fallback instead of a blur, whatever the user's
    /// preference. The user's reduced-transparency preference makes every
    /// region fall back without it
    /// ([`uses_solid_fallback`](Self::uses_solid_fallback)).
    /// Default: false
    pub reduced_transparency: bool,

    /// The solid colour the region draws when it falls back, or `None` for
    /// the grey of the effective colour scheme
    /// ([`solid_fallback`](Self::solid_fallback)). Default: `None`.
    pub solid_fallback_color: Option<Color>,

    // === Adaptive Vibrancy ===
    /// Adaptive features for dynamic backdrops.
    ///
    /// When `Some`, enables multi-scale sampling and temporal coherence
    /// for stable vibrancy over rapidly changing backgrounds (game scenes,
    /// AR camera feeds, etc.).
    ///
    /// When `None` (default), uses the standard single-sample vibrancy
    /// which is faster and works well for static or slowly-changing content.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Use a preset
    /// let config = BackdropConfig::game_hud();
    ///
    /// // Or add temporal to any config
    /// let config = BackdropConfig::frosted_glass().with_temporal(0.3);
    /// ```
    pub adaptive: Option<AdaptiveVibrancyConfig>,

    // === UV Displacement (Refractive Glass) ===
    /// Displacement shape for UV refraction.
    ///
    /// - 0 = none (disabled)
    /// - 1 = convex lens (center magnifies) - refractive lens effect
    /// - 2 = concave lens (center shrinks/fisheye)
    /// - 3 = ripple (animated concentric waves)
    /// - 4 = heat haze (animated noise shimmer)
    /// - 5 = swirl (rotational vortex)
    ///
    /// Default: 0 (disabled)
    pub displacement_shape: u32,

    /// Displacement strength.
    ///
    /// The meaning varies by shape:
    /// - ConvexLens/ConcaveLens: magnification amount (0.0-0.5, typical: 0.1-0.2)
    /// - Ripple: wave amplitude (0.0-0.3, typical: 0.05-0.15)
    /// - HeatHaze: distortion amount (0.0-0.2, typical: 0.03-0.08)
    /// - Swirl: rotation in radians (0.0-2.0, typical: 0.3-1.0)
    ///
    /// Default: 0.0
    pub displacement_strength: f32,

    /// Displacement edge refraction strength.
    ///
    /// Controls edge refraction independently from center magnification.
    /// Only applies to lens shapes (ConvexLens, ConcaveLens).
    /// When 0.0, the shader uses `displacement_strength` for both.
    ///
    /// Default: 0.0
    pub displacement_edge_strength: f32,

    /// E-fold width of the [`DisplacementShape::EdgeBand`] pull, logical px.
    ///
    /// [`DisplacementShape::EdgeBand`]: crate::backend::materials::DisplacementShape::EdgeBand
    pub displacement_edge_width: f32,

    /// Inward pull of the [`DisplacementShape::EdgeBand`] at the edge, logical px.
    ///
    /// [`DisplacementShape::EdgeBand`]: crate::backend::materials::DisplacementShape::EdgeBand
    pub displacement_edge_pull: f32,

    /// Index of refraction / secondary parameter for displacement.
    ///
    /// The meaning varies by shape:
    /// - ConvexLens/ConcaveLens: IOR (1.0 = air, 1.5 = glass, 2.0 = crystal)
    /// - Ripple: wave frequency multiplier (higher = more waves)
    /// - HeatHaze: noise scale (higher = finer detail)
    /// - Swirl: falloff exponent (higher = rotation concentrated at center)
    ///
    /// Default: 1.5
    pub displacement_ior: f32,

    /// Corner smoothing for squircle geometry (refractive glass).
    ///
    /// Controls how much to blend from standard rounded corners to
    /// superellipse (squircle) corners:
    /// - 0.0 = standard rounded rect (circular arcs)
    /// - 0.6 = squircle (continuous curvature)
    /// - 1.0 = superellipse (more rectangular, softer corners)
    ///
    /// This affects the SDF mask used for clipping backdrop effects.
    ///
    /// Default: 0.0
    pub corner_smoothing: f32,

    /// Glass fill color blended over the blurred backdrop before processing.
    ///
    /// Provides the semi-opaque base that controls overall glass opacity.
    /// For `.regular` glass: dark gray at ~55% opacity.
    /// For `.clear` glass: white at ~12% opacity.
    ///
    /// Alpha controls blend strength. Default: transparent (disabled).
    pub glass_fill_color: Color,

    /// Tint laid over the finished blur, the way a platform's tint modifier
    /// colours a material. Alpha is the overlay's opacity.
    /// Default: transparent (no tint).
    pub tint: Color,

    /// Width of the colour stage's rim band inside the edge, logical px.
    /// `0` = no rim. See [`rim`](Self::rim).
    pub rim_width: f32,
    /// Fill mixed over the blur inside the rim band, in place of
    /// [`glass_fill_color`](Self::glass_fill_color); alpha is its strength.
    pub rim_fill_color: Color,
    /// Brightness offset inside the rim band, in place of
    /// [`brightness`](Self::brightness).
    pub rim_brightness: f32,

    // === Magnifier / Offset Sampling ===
    /// Scene-space displacement `[dx, dy]` in logical pixels of the sampled
    /// backdrop region relative to this element's own bounds.
    ///
    /// Positive `dy` samples *below* the element (e.g. a touch selection loupe
    /// floating above a finger). Default: `[0.0, 0.0]`.
    pub sample_offset: [f32; 2],
    /// Uniform zoom factor applied to the sampled backdrop (`>= 1.0`).
    ///
    /// Values above `1.0` sample a `1 / sample_scale` sub-box centered at the
    /// element's (possibly offset) center and magnify it uniformly across the
    /// element without fisheye distortion. Default: `1.0`.
    pub sample_scale: f32,
}

impl Default for BackdropConfig {
    fn default() -> Self {
        Self {
            blur_radius: 10.0,
            capture_scale: 0.5,
            ramp: None,
            algorithm: BlurAlgorithm::Kawase,
            vibrancy: 1.0,
            brightness: 0.0,
            effect_strength: 1.0,
            noise_intensity: 0.0,
            noise_stable: true,
            blue_noise: false,
            layer: 0,
            filter_space: crate::backend::BlendSpace::Linear,
            reduced_transparency: false,
            solid_fallback_color: None,
            adaptive: None,
            displacement_shape: 0,
            displacement_strength: 0.0,
            displacement_edge_strength: 0.0,
            displacement_edge_width: 0.0,
            displacement_edge_pull: 0.0,
            displacement_ior: 1.5,
            corner_smoothing: 0.0,
            glass_fill_color: Color::TRANSPARENT,
            tint: Color::TRANSPARENT,
            rim_width: 0.0,
            rim_fill_color: Color::TRANSPARENT,
            rim_brightness: 0.0,
            sample_offset: [0.0, 0.0],
            sample_scale: 1.0,
        }
    }
}

impl BackdropConfig {
    /// Builds a backdrop configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this backdrop configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Create configuration from a quality preset.
    ///
    /// Quality presets provide sensible defaults for different performance targets:
    /// - `Performance`: Fastest, for integrated GPUs and mobile
    /// - `Balanced`: Good balance for most desktop hardware (default)
    /// - `Quality`: High quality for dedicated GPUs
    /// - `Ultra`: Maximum quality using Gaussian blur
    pub fn with_quality(quality: MaterialQuality) -> Self {
        match quality {
            MaterialQuality::Performance => Self {
                algorithm: BlurAlgorithm::Kawase,
                blur_radius: 16.0,
                // Gamma-space blur skips the sRGB transfer functions per tap.
                filter_space: crate::backend::BlendSpace::Srgb,
                noise_intensity: 0.0,
                ..Default::default()
            },
            MaterialQuality::Balanced => Self::default(),
            MaterialQuality::Quality => Self {
                blur_radius: 24.0,
                ..Default::default()
            },
            MaterialQuality::Ultra => Self {
                algorithm: BlurAlgorithm::Gaussian,
                blur_radius: 24.0,
                noise_intensity: 0.03,
                blue_noise: true, // Blue noise enabled for maximum quality
                ..Default::default()
            },
        }
    }

    /// Light frosted glass material.
    ///
    /// A bright, translucent material with enhanced vibrancy, similar to
    /// macOS window backgrounds and iOS control backgrounds.
    pub fn frosted_glass() -> Self {
        Self {
            blur_radius: 20.0,
            vibrancy: 1.8,
            brightness: 0.05,
            effect_strength: 0.72,
            noise_intensity: 0.025,
            solid_fallback_color: Some(SOLID_FALLBACK_LIGHT),
            ..Default::default()
        }
    }

    /// Dark vibrant glass material.
    ///
    /// A dark, translucent material that lets background colors show through
    /// while maintaining contrast, similar to macOS dark mode sidebars.
    pub fn vibrant_dark() -> Self {
        Self {
            blur_radius: 20.0,
            vibrancy: 1.6,
            brightness: -0.15,
            effect_strength: 0.85,
            // The darkening that used to ride the effect mix as a 0.15 multiply.
            tint: Color::linear(0.0, 0.0, 0.0, 0.72),
            noise_intensity: 0.03,
            solid_fallback_color: Some(SOLID_FALLBACK_DARK),
            ..Default::default()
        }
    }

    /// Ultra-thin material (like macOS menu bar).
    ///
    /// A very subtle material with high transparency, used for
    /// overlays that should be nearly invisible.
    pub fn ultra_thin() -> Self {
        Self {
            blur_radius: 30.0,
            vibrancy: 1.3,
            brightness: 0.0,
            effect_strength: 0.4,
            noise_intensity: 0.02,
            ..Default::default()
        }
    }

    /// Thick material (like macOS sidebar).
    ///
    /// A more opaque material with strong blur, providing
    /// better contrast for content displayed on top.
    pub fn thick() -> Self {
        Self {
            blur_radius: 40.0,
            vibrancy: 1.5,
            brightness: -0.05,
            effect_strength: 0.9,
            // The faint cool darkening that used to ride the effect mix.
            tint: Color::linear(0.0, 0.0, 0.2, 0.09),
            noise_intensity: 0.035,
            ..Default::default()
        }
    }

    // === Adaptive Presets ===

    /// Game HUD over dynamic 3D scenes.
    ///
    /// Temporal smoothing prevents flicker during explosions and camera
    /// movement. Optimized for fixed-position HUD elements like health bars,
    /// minimaps, and inventory panels.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let health_bar = BackdropRegion::new(
    ///     10.0, 10.0, 200.0, 30.0,
    ///     BackdropConfig::game_hud()
    /// );
    /// ```
    pub fn game_hud() -> Self {
        Self {
            adaptive: Some(AdaptiveVibrancyConfig::game_hud()),
            ..Self::frosted_glass()
        }
    }

    /// AR interface over live camera feed.
    ///
    /// Aggressive temporal smoothing handles varying lighting conditions
    /// and camera noise. Uses 5x5 sampling for better edge detection on
    /// noisy camera input.
    ///
    /// Best for: AR glasses, phone AR, camera overlay UIs.
    pub fn augmented_reality() -> Self {
        Self {
            adaptive: Some(AdaptiveVibrancyConfig::augmented_reality()),
            ..Self::ultra_thin()
        }
    }

    /// VR interface panels.
    ///
    /// Moderate temporal smoothing works well with head movement.
    /// Slightly crisper borders help with depth perception in 3D space.
    ///
    /// Best for: VR menus, floating panels, in-world UI.
    pub fn virtual_reality() -> Self {
        Self {
            adaptive: Some(AdaptiveVibrancyConfig::virtual_reality()),
            ..Self::frosted_glass()
        }
    }

    /// Create a layered material configuration.
    ///
    /// Use this for stacked blur effects where an inner element (like a modal)
    /// should blur the already-blurred outer element (like a sidebar).
    ///
    /// # Arguments
    /// * `base` - The base configuration to modify
    /// * `layer` - The layer index (0 = blur scene, 1+ = blur previous layer's composite)
    pub fn layered(base: Self, layer: u32) -> Self {
        Self { layer, ..base }
    }

    /// Draws the solid fallback instead of a blur, whatever the user's
    /// preference; `solid_color` names its colour, or `None` keeps the
    /// config's own ([`solid_fallback`](Self::solid_fallback)).
    pub fn with_reduced_transparency(mut self, solid_color: Option<Color>) -> Self {
        self.reduced_transparency = true;
        if solid_color.is_some() {
            self.solid_fallback_color = solid_color;
        }
        self
    }

    /// Names the solid colour the region draws when it falls back, under the
    /// user's reduced-transparency preference or its own
    /// [`reduced_transparency`](Self::reduced_transparency). A material whose
    /// tone the colour scheme does not predict, a dark panel in a light app,
    /// names its own.
    pub fn with_solid_fallback(mut self, color: Color) -> Self {
        self.solid_fallback_color = Some(color);
        self
    }

    /// The colour a region with this config draws when it falls back: its
    /// own [`solid_fallback_color`](Self::solid_fallback_color), or the grey
    /// of `scheme`.
    pub fn solid_fallback(&self, scheme: crate::ColorScheme) -> Color {
        self.solid_fallback_color.unwrap_or(match scheme {
            crate::ColorScheme::Light => SOLID_FALLBACK_LIGHT,
            crate::ColorScheme::Dark => SOLID_FALLBACK_DARK,
        })
    }

    // === Adaptive Builder Methods ===

    /// Enable temporal coherence on any config.
    ///
    /// Adds temporal blending to reduce flicker over dynamic backdrops.
    /// This is a builder method—it returns a modified config.
    ///
    /// # Arguments
    /// * `blend` - Temporal blend factor (0.0-0.5). Higher = smoother but more ghosting.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Add temporal smoothing to vibrant dark
    /// let config = BackdropConfig::vibrant_dark().with_temporal(0.3);
    /// ```
    pub fn with_temporal(mut self, blend: f32) -> Self {
        self.adaptive
            .get_or_insert_with(AdaptiveVibrancyConfig::default)
            .temporal_blend = blend;
        self
    }

    /// Enable adaptive vibrancy with default settings.
    ///
    /// Enables multi-scale sampling and temporal coherence with conservative
    /// defaults. Use this when you want adaptive features but don't need
    /// to customize them.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let config = BackdropConfig::frosted_glass().with_adaptive();
    /// ```
    pub fn with_adaptive(mut self) -> Self {
        self.adaptive = Some(AdaptiveVibrancyConfig::default());
        self
    }

    /// Customize the adaptive vibrancy settings.
    ///
    /// Use this for fine-grained control over adaptive behavior.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let config = BackdropConfig::frosted_glass()
    ///     .with_adaptive_config(AdaptiveVibrancyConfig {
    ///         sample_radius: 2.0,
    ///         temporal_blend: 0.35,
    ///         blend_mode: BlendMode::Overlay,
    ///         ..Default::default()
    ///     });
    /// ```
    pub fn with_adaptive_config(mut self, config: AdaptiveVibrancyConfig) -> Self {
        self.adaptive = Some(config);
        self
    }

    /// Enable blue noise dithering for smoother gradients.
    ///
    /// Blue noise produces perceptually smoother dithering than the default
    /// white noise, especially at higher noise intensities. Recommended for:
    /// - Large blur regions where banding is more visible
    /// - Material effects with `noise_intensity > 0.02`
    /// - High-quality rendering where visual smoothness matters
    ///
    /// # Example
    ///
    /// ```ignore
    /// let config = BackdropConfig::frosted_glass()
    ///     .with_blue_noise(true);
    /// ```
    pub fn with_blue_noise(mut self, enable: bool) -> Self {
        self.blue_noise = enable;
        self
    }

    // === Core Field Builder Methods ===

    /// Sets the blur radius.
    ///
    /// Interpretation depends on algorithm:
    /// - Gaussian: sigma value (0.0-50.0)
    /// - Kawase: iteration count derived from this
    /// - DualFilter: number of levels derived from this
    ///
    /// A radius of `0.0` with no [`ramp`](Self::ramp) disables blurring and
    /// captures the backdrop at full physical resolution (`1.0`), ignoring
    /// lower [`capture_scale`](Self::capture_scale) values so `blur(0)` stays
    /// pixel-sharp.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().blur_radius(30.0);
    /// ```
    pub fn blur_radius(mut self, radius: f32) -> Self {
        self.blur_radius = radius;
        self
    }

    /// Capture density actually used for this region.
    ///
    /// When blur is disabled (`blur_radius <= 0.0` with no [`ramp`](Self::ramp)),
    /// returns `1.0` so zero-radius backdrops stay pixel-sharp instead of
    /// resampling at the default `0.5` downscale factor.
    #[inline]
    pub(crate) fn effective_capture_scale(&self) -> f32 {
        if self.blur_radius <= 0.0 && self.ramp.is_none() {
            1.0
        } else {
            self.capture_scale
        }
    }

    /// Ramps the blur from sharp to `blur_radius` across the region — see
    /// [`ramp`](Self::ramp). `BlurRamp::vertical()` is the toolbar scrim:
    /// sharp along the bottom edge, fully blurred along the top.
    pub fn ramp(mut self, ramp: crate::api::BlurRamp) -> Self {
        self.ramp = Some(ramp);
        // The sharp end of a ramp reads the capture as it is.
        self.capture_scale = 1.0;
        self
    }

    /// Sets the vibrancy (selective saturation boost).
    ///
    /// Unlike simple saturation, vibrancy boosts muted colors more than
    /// already-saturated ones, preventing oversaturation.
    /// Range: 0.0-2.0. 1.0 = neutral.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().vibrancy(1.3);
    /// ```
    pub fn vibrancy(mut self, value: f32) -> Self {
        self.vibrancy = value;
        self
    }

    /// Sets the brightness offset.
    ///
    /// Applied multiplicatively to the composited backdrop as `color *= 1 + brightness`.
    /// Range: -1.0 to 1.0. -1.0 = black, 0.0 = neutral, +1.0 = doubled. Values
    /// outside this range are clamped to keep the multiplier non-negative.
    ///
    /// Multiplicative (rather than additive) so dark backdrops scale gracefully
    /// instead of clipping at zero — additive offsets crushed any post-fill
    /// sample smaller than `|brightness|`, which on dark scenes produced a
    /// hard cliff where the entire processed branch went black.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().brightness(-0.3); // 70% of original
    /// ```
    pub fn brightness(mut self, value: f32) -> Self {
        self.brightness = value;
        self
    }

    /// Lays `color` over the finished blur; its alpha is the overlay's opacity.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default()
    ///     .tint(Color::linear(0.2, 0.4, 0.9, 0.3));
    /// ```
    pub fn tint(mut self, color: Color) -> Self {
        self.tint = color;
        self
    }

    /// Sets how much of the material processing reaches the output; see
    /// [`effect_strength`](Self::effect_strength). Clamped to `[0, 1]`.
    pub fn effect_strength(mut self, strength: f32) -> Self {
        self.effect_strength = strength.clamp(0.0, 1.0);
        self
    }

    /// Blends `color` over the blurred backdrop before any processing — the
    /// semi-opaque body of a glass material; see
    /// [`glass_fill_color`](Self::glass_fill_color).
    pub fn glass_fill(mut self, color: Color) -> Self {
        self.glass_fill_color = color;
        self
    }

    /// Sets the noise grain intensity for anti-banding.
    ///
    /// Range: 0.0-0.15. 0.0 = disabled.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().noise_intensity(0.03);
    /// ```
    pub fn noise_intensity(mut self, intensity: f32) -> Self {
        self.noise_intensity = intensity;
        self
    }

    /// Sets the capture density; see [`capture_scale`](Self::capture_scale).
    /// Clamped to `[0.125, 1.0]`.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().capture_scale(0.25);
    /// ```
    pub fn capture_scale(mut self, scale: f32) -> Self {
        self.capture_scale = scale.clamp(0.125, 1.0);
        self
    }

    /// Sets the blur algorithm.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default()
    ///     .algorithm(BlurAlgorithm::Gaussian);
    /// ```
    pub fn algorithm(mut self, algo: BlurAlgorithm) -> Self {
        self.algorithm = algo;
        self
    }

    /// Refracts the backdrop as a fixed-width inward pull along the edge:
    /// `pull` logical px at the edge, decaying with an e-fold of `width`
    /// logical px, flat interior. Neither scales with the element. Selects
    /// [`DisplacementShape::EdgeBand`].
    ///
    /// [`DisplacementShape::EdgeBand`]: crate::backend::materials::DisplacementShape::EdgeBand
    pub fn edge_band(mut self, pull: f32, width: f32) -> Self {
        self.displacement_shape = crate::backend::materials::DisplacementShape::EdgeBand as u32;
        self.displacement_edge_pull = pull.max(0.0);
        self.displacement_edge_width = width.max(0.0);
        self
    }

    /// Gives the colour stage a rim: inside `width` logical px of the edge
    /// the blur is filled with `fill` and brightened by `brightness` in
    /// place of the interior's fill and brightness, through the same
    /// vibrancy and effect strength. The rim is therefore a function of the
    /// backdrop like the interior is, and can be brighter than the interior
    /// by more than a blend over it could reach, which is how a measured
    /// menu surface's edge behaves. A pixel the band partly covers takes
    /// the coverage-weighted mean of the two results.
    pub fn rim(mut self, width: f32, fill: Color, brightness: f32) -> Self {
        self.rim_width = width.max(0.0);
        self.rim_fill_color = fill;
        self.rim_brightness = brightness;
        self
    }

    /// Logical px the backdrop may be pulled in from beyond the region by
    /// its displacement, or `None` when nothing is displaced. Capture rects
    /// (`ExpandedRect::for_backdrop`)
    /// expand by this so the pulled-in pixels are present in the blur slot;
    /// composite scissors stay bounded by the region itself.
    pub fn displacement_padding(&self, region_w: f32, region_h: f32) -> Option<f32> {
        use crate::backend::materials::DisplacementShape;
        if self.displacement_shape == DisplacementShape::EdgeBand as u32 {
            return (self.displacement_edge_pull > 0.001)
                .then_some(self.displacement_edge_pull + 8.0);
        }
        if self.displacement_shape == DisplacementShape::None as u32
            || self.displacement_strength <= 0.001
        {
            return None;
        }
        let effective_strength = self
            .displacement_strength
            .max(self.displacement_edge_strength);
        let max_uv_displacement = effective_strength * self.displacement_ior.max(1.0);
        Some((region_w.max(region_h) * max_uv_displacement).ceil() + 8.0)
    }

    /// Sets the color space the blur runs in.
    ///
    /// `Linear` (default) averages light and prevents dark halos around
    /// bright objects; `Srgb` matches browser backdrop-filter output.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().filter_space(BlendSpace::Srgb);
    /// ```
    pub fn filter_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.filter_space = space;
        self
    }

    /// Sets the backdrop layer for stacking order.
    ///
    /// Layer 0: blur the scene directly (default).
    /// Layer 1+: blur the previous layer's composite result.
    ///
    /// # Example
    /// ```ignore
    /// let config = BackdropConfig::default().layer(1);
    /// ```
    pub fn layer(mut self, layer: u32) -> Self {
        self.layer = layer;
        self
    }

    /// Returns whether this configuration uses adaptive vibrancy.
    #[inline]
    pub fn uses_adaptive(&self) -> bool {
        self.adaptive.is_some()
    }

    /// Whether a region with this configuration draws its
    /// [`solid_fallback_color`](Self::solid_fallback_color) instead of a
    /// blur: it asks for [`reduced_transparency`](Self::reduced_transparency),
    /// or the user prefers reduced transparency. Every backdrop path decides
    /// by this.
    #[inline]
    /// Uniform-zoom backdrop magnifier sampling the scene at `offset` (logical
    /// px from this element's center) and zooming by `scale` (`>= 1.0`), with
    /// blur disabled and full physical-resolution capture (`capture_scale = 1.0`).
    pub fn magnifier(scale: f32, offset: [f32; 2]) -> Self {
        Self {
            blur_radius: 0.0,
            capture_scale: 1.0,
            sample_offset: offset,
            sample_scale: scale.max(1.0),
            ..Self::default()
        }
    }

    /// Shifts the sampled backdrop region by `offset` (`[dx, dy]` logical px).
    pub fn sample_offset(mut self, offset: [f32; 2]) -> Self {
        self.sample_offset = offset;
        self
    }

    /// Sets the uniform magnification factor (`>= 1.0`) for backdrop sampling.
    pub fn sample_scale(mut self, scale: f32) -> Self {
        self.sample_scale = scale.max(1.0);
        self
    }

    /// Returns whether this backdrop acts as an offset or zoomed magnifier.
    #[inline]
    pub fn is_magnifier(&self) -> bool {
        self.sample_scale > 1.001
            || self.sample_offset[0].abs() > 0.001
            || self.sample_offset[1].abs() > 0.001
    }

    /// Returns true if this region should render a solid fallback instead of
    /// sampling/blurring the backdrop.
    ///
    /// Magnifier regions stay live under OS reduced-transparency (they are
    /// functional accessibility loupes, not decorative glass) unless
    /// `reduced_transparency` is set explicitly on the config.
    #[inline]
    pub fn uses_solid_fallback(&self, preference: crate::TransparencyPreference) -> bool {
        self.reduced_transparency || (preference.prefers_reduced() && !self.is_magnifier())
    }

    /// Returns whether this configuration requires the material composite pipeline.
    ///
    /// Material effects are non-default vibrancy, brightness, noise, displacement,
    /// a glass fill, a tint, a rim, or magnifier sampling (so non-rectangular
    /// shapes such as `Shape::Ellipse` clip through the SDF material shader).
    /// When false the blur composites through a plain blit.
    #[inline]
    pub fn has_material_effects(&self) -> bool {
        (self.vibrancy - 1.0).abs() > 0.001
            || self.brightness.abs() > 0.001
            || self.noise_intensity > 0.001
            || self.displacement_shape > 0
            || self.glass_fill_color.alpha() > 0.001
            || self.tint.alpha() > 0.001
            || self.rim_width > 0.001
            || self.is_magnifier()
    }

    /// Returns the pipelines required to render this backdrop configuration.
    ///
    /// This derives requirements from actual configuration values:
    /// - Blur pipeline based on [`algorithm`](Self::algorithm) (if blur_radius > 0)
    /// - Material pipeline if vibrancy, tint, or noise are non-default
    /// - Blit pipeline for texture copy operations
    ///
    /// Use this to validate pipeline availability before rendering.
    pub fn required_pipelines(&self) -> Vec<Pipeline> {
        let mut required = Vec::with_capacity(4);

        // Always need Blit for texture copy operations
        required.push(Pipeline::Blit);

        // Blur pipeline based on algorithm (if blur is enabled); a ramped
        // blur runs the mip pyramid instead of the algorithm.
        if self.blur_radius > 0.0 {
            if self.ramp.is_some() {
                required.push(Pipeline::MipPyramid);
            } else {
                match self.algorithm {
                    BlurAlgorithm::Gaussian => required.push(Pipeline::Blur),
                    BlurAlgorithm::Kawase => required.push(Pipeline::Kawase),
                    BlurAlgorithm::DualFilter => required.push(Pipeline::DualFilter),
                }
            }
        }

        // Material pipeline needed for post-blur processing effects
        if self.has_material_effects() {
            required.push(Pipeline::Material);
        }

        required
    }

    /// Returns a human-readable description of this configuration.
    ///
    /// Used in error messages to help users understand which effect
    /// triggered a missing pipeline error.
    pub fn describe(&self) -> &'static str {
        // Check for adaptive presets first (they have specific temporal settings)
        if let Some(adaptive) = &self.adaptive {
            let is_game_hud = (adaptive.temporal_blend - 0.3).abs() < 0.01
                && (adaptive.border_blend - 0.2).abs() < 0.01;
            let is_ar = (adaptive.temporal_blend - 0.4).abs() < 0.01
                && (adaptive.sample_radius - 2.0).abs() < 0.01;
            let is_vr = (adaptive.temporal_blend - 0.25).abs() < 0.01
                && (adaptive.border_blend - 0.15).abs() < 0.01;

            if is_game_hud {
                return "game_hud()";
            } else if is_ar {
                return "augmented_reality()";
            } else if is_vr {
                return "virtual_reality()";
            }
            // Has adaptive but not a named preset
            return "backdrop blur with adaptive vibrancy";
        }

        // Check for standard presets
        let is_frosted = (self.vibrancy - 1.8).abs() < 0.01
            && (self.brightness - 0.05).abs() < 0.01
            && (self.effect_strength - 0.72).abs() < 0.01;

        let is_vibrant_dark = (self.vibrancy - 1.6).abs() < 0.01
            && (self.brightness - (-0.15)).abs() < 0.01
            && (self.effect_strength - 0.85).abs() < 0.01;

        let is_ultra_thin = (self.vibrancy - 1.3).abs() < 0.01
            && (self.blur_radius - 30.0).abs() < 0.01
            && (self.effect_strength - 0.4).abs() < 0.01;

        let is_thick = (self.vibrancy - 1.5).abs() < 0.01
            && (self.blur_radius - 40.0).abs() < 0.01
            && (self.effect_strength - 0.9).abs() < 0.01;

        if is_frosted {
            "frosted_glass()"
        } else if is_vibrant_dark {
            "vibrant_dark()"
        } else if is_ultra_thin {
            "ultra_thin()"
        } else if is_thick {
            "thick()"
        } else if self.blur_radius > 0.0 && self.vibrancy != 1.0 {
            "backdrop blur with vibrancy"
        } else if self.blur_radius > 0.0 {
            "backdrop blur"
        } else {
            "backdrop effect"
        }
    }

    /// Apply material overrides for vibrancy and tint.
    ///
    /// If the material has non-default vibrancy or tint values, they replace
    /// this config's values. This enables per-quad customization of backdrop
    /// appearance while using a base config for blur settings.
    ///
    /// # Arguments
    /// * `material` - The material to apply overrides from
    ///
    /// # Example
    /// ```ignore
    /// let base_config = BackdropConfig::frosted_glass();
    /// let material = QuadMaterial::new().backdrop_vibrancy(2.0).backdrop_tint(Color::BLUE);
    /// let custom_config = base_config.with_material_overrides(&material);
    /// ```
    pub fn with_material_overrides(
        mut self,
        material: &crate::backend::materials::QuadMaterial,
    ) -> Self {
        // Override vibrancy if material has a non-default value (default is 1.0)
        if (material.backdrop_vibrancy - 1.0).abs() > 0.001 {
            self.vibrancy = material.backdrop_vibrancy;
        }

        // Override the effect strength when the material carries one (the
        // flag, not a magic zero, says so — a strength of 0 is a real value).
        if material.backdrop_flags & backdrop_flags::EFFECT_STRENGTH_SET != 0 {
            self.effect_strength = material.backdrop_effect[0];
        }

        // Override the tint when the material has one (transparent = none).
        let tint = Color::linear(
            material.backdrop_tint[0],
            material.backdrop_tint[1],
            material.backdrop_tint[2],
            material.backdrop_tint[3],
        );
        if tint.alpha() > 0.001 {
            self.tint = tint;
        }

        self
    }

    /// Creates a `BackdropConfig` from a material's embedded backdrop settings.
    ///
    /// This creates a full config using the material's blur radius, vibrancy,
    /// brightness, noise, and tint values. Other settings (algorithm, layer, etc.)
    /// use sensible defaults.
    ///
    /// # Arguments
    /// * `material` - The material containing backdrop configuration
    ///
    /// # Example
    /// ```ignore
    /// let material = Material::new()
    ///     .backdrop_blur(BackdropConfig::frosted_glass())
    ///     .build();
    /// let config = BackdropConfig::from_material(&material);
    /// ```
    pub fn from_material(material: &crate::backend::materials::QuadMaterial) -> Self {
        // Capture scale: 0.0 is the zero-init sentinel meaning "never
        // explicitly set" — fall back to the library default (0.5) so a
        // freshly-defaulted QuadMaterial round-trips cleanly.
        let capture_scale = if material.backdrop_capture_scale > 0.0 {
            material.backdrop_capture_scale
        } else {
            Self::default().capture_scale
        };
        let ramp = (material.backdrop_flags & backdrop_flags::RAMP != 0).then(|| {
            let [a, b, c, d] = material.backdrop_ramp;
            if material.backdrop_flags & backdrop_flags::RAMP_RADIAL != 0 {
                crate::api::BlurRamp::radial([a, b], c, d)
            } else {
                crate::api::BlurRamp::linear([a, b], [c, d])
            }
        });
        Self {
            blur_radius: material.backdrop_blur_radius,
            capture_scale,
            ramp,
            algorithm: BlurAlgorithm::from_u32(material.backdrop_algorithm),
            vibrancy: material.backdrop_vibrancy,
            brightness: material.backdrop_brightness,
            noise_intensity: material.backdrop_noise,
            displacement_shape: material.displacement_shape,
            displacement_strength: material.displacement_strength,
            displacement_edge_strength: material.displacement_edge_strength,
            displacement_edge_width: material.displacement_edge_band[0],
            displacement_edge_pull: material.displacement_edge_band[1],
            displacement_ior: material.displacement_ior,
            corner_smoothing: material.corner_smoothing,
            glass_fill_color: Color::linear(
                material.backdrop_glass_fill_color[0],
                material.backdrop_glass_fill_color[1],
                material.backdrop_glass_fill_color[2],
                material.backdrop_glass_fill_color[3],
            ),
            tint: Color::linear(
                material.backdrop_tint[0],
                material.backdrop_tint[1],
                material.backdrop_tint[2],
                material.backdrop_tint[3],
            ),
            effect_strength: if material.backdrop_flags & backdrop_flags::EFFECT_STRENGTH_SET != 0 {
                material.backdrop_effect[0]
            } else {
                Self::default().effect_strength
            },
            noise_stable: material.backdrop_flags & backdrop_flags::NOISE_UNSTABLE == 0,
            blue_noise: material.backdrop_flags & backdrop_flags::BLUE_NOISE != 0,
            reduced_transparency: material.backdrop_flags & backdrop_flags::REDUCED_TRANSPARENCY
                != 0,
            filter_space: if material.backdrop_flags & backdrop_flags::FILTER_SRGB != 0 {
                crate::backend::BlendSpace::Srgb
            } else {
                crate::backend::BlendSpace::Linear
            },
            layer: material.backdrop_layer,
            rim_width: material.backdrop_rim[0],
            rim_brightness: material.backdrop_rim[1],
            rim_fill_color: Color::linear(
                material.backdrop_rim_fill_color[0],
                material.backdrop_rim_fill_color[1],
                material.backdrop_rim_fill_color[2],
                material.backdrop_rim_fill_color[3],
            ),
            sample_offset: [material.backdrop_sample[0], material.backdrop_sample[1]],
            sample_scale: if material.backdrop_sample[2] > 0.0 {
                material.backdrop_sample[2].max(1.0)
            } else {
                1.0
            },
            solid_fallback_color: (material.backdrop_flags & backdrop_flags::SOLID_FALLBACK_SET
                != 0)
                .then(|| {
                    Color::linear(
                        material.backdrop_solid_fallback[0],
                        material.backdrop_solid_fallback[1],
                        material.backdrop_solid_fallback[2],
                        material.backdrop_solid_fallback[3],
                    )
                }),
            adaptive: (material.backdrop_flags & backdrop_flags::ADAPTIVE != 0).then(|| {
                AdaptiveVibrancyConfig {
                    sample_radius: material.adaptive_sample_radius,
                    vibrancy_boost: material.adaptive_vibrancy_boost,
                    border_blend: material.adaptive_border_blend,
                    temporal_blend: material.adaptive_temporal_blend,
                    blend_mode: VibrancyBlendMode::from_u32(material.adaptive_blend_mode),
                }
            }),
        }
    }
}

/// Configuration for overlay/game UI mode.
///
/// Use this when integrating Lumina with a game engine to render UI
/// as an overlay texture that can be composited over the game scene.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct OverlayConfig {
    /// Texture format to use (must match game's format).
    pub format: wgpu::TextureFormat,
    /// Whether to use premultiplied alpha.
    pub premultiplied_alpha: bool,
    /// Enable backdrop blur effects (requires background texture access).
    pub backdrop_enabled: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            premultiplied_alpha: true,
            backdrop_enabled: false,
        }
    }
}

impl OverlayConfig {
    /// Builds an overlay configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this overlay configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Creates a new overlay configuration with the specified texture format.
    pub fn with_format(format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_algorithm_default_is_kawase() {
        assert_eq!(BlurAlgorithm::default(), BlurAlgorithm::Kawase);
    }

    #[test]
    fn blur_algorithm_repr_roundtrip() {
        // The #[repr(u32)] discriminants pin Kawase at 0 so a zero-init
        // QuadMaterial round-trips to the library default. Lock the
        // mapping — changing discriminants would silently corrupt every
        // saved material.
        assert_eq!(BlurAlgorithm::Kawase as u32, 0);
        assert_eq!(BlurAlgorithm::Gaussian as u32, 1);
        assert_eq!(BlurAlgorithm::DualFilter as u32, 2);

        assert_eq!(BlurAlgorithm::from_u32(0), BlurAlgorithm::Kawase);
        assert_eq!(BlurAlgorithm::from_u32(1), BlurAlgorithm::Gaussian);
        assert_eq!(BlurAlgorithm::from_u32(2), BlurAlgorithm::DualFilter);
        // Unknown discriminants fall back to Kawase rather than panicking.
        assert_eq!(BlurAlgorithm::from_u32(42), BlurAlgorithm::Kawase);
    }

    #[test]
    fn from_material_roundtrips_algorithm_and_downsample() {
        use crate::backend::materials::Material;

        for algorithm in [
            BlurAlgorithm::Kawase,
            BlurAlgorithm::Gaussian,
            BlurAlgorithm::DualFilter,
        ] {
            for capture in [0.125, 0.25, 0.5, 1.0] {
                let input = BackdropConfig {
                    algorithm,
                    capture_scale: capture,
                    blur_radius: 24.0,
                    vibrancy: 1.2,
                    brightness: 0.1,
                    ..Default::default()
                };
                let quad_material = Material::new().backdrop_blur(input).build().unwrap();
                let output = BackdropConfig::from_material(&quad_material);
                assert_eq!(
                    output.algorithm, algorithm,
                    "algorithm did not round-trip for {algorithm:?}"
                );
                assert!(
                    (output.capture_scale - capture).abs() < 1e-6,
                    "capture scale did not round-trip: {} != {}",
                    output.capture_scale,
                    capture
                );
            }
        }
    }

    #[test]
    fn from_material_roundtrips_noise_layer_fallback_and_adaptive() {
        use crate::backend::materials::Material;

        let input = BackdropConfig {
            blur_radius: 24.0,
            noise_intensity: 0.08,
            // false is the non-default value — exercises the inverted
            // NOISE_UNSTABLE bit encoding.
            noise_stable: false,
            blue_noise: true,
            layer: 3,
            reduced_transparency: true,
            solid_fallback_color: Some(Color::linear(0.2, 0.3, 0.4, 1.0)),
            adaptive: Some(AdaptiveVibrancyConfig {
                sample_radius: 2.0,
                vibrancy_boost: 0.4,
                border_blend: 0.7,
                temporal_blend: 0.25,
                blend_mode: VibrancyBlendMode::SoftLight,
            }),
            ..Default::default()
        };
        let quad = Material::new().backdrop_blur(input).build().unwrap();
        let output = BackdropConfig::from_material(&quad);

        assert!(
            !output.noise_stable,
            "noise_stable=false did not round-trip"
        );
        assert!(output.blue_noise, "blue_noise did not round-trip");
        assert!(
            output.reduced_transparency,
            "reduced_transparency did not round-trip"
        );
        assert_eq!(output.layer, 3, "layer did not round-trip");
        assert_eq!(
            output.solid_fallback_color,
            Some(Color::linear(0.2, 0.3, 0.4, 1.0)),
            "solid_fallback_color did not round-trip"
        );
        assert_eq!(
            BackdropConfig::from_material(
                &Material::new()
                    .backdrop_blur(BackdropConfig::default())
                    .build()
                    .unwrap()
            )
            .solid_fallback_color,
            None,
            "an unnamed fallback round-trips as unnamed, not as black"
        );
        let adaptive = output.adaptive.expect("adaptive did not round-trip");
        assert!((adaptive.sample_radius - 2.0).abs() < 1e-6);
        assert!((adaptive.vibrancy_boost - 0.4).abs() < 1e-6);
        assert!((adaptive.border_blend - 0.7).abs() < 1e-6);
        assert!((adaptive.temporal_blend - 0.25).abs() < 1e-6);
        assert_eq!(adaptive.blend_mode, VibrancyBlendMode::SoftLight);

        // A default config round-trips its own flag values: adaptive stays
        // None, noise_stable keeps its `true` library default, the rest
        // stay false.
        let plain = Material::new()
            .backdrop_blur(BackdropConfig::default())
            .build()
            .unwrap();
        let output = BackdropConfig::from_material(&plain);
        assert!(output.adaptive.is_none());
        assert!(
            output.noise_stable,
            "library default noise_stable=true survives"
        );
        assert!(!output.blue_noise && !output.reduced_transparency);
        assert_eq!(output.layer, 0);
    }

    #[test]
    fn vibrancy_blend_mode_repr_roundtrip() {
        for mode in [
            VibrancyBlendMode::Auto,
            VibrancyBlendMode::Lighten,
            VibrancyBlendMode::Darken,
            VibrancyBlendMode::Overlay,
            VibrancyBlendMode::SoftLight,
        ] {
            assert_eq!(VibrancyBlendMode::from_u32(mode as u32), mode);
        }
        assert_eq!(VibrancyBlendMode::from_u32(99), VibrancyBlendMode::Auto);
    }

    #[test]
    fn from_default_material_reads_library_defaults() {
        // A zero-init QuadMaterial must produce the library default
        // BackdropConfig values for algorithm + downsample. Without the
        // `0.0 → 0.5` sentinel handling in from_material, a freshly
        // defaulted material would round-trip to downsample = 0.0, which
        // breaks the blur dispatch.
        let qm = crate::backend::materials::QuadMaterial::DEFAULT;
        let cfg = BackdropConfig::from_material(&qm);
        assert_eq!(cfg.algorithm, BlurAlgorithm::Kawase);
        assert!((cfg.capture_scale - 0.5).abs() < 1e-6);
    }

    #[test]
    fn rim_round_trips_and_needs_the_material_pipeline() {
        let fill = Color::linear(0.9, 0.8, 0.7, 0.6);
        let config = BackdropConfig::default().rim(0.75, fill, 0.3);
        assert!(config.has_material_effects());
        assert!(!BackdropConfig::default().has_material_effects());
        let material = crate::backend::materials::Material::new()
            .backdrop_blur(config)
            .build()
            .expect("material builds");
        let back = BackdropConfig::from_material(&material);
        assert_eq!(back.rim_width, 0.75);
        assert_eq!(back.rim_brightness, 0.3);
        assert_eq!(back.rim_fill_color, fill);
    }

    #[test]
    fn edge_band_round_trips_and_pads_by_its_pull() {
        use crate::backend::materials::DisplacementShape;
        let config = BackdropConfig::default().edge_band(23.5, 3.5);
        assert_eq!(
            config.displacement_shape,
            DisplacementShape::EdgeBand as u32
        );
        let material = crate::backend::materials::Material::new()
            .backdrop_blur(config)
            .build()
            .expect("material builds");
        let back = BackdropConfig::from_material(&material);
        assert_eq!(back.displacement_shape, DisplacementShape::EdgeBand as u32);
        assert_eq!(back.displacement_edge_pull, 23.5);
        assert_eq!(back.displacement_edge_width, 3.5);
        // The band's reach is its pull, whatever the region size.
        assert_eq!(back.displacement_padding(100.0, 50.0), Some(31.5));
        assert_eq!(back.displacement_padding(1000.0, 500.0), Some(31.5));
        assert_eq!(
            BackdropConfig::default()
                .edge_band(0.0, 3.5)
                .displacement_padding(100.0, 50.0),
            None
        );
    }

    #[test]
    fn lens_padding_scales_with_the_region() {
        let mut lens = BackdropConfig::default();
        assert_eq!(lens.displacement_padding(100.0, 50.0), None);
        lens.displacement_shape = 1;
        lens.displacement_strength = 0.2;
        lens.displacement_edge_strength = 0.5;
        lens.displacement_ior = 1.5;
        // max(strength, edge) · ior · longest side, ceiled, plus 8.
        assert_eq!(lens.displacement_padding(100.0, 50.0), Some(83.0));
        assert_eq!(lens.displacement_padding(200.0, 50.0), Some(158.0));
        // A strength with no shape displaces nothing.
        lens.displacement_shape = 0;
        assert_eq!(lens.displacement_padding(100.0, 50.0), None);
    }

    #[test]
    fn filter_space_round_trips_through_the_material() {
        use crate::backend::BlendSpace;
        for space in [BlendSpace::Linear, BlendSpace::Srgb] {
            let material = crate::backend::materials::Material::new()
                .backdrop_blur(BackdropConfig::default().filter_space(space))
                .build()
                .expect("material builds");
            assert_eq!(BackdropConfig::from_material(&material).filter_space, space);
        }
    }

    #[test]
    fn ramp_round_trips_through_the_material() {
        use crate::api::BlurRamp;
        for ramp in [
            BlurRamp::vertical(),
            BlurRamp::linear([0.1, 0.2], [0.9, 0.7]),
            BlurRamp::radial([0.5, 0.4], 0.1, 0.8),
        ] {
            let config = BackdropConfig::default().blur_radius(12.0).ramp(ramp);
            let material = crate::backend::materials::Material::new()
                .backdrop_blur(config)
                .build()
                .expect("material builds");
            let back = BackdropConfig::from_material(&material);
            assert_eq!(back.ramp, Some(ramp));
            assert!((back.blur_radius - 12.0).abs() < 1e-6);
        }
        let plain = crate::backend::materials::Material::new()
            .backdrop_blur(BackdropConfig::default())
            .build()
            .expect("material builds");
        assert_eq!(BackdropConfig::from_material(&plain).ramp, None);
    }

    #[test]
    fn a_ramp_captures_at_full_density_and_the_scale_clamps() {
        let ramped = BackdropConfig::default().ramp(crate::api::BlurRamp::vertical());
        assert_eq!(ramped.capture_scale, 1.0);
        // A caller may still trade the sharp end for speed afterwards.
        assert_eq!(ramped.capture_scale(0.5).capture_scale, 0.5);
        assert_eq!(
            BackdropConfig::default().capture_scale(0.01).capture_scale,
            0.125
        );
        assert_eq!(
            BackdropConfig::default().capture_scale(3.0).capture_scale,
            1.0
        );
    }

    #[test]
    fn a_ramped_config_requires_the_pyramid_pipeline() {
        let ramped = BackdropConfig::default().ramp(crate::api::BlurRamp::vertical());
        assert!(ramped.required_pipelines().contains(&Pipeline::MipPyramid));
        assert!(!ramped.required_pipelines().contains(&Pipeline::Kawase));
        assert!(
            !BackdropConfig::default()
                .required_pipelines()
                .contains(&Pipeline::MipPyramid)
        );
    }

    #[test]
    fn backdrop_config_default_values() {
        let config = BackdropConfig::default();
        assert_eq!(config.algorithm, BlurAlgorithm::Kawase);
        assert!((config.blur_radius - 10.0).abs() < 0.001);
        assert!((config.capture_scale - 0.5).abs() < 0.001);
        assert!((config.vibrancy - 1.0).abs() < 0.001);
        assert!((config.brightness - 0.0).abs() < 0.001);
        assert!((config.noise_intensity - 0.0).abs() < 0.001);
        assert!(config.noise_stable);
        assert_eq!(config.layer, 0);
        assert!(config.filter_space.is_linear());
    }

    #[test]
    fn overlay_config_default_values() {
        let config = OverlayConfig::default();
        assert_eq!(config.format, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert!(config.premultiplied_alpha);
        assert!(!config.backdrop_enabled);
    }

    #[test]
    fn overlay_config_with_format() {
        let config = OverlayConfig::with_format(wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(config.format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert!(config.premultiplied_alpha); // Defaults preserved
    }

    #[test]
    fn required_pipelines_default_needs_kawase() {
        let config = BackdropConfig::default();
        let pipelines = config.required_pipelines();
        assert!(pipelines.contains(&Pipeline::Blit));
        assert!(pipelines.contains(&Pipeline::Kawase));
        // The default is a pure blur: no material processing to composite.
        assert!(!pipelines.contains(&Pipeline::Material));
    }

    #[test]
    fn required_pipelines_frosted_glass_needs_material() {
        let config = BackdropConfig::frosted_glass();
        let pipelines = config.required_pipelines();
        assert!(pipelines.contains(&Pipeline::Blit));
        assert!(pipelines.contains(&Pipeline::Kawase));
        // Frosted glass has vibrancy=1.8, needs Material
        assert!(pipelines.contains(&Pipeline::Material));
    }

    #[test]
    fn required_pipelines_gaussian_algorithm() {
        let config = BackdropConfig {
            algorithm: BlurAlgorithm::Gaussian,
            ..Default::default()
        };
        let pipelines = config.required_pipelines();
        assert!(pipelines.contains(&Pipeline::Blur));
        assert!(!pipelines.contains(&Pipeline::Kawase));
    }

    #[test]
    fn required_pipelines_dual_filter_algorithm() {
        let config = BackdropConfig {
            algorithm: BlurAlgorithm::DualFilter,
            ..Default::default()
        };
        let pipelines = config.required_pipelines();
        assert!(pipelines.contains(&Pipeline::DualFilter));
        assert!(!pipelines.contains(&Pipeline::Kawase));
    }

    #[test]
    fn required_pipelines_no_blur_skips_blur_pipeline() {
        let config = BackdropConfig {
            blur_radius: 0.0,
            vibrancy: 1.0,
            brightness: 0.0,
            noise_intensity: 0.0,
            ..Default::default()
        };
        let pipelines = config.required_pipelines();
        assert!(pipelines.contains(&Pipeline::Blit));
        assert!(!pipelines.contains(&Pipeline::Kawase));
        assert!(!pipelines.contains(&Pipeline::Blur));
        assert!(!pipelines.contains(&Pipeline::Material));
    }

    #[test]
    fn describe_frosted_glass() {
        let config = BackdropConfig::frosted_glass();
        assert_eq!(config.describe(), "frosted_glass()");
    }

    #[test]
    fn describe_vibrant_dark() {
        let config = BackdropConfig::vibrant_dark();
        assert_eq!(config.describe(), "vibrant_dark()");
    }

    #[test]
    fn describe_custom_blur_with_vibrancy() {
        let config = BackdropConfig {
            blur_radius: 15.0,
            vibrancy: 1.5,
            ..Default::default()
        };
        assert_eq!(config.describe(), "backdrop blur with vibrancy");
    }

    #[test]
    fn describe_simple_blur() {
        let config = BackdropConfig {
            blur_radius: 15.0,
            vibrancy: 1.0,
            brightness: 0.0,
            tint: Color::linear(1.0, 1.0, 1.0, 1.0),
            ..Default::default()
        };
        assert_eq!(config.describe(), "backdrop blur");
    }

    // ========================================================================
    // Adaptive Vibrancy Tests
    // ========================================================================

    #[test]
    fn vibrancy_blend_mode_default_is_auto() {
        assert_eq!(VibrancyBlendMode::default(), VibrancyBlendMode::Auto);
    }

    #[test]
    fn adaptive_vibrancy_config_defaults() {
        let config = AdaptiveVibrancyConfig::default();
        assert!((config.sample_radius - 1.0).abs() < 0.001);
        assert!((config.vibrancy_boost - 0.0).abs() < 0.001);
        assert!((config.border_blend - 0.0).abs() < 0.001);
        assert!((config.temporal_blend - 0.2).abs() < 0.001);
        assert_eq!(config.blend_mode, VibrancyBlendMode::Auto);
    }

    #[test]
    fn adaptive_game_hud_preset() {
        let config = AdaptiveVibrancyConfig::game_hud();
        assert!((config.temporal_blend - 0.3).abs() < 0.001);
        assert!((config.border_blend - 0.2).abs() < 0.001);
    }

    #[test]
    fn adaptive_augmented_reality_preset() {
        let config = AdaptiveVibrancyConfig::augmented_reality();
        assert!((config.sample_radius - 2.0).abs() < 0.001);
        assert!((config.temporal_blend - 0.4).abs() < 0.001);
        assert!((config.border_blend - 0.3).abs() < 0.001);
    }

    #[test]
    fn adaptive_virtual_reality_preset() {
        let config = AdaptiveVibrancyConfig::virtual_reality();
        assert!((config.temporal_blend - 0.25).abs() < 0.001);
        assert!((config.border_blend - 0.15).abs() < 0.001);
    }

    #[test]
    fn backdrop_game_hud_preset() {
        let config = BackdropConfig::game_hud();
        assert!(config.adaptive.is_some());
        assert!(config.uses_adaptive());
        // Based on frosted_glass
        assert!((config.vibrancy - 1.8).abs() < 0.01);
    }

    #[test]
    fn backdrop_augmented_reality_preset() {
        let config = BackdropConfig::augmented_reality();
        assert!(config.adaptive.is_some());
        // Based on ultra_thin
        assert!((config.blur_radius - 30.0).abs() < 0.01);
    }

    #[test]
    fn backdrop_virtual_reality_preset() {
        let config = BackdropConfig::virtual_reality();
        assert!(config.adaptive.is_some());
        // Based on frosted_glass
        assert!((config.vibrancy - 1.8).abs() < 0.01);
    }

    #[test]
    fn with_temporal_creates_adaptive() {
        let config = BackdropConfig::frosted_glass().with_temporal(0.35);
        assert!(config.adaptive.is_some());
        let adaptive = config.adaptive.unwrap();
        assert!((adaptive.temporal_blend - 0.35).abs() < 0.001);
    }

    #[test]
    fn with_temporal_preserves_existing_adaptive() {
        let config = BackdropConfig::game_hud().with_temporal(0.5);
        let adaptive = config.adaptive.unwrap();
        assert!((adaptive.temporal_blend - 0.5).abs() < 0.001);
        // Other settings should be preserved from game_hud
        assert!((adaptive.border_blend - 0.2).abs() < 0.001);
    }

    #[test]
    fn with_adaptive_enables_defaults() {
        let config = BackdropConfig::frosted_glass().with_adaptive();
        assert!(config.adaptive.is_some());
        let adaptive = config.adaptive.unwrap();
        assert!((adaptive.temporal_blend - 0.2).abs() < 0.001); // Default
    }

    #[test]
    fn with_adaptive_config_sets_custom() {
        let custom = AdaptiveVibrancyConfig {
            sample_radius: 1.5,
            temporal_blend: 0.35,
            blend_mode: VibrancyBlendMode::Overlay,
            ..Default::default()
        };
        let config = BackdropConfig::frosted_glass().with_adaptive_config(custom);
        let adaptive = config.adaptive.unwrap();
        assert!((adaptive.sample_radius - 1.5).abs() < 0.001);
        assert_eq!(adaptive.blend_mode, VibrancyBlendMode::Overlay);
    }

    #[test]
    fn scaled_for_quality_clamps_sample_radius_performance() {
        let config = AdaptiveVibrancyConfig {
            sample_radius: 2.0,
            temporal_blend: 0.4,
            ..Default::default()
        };
        let scaled = config.scaled_for_quality(MaterialQuality::Performance);
        assert!((scaled.sample_radius - 1.0).abs() < 0.001); // Clamped to 1.0
        assert!((scaled.temporal_blend - 0.4).abs() < 0.001); // Never touched
    }

    #[test]
    fn scaled_for_quality_clamps_sample_radius_balanced() {
        let config = AdaptiveVibrancyConfig {
            sample_radius: 2.0,
            ..Default::default()
        };
        let scaled = config.scaled_for_quality(MaterialQuality::Balanced);
        assert!((scaled.sample_radius - 1.5).abs() < 0.001); // Clamped to 1.5
    }

    #[test]
    fn scaled_for_quality_preserves_sample_radius_quality() {
        let config = AdaptiveVibrancyConfig {
            sample_radius: 2.0,
            ..Default::default()
        };
        let scaled = config.scaled_for_quality(MaterialQuality::Quality);
        assert!((scaled.sample_radius - 2.0).abs() < 0.001); // Preserved
    }

    #[test]
    fn temporal_blend_never_scaled() {
        // This is a critical correctness test - temporal_blend should NEVER
        // be reduced by quality scaling because it's a correctness feature,
        // not a luxury feature.
        for quality in [
            MaterialQuality::Performance,
            MaterialQuality::Balanced,
            MaterialQuality::Quality,
            MaterialQuality::Ultra,
        ] {
            let config = AdaptiveVibrancyConfig {
                temporal_blend: 0.4,
                ..Default::default()
            };
            let scaled = config.scaled_for_quality(quality);
            assert!(
                (scaled.temporal_blend - 0.4).abs() < 0.001,
                "temporal_blend was modified for {:?}",
                quality
            );
        }
    }

    #[test]
    fn describe_game_hud() {
        let config = BackdropConfig::game_hud();
        assert_eq!(config.describe(), "game_hud()");
    }

    #[test]
    fn describe_augmented_reality() {
        let config = BackdropConfig::augmented_reality();
        assert_eq!(config.describe(), "augmented_reality()");
    }

    #[test]
    fn describe_virtual_reality() {
        let config = BackdropConfig::virtual_reality();
        assert_eq!(config.describe(), "virtual_reality()");
    }

    #[test]
    fn describe_custom_adaptive() {
        let config = BackdropConfig::frosted_glass().with_temporal(0.15);
        assert_eq!(config.describe(), "backdrop blur with adaptive vibrancy");
    }

    #[test]
    fn backdrop_default_has_no_adaptive() {
        let config = BackdropConfig::default();
        assert!(config.adaptive.is_none());
        assert!(!config.uses_adaptive());
    }

    // ========================================================================
    // has_material_effects Tests
    // ========================================================================

    #[test]
    fn has_material_effects_default_is_false() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: 0.0,
            noise_intensity: 0.0,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(!config.has_material_effects());
    }

    #[test]
    fn has_material_effects_vibrancy_above_threshold() {
        let config = BackdropConfig {
            vibrancy: 1.5,
            ..Default::default()
        };
        assert!(config.has_material_effects());
    }

    #[test]
    fn has_material_effects_vibrancy_within_epsilon() {
        let config = BackdropConfig {
            vibrancy: 1.0005,
            brightness: 0.0,
            noise_intensity: 0.0,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(!config.has_material_effects());
    }

    #[test]
    fn has_material_effects_brightness_positive() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: 0.1,
            noise_intensity: 0.0,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(config.has_material_effects());
    }

    #[test]
    fn has_material_effects_brightness_negative() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: -0.1,
            noise_intensity: 0.0,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(config.has_material_effects());
    }

    #[test]
    fn has_material_effects_brightness_within_epsilon() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: 0.0005,
            noise_intensity: 0.0,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(!config.has_material_effects());
    }

    #[test]
    fn has_material_effects_noise() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: 0.0,
            noise_intensity: 0.05,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(config.has_material_effects());
    }

    #[test]
    fn has_material_effects_noise_within_epsilon() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: 0.0,
            noise_intensity: 0.0005,
            displacement_shape: 0,
            ..Default::default()
        };
        assert!(!config.has_material_effects());
    }

    #[test]
    fn has_material_effects_displacement() {
        let config = BackdropConfig {
            vibrancy: 1.0,
            brightness: 0.0,
            noise_intensity: 0.0,
            displacement_shape: 1,
            ..Default::default()
        };
        assert!(config.has_material_effects());
    }

    #[test]
    fn has_material_effects_frosted_glass() {
        assert!(BackdropConfig::frosted_glass().has_material_effects());
    }

    #[test]
    fn has_material_effects_vibrant_dark() {
        assert!(BackdropConfig::vibrant_dark().has_material_effects());
    }

    #[test]
    fn has_material_effects_ultra_thin() {
        assert!(BackdropConfig::ultra_thin().has_material_effects());
    }

    #[test]
    fn has_material_effects_thick() {
        assert!(BackdropConfig::thick().has_material_effects());
    }

    #[test]
    fn effective_capture_scale_forces_full_res_for_zero_blur() {
        let zero = BackdropConfig::default().blur_radius(0.0);
        assert_eq!(zero.capture_scale, 0.5);
        assert_eq!(zero.effective_capture_scale(), 1.0);

        let zero_low = BackdropConfig::default()
            .blur_radius(0.0)
            .capture_scale(0.25);
        assert_eq!(zero_low.effective_capture_scale(), 1.0);

        let blurred = BackdropConfig::default().blur_radius(8.0);
        assert_eq!(blurred.effective_capture_scale(), 0.5);

        let ramped = BackdropConfig::default()
            .blur_radius(0.0)
            .ramp(crate::api::BlurRamp::vertical())
            .capture_scale(0.5);
        assert_eq!(ramped.effective_capture_scale(), 0.5);
    }
}
