//! Configuration types for compositor effects.

use crate::api::Color;
use crate::backend::pipelines::Pipeline;

// ============================================================================
// Feedback Effect Configuration
// ============================================================================

/// Warp modes for feedback texture distortion.
///
/// These shader-based distortions are applied to the feedback texture
/// before compositing, creating classic visual effects.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WarpMode {
    /// No distortion - feedback is applied without spatial transformation.
    None,

    /// Radial fisheye/barrel distortion.
    ///
    /// Positive strength creates barrel distortion (bulge outward).
    /// Negative strength creates pincushion distortion (pinch inward).
    ///
    /// Range: -0.5 to 0.5 for subtle effects.
    Radial {
        /// Distortion strength. 0.0 = no distortion.
        strength: f32,
    },

    /// Spiral/swirl distortion around a center point.
    ///
    /// Creates a twisting effect that rotates pixels based on their
    /// distance from the center.
    Swirl {
        /// Swirl strength in radians per unit distance.
        strength: f32,
        /// Center point in normalized coordinates (0.5, 0.5 = center).
        center: [f32; 2],
    },

    /// Sine wave displacement.
    ///
    /// Displaces pixels based on a sinusoidal wave pattern,
    /// creating ripple or wave effects.
    Wave {
        /// Wave amplitude in normalized UV units.
        amplitude: f32,
        /// Wave frequency (number of waves across the texture).
        frequency: f32,
        /// Wave phase offset (animating this creates moving waves).
        phase: f32,
    },
}

impl Default for WarpMode {
    fn default() -> Self {
        Self::None
    }
}

/// Configuration for render-to-texture feedback effects.
///
/// Feedback effects feed the previous frame back into the current frame
/// with optional transformations, creating iconic visualizer effects:
///
/// - **Infinite tunnels** - Zoom slightly each frame
/// - **Motion blur/trails** - High decay with no transform
/// - **Kaleidoscope** - Rotation with high decay
/// - **Psychedelic warp** - Combine warp modes with transforms
///
/// # Example
///
/// ```ignore
/// // Classic tunnel effect
/// compositor.enable_feedback(FeedbackConfig {
///     decay: 0.95,
///     zoom: 1.02,
///     rotation: 0.5_f32.to_radians(),
///     warp: WarpMode::Radial { strength: 0.01 },
///     ..Default::default()
/// });
///
/// // Simple motion trails
/// compositor.enable_feedback(FeedbackConfig {
///     decay: 0.9,
///     ..Default::default()
/// });
///
/// // Disable feedback
/// compositor.disable_feedback();
/// ```
///
/// # Performance
///
/// Feedback adds one texture copy per frame plus warp shader cost:
/// - No warp: ~0.1ms
/// - Radial/Swirl: ~0.2ms
/// - Wave: ~0.3ms
///
/// These are approximate values for 1080p at 60fps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeedbackConfig {
    /// Alpha decay per frame.
    ///
    /// Controls how quickly previous frames fade:
    /// - `1.0` = No fade (infinite persistence)
    /// - `0.95` = Slow fade (classic visualizer look)
    /// - `0.5` = Fast fade (short trails)
    /// - `0.0` = No persistence (feedback disabled)
    ///
    /// Default: 0.95
    pub decay: f32,

    /// Zoom factor per frame.
    ///
    /// - `1.0` = No zoom
    /// - `>1.0` = Zoom in (tunnel effect, things appear to approach)
    /// - `<1.0` = Zoom out (things recede)
    ///
    /// Typical values: 1.01 to 1.05 for subtle tunnels.
    ///
    /// Default: 1.0
    pub zoom: f32,

    /// Rotation per frame in radians.
    ///
    /// Positive = counter-clockwise rotation.
    /// Typical values: 0.01 to 0.05 radians for slow spin.
    ///
    /// Default: 0.0
    pub rotation: f32,

    /// Translation offset per frame in normalized coordinates.
    ///
    /// [0.0, 0.0] = no translation
    /// [0.01, 0.0] = drift right
    /// [0.0, -0.01] = drift up
    ///
    /// Default: [0.0, 0.0]
    pub translation: [f32; 2],

    /// Warp/distortion mode.
    ///
    /// Applied after zoom/rotation/translation.
    ///
    /// Default: WarpMode::None
    pub warp: WarpMode,

    /// Blend mode for compositing feedback onto the scene.
    ///
    /// - `true` = Additive blend (bright areas accumulate)
    /// - `false` = Normal alpha blend (standard compositing)
    ///
    /// Default: false
    pub additive_blend: bool,
}

