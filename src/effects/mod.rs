//! Compositor effects infrastructure.
//!
//! This module provides the core types for implementing Compiz-style
//! window effects like wobbly windows, magic lamp minimize, and dissolve.
//!
//! # Architecture
//!
//! The effects system uses a trait-based design:
//!
//! - [`WindowEffect`]: Trait implemented by each effect type
//! - [`EffectRegistry`]: Manages active effects and dispatches triggers
//! - [`EffectConfig`]: Global configuration for enabling/tuning effects
//! - [`WindowEffectOverride`]: Per-window effect overrides
//!
//! # Usage
//!
//! Effects are implemented in the `lumina-effects` crate and registered
//! with the compositor:
//!
//! ```ignore
//! use lumina::effects::{EffectRegistry, EffectConfig, EffectId};
//! use lumina_effects::{WobblyEffect, WobblyConfig};
//!
//! // Create registry and register effects
//! let mut registry = EffectRegistry::new();
//! registry.register(Box::new(WobblyEffect::new(WobblyConfig::default())));
//!
//! // Configure which effects are active
//! let config = EffectConfig::new().enable(EffectId::Wobbly);
//! registry.set_config(config);
//!
//! // Dispatch triggers from window events
//! registry.dispatch(window_id, EffectTrigger::DragStart { position });
//!
//! // In render loop
//! registry.update(dt);
//! let output = registry.render(window_id, &base_instances, &mut buffer);
//! ```

mod config;
mod trigger;

pub use config::{EffectConfig, EffectId, EffectParams, WindowEffectOverride};
pub use trigger::{EffectTrigger, EffectTriggerKind};

use crate::backend::buffers::QuadInstance;
use crate::layout::Rect;
use std::collections::HashMap;

/// Output from an effect's render phase.
///
/// Contains the modified instances to render and status information.
pub struct EffectOutput<'a> {
    /// Modified quad instances (mesh-deformed or transformed)
    pub instances: &'a [QuadInstance],
    /// Optional additional instances (particles, glow, etc.)
    pub extras: Option<&'a [QuadInstance]>,
    /// Whether the effect is still animating
    pub active: bool,
}

impl<'a> EffectOutput<'a> {
    /// Create an output indicating no effect was applied.
    pub fn passthrough(instances: &'a [QuadInstance]) -> Self {
        Self {
            instances,
            extras: None,
            active: false,
        }
    }

    /// Create an output with modified instances.
    pub fn modified(instances: &'a [QuadInstance], active: bool) -> Self {
        Self {
            instances,
            extras: None,
            active,
        }
    }

    /// Create an output with extras (particles, etc.).
    pub fn with_extras(
        instances: &'a [QuadInstance],
        extras: &'a [QuadInstance],
        active: bool,
    ) -> Self {
        Self {
            instances,
            extras: Some(extras),
            active,
        }
    }
}

/// Core effect trait implemented by all window effects.
///
/// Effects handle the lifecycle of visual transformations applied to windows.
/// They receive triggers, update their internal state, and produce modified
/// instances for rendering.
///
/// # Implementation Notes
///
/// - `update()` should be pure physics/animation logic with no allocations
/// - `render()` should generate instances without GPU operations
/// - Effects must be `Send + Sync` for multi-threaded compositors
pub trait WindowEffect: Send + Sync {
    /// Human-readable name for debugging and configuration.
    fn name(&self) -> &'static str;

    /// The effect ID for configuration matching.
    fn id(&self) -> EffectId;

    /// Which trigger kinds this effect responds to.
    ///
    /// Return a static slice of trigger kinds. The registry uses this
    /// to efficiently dispatch only relevant triggers to each effect.
    fn trigger_kinds(&self) -> &'static [EffectTriggerKind];

    /// Called when a matching trigger event occurs.
    ///
    /// The `window_bounds` parameter provides the current window geometry
    /// for effects that need spatial information.
    fn on_trigger(&mut self, trigger: EffectTrigger, window_bounds: Rect);

    /// Update physics/animation state.
    ///
    /// Called every frame with the time delta in seconds.
    /// Returns `true` if the effect is still animating, `false` when complete.
    ///
    /// This method should be allocation-free for performance.
    fn update(&mut self, dt: f32) -> bool;

