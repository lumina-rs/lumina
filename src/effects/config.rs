//! Effect configuration types.
//!
//! This module provides configuration for enabling/disabling effects
//! and tuning their parameters at both global and per-window levels.

use std::collections::HashSet;

/// Typed effect identifier.
///
/// Used for enabling/disabling specific effects without string matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectId {
    /// Wobbly windows (mesh deformation on drag)
    Wobbly,
    /// Magic lamp minimize/restore animation
    MagicLamp,
    /// Noise-based dissolve on close
    Dissolve,
    /// Fire-edge burn effect on close
    Burn,
    /// Radial explosion effect on close
    Explode,
    /// Custom effect with user-defined ID
    Custom(u32),
}

/// Global effect configuration.
///
/// Controls which effects are enabled and their global parameters.
///
/// # Example
///
/// ```
/// use lumina::effects::{EffectConfig, EffectId};
///
/// let config = EffectConfig::new()
///     .enable(EffectId::Wobbly)
///     .enable(EffectId::MagicLamp)
///     .with_speed(1.2);
/// ```
#[derive(Debug, Clone)]
pub struct EffectConfig {
    /// Master enable/disable for all effects
    pub enabled: bool,
    /// Which effects are enabled globally
    enabled_effects: HashSet<EffectId>,
    /// Global parameters
    pub params: EffectParams,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            enabled_effects: HashSet::new(),
            params: EffectParams::default(),
        }
    }
}

impl EffectConfig {
    /// Create a new effect configuration with defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable a specific effect.
    #[must_use]
    pub fn enable(mut self, effect: EffectId) -> Self {
        self.enabled_effects.insert(effect);
        self
    }

    /// Disable a specific effect.
    #[must_use]
    pub fn disable(mut self, effect: EffectId) -> Self {
        self.enabled_effects.remove(&effect);
        self
    }

    /// Check if a specific effect is enabled.
    pub fn is_enabled(&self, effect: EffectId) -> bool {
        self.enabled && self.enabled_effects.contains(&effect)
    }

    /// Get all enabled effects.
    pub fn enabled_effects(&self) -> &HashSet<EffectId> {
        &self.enabled_effects
    }

    /// Set the global speed multiplier.
    #[must_use]
    pub fn with_speed(mut self, speed: f32) -> Self {
        self.params.speed = speed;
        self
    }

    /// Set the global intensity.
    #[must_use]
    pub fn with_intensity(mut self, intensity: f32) -> Self {
        self.params.intensity = intensity.clamp(0.0, 1.0);
        self
    }

    /// Enable the master switch.
    #[must_use]
    pub fn enabled(mut self) -> Self {
        self.enabled = true;
        self
    }

    /// Disable the master switch (turns off all effects).
    #[must_use]
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// Global effect parameters.
#[derive(Debug, Clone)]
pub struct EffectParams {
    /// Animation speed multiplier (1.0 = normal, 2.0 = double speed)
    pub speed: f32,
    /// Effect intensity (0.0 = subtle, 1.0 = full strength)
    pub intensity: f32,
}

impl Default for EffectParams {
    fn default() -> Self {
        Self {
            speed: 1.0,
            intensity: 1.0,
        }
    }
}

/// Per-window effect override.
///
/// Allows disabling effects for specific windows (e.g., dialogs shouldn't wobble).
///
/// # Example
///
/// ```
/// use lumina::effects::{WindowEffectOverride, EffectId};
///
/// // Dialogs: no wobbly, keep other effects
/// let dialog_override = WindowEffectOverride::new()
///     .disable_effect(EffectId::Wobbly);
///
/// // Video player: no effects at all
/// let video_override = WindowEffectOverride::new()
///     .disable_all();
/// ```
#[derive(Debug, Clone, Default)]
pub struct WindowEffectOverride {
    /// Disable all effects for this window
    disable_all: bool,
    /// Specific effects to disable
    disabled_effects: HashSet<EffectId>,
}

impl WindowEffectOverride {
    /// Create a new window override with no modifications.
    pub fn new() -> Self {
        Self::default()
    }

    /// Disable all effects for this window.
    #[must_use]
    pub fn disable_all(mut self) -> Self {
        self.disable_all = true;
        self
    }

    /// Disable a specific effect for this window.
    #[must_use]
    pub fn disable_effect(mut self, effect: EffectId) -> Self {
        self.disabled_effects.insert(effect);
        self
    }

    /// Check if all effects are disabled for this window.
    pub fn is_all_disabled(&self) -> bool {
        self.disable_all
    }

    /// Check if a specific effect is disabled for this window.
    pub fn is_effect_disabled(&self, effect: EffectId) -> bool {
        self.disable_all || self.disabled_effects.contains(&effect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_builder() {
        let config = EffectConfig::new()
            .enable(EffectId::Wobbly)
            .enable(EffectId::MagicLamp)
            .with_speed(1.5);

        assert!(config.is_enabled(EffectId::Wobbly));
        assert!(config.is_enabled(EffectId::MagicLamp));
        assert!(!config.is_enabled(EffectId::Dissolve));
        assert_eq!(config.params.speed, 1.5);
    }

    #[test]
    fn config_master_switch() {
        let config = EffectConfig::new()
            .enable(EffectId::Wobbly)
            .disabled();

        // Effect is in the set but master switch is off
        assert!(!config.is_enabled(EffectId::Wobbly));
    }

    #[test]
    fn config_disable_effect() {
        let config = EffectConfig::new()
            .enable(EffectId::Wobbly)
            .enable(EffectId::MagicLamp)
            .disable(EffectId::Wobbly);

        assert!(!config.is_enabled(EffectId::Wobbly));
        assert!(config.is_enabled(EffectId::MagicLamp));
    }

    #[test]
    fn intensity_clamping() {
        let config = EffectConfig::new().with_intensity(1.5);
        assert_eq!(config.params.intensity, 1.0);

        let config = EffectConfig::new().with_intensity(-0.5);
        assert_eq!(config.params.intensity, 0.0);
    }

    #[test]
    fn window_override_disable_all() {
        let override_ = WindowEffectOverride::new().disable_all();

        assert!(override_.is_all_disabled());
        assert!(override_.is_effect_disabled(EffectId::Wobbly));
        assert!(override_.is_effect_disabled(EffectId::MagicLamp));
    }

    #[test]
    fn window_override_specific() {
        let override_ = WindowEffectOverride::new()
            .disable_effect(EffectId::Wobbly);

        assert!(!override_.is_all_disabled());
        assert!(override_.is_effect_disabled(EffectId::Wobbly));
        assert!(!override_.is_effect_disabled(EffectId::MagicLamp));
    }

    #[test]
    fn effect_id_equality() {
        assert_eq!(EffectId::Wobbly, EffectId::Wobbly);
        assert_ne!(EffectId::Wobbly, EffectId::MagicLamp);
        assert_eq!(EffectId::Custom(42), EffectId::Custom(42));
        assert_ne!(EffectId::Custom(1), EffectId::Custom(2));
    }

    #[test]
    fn effect_id_hash() {
        let mut set = HashSet::new();
        set.insert(EffectId::Wobbly);
        set.insert(EffectId::Custom(100));

        assert!(set.contains(&EffectId::Wobbly));
        assert!(set.contains(&EffectId::Custom(100)));
        assert!(!set.contains(&EffectId::Custom(101)));
    }
}
