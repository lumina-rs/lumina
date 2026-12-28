//! Configuration types for feedback visual effects.

/// Warp modes for feedback texture distortion.
///
/// These shader-based distortions are applied to the feedback texture
/// before compositing, creating classic visual effects.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum WarpMode {
    /// No distortion - feedback is applied without spatial transformation.
    #[default]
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
#[non_exhaustive]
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
    /// Builds a feedback configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this feedback configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Creates a classic tunnel effect.
    ///
    /// Zoom in with rotation creates the iconic infinite tunnel visualization.
    pub fn tunnel() -> Self {
        Self {
            decay: 0.85,
            zoom: 1.03,
            rotation: 0.015,
            warp: WarpMode::Radial { strength: 0.01 },
            ..Default::default()
        }
    }

    /// Creates simple motion trails without transformation.
    ///
    /// Previous frames fade gradually, leaving ghost images
    /// of moving elements.
    pub fn trails() -> Self {
        Self {
            decay: 0.72,
            ..Default::default()
        }
    }

    /// Creates a psychedelic swirl effect.
    ///
    /// Combines rotation with swirl warp for a trippy,
    /// spiraling visualization.
    pub fn psychedelic() -> Self {
        Self {
            decay: 0.85,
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
            decay: 0.81,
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

    /// Maximum distance in normalized UV units that pixels can move due to warp.
    ///
    /// Used for damage region expansion in partial redraws. When a feedback
    /// transform is applied, pixels can move by this distance, so the damage
    /// region must be expanded accordingly.
    ///
    /// This includes both warp distortion and linear transforms (zoom, translation).
    /// Rotation doesn't expand the damage region since it's a rotation around center.
    pub fn max_warp_distance(&self) -> f32 {
        // Start with translation distance
        let translation_dist = (self.translation[0] * self.translation[0]
            + self.translation[1] * self.translation[1])
            .sqrt();

        // Zoom expands from center - at edges, distance is (zoom - 1) * 0.5
        let zoom_dist = if self.zoom > 1.0 {
            (self.zoom - 1.0) * 0.5
        } else if self.zoom < 1.0 {
            (1.0 - self.zoom) * 0.5
        } else {
            0.0
        };

        // Warp mode contribution
        let warp_dist = match &self.warp {
            WarpMode::None => 0.0,
            WarpMode::Radial { strength } => {
                // Radial distortion - approximate max displacement
                strength.abs() * 0.5
            }
            WarpMode::Swirl { strength, .. } => {
                // Swirl rotates pixels - approximate max displacement
                strength.abs() * 0.25
            }
            WarpMode::Wave { amplitude, .. } => {
                // Wave directly displaces by amplitude
                *amplitude
            }
        };

        // Return maximum of all contributors
        translation_dist.max(zoom_dist).max(warp_dist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!((config.decay - 0.85).abs() < 0.001);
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
        assert!((config.decay - 0.72).abs() < 0.001);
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
        assert!((config.decay - 0.85).abs() < 0.001);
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
        assert!((config.decay - 0.81).abs() < 0.001);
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
        let cloned = original;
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

    #[test]
    fn max_warp_distance_default_is_zero() {
        let config = FeedbackConfig::default();
        assert!(config.max_warp_distance().abs() < 0.001);
    }

    #[test]
    fn max_warp_distance_with_translation() {
        let config = FeedbackConfig {
            translation: [0.03, 0.04], // Pythagorean triple: distance = 0.05
            ..Default::default()
        };
        let dist = config.max_warp_distance();
        assert!((dist - 0.05).abs() < 0.001);
    }

    #[test]
    fn max_warp_distance_with_zoom_in() {
        let config = FeedbackConfig {
            zoom: 1.1, // 10% zoom in -> max edge distance = 0.05
            ..Default::default()
        };
        let dist = config.max_warp_distance();
        assert!((dist - 0.05).abs() < 0.001);
    }

    #[test]
    fn max_warp_distance_with_zoom_out() {
        let config = FeedbackConfig {
            zoom: 0.9, // 10% zoom out -> max edge distance = 0.05
            ..Default::default()
        };
        let dist = config.max_warp_distance();
        assert!((dist - 0.05).abs() < 0.001);
    }

    #[test]
    fn max_warp_distance_with_radial_warp() {
        let config = FeedbackConfig {
            warp: WarpMode::Radial { strength: 0.2 },
            ..Default::default()
        };
        let dist = config.max_warp_distance();
        // Radial: strength * 0.5 = 0.1
        assert!((dist - 0.1).abs() < 0.001);
    }

    #[test]
    fn max_warp_distance_with_wave() {
        let config = FeedbackConfig {
            warp: WarpMode::Wave {
                amplitude: 0.08,
                frequency: 4.0,
                phase: 0.0,
            },
            ..Default::default()
        };
        let dist = config.max_warp_distance();
        // Wave: amplitude directly
        assert!((dist - 0.08).abs() < 0.001);
    }

    #[test]
    fn max_warp_distance_returns_maximum() {
        // Multiple contributors - should return the largest
        let config = FeedbackConfig {
            zoom: 1.02,                               // 0.01
            translation: [0.02, 0.0],                 // 0.02
            warp: WarpMode::Radial { strength: 0.1 }, // 0.05
            ..Default::default()
        };
        let dist = config.max_warp_distance();
        // Should be radial warp distance = 0.05
        assert!((dist - 0.05).abs() < 0.001);
    }
}