    /// Apply the effect to instances for rendering.
    ///
    /// Takes the base instances and an output buffer, returns an `EffectOutput`
    /// containing the modified instances.
    ///
    /// If the effect is not active, implementations should return
    /// `EffectOutput::passthrough(base_instances)`.
    fn render<'a>(
        &'a self,
        base_instances: &'a [QuadInstance],
        output_buffer: &'a mut Vec<QuadInstance>,
    ) -> EffectOutput<'a>;

    /// Reset the effect to its initial state.
    ///
    /// Called when a window is destroyed or effects are disabled.
    fn reset(&mut self);

    /// Check if the effect is currently active/animating.
    fn is_active(&self) -> bool;
}

/// Unique identifier for a window in the effect system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub u64);

impl From<u64> for WindowId {
    fn from(id: u64) -> Self {
        Self(id)
    }
}

/// Per-window effect state.
struct WindowEffectState {
    /// Active effects for this window
    effects: Vec<Box<dyn WindowEffect>>,
    /// Window bounds (updated on triggers)
    bounds: Rect,
    /// Per-window override configuration
    override_config: Option<WindowEffectOverride>,
}

impl WindowEffectState {
    fn new(bounds: Rect) -> Self {
        Self {
            effects: Vec::new(),
            bounds,
            override_config: None,
        }
    }
}

/// Registry for managing window effects.
///
/// The registry maintains per-window effect instances and handles
/// trigger dispatch, updates, and rendering integration.
///
/// # Example
///
/// ```
/// use lumina::effects::{EffectRegistry, EffectConfig, EffectId, WindowId};
///
/// let mut registry = EffectRegistry::new();
///
/// // Configure enabled effects
/// let config = EffectConfig::new()
///     .enable(EffectId::Wobbly)
///     .enable(EffectId::MagicLamp);
/// registry.set_config(config);
///
/// // Register a window
/// let window_id = WindowId(1);
/// registry.register_window(window_id, lumina::Rect::new(0.0, 0.0, 800.0, 600.0));
/// ```
pub struct EffectRegistry {
    /// Global configuration
    config: EffectConfig,
    /// Per-window effect state
    windows: HashMap<WindowId, WindowEffectState>,
    /// Effect factory functions (create instances for new windows)
    factories: Vec<Box<dyn Fn() -> Box<dyn WindowEffect> + Send + Sync>>,
    /// Shared output buffer to avoid allocations (reserved for compositor integration)
    #[allow(dead_code)]
    output_buffer: Vec<QuadInstance>,
    /// Shared extras buffer for particles etc. (reserved for compositor integration)
    #[allow(dead_code)]
    extras_buffer: Vec<QuadInstance>,
}

impl Default for EffectRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectRegistry {
    /// Create a new empty effect registry.
    pub fn new() -> Self {
        Self {
            config: EffectConfig::default(),
            windows: HashMap::new(),
            factories: Vec::new(),
            output_buffer: Vec::with_capacity(1024),
            extras_buffer: Vec::with_capacity(256),
        }
    }

    /// Set the global effect configuration.
    pub fn set_config(&mut self, config: EffectConfig) {
        self.config = config;
    }

    /// Get the current configuration.
    pub fn config(&self) -> &EffectConfig {
        &self.config
    }

    /// Register an effect factory.
    ///
    /// The factory will be called to create effect instances for each new window.
    pub fn register_effect<F>(&mut self, factory: F)
    where
        F: Fn() -> Box<dyn WindowEffect> + Send + Sync + 'static,
    {
        self.factories.push(Box::new(factory));
    }

    /// Register a window with the effect system.
    ///
    /// Creates effect instances for the window based on registered factories.
    pub fn register_window(&mut self, window_id: WindowId, bounds: Rect) {
        let mut state = WindowEffectState::new(bounds);

        // Create effect instances from factories
        for factory in &self.factories {
            let effect = factory();
            // Only add if the effect is enabled
            if self.config.is_enabled(effect.id()) {
                state.effects.push(effect);
            }
        }

        self.windows.insert(window_id, state);
    }

    /// Unregister a window from the effect system.
    pub fn unregister_window(&mut self, window_id: WindowId) {
        self.windows.remove(&window_id);
    }

    /// Set a per-window effect override.
    pub fn set_window_override(&mut self, window_id: WindowId, override_config: WindowEffectOverride) {
        if let Some(state) = self.windows.get_mut(&window_id) {
            state.override_config = Some(override_config);
        }
    }

    /// Clear a per-window effect override.
    pub fn clear_window_override(&mut self, window_id: WindowId) {
        if let Some(state) = self.windows.get_mut(&window_id) {
            state.override_config = None;
        }
    }