impl Default for FeedbackConfig {
    fn default() -> Self {
        Self {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        }
    }
}

impl FeedbackConfig {
    /// Creates a classic tunnel effect.
    ///
    /// Slow zoom in with subtle rotation creates the iconic
    /// infinite tunnel visualization.
    pub fn tunnel() -> Self {
        Self {
            decay: 0.96,
            zoom: 1.015,
            rotation: 0.005,
            warp: WarpMode::Radial { strength: 0.005 },
            ..Default::default()
        }
    }

    /// Creates simple motion trails without transformation.
    ///
    /// Previous frames fade gradually, leaving ghost images
    /// of moving elements.
    pub fn trails() -> Self {
        Self {
            decay: 0.85,
            ..Default::default()
        }
    }

    /// Creates a psychedelic swirl effect.
    ///
    /// Combines rotation with swirl warp for a trippy,
    /// spiraling visualization.
    pub fn psychedelic() -> Self {
        Self {
            decay: 0.92,
            zoom: 1.01,
            rotation: 0.02,
            warp: WarpMode::Swirl {
                strength: 0.15,
                center: [0.5, 0.5],
            },
            ..Default::default()
        }
    }

    /// Creates a ripple/water effect.
    ///
    /// Wave distortion creates expanding ripple patterns.
    /// Animate the phase parameter for moving waves.
    pub fn ripple(phase: f32) -> Self {
        Self {
            decay: 0.9,
            warp: WarpMode::Wave {
                amplitude: 0.01,
                frequency: 8.0,
                phase,
            },
            ..Default::default()
        }
    }

    /// Returns true if this configuration would have any visible effect.
    ///
    /// Feedback is effectively disabled if decay is 0.
    pub fn is_active(&self) -> bool {
        self.decay > 0.0
    }

    /// Returns true if any spatial transformation is applied.
    pub fn has_transform(&self) -> bool {
        (self.zoom - 1.0).abs() > 0.0001
            || self.rotation.abs() > 0.0001
            || self.translation[0].abs() > 0.0001
            || self.translation[1].abs() > 0.0001
    }

    /// Returns true if warp distortion is applied.
    pub fn has_warp(&self) -> bool {
        !matches!(self.warp, WarpMode::None)
    }
}

// ============================================================================
// Enums
// ============================================================================

/// Blur algorithm selection for backdrop effects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BlurAlgorithm {
    /// Classic Gaussian blur with separable passes.
    /// Highest quality, highest cost. Best for small radii (σ < 8).
    Gaussian,
    /// Kawase blur using iterative box filtering.
    /// ~7× faster than Gaussian with near-identical results.
    /// Best for most use cases.
    #[default]
    Kawase,
    /// Dual-filter blur (downsample then upsample chain).
    /// ~14× faster than Gaussian. Best for very large blur radii.
    DualFilter,
}

/// Material quality presets for performance scaling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MaterialQuality {
    /// Fastest. Kawase 2 iterations, no linear space.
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
    /// - `1.0` = hard cutoff edge (0.5px feather)
    ///
    /// Controls the smoothstep width at the panel boundary using SDF.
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

/// Configuration for backdrop blur effects with Apple-style vibrancy.
///
/// This controls the multi-pass blur applied to content behind UI elements,
/// similar to CSS `backdrop-filter: blur()` but with additional material
/// properties for high-quality Apple-style visual effects.
#[derive(Debug, Clone, Copy)]
pub struct BackdropConfig {
    // === Blur Settings ===

    /// Blur strength. Interpretation depends on algorithm:
    /// - Gaussian: sigma value (0.0-50.0)
    /// - Kawase: iteration count derived from this (maps to visual equivalence)
    /// - DualFilter: number of levels derived from this
    ///
    /// Default: 20.0
    pub blur_radius: f32,

    /// Downsample factor for blur (0.5 = half size, 0.25 = quarter).
    /// Lower values improve performance but reduce quality.
    /// Range: 0.125-1.0. Default: 0.5
    pub downsample_factor: f32,

    /// Blur algorithm to use.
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

    /// Tint color applied after blur (premultiplied alpha).
    /// Default: white at 78% opacity
    pub tint: Color,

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

    /// Process blur in linear color space.
    /// Prevents dark halos around bright objects.
    /// Default: true
    pub linear_space: bool,

    // === Accessibility ===

    /// Reduced transparency mode for accessibility.
    /// When enabled, uses a solid color instead of blur effects.
    /// Respects platform preferences (macOS "Reduce transparency").
    /// Default: false
    pub reduced_transparency: bool,

