//! Dissolution effects for window close animations.
//!
//! Provides burn, dissolve, and explode effects for closing windows.

mod types;

pub use types::DissolveType;

use glam::Vec2;
use lumina::effects::{
    EffectId, EffectOutput, EffectTrigger, EffectTriggerKind, WindowEffect,
};
use lumina::{QuadInstance, Rect};

/// Dissolve effect configuration.
#[derive(Debug, Clone)]
pub struct DissolveConfig {
    /// Animation duration in seconds. Default: 0.5
    pub duration: f32,
    /// Noise scale for dissolve pattern. Default: 10.0
    pub noise_scale: f32,
    /// Ember/fire color for burn effect. Default: orange
    pub ember_color: [f32; 4],
    /// Enable particle enhancement. Default: true
    pub particles_enabled: bool,
}

impl Default for DissolveConfig {
    fn default() -> Self {
        Self {
            duration: 0.5,
            noise_scale: 10.0,
            ember_color: [1.0, 0.5, 0.1, 1.0],
            particles_enabled: true,
        }
    }
}

/// Dissolution effect for window close.
pub struct DissolveEffect {
    effect_type: DissolveType,
    config: DissolveConfig,
    progress: f32,
    active: bool,
    bounds: Rect,
    /// Center point for explosion effect
    center: Vec2,
}

impl DissolveEffect {
    /// Create a new dissolve effect.
    pub fn new(effect_type: DissolveType, config: DissolveConfig) -> Self {
        Self {
            effect_type,
            config,
            progress: 0.0,
            active: false,
            bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
            center: Vec2::ZERO,
        }
    }

    /// Create a standard dissolve effect.
    pub fn dissolve() -> Self {
        Self::new(DissolveType::Dissolve, DissolveConfig::default())
    }

    /// Create a burn effect.
    pub fn burn() -> Self {
        Self::new(DissolveType::Burn, DissolveConfig::default())
    }

    /// Create an explode effect.
    pub fn explode() -> Self {
        Self::new(DissolveType::Explode, DissolveConfig::default())
    }

    /// Get the effect type.
    pub fn effect_type(&self) -> DissolveType {
        self.effect_type
    }

    /// Get animation progress (0.0-1.0).
    pub fn progress(&self) -> f32 {
        self.progress
    }

    fn id_for_type(&self) -> EffectId {
        match self.effect_type {
            DissolveType::Dissolve => EffectId::Dissolve,
            DissolveType::Burn => EffectId::Burn,
            DissolveType::Explode => EffectId::Explode,
        }
    }
}

impl WindowEffect for DissolveEffect {
    fn name(&self) -> &'static str {
        match self.effect_type {
            DissolveType::Dissolve => "dissolve",
            DissolveType::Burn => "burn",
            DissolveType::Explode => "explode",
        }
    }

    fn id(&self) -> EffectId {
        self.id_for_type()
    }

    fn trigger_kinds(&self) -> &'static [EffectTriggerKind] {
        &[EffectTriggerKind::Close]
    }

    fn on_trigger(&mut self, trigger: EffectTrigger, bounds: Rect) {
        if let EffectTrigger::Close = trigger {
            self.bounds = bounds;
            self.center = Vec2::new(
                bounds.x + bounds.width * 0.5,
                bounds.y + bounds.height * 0.5,
            );
            self.progress = 0.0;
            self.active = true;
        }
    }

    fn update(&mut self, dt: f32) -> bool {
        if !self.active {
            return false;
        }

        self.progress += dt / self.config.duration;

        if self.progress >= 1.0 {
            self.progress = 1.0;
            self.active = false;
        }

        self.active
    }

    fn render<'a>(
        &'a self,
        base_instances: &'a [QuadInstance],
        output_buffer: &'a mut Vec<QuadInstance>,
    ) -> EffectOutput<'a> {
        if !self.active {
            return EffectOutput::passthrough(base_instances);
        }

        output_buffer.clear();

        // For dissolve effects, we modify the alpha/color of instances
        // based on a noise pattern and progress
        for base in base_instances {
            let mut quad = *base;

            // Simple fade based on progress for now
            // Full implementation would use noise-based masking
            match self.effect_type {
                DissolveType::Dissolve => {
                    // Fade out
                    quad.color[3] *= 1.0 - self.progress;
                }
                DissolveType::Burn => {
                    // Bottom-to-top burn with fire colors at edge
                    let burn_line = self.progress * 1.3;
                    let y_normalized =
                        (quad.position[1] - self.bounds.y) / self.bounds.height;

                    if y_normalized < burn_line {
                        quad.color[3] = 0.0; // Dissolved
                    } else if y_normalized < burn_line + 0.15 {
                        // Fire edge
                        let edge_t = (y_normalized - burn_line) / 0.15;
                        quad.color[0] = self.config.ember_color[0];
                        quad.color[1] = self.config.ember_color[1] * edge_t;
                        quad.color[2] = self.config.ember_color[2] * edge_t;
                    }
                }
                DissolveType::Explode => {
                    // Radial dissolve from center
                    let pos = Vec2::new(
                        quad.position[0] + quad.size[0] * 0.5,
                        quad.position[1] + quad.size[1] * 0.5,
                    );
                    let dist = (pos - self.center).length();
                    let max_dist = (self.bounds.width.max(self.bounds.height)) * 0.7;
                    let threshold = self.progress * max_dist;

                    if dist < threshold {
                        quad.color[3] = 0.0;
                    }
                }
            }

            if quad.color[3] > 0.01 {
                output_buffer.push(quad);
            }
        }

        EffectOutput::modified(output_buffer, true)
    }

    fn reset(&mut self) {
        self.progress = 0.0;
        self.active = false;
    }

    fn is_active(&self) -> bool {
        self.active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dissolve_creation() {
        let effect = DissolveEffect::dissolve();
        assert_eq!(effect.name(), "dissolve");
        assert!(!effect.is_active());
    }

    #[test]
    fn burn_creation() {
        let effect = DissolveEffect::burn();
        assert_eq!(effect.name(), "burn");
        assert_eq!(effect.id(), EffectId::Burn);
    }

    #[test]
    fn close_trigger_activates() {
        let mut effect = DissolveEffect::dissolve();
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        effect.on_trigger(EffectTrigger::Close, bounds);

        assert!(effect.is_active());
        assert_eq!(effect.progress(), 0.0);
    }

    #[test]
    fn animation_completes() {
        let mut effect = DissolveEffect::new(
            DissolveType::Dissolve,
            DissolveConfig {
                duration: 1.0,
                ..Default::default()
            },
        );
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        effect.on_trigger(EffectTrigger::Close, bounds);
        effect.update(1.0);

        assert!(!effect.is_active());
        assert!((effect.progress() - 1.0).abs() < 0.01);
    }
}