    /// Dispatch a trigger to all relevant effects for a window.
    pub fn dispatch(&mut self, window_id: WindowId, trigger: EffectTrigger) {
        let Some(state) = self.windows.get_mut(&window_id) else {
            return;
        };

        // Check per-window override
        if let Some(ref override_config) = state.override_config
            && override_config.is_all_disabled()
        {
            return;
        }

        let trigger_kind = trigger.kind();
        let bounds = state.bounds;

        for effect in &mut state.effects {
            // Check if effect is enabled globally
            if !self.config.is_enabled(effect.id()) {
                continue;
            }

            // Check per-window override
            if let Some(ref override_config) = state.override_config
                && override_config.is_effect_disabled(effect.id())
            {
                continue;
            }

            // Check if effect responds to this trigger kind
            if effect.trigger_kinds().contains(&trigger_kind) {
                effect.on_trigger(trigger, bounds);
            }
        }
    }

    /// Update all active effects.
    ///
    /// Call this once per frame with the time delta in seconds.
    pub fn update(&mut self, dt: f32) {
        let speed = self.config.params.speed;
        let adjusted_dt = dt * speed;

        for state in self.windows.values_mut() {
            for effect in &mut state.effects {
                if effect.is_active() {
                    effect.update(adjusted_dt);
                }
            }
        }
    }

    /// Update window bounds (e.g., after move/resize).
    pub fn update_window_bounds(&mut self, window_id: WindowId, bounds: Rect) {
        if let Some(state) = self.windows.get_mut(&window_id) {
            state.bounds = bounds;
        }
    }

    /// Check if any effect is active for a window.
    pub fn has_active_effects(&self, window_id: WindowId) -> bool {
        self.windows
            .get(&window_id)
            .map(|state| state.effects.iter().any(|e| e.is_active()))
            .unwrap_or(false)
    }

    /// Get the number of registered windows.
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    /// Get the number of registered effect factories.
    pub fn effect_count(&self) -> usize {
        self.factories.len()
    }