    /// Solid fallback color when reduced_transparency is enabled.
    /// Default: light gray (95% white, opaque)
    pub solid_fallback_color: Color,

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
}

impl Default for BackdropConfig {
    fn default() -> Self {
        Self {
            blur_radius: 20.0,
            downsample_factor: 0.5,
            algorithm: BlurAlgorithm::Kawase,
            vibrancy: 1.0,
            brightness: 0.0,
            tint: Color::new(1.0, 1.0, 1.0, 0.78),
            noise_intensity: 0.0,
            noise_stable: true,
            blue_noise: false,
            layer: 0,
            linear_space: true,
            reduced_transparency: false,
            solid_fallback_color: Color::new(0.95, 0.95, 0.95, 1.0),
            adaptive: None,
        }
    }
}

impl BackdropConfig {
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
                linear_space: false,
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

    /// Apple-style light frosted glass material.
    ///
    /// A bright, translucent material with enhanced vibrancy, similar to
    /// macOS window backgrounds and iOS control backgrounds.
    pub fn frosted_glass() -> Self {
        Self {
            blur_radius: 20.0,
            vibrancy: 1.8,
            brightness: 0.05,
            tint: Color::new(1.0, 1.0, 1.0, 0.72),
            noise_intensity: 0.025,
            ..Default::default()
        }
    }