    /// Apply active effects to window instances.
    ///
    /// Takes base instances and returns modified instances through the output buffer.
    /// If no effects are active, returns a reference to the original instances.
    ///
    /// This is the main integration point for the compositor. Call this method
    /// to get the final instances to render for a window.
    ///
    /// # Arguments
    /// * `window_id` - The window to apply effects for
    /// * `base_instances` - The original quad instances for the window
    ///
    /// # Returns
    /// An `EffectOutput` containing either the modified instances or a passthrough
    /// to the original instances.
    pub fn render<'a>(
        &'a mut self,
        window_id: WindowId,
        base_instances: &'a [QuadInstance],
    ) -> EffectOutput<'a> {
        let Some(state) = self.windows.get_mut(&window_id) else {
            return EffectOutput::passthrough(base_instances);
        };

        // Find first active effect (effects are mutually exclusive per window)
        let active_effect = state.effects.iter_mut().find(|e| e.is_active());

        let Some(effect) = active_effect else {
            return EffectOutput::passthrough(base_instances);
        };

        // Use the shared output buffer
        self.output_buffer.clear();

        // Apply the effect transformation
        effect.render(base_instances, &mut self.output_buffer)
    }

    /// Get the extras buffer for particle rendering.
    ///
    /// Returns the shared extras buffer which can be used for particle
    /// effects and other supplemental rendering. Call this after `render()`
    /// to get any extra instances that should be rendered on top.
    pub fn extras(&self) -> &[QuadInstance] {
        &self.extras_buffer
    }

    /// Clear the extras buffer.
    ///
    /// Call this at the start of each frame before rendering.
    pub fn clear_extras(&mut self) {
        self.extras_buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    // Mock effect for testing
    struct MockEffect {
        name: &'static str,
        id: EffectId,
        triggers: &'static [EffectTriggerKind],
        active: bool,
        trigger_count: u32,
        update_count: u32,
    }

    impl MockEffect {
        fn new(name: &'static str, id: EffectId, triggers: &'static [EffectTriggerKind]) -> Self {
            Self {
                name,
                id,
                triggers,
                active: false,
                trigger_count: 0,
                update_count: 0,
            }
        }
    }

    impl WindowEffect for MockEffect {
        fn name(&self) -> &'static str {
            self.name
        }

        fn id(&self) -> EffectId {
            self.id
        }

        fn trigger_kinds(&self) -> &'static [EffectTriggerKind] {
            self.triggers
        }

        fn on_trigger(&mut self, _trigger: EffectTrigger, _bounds: Rect) {
            self.trigger_count += 1;
            self.active = true;
        }

        fn update(&mut self, _dt: f32) -> bool {
            self.update_count += 1;
            self.active
        }

        fn render<'a>(
            &'a self,
            base_instances: &'a [QuadInstance],
            _output_buffer: &'a mut Vec<QuadInstance>,
        ) -> EffectOutput<'a> {
            EffectOutput::passthrough(base_instances)
        }

        fn reset(&mut self) {
            self.active = false;
            self.trigger_count = 0;
            self.update_count = 0;
        }

        fn is_active(&self) -> bool {
            self.active
        }
    }

    #[test]
    fn registry_creation() {
        let registry = EffectRegistry::new();
        assert_eq!(registry.window_count(), 0);
        assert_eq!(registry.effect_count(), 0);
    }

    #[test]
    fn register_window() {
        let mut registry = EffectRegistry::new();
        let window_id = WindowId(1);
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        registry.register_window(window_id, bounds);
        assert_eq!(registry.window_count(), 1);
    }

    #[test]
    fn unregister_window() {
        let mut registry = EffectRegistry::new();
        let window_id = WindowId(1);
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        registry.register_window(window_id, bounds);
        registry.unregister_window(window_id);
        assert_eq!(registry.window_count(), 0);
    }

    #[test]
    fn config_builder_chain() {
        let config = EffectConfig::new()
            .enable(EffectId::Wobbly)
            .enable(EffectId::MagicLamp)
            .with_speed(1.5)
            .with_intensity(0.8);

        assert!(config.is_enabled(EffectId::Wobbly));
        assert!(config.is_enabled(EffectId::MagicLamp));
        assert!(!config.is_enabled(EffectId::Dissolve));
        assert_eq!(config.params.speed, 1.5);
        assert_eq!(config.params.intensity, 0.8);
    }

    #[test]
    fn effect_output_passthrough() {
        let instances = vec![QuadInstance::default()];
        let output = EffectOutput::passthrough(&instances);

        assert_eq!(output.instances.len(), 1);
        assert!(output.extras.is_none());
        assert!(!output.active);
    }

    #[test]
    fn window_id_from_u64() {
        let id: WindowId = 42u64.into();
        assert_eq!(id.0, 42);
    }

    #[test]
    fn dispatch_respects_trigger_kinds() {
        let mut registry = EffectRegistry::new();

        // Register factory that creates effect responding only to DragStart
        static DRAG_TRIGGERS: &[EffectTriggerKind] = &[EffectTriggerKind::DragStart];
        registry.register_effect(|| {
            Box::new(MockEffect::new("drag_only", EffectId::Wobbly, DRAG_TRIGGERS))
        });

        let config = EffectConfig::new().enable(EffectId::Wobbly);
        registry.set_config(config);

        let window_id = WindowId(1);
        registry.register_window(window_id, Rect::new(0.0, 0.0, 800.0, 600.0));

        // DragStart should trigger
        registry.dispatch(window_id, EffectTrigger::DragStart { position: Vec2::ZERO });
        assert!(registry.has_active_effects(window_id));
    }

    #[test]
    fn dispatch_respects_config() {
        let mut registry = EffectRegistry::new();

        static TRIGGERS: &[EffectTriggerKind] = &[EffectTriggerKind::DragStart];
        registry.register_effect(|| {
            Box::new(MockEffect::new("test", EffectId::Wobbly, TRIGGERS))
        });

        // Don't enable the effect
        let config = EffectConfig::new();
        registry.set_config(config);

        let window_id = WindowId(1);
        registry.register_window(window_id, Rect::new(0.0, 0.0, 800.0, 600.0));

        // Should not create effect instance since not enabled
        registry.dispatch(window_id, EffectTrigger::DragStart { position: Vec2::ZERO });
        // Window exists but no effects active
        assert!(!registry.has_active_effects(window_id));
    }

    #[test]
    fn window_override_disables_effect() {
        let mut registry = EffectRegistry::new();

        static TRIGGERS: &[EffectTriggerKind] = &[EffectTriggerKind::DragStart];
        registry.register_effect(|| {
            Box::new(MockEffect::new("test", EffectId::Wobbly, TRIGGERS))
        });

        let config = EffectConfig::new().enable(EffectId::Wobbly);
        registry.set_config(config);

        let window_id = WindowId(1);
        registry.register_window(window_id, Rect::new(0.0, 0.0, 800.0, 600.0));

        // Set override to disable wobbly
        registry.set_window_override(
            window_id,
            WindowEffectOverride::new().disable_effect(EffectId::Wobbly),
        );

        registry.dispatch(window_id, EffectTrigger::DragStart { position: Vec2::ZERO });
        assert!(!registry.has_active_effects(window_id));
    }
}