    /// Apple-style dark vibrant material.
    ///
    /// A dark, translucent material that lets background colors show through
    /// while maintaining contrast, similar to macOS dark mode sidebars.
    pub fn vibrant_dark() -> Self {
        Self {
            blur_radius: 20.0,
            vibrancy: 1.6,
            brightness: -0.15,
            tint: Color::new(0.15, 0.15, 0.15, 0.85),
            noise_intensity: 0.03,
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
            tint: Color::new(1.0, 1.0, 1.0, 0.4),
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
            tint: Color::new(0.9, 0.9, 0.92, 0.9),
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

    /// Enable reduced transparency mode for accessibility.
    ///
    /// When enabled, the backdrop uses a solid color instead of blur effects.
    /// This improves readability for users who have reduced motion/transparency
    /// preferences enabled in their system settings.
    ///
    /// # Arguments
    /// * `solid_color` - The solid color to use. If None, uses the default light gray.
    pub fn with_reduced_transparency(mut self, solid_color: Option<Color>) -> Self {
        self.reduced_transparency = true;
        if let Some(color) = solid_color {
            self.solid_fallback_color = color;
        }
        self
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

    /// Returns whether this configuration uses adaptive vibrancy.
    #[inline]
    pub fn uses_adaptive(&self) -> bool {
        self.adaptive.is_some()
    }

    /// Returns whether this configuration should use solid color fallback.
    ///
    /// This is true when `reduced_transparency` is enabled.
    #[inline]
    pub fn uses_solid_fallback(&self) -> bool {
        self.reduced_transparency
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

        // Blur pipeline based on algorithm (if blur is enabled)
        if self.blur_radius > 0.0 {
            match self.algorithm {
                BlurAlgorithm::Gaussian => required.push(Pipeline::Blur),
                BlurAlgorithm::Kawase => required.push(Pipeline::Kawase),
                BlurAlgorithm::DualFilter => required.push(Pipeline::DualFilter),
            }
        }

        // Material pipeline needed for post-blur processing effects
        let needs_material = self.vibrancy != 1.0
            || self.brightness != 0.0
            || self.noise_intensity > 0.0
            || self.tint.a < 1.0; // Non-opaque tint requires material compositing

        if needs_material {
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
            && (self.tint.a - 0.72).abs() < 0.01;

        let is_vibrant_dark = (self.vibrancy - 1.6).abs() < 0.01
            && (self.brightness - (-0.15)).abs() < 0.01
            && (self.tint.a - 0.85).abs() < 0.01;

        let is_ultra_thin = (self.vibrancy - 1.3).abs() < 0.01
            && (self.blur_radius - 30.0).abs() < 0.01
            && (self.tint.a - 0.4).abs() < 0.01;

        let is_thick = (self.vibrancy - 1.5).abs() < 0.01
            && (self.blur_radius - 40.0).abs() < 0.01
            && (self.tint.a - 0.9).abs() < 0.01;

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
    pub fn with_material_overrides(mut self, material: &crate::backend::materials::QuadMaterial) -> Self {
        // Override vibrancy if material has a non-default value (default is 1.0)
        if (material.backdrop_vibrancy - 1.0).abs() > 0.001 {
            self.vibrancy = material.backdrop_vibrancy;
        }

        // Override tint if material has a non-default value (default is transparent)
        let tint = Color::from_rgba(
            material.backdrop_tint[0],
            material.backdrop_tint[1],
            material.backdrop_tint[2],
            material.backdrop_tint[3],
        );
        if tint.a > 0.001 {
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
        Self {
            blur_radius: material.backdrop_blur_radius,
            vibrancy: material.backdrop_vibrancy,
            brightness: material.backdrop_brightness,
            noise_intensity: material.backdrop_noise,
            tint: Color::from_rgba(
                material.backdrop_tint[0],
                material.backdrop_tint[1],
                material.backdrop_tint[2],
                material.backdrop_tint[3],
            ),
            ..Default::default()
        }
    }
}

/// Configuration for overlay/game UI mode.
///
/// Use this when integrating Lumina with a game engine to render UI
/// as an overlay texture that can be composited over the game scene.
#[derive(Debug, Clone)]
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
    fn backdrop_config_default_values() {
        let config = BackdropConfig::default();
        assert_eq!(config.algorithm, BlurAlgorithm::Kawase);
        assert!((config.blur_radius - 20.0).abs() < 0.001);
        assert!((config.downsample_factor - 0.5).abs() < 0.001);
        assert!((config.vibrancy - 1.0).abs() < 0.001);
        assert!((config.brightness - 0.0).abs() < 0.001);
        assert!((config.noise_intensity - 0.0).abs() < 0.001);
        assert!(config.noise_stable);
        assert_eq!(config.layer, 0);
        assert!(config.linear_space);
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
        // Default has non-opaque tint (0.78 alpha), so needs Material
        assert!(pipelines.contains(&Pipeline::Material));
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
            tint: Color::new(1.0, 1.0, 1.0, 1.0), // Opaque tint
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
            tint: Color::new(1.0, 1.0, 1.0, 1.0),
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
    // Feedback Effect Configuration Tests
    // ========================================================================

    #[test]
    fn warp_mode_default_is_none() {
        assert_eq!(WarpMode::default(), WarpMode::None);
    }

    #[test]
    fn warp_mode_radial_stores_strength() {
        let warp = WarpMode::Radial { strength: 0.25 };
        if let WarpMode::Radial { strength } = warp {
            assert!((strength - 0.25).abs() < 0.001);
        } else {
            panic!("Expected WarpMode::Radial");
        }
    }

    #[test]
    fn warp_mode_swirl_stores_strength_and_center() {
        let warp = WarpMode::Swirl {
            strength: 0.5,
            center: [0.3, 0.7],
        };
        if let WarpMode::Swirl { strength, center } = warp {
            assert!((strength - 0.5).abs() < 0.001);
            assert!((center[0] - 0.3).abs() < 0.001);
            assert!((center[1] - 0.7).abs() < 0.001);
        } else {
            panic!("Expected WarpMode::Swirl");
        }
    }

    #[test]
    fn warp_mode_wave_stores_all_params() {
        let warp = WarpMode::Wave {
            amplitude: 0.02,
            frequency: 5.0,
            phase: 1.5,
        };
        if let WarpMode::Wave {
            amplitude,
            frequency,
            phase,
        } = warp
        {
            assert!((amplitude - 0.02).abs() < 0.001);
            assert!((frequency - 5.0).abs() < 0.001);
            assert!((phase - 1.5).abs() < 0.001);
        } else {
            panic!("Expected WarpMode::Wave");
        }
    }

    #[test]
    fn feedback_config_default_values() {
        let config = FeedbackConfig::default();
        assert!((config.decay - 0.95).abs() < 0.001);
        assert!((config.zoom - 1.0).abs() < 0.001);
        assert!((config.rotation - 0.0).abs() < 0.001);
        assert!((config.translation[0] - 0.0).abs() < 0.001);
        assert!((config.translation[1] - 0.0).abs() < 0.001);
        assert_eq!(config.warp, WarpMode::None);
        assert!(!config.additive_blend);
    }

    #[test]
    fn feedback_config_tunnel_preset() {
        let config = FeedbackConfig::tunnel();
        assert!(config.zoom > 1.0, "tunnel should zoom in");
        assert!(config.rotation > 0.0, "tunnel should rotate");
        assert!((config.decay - 0.96).abs() < 0.001);
        // Tunnel uses radial warp
        if let WarpMode::Radial { strength } = config.warp {
            assert!(strength > 0.0);
        } else {
            panic!("tunnel() should use WarpMode::Radial");
        }
    }

    #[test]
    fn feedback_config_trails_preset() {
        let config = FeedbackConfig::trails();
        assert!((config.decay - 0.85).abs() < 0.001);
        assert!((config.zoom - 1.0).abs() < 0.001, "trails should not zoom");
        assert!(
            (config.rotation - 0.0).abs() < 0.001,
            "trails should not rotate"
        );
        assert_eq!(config.warp, WarpMode::None, "trails should not warp");
    }

    #[test]
    fn feedback_config_psychedelic_preset() {
        let config = FeedbackConfig::psychedelic();
        assert!(config.rotation > 0.0, "psychedelic should rotate");
        // Psychedelic uses swirl warp
        if let WarpMode::Swirl { strength, center } = config.warp {
            assert!(strength > 0.0);
            assert!((center[0] - 0.5).abs() < 0.001, "center should be middle");
            assert!((center[1] - 0.5).abs() < 0.001, "center should be middle");
        } else {
            panic!("psychedelic() should use WarpMode::Swirl");
        }
    }

    #[test]
    fn feedback_config_ripple_preset() {
        let initial_phase = 2.5;
        let config = FeedbackConfig::ripple(initial_phase);
        // Ripple uses wave warp
        if let WarpMode::Wave {
            amplitude,
            frequency,
            phase,
        } = config.warp
        {
            assert!(amplitude > 0.0);
            assert!(frequency > 0.0);
            assert!((phase - initial_phase).abs() < 0.001);
        } else {
            panic!("ripple() should use WarpMode::Wave");
        }
    }

    #[test]
    fn feedback_config_is_active_with_positive_decay() {
        let config = FeedbackConfig {
            decay: 0.5,
            ..Default::default()
        };
        assert!(config.is_active());
    }

    #[test]
    fn feedback_config_is_not_active_with_zero_decay() {
        let config = FeedbackConfig {
            decay: 0.0,
            ..Default::default()
        };
        assert!(!config.is_active());
    }

    #[test]
    fn feedback_config_has_transform_with_zoom() {
        let config = FeedbackConfig {
            zoom: 1.05,
            ..Default::default()
        };
        assert!(config.has_transform());
    }

    #[test]
    fn feedback_config_has_transform_with_rotation() {
        let config = FeedbackConfig {
            rotation: 0.01,
            ..Default::default()
        };
        assert!(config.has_transform());
    }

    #[test]
    fn feedback_config_has_transform_with_translation() {
        let config = FeedbackConfig {
            translation: [0.01, 0.0],
            ..Default::default()
        };
        assert!(config.has_transform());
    }

    #[test]
    fn feedback_config_no_transform_when_default() {
        let config = FeedbackConfig::default();
        assert!(!config.has_transform());
    }

    #[test]
    fn feedback_config_has_warp_with_radial() {
        let config = FeedbackConfig {
            warp: WarpMode::Radial { strength: 0.01 },
            ..Default::default()
        };
        assert!(config.has_warp());
    }

    #[test]
    fn feedback_config_has_warp_with_swirl() {
        let config = FeedbackConfig {
            warp: WarpMode::Swirl {
                strength: 0.5,
                center: [0.5, 0.5],
            },
            ..Default::default()
        };
        assert!(config.has_warp());
    }

    #[test]
    fn feedback_config_has_warp_with_wave() {
        let config = FeedbackConfig {
            warp: WarpMode::Wave {
                amplitude: 0.02,
                frequency: 4.0,
                phase: 0.0,
            },
            ..Default::default()
        };
        assert!(config.has_warp());
    }

    #[test]
    fn feedback_config_no_warp_when_none() {
        let config = FeedbackConfig {
            warp: WarpMode::None,
            ..Default::default()
        };
        assert!(!config.has_warp());
    }

    #[test]
    fn feedback_config_equality() {
        let a = FeedbackConfig::tunnel();
        let b = FeedbackConfig::tunnel();
        assert_eq!(a, b);

        let c = FeedbackConfig::trails();
        assert_ne!(a, c);
    }

    #[test]
    fn feedback_config_clone() {
        let original = FeedbackConfig::psychedelic();
        let cloned = original.clone();
        assert_eq!(original, cloned);
    }

    #[test]
    fn warp_mode_equality() {
        assert_eq!(WarpMode::None, WarpMode::None);
        assert_eq!(
            WarpMode::Radial { strength: 0.1 },
            WarpMode::Radial { strength: 0.1 }
        );
        assert_ne!(
            WarpMode::Radial { strength: 0.1 },
            WarpMode::Radial { strength: 0.2 }
        );
        assert_ne!(WarpMode::None, WarpMode::Radial { strength: 0.1 });
    }
}
